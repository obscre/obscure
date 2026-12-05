// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! Microsoft sign-in with a device code, and the accounts it gives.
//!
//! The player enters a short code at a Microsoft address on any device.
//! Obscure then gets Xbox Live, XSTS, and Minecraft tokens, checks that the
//! account owns Minecraft: Java Edition, and reads the profile.
//!
//! Only the Microsoft refresh token is saved, in the OS keychain. Obscure
//! never falls back to a file by itself: when no keychain works, sign-in says
//! so with [`Saved::StorageUnavailable`], and the caller may then ask for
//! [`Accounts::store_in_file`]. Without that, the account lasts for this run
//! only. Access tokens stay in memory.
//!
//! The browser sign-in will come later, next to [`Accounts::begin_sign_in`].

mod flow;
mod store;

use std::collections::HashMap;
use std::fmt;
use std::future::{Future, poll_fn};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::{Duration, Instant};

use keyring_core::CredentialStore;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use tokio::task::spawn_blocking;

use self::flow::Net;
use self::store::{AccountsFile, Listed};
pub use self::store::{MAX_KEYCHAIN_SECRET, StorageProblem};
use crate::clock::Clock;
use crate::launch::Account;
use crate::net::Client;
use crate::{Error, Result};

/// Obscure's Microsoft app registration. A public client: there is no secret.
/// This is the only place it is written.
pub const CLIENT_ID: &str = "ba1e93e6-1db4-40c3-a43a-2b38ed56f1a3";
/// `offline_access` is what makes Microsoft give a refresh token.
const SCOPES: &str = "XboxLive.signin offline_access";
/// A Minecraft token with less left than this is renewed before a launch.
const RENEW_BEFORE: Duration = Duration::from_secs(5 * 60);

/// Where each service is. Tests point these at a local server.
#[derive(Clone, Debug)]
pub struct Endpoints {
    /// Microsoft's OAuth endpoints for personal accounts.
    pub microsoft: String,
    pub xbox: String,
    pub xsts: String,
    pub minecraft: String,
}

impl Endpoints {
    pub fn official() -> Self {
        Self {
            microsoft: "https://login.microsoftonline.com/consumers/oauth2/v2.0".to_owned(),
            xbox: "https://user.auth.xboxlive.com".to_owned(),
            xsts: "https://xsts.auth.xboxlive.com".to_owned(),
            minecraft: "https://api.minecraftservices.com".to_owned(),
        }
    }
}

/// A token. It has no `Display` or `Serialize`, and its debug output is empty.
#[derive(Clone)]
pub(crate) struct Secret(String);

impl Secret {
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

/// Their debug output is empty, so that tokens, names, and codes cannot end up
/// in a log.
macro_rules! hide_debug_output {
    ($($name:ident),+) => {
        $(impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        })+
    };
}
hide_debug_output!(
    Secret,
    DeviceCode,
    AccountSummary,
    SignedIn,
    LaunchAccount,
    Accounts
);

/// An Xbox refusal. The codes come from the Minecraft Wiki's "Microsoft
/// authentication" page and from OneLauncher's `friendly_xbox_error`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XboxProblem {
    /// 2148916233
    NoXboxAccount,
    /// 2148916235
    RegionUnavailable,
    /// 2148916238
    ChildNeedsFamily,
    /// 2148916229. From OneLauncher only, not the wiki, so its message only
    /// suggests a cause.
    Restricted,
    /// 2148916227
    Banned,
    /// 2148916236 and 2148916237
    AdultVerification,
    /// 2148916234. From OneLauncher only, not the wiki, so its message only
    /// suggests a cause.
    TermsNotAccepted,
    Other(u64),
}

impl XboxProblem {
    pub fn from_code(code: u64) -> Self {
        match code {
            2_148_916_233 => Self::NoXboxAccount,
            2_148_916_235 => Self::RegionUnavailable,
            2_148_916_238 => Self::ChildNeedsFamily,
            // OneLauncher only, not on the Minecraft Wiki. Unconfirmed: the
            // message is cautious.
            2_148_916_229 => Self::Restricted,
            2_148_916_227 => Self::Banned,
            2_148_916_236 | 2_148_916_237 => Self::AdultVerification,
            // OneLauncher only, not on the Minecraft Wiki. Unconfirmed: the
            // message is cautious.
            2_148_916_234 => Self::TermsNotAccepted,
            code => Self::Other(code),
        }
    }
}

