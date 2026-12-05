// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! Where accounts and their refresh tokens are kept.
//!
//! `accounts.json` lists the accounts, without any token. Each refresh token
//! is in the OS keychain, or, only if the player chose it, in
//! `refresh-tokens.json`, which only the user may read.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;

use keyring_core::{CredentialStore, Entry};
use serde::{Deserialize, Serialize};

use super::{AccountId, Secret, Storage};
use crate::file::{write_atomic, write_private};
use crate::{Error, Result};

pub(super) const ACCOUNTS_FILE: &str = "accounts.json";
pub(super) const TOKENS_FILE: &str = "refresh-tokens.json";
const SCHEMA: u32 = 1;
/// The keychain entries are named "Obscure" and the account's local ID.
const SERVICE: &str = "Obscure";
/// Windows Credential Manager holds at most 2560 bytes. The same limit is used
/// on every system, so an account behaves the same everywhere. Tokens are
/// stored as UTF-8 bytes, not as text, which Windows would make UTF-16 and so
/// twice as long.
pub const MAX_KEYCHAIN_SECRET: usize = 2560;

/// Why a refresh token could not be saved in, or read from, the keychain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageProblem {
    /// This system has no keychain Obscure can use, such as a Linux system
    /// without a Secret Service.
    NoKeychain,
    /// The keychain is locked or refused access.
    KeychainLocked,
    /// The keychain failed.
    KeychainFailed,
    /// The token is larger than the keychain holds. Nothing was cut short.
    TooLarge { size: usize },
}

impl fmt::Display for StorageProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoKeychain => f.write_str("this system has no keychain Obscure can use"),
            Self::KeychainLocked => f.write_str("the system keychain is locked or refused access"),
            Self::KeychainFailed => f.write_str("the system keychain failed"),
            Self::TooLarge { size } => write!(
                f,
                "the sign-in token is {size} bytes, more than the {MAX_KEYCHAIN_SECRET} the keychain can hold"
            ),
        }
    }
}

/// Keyring errors are never passed on: some of them carry the secret's bytes.
fn problem(error: keyring_core::Error) -> StorageProblem {
    use keyring_core::Error as E;
    match error {
        E::NoStorageAccess(_) => StorageProblem::KeychainLocked,
        E::NoDefaultStore | E::NotSupportedByStore(_) => StorageProblem::NoKeychain,
        E::TooLong(_, _) => StorageProblem::TooLarge { size: 0 },
        _ => StorageProblem::KeychainFailed,
    }
}

fn entry(
    keychain: &Arc<CredentialStore>,
    id: &AccountId,
) -> std::result::Result<Entry, StorageProblem> {
    Entry::new_in_store(keychain, SERVICE, id.as_str()).map_err(problem)
}

/// Refuses a token larger than [`MAX_KEYCHAIN_SECRET`] before the keychain is
/// asked. It never cuts one short. This blocks.
pub(super) fn keychain_save(
    keychain: &Arc<CredentialStore>,
    id: &AccountId,
    secret: &Secret,
) -> std::result::Result<(), StorageProblem> {
    let bytes = secret.expose().as_bytes();
    if bytes.len() > MAX_KEYCHAIN_SECRET {
        return Err(StorageProblem::TooLarge { size: bytes.len() });
    }
    entry(keychain, id)?
        .set_secret(bytes)
        .map_err(|error| match problem(error) {
            StorageProblem::TooLarge { .. } => StorageProblem::TooLarge { size: bytes.len() },
            other => other,
        })
}

/// `None` if there is no entry. This blocks.
pub(super) fn keychain_load(
    keychain: &Arc<CredentialStore>,
    id: &AccountId,
) -> std::result::Result<Option<Secret>, StorageProblem> {
    match entry(keychain, id)?.get_secret() {
        Ok(bytes) => Ok(String::from_utf8(bytes).ok().map(Secret)),
        Err(keyring_core::Error::NoEntry) => Ok(None),
        Err(error) => Err(problem(error)),
    }
}

/// Succeeds if there was no entry. This blocks.
pub(super) fn keychain_delete(
    keychain: &Arc<CredentialStore>,
    id: &AccountId,
) -> std::result::Result<(), StorageProblem> {
    match entry(keychain, id)?.delete_credential() {
        Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
        Err(error) => Err(problem(error)),
    }
}

#[derive(Default, Serialize, Deserialize)]
struct TokensFile {
    schema: u32,
    tokens: BTreeMap<AccountId, String>,
}

fn read_tokens(root: &Path) -> Result<TokensFile> {
    match fs::read(root.join(TOKENS_FILE)) {
        Ok(json) => serde_json::from_slice(&json).map_err(|_| Error::SignInAnswer("saved tokens")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(TokensFile::default()),
        Err(error) => Err(error.into()),
    }
}

/// Saves, or with `None` removes, a token in the file only the user may read.
/// The file is deleted once it holds none.
pub(super) fn file_save(root: &Path, id: &AccountId, secret: Option<&Secret>) -> Result<()> {
    let mut file = read_tokens(root)?;
    match secret {
        Some(secret) => file.tokens.insert(id.clone(), secret.expose().to_owned()),
        None => file.tokens.remove(id),
    };
    let path = root.join(TOKENS_FILE);
    if file.tokens.is_empty() {
        return match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        };
    }
    file.schema = SCHEMA;
    write_private(&path, &serde_json::to_vec(&file)?)
}

pub(super) fn file_load(root: &Path, id: &AccountId) -> Result<Option<Secret>> {
    Ok(read_tokens(root)?.tokens.remove(id).map(Secret))
}

/// An account as `accounts.json` lists it. Never a token.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Listed {
    pub id: AccountId,
    pub uuid: String,
    pub name: String,
    pub storage: Storage,
    #[serde(default)]
    pub needs_sign_in: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct AccountsFile {
    pub schema: u32,
    #[serde(default)]
    pub selected: Option<AccountId>,
    #[serde(default)]
    pub accounts: Vec<Listed>,
}

/// A missing file means no accounts. A damaged one is refused rather than
/// overwritten, because its tokens would be left behind in the keychain.
pub(super) fn read_accounts(root: &Path) -> Result<AccountsFile> {
    let json = match fs::read(root.join(ACCOUNTS_FILE)) {
        Ok(json) => json,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(AccountsFile::default()),
        Err(error) => return Err(error.into()),
    };
    #[derive(Deserialize)]
    struct Schema {
        schema: u32,
    }
    let Schema { schema } = serde_json::from_slice(&json)?;
    if schema > SCHEMA {
        return Err(Error::NewerSettings { found: schema });
    }
    let mut file: AccountsFile = serde_json::from_slice(&json)?;
    // Only accounts whose token is saved somewhere are listed.
    file.accounts
        .retain(|account| account.storage != Storage::ThisRunOnly);
    Ok(file)
}

pub(super) fn write_accounts(root: &Path, file: &AccountsFile) -> Result<()> {
    let listed: Vec<&Listed> = file
        .accounts
        .iter()
        .filter(|account| account.storage != Storage::ThisRunOnly)
        .collect();
    let selected = file
        .selected
        .as_ref()
        .filter(|id| listed.iter().any(|account| account.id == **id));
    let json = serde_json::json!({
        "schema": SCHEMA,
        "selected": selected,
        "accounts": listed,
    });
    write_atomic(
        &root.join(ACCOUNTS_FILE),
        &serde_json::to_vec_pretty(&json)?,
    )
}