impl fmt::Display for XboxProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoXboxAccount => {
                "this Microsoft account has no Xbox profile yet: create one at xbox.com, then sign in again"
            }
            Self::RegionUnavailable => "Xbox Live is not available in this account's country or region",
            Self::ChildNeedsFamily => {
                "this is a child account: an adult must add it to a Microsoft family group before it can sign in"
            }
            Self::Restricted => {
                "Xbox restricted this account's sign-in (error 2148916229). This may be a child account that an adult must add to a Microsoft family group"
            }
            Self::Banned => "this account is banned from Xbox",
            Self::AdultVerification => {
                "this account needs adult verification on the Xbox website before it can sign in"
            }
            Self::TermsNotAccepted => {
                "Xbox refused the sign-in (error 2148916234). This may mean the account has not accepted the Xbox terms: signing in at xbox.com may show them"
            }
            Self::Other(code) => return write!(f, "Xbox refused the sign-in (error {code})"),
        })
    }
}

/// A local ID: base 36, so it is safe as a keychain name and in a file.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AccountId(String);

impl AccountId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn from_number(mut number: u64) -> Self {
        let mut digits = Vec::new();
        loop {
            digits.push(char::from_digit((number % 36) as u32, 36).unwrap_or('0'));
            number /= 36;
            if number == 0 {
                break;
            }
        }
        Self(digits.into_iter().rev().collect())
    }
}

impl TryFrom<String> for AccountId {
    type Error = Error;

    fn try_from(id: String) -> Result<Self> {
        let valid = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
        match !id.is_empty() && id.len() <= 16 && id.chars().all(valid) {
            true => Ok(Self(id)),
            false => Err(Error::AccountNotFound),
        }
    }
}

impl FromStr for AccountId {
    type Err = Error;

    fn from_str(id: &str) -> Result<Self> {
        id.to_owned().try_into()
    }
}

impl From<AccountId> for String {
    fn from(id: AccountId) -> Self {
        id.0
    }
}

impl fmt::Display for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where an account's refresh token is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Storage {
    Keychain,
    /// The player chose a file only they may read.
    File,
    /// Nowhere: the account lasts until Obscure closes.
    ThisRunOnly,
}

/// A code for the player to enter at [`verification_uri`](Self::verification_uri).
/// The UI must warn never to enter a code that someone else gave them.
pub struct DeviceCode {
    pub user_code: String,
    /// Checked to be plain HTTPS on a Microsoft host.
    pub verification_uri: String,
    pub expires_in: Duration,
    pub interval: Duration,
    device_code: Secret,
    started: Instant,
}

/// Stops a sign-in at once, also in the middle of a request.
#[derive(Clone, Default)]
pub struct Cancel(Arc<CancelState>);

#[derive(Default)]
struct CancelState {
    cancelled: AtomicBool,
    notify: Notify,
}

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::SeqCst);
        self.0.notify.notify_waiters();
    }

    fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::SeqCst)
    }

    /// Runs `work` until it ends or this is cancelled.
    async fn run<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        let mut notified = pin!(self.0.notify.notified());
        notified.as_mut().enable();
        if self.is_cancelled() {
            return Err(Error::SignInCancelled);
        }
        let mut work = pin!(work);
        poll_fn(|cx| {
            if notified.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Err(Error::SignInCancelled));
            }
            work.as_mut().poll(cx)
        })
        .await
    }
}

/// What an account list shows. It holds no token.
#[derive(Clone)]
pub struct AccountSummary {
    pub id: AccountId,
    /// Without dashes.
    pub uuid: String,
    pub name: String,
    pub storage: Storage,
    /// The saved sign-in stopped working.
    pub needs_sign_in: bool,
    pub selected: bool,
}

/// Where a sign-in's refresh token went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Saved {
    Keychain,
    /// The account was already kept in the file, as the player chose before.
    File,
    /// Nothing was saved. The account works until Obscure closes, unless the
    /// player agrees to [`Accounts::store_in_file`].
    StorageUnavailable(StorageProblem),
}

pub struct SignedIn {
    pub account: AccountSummary,
    pub saved: Saved,
}

/// Something the player should know, although the launch can go ahead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warning {
    /// Microsoft replaced the refresh token and the new one could not be
    /// saved. This run works, but the next one will need a new sign-in.
    NotSaved(StorageProblem),
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSaved(problem) => write!(
                f,
                "the renewed sign-in could not be saved ({problem}): you will need to sign in again next time"
            ),
        }
    }
}

/// What piece 3's launch arguments need, and any warning for the player.
pub struct LaunchAccount {
    pub account: Account,
    pub warning: Option<Warning>,
}

/// The accounts, their tokens, and sign-in. Cheap to clone.
#[derive(Clone)]
pub struct Accounts {
    inner: Arc<Inner>,
}

struct Inner {
    root: PathBuf,
    keychain: Option<Arc<CredentialStore>>,
    client: Client,
    clock: Arc<dyn Clock>,
    endpoints: Endpoints,
    state: Mutex<State>,
    /// Microsoft replaces the refresh token on every use, so two renewals of
    /// one account at once would lose one of them.
    renewing: Mutex<HashMap<AccountId, Arc<tokio::sync::Mutex<()>>>>,
}

struct State {
    file: AccountsFile,
    /// Accounts whose token is saved nowhere.
    this_run: Vec<Listed>,
    sessions: HashMap<AccountId, Session>,
}

/// What is only in memory.
#[derive(Default)]
struct Session {
    minecraft: Option<(Secret, u64)>,
    /// Set when the refresh token is not saved, or saving a new one failed.
    refresh: Option<Secret>,
}

impl Accounts {
    /// `keychain` is the OS keychain from [`os_keychain`], or `None` if there
    /// is none. Nothing is sent until a sign-in or a launch asks.
    pub fn open(
        root: &Path,
        keychain: Option<Arc<CredentialStore>>,
        client: Client,
        clock: Arc<dyn Clock>,
        endpoints: Endpoints,
    ) -> Result<Self> {
        let file = store::read_accounts(root)?;
        Ok(Self {
            inner: Arc::new(Inner {
                root: root.to_path_buf(),
                keychain,
                client,
                clock,
                endpoints,
                state: Mutex::new(State {
                    file,
                    this_run: Vec::new(),
                    sessions: HashMap::new(),
                }),
                renewing: Mutex::new(HashMap::new()),
            }),
        })
    }

    fn net(&self) -> Net<'_> {
        Net {
            client: &self.inner.client,
            clock: &*self.inner.clock,
            endpoints: &self.inner.endpoints,
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn renew_lock(&self, id: &AccountId) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self
            .inner
            .renewing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks.entry(id.clone()).or_default().clone()
    }

    pub fn list(&self) -> Vec<AccountSummary> {
        let state = self.state();
        let selected = state.file.selected.as_ref();
        let all = state.file.accounts.iter().chain(&state.this_run);
        all.map(|listed| summary(listed, selected)).collect()
    }

    pub fn select(&self, id: &AccountId) -> Result<()> {
        let mut state = self.state();
        if !state.knows(id) {
            return Err(Error::AccountNotFound);
        }
        state.file.selected = Some(id.clone());
        store::write_accounts(&self.inner.root, &state.file)
    }

    /// Step 1 of a sign-in. Show the code and address to the player, then call
    /// [`finish_sign_in`](Self::finish_sign_in).
    pub async fn begin_sign_in(&self) -> Result<DeviceCode> {
        flow::device_code(&self.net()).await
    }

    /// Waits for the player, then gets the account. Signing in to an account
    /// that is already listed updates it.
    pub async fn finish_sign_in(&self, code: &DeviceCode, cancel: &Cancel) -> Result<SignedIn> {
        let net = self.net();
        let session = cancel
            .run(async {
                let tokens = flow::wait_for_player(&net, code).await?;
                let session = flow::minecraft(&net, &tokens.access).await?;
                Ok((tokens.refresh, session))
            })
            .await?;
        let (refresh, session) = session;

        let id = self.id_for(&session.uuid);
        let lock = self.renew_lock(&id);
        let _renewing = lock.lock().await;
        let previous = self.state().find(&id).map(|listed| listed.storage);
        let saved = match previous {
            Some(Storage::File) => {
                self.save_file(&id, Some(&refresh)).await?;
                Saved::File
            }
            _ => match self.save_keychain(&id, &refresh).await {
                Ok(()) => Saved::Keychain,
                Err(problem) => Saved::StorageUnavailable(problem),
            },
        };
        let storage = match saved {
            Saved::Keychain => Storage::Keychain,
            Saved::File => Storage::File,
            Saved::StorageUnavailable(_) => Storage::ThisRunOnly,
        };
        let listed = Listed {
            id: id.clone(),
            uuid: session.uuid,
            name: session.name,
            storage,
            needs_sign_in: false,
        };
        let mut state = self.state();
        state.remove(&id);
        if storage == Storage::ThisRunOnly {
            state.this_run.push(listed.clone());
        } else {
            state.file.accounts.push(listed.clone());
        }
        let keep = state
            .file
            .selected
            .as_ref()
            .is_some_and(|selected| state.knows(selected));
        if !keep {
            state.file.selected = Some(id.clone());
        }
        state.sessions.insert(
            id.clone(),
            Session {
                minecraft: Some((session.token, session.expires_at)),
                refresh: (storage == Storage::ThisRunOnly).then_some(refresh),
            },
        );
        store::write_accounts(&self.inner.root, &state.file)?;
        let account = summary(&listed, state.file.selected.as_ref());
        Ok(SignedIn { account, saved })
    }

    /// Keeps a this-run-only account's refresh token in a file only the user
    /// may read. Call it only after the player agreed.
    pub async fn store_in_file(&self, id: &AccountId) -> Result<()> {
        let lock = self.renew_lock(id);
        let _renewing = lock.lock().await;
        let refresh = {
            let state = self.state();
            let listed = state.this_run.iter().find(|listed| listed.id == *id);
            let session = state.sessions.get(id);
            match (listed, session.and_then(|session| session.refresh.clone())) {
                (Some(_), Some(refresh)) => refresh,
                _ => return Err(Error::AccountNotFound),
            }
        };
        self.save_file(id, Some(&refresh)).await?;
        let mut state = self.state();
        let index = state.this_run.iter().position(|listed| listed.id == *id);
        let Some(index) = index else {
            return Err(Error::AccountNotFound);
        };
        let mut listed = state.this_run.remove(index);
        listed.storage = Storage::File;
        state.file.accounts.push(listed);
        if let Some(session) = state.sessions.get_mut(id) {
            session.refresh = None;
        }
        store::write_accounts(&self.inner.root, &state.file)
    }

    /// Removes the account and deletes its saved token. If the token cannot be
    /// deleted, the account stays, so that no token is left behind.
    pub async fn remove(&self, id: &AccountId) -> Result<()> {
        let lock = self.renew_lock(id);
        let _renewing = lock.lock().await;
        let storage = self.state().find(id).map(|listed| listed.storage);
        match storage {
            None => return Err(Error::AccountNotFound),
            Some(Storage::Keychain) => self.delete_keychain(id).await?,
            Some(Storage::File) => self.save_file(id, None).await?,
            Some(Storage::ThisRunOnly) => {}
        }
        let mut state = self.state();
        state.remove(id);
        state.sessions.remove(id);
        if state.file.selected.as_ref() == Some(id) {
            state.file.selected = state.file.accounts.first().map(|listed| listed.id.clone());
        }
        store::write_accounts(&self.inner.root, &state.file)
    }

    /// The account for a launch, renewing its Minecraft token if it has less
    /// than five minutes left. A refresh token Microsoft refuses gives
    /// [`Error::SignInAgain`] at once, and is deleted.
    pub async fn launch_account(&self, id: &AccountId) -> Result<LaunchAccount> {
        let lock = self.renew_lock(id);
        let _renewing = lock.lock().await;
        let (listed, cached) = {
            let state = self.state();
            let listed = state.find(id).cloned().ok_or(Error::AccountNotFound)?;
            let cached = state
                .sessions
                .get(id)
                .and_then(|session| session.minecraft.clone());
            (listed, cached)
        };
        let now = self.inner.clock.unix_millis();
        if let Some((token, expires_at)) = cached
            && expires_at.saturating_sub(now) > RENEW_BEFORE.as_millis() as u64
        {
            return Ok(launch(&listed, token, None));
        }
        if listed.needs_sign_in {
            return Err(Error::SignInAgain);
        }

        let refresh = self.refresh_token(&listed).await?;
        let net = self.net();
        let tokens = match flow::refresh(&net, &refresh).await {
            Err(Error::SignInAgain) => {
                self.forget(&listed).await;
                return Err(Error::SignInAgain);
            }
            result => result?,
        };
        // Saved before anything else, because the old one may no longer work.
        let warning = self.save_renewed(&listed, &tokens.refresh).await;
        let session = flow::minecraft(&net, &tokens.access).await?;

        let mut state = self.state();
        let mut updated = listed.clone();
        if let Some(listed) = state.find_mut(id) {
            listed.name = session.name.clone();
            listed.uuid = session.uuid.clone();
            updated = listed.clone();
        }
        let entry = state.sessions.entry(id.clone()).or_default();
        entry.minecraft = Some((session.token.clone(), session.expires_at));
        if updated.name != listed.name || updated.uuid != listed.uuid {
            store::write_accounts(&self.inner.root, &state.file)?;
        }
        Ok(launch(&updated, session.token, warning))
    }

    /// The saved refresh token, or the one in memory if saving failed.
    async fn refresh_token(&self, listed: &Listed) -> Result<Secret> {
        let in_memory = self
            .state()
            .sessions
            .get(&listed.id)
            .and_then(|session| session.refresh.clone());
        if let Some(refresh) = in_memory {
            return Ok(refresh);
        }
        let saved = match listed.storage {
            Storage::Keychain => self.load_keychain(&listed.id).await?,
            Storage::File => {
                let (root, id) = (self.inner.root.clone(), listed.id.clone());
                blocking(move || store::file_load(&root, &id)).await?
            }
            Storage::ThisRunOnly => None,
        };
        match saved {
            Some(refresh) => Ok(refresh),
            None => {
                self.forget(listed).await;
                Err(Error::SignInAgain)
            }
        }
    }

    /// Saves Microsoft's new refresh token where the old one was. If that
    /// fails, it is kept in memory, so this run goes on working.
    async fn save_renewed(&self, listed: &Listed, refresh: &Secret) -> Option<Warning> {
        let result = match listed.storage {
            Storage::Keychain => self.save_keychain(&listed.id, refresh).await,
            Storage::File => self
                .save_file(&listed.id, Some(refresh))
                .await
                .map_err(|_| StorageProblem::KeychainFailed),
            Storage::ThisRunOnly => Err(StorageProblem::NoKeychain),
        };
        let mut state = self.state();
        let session = state.sessions.entry(listed.id.clone()).or_default();
        match result {
            Ok(()) => {
                session.refresh = None;
                None
            }
            Err(problem) => {
                session.refresh = Some(refresh.clone());
                // An account that was never saved has nothing to warn about.
                (listed.storage != Storage::ThisRunOnly).then_some(Warning::NotSaved(problem))
            }
        }
    }

    /// After Microsoft refused the token: deletes it and marks the account.
    async fn forget(&self, listed: &Listed) {
        match listed.storage {
            Storage::Keychain => {
                let _ = self.delete_keychain(&listed.id).await;
            }
            Storage::File => {
                let _ = self.save_file(&listed.id, None).await;
            }
            Storage::ThisRunOnly => {}
        }
        let mut state = self.state();
        state.sessions.remove(&listed.id);
        if let Some(listed) = state.find_mut(&listed.id) {
            listed.needs_sign_in = true;
        }
        let _ = store::write_accounts(&self.inner.root, &state.file);
    }

    /// The listed account with this profile, or a new ID.
    fn id_for(&self, uuid: &str) -> AccountId {
        let state = self.state();
        let all = state.file.accounts.iter().chain(&state.this_run);
        let listed = all.clone().find(|listed| listed.uuid == uuid);
        if let Some(listed) = listed {
            return listed.id.clone();
        }
        let mut number = self.inner.clock.unix_millis();
        loop {
            let id = AccountId::from_number(number);
            if !all.clone().any(|listed| listed.id == id) {
                return id;
            }
            number += 1;
        }
    }

    async fn save_keychain(
        &self,
        id: &AccountId,
        secret: &Secret,
    ) -> std::result::Result<(), StorageProblem> {
        let Some(keychain) = self.inner.keychain.clone() else {
            return Err(StorageProblem::NoKeychain);
        };
        let (id, secret) = (id.clone(), secret.clone());
        spawn_blocking(move || store::keychain_save(&keychain, &id, &secret))
            .await
            .unwrap_or(Err(StorageProblem::KeychainFailed))
    }

    async fn load_keychain(&self, id: &AccountId) -> Result<Option<Secret>> {
        let Some(keychain) = self.inner.keychain.clone() else {
            return Err(Error::Storage(StorageProblem::NoKeychain));
        };
        let id = id.clone();
        spawn_blocking(move || store::keychain_load(&keychain, &id))
            .await
            .unwrap_or(Err(StorageProblem::KeychainFailed))
            .map_err(Error::Storage)
    }

    async fn delete_keychain(&self, id: &AccountId) -> Result<()> {
        let Some(keychain) = self.inner.keychain.clone() else {
            return Err(Error::Storage(StorageProblem::NoKeychain));
        };
        let id = id.clone();
        spawn_blocking(move || store::keychain_delete(&keychain, &id))
            .await
            .unwrap_or(Err(StorageProblem::KeychainFailed))
            .map_err(Error::Storage)
    }

    async fn save_file(&self, id: &AccountId, secret: Option<&Secret>) -> Result<()> {
        let (root, id, secret) = (self.inner.root.clone(), id.clone(), secret.cloned());
        blocking(move || store::file_save(&root, &id, secret.as_ref())).await
    }
}

impl State {
    fn find(&self, id: &AccountId) -> Option<&Listed> {
        let mut all = self.file.accounts.iter().chain(&self.this_run);
        all.find(|listed| listed.id == *id)
    }

    fn find_mut(&mut self, id: &AccountId) -> Option<&mut Listed> {
        let mut all = self.file.accounts.iter_mut().chain(&mut self.this_run);
        all.find(|listed| listed.id == *id)
    }

    fn knows(&self, id: &AccountId) -> bool {
        self.find(id).is_some()
    }

    fn remove(&mut self, id: &AccountId) {
        self.file.accounts.retain(|listed| listed.id != *id);
        self.this_run.retain(|listed| listed.id != *id);
    }
}

fn summary(listed: &Listed, selected: Option<&AccountId>) -> AccountSummary {
    AccountSummary {
        id: listed.id.clone(),
        uuid: listed.uuid.clone(),
        name: listed.name.clone(),
        storage: listed.storage,
        needs_sign_in: listed.needs_sign_in,
        selected: selected == Some(&listed.id),
    }
}

fn launch(listed: &Listed, token: Secret, warning: Option<Warning>) -> LaunchAccount {
    LaunchAccount {
        account: Account {
            name: listed.name.clone(),
            uuid: listed.uuid.clone(),
            access_token: token.0,
        },
        warning,
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    spawn_blocking(work).await.map_err(std::io::Error::other)?
}

/// The OS keychain: Credential Manager on Windows, the login keychain on
/// macOS, and the Secret Service on Linux. Building it sends nothing.
pub fn os_keychain() -> std::result::Result<Arc<CredentialStore>, StorageProblem> {
    #[cfg(windows)]
    let store: keyring_core::Result<Arc<CredentialStore>> =
        windows_native_keyring_store::Store::new().map(|store| store as Arc<CredentialStore>);
    #[cfg(target_os = "macos")]
    let store: keyring_core::Result<Arc<CredentialStore>> =
        apple_native_keyring_store::keychain::Store::new()
            .map(|store| store as Arc<CredentialStore>);
    #[cfg(target_os = "linux")]
    let store: keyring_core::Result<Arc<CredentialStore>> = {
        // Gives up on a session bus that never answers.
        let config = HashMap::from([("connect-timeout", "5")]);
        dbus_secret_service_keyring_store::Store::new_with_configuration(&config)
            .map(|store| store as Arc<CredentialStore>)
    };
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    let store: keyring_core::Result<Arc<CredentialStore>> =
        Err(keyring_core::Error::NoDefaultStore);

    store.map_err(|_| StorageProblem::NoKeychain)
}

#[cfg(test)]
mod tests;
