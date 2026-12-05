// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! The whole chain against a local server standing in for Microsoft, Xbox
//! Live, XSTS, and Minecraft services. No test touches a real keychain: they
//! use keyring-core's mock store, or none.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use keyring_core::{Entry, mock};
use serde_json::{Value, json};

use super::*;
use crate::clock::FakeClock;
use crate::testing::{Server, TestDir, run, send};

const HOSTS: [&str; 5] = [
    "login.microsoftonline.com",
    "user.auth.xboxlive.com",
    "xsts.auth.xboxlive.com",
    "api.minecraftservices.com",
    // Must never be contacted.
    "mc-heads.net",
];

const DEVICE_CODE: &str = "login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
const TOKEN: &str = "login.microsoftonline.com/consumers/oauth2/v2.0/token";
const XBOX: &str = "user.auth.xboxlive.com/user/authenticate";
const XSTS: &str = "xsts.auth.xboxlive.com/xsts/authorize";
const LOGIN: &str = "api.minecraftservices.com/authentication/login_with_xbox";
const STORE: &str = "api.minecraftservices.com/entitlements/mcstore";
const PROFILE: &str = "api.minecraftservices.com/minecraft/profile";
const ALL_STEPS: [&str; 7] = [DEVICE_CODE, TOKEN, XBOX, XSTS, LOGIN, STORE, PROFILE];

/// Every token the fake gives contains this, so a leak is easy to find.
const MARK: &str = "SECRET";
const UUID: &str = "0123456789abcdef0123456789abcdef";
const NAME: &str = "Player_1";
const USER_HASH: &str = "1234567890123456";

struct Reply {
    status: &'static str,
    headers: String,
    body: Vec<u8>,
    delay: Duration,
}

fn reply(status: &'static str, body: Value) -> Reply {
    Reply {
        status,
        headers: "Content-Type: application/json\r\n".to_owned(),
        body: body.to_string().into_bytes(),
        delay: Duration::ZERO,
    }
}

fn raw(status: &'static str, body: &[u8]) -> Reply {
    Reply {
        status,
        headers: String::new(),
        body: body.to_vec(),
        delay: Duration::ZERO,
    }
}

type Hook = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Queued {
    replies: HashMap<String, VecDeque<Reply>>,
    hooks: HashMap<String, Hook>,
}

/// All four services. Unless told otherwise, every step succeeds, and each
/// token answer gives new tokens numbered by how often it was asked.
struct FakeSignIn {
    server: Server,
    queued: Arc<Mutex<Queued>>,
}

fn default_reply(target: &str, count: usize) -> Reply {
    match target {
        DEVICE_CODE => reply(
            "200 OK",
            json!({
                "device_code": format!("device-{MARK}-code"),
                "user_code": "ABCD-1234",
                "verification_uri": "https://www.microsoft.com/link",
                "expires_in": 900,
                "interval": 5,
                "message": "Go to https://evil.example and enter the code",
            }),
        ),
        TOKEN => reply(
            "200 OK",
            json!({
                "token_type": "Bearer",
                "access_token": format!("msaccess-{MARK}-{count}"),
                "refresh_token": format!("refresh-{MARK}-{count}"),
                "expires_in": 3600,
            }),
        ),
        XBOX => reply(
            "200 OK",
            json!({
                "Token": format!("xbl-{MARK}"),
                "DisplayClaims": { "xui": [{ "uhs": USER_HASH }] },
            }),
        ),
        XSTS => reply(
            "200 OK",
            json!({
                "Token": format!("xsts-{MARK}"),
                "DisplayClaims": { "xui": [{ "uhs": USER_HASH }] },
            }),
        ),
        LOGIN => reply(
            "200 OK",
            json!({
                "username": "not-the-uuid",
                "access_token": format!("mc-{MARK}-{count}"),
                "token_type": "Bearer",
                "expires_in": 86400,
            }),
        ),
        STORE => reply(
            "200 OK",
            json!({
                "items": [
                    { "name": "product_minecraft", "signature": "x" },
                    { "name": "game_minecraft", "signature": "x" },
                ],
                "signature": "x",
                "keyId": "1",
            }),
        ),
        PROFILE => reply(
            "200 OK",
            json!({ "id": UUID, "name": NAME, "skins": [], "capes": [] }),
        ),
        _ => raw("404 Not Found", b""),
    }
}

impl FakeSignIn {
    fn new() -> Self {
        let queued = Arc::new(Mutex::new(Queued::default()));
        let shared = queued.clone();
        let server = Server::start(move |target, count, stream| {
            let target = target.split('?').next().unwrap_or_default();
            let (queued, hook) = {
                let mut shared = shared.lock().unwrap();
                let queued = shared.replies.get_mut(target).and_then(VecDeque::pop_front);
                (queued, shared.hooks.remove(target))
            };
            if let Some(hook) = hook {
                hook();
            }
            let reply = queued.unwrap_or_else(|| default_reply(target, count));
            thread::sleep(reply.delay);
            send(stream, reply.status, &reply.headers, &reply.body);
        });
        Self { server, queued }
    }

    fn then(&self, target: &str, reply: Reply) -> &Self {
        let mut queued = self.queued.lock().unwrap();
        let replies = queued.replies.entry(target.to_owned()).or_default();
        replies.push_back(reply);
        self
    }

    /// Runs when `target` is next asked, before it answers.
    fn hook(&self, target: &str, hook: impl FnOnce() + Send + 'static) {
        let mut queued = self.queued.lock().unwrap();
        queued.hooks.insert(target.to_owned(), Box::new(hook));
    }

    fn endpoints(&self) -> Endpoints {
        Endpoints {
            microsoft: self
                .server
                .url("login.microsoftonline.com/consumers/oauth2/v2.0"),
            xbox: self.server.url("user.auth.xboxlive.com/"),
            xsts: self.server.url("xsts.auth.xboxlive.com/"),
            minecraft: self.server.url("api.minecraftservices.com/"),
        }
        .trimmed()
    }

    fn count(&self, target: &str) -> usize {
        self.server
            .seen()
            .iter()
            .filter(|seen| seen.split('?').next() == Some(target))
            .count()
    }

    /// The body of the last request for `target`.
    fn body(&self, target: &str) -> String {
        let requests = self.server.requests();
        let request = requests
            .iter()
            .rev()
            .find(|request| request.target == target)
            .unwrap();
        String::from_utf8(request.body.clone()).unwrap()
    }

    fn header(&self, target: &str, name: &str) -> Option<String> {
        let requests = self.server.requests();
        let request = requests
            .iter()
            .rev()
            .find(|request| request.target == target)?;
        let header = request.headers.iter().find(|(header, _)| header == name);
        header.map(|(_, value)| value.clone())
    }

    fn banned_host_untouched(&self) {
        let seen = self.server.seen();
        assert!(
            !seen.iter().any(|target| target.starts_with("mc-heads.net")),
            "{seen:?}"
        );
    }
}

impl Endpoints {
    /// `Server::url` needs a path, so the test addresses end with a slash.
    fn trimmed(mut self) -> Self {
        for url in [
            &mut self.microsoft,
            &mut self.xbox,
            &mut self.xsts,
            &mut self.minecraft,
        ] {
            while url.ends_with('/') {
                url.pop();
            }
        }
        self
    }
}

fn mock_keychain() -> Arc<CredentialStore> {
    mock::Store::new().unwrap()
}

struct Setup {
    fake: FakeSignIn,
    dir: TestDir,
    clock: Arc<FakeClock>,
    keychain: Option<Arc<CredentialStore>>,
    accounts: Accounts,
}

impl Setup {
    fn new() -> Self {
        Self::with(Some(mock_keychain()))
    }

    fn with(keychain: Option<Arc<CredentialStore>>) -> Self {
        let fake = FakeSignIn::new();
        let dir = TestDir::new();
        let clock = Arc::new(FakeClock::default());
        let accounts = open(&fake, &dir, &clock, keychain.clone());
        Self {
            fake,
            dir,
            clock,
            keychain,
            accounts,
        }
    }

    /// The same folder and keychain, as after a restart.
    fn reopen(&self) -> Accounts {
        open(&self.fake, &self.dir, &self.clock, self.keychain.clone())
    }

    fn sign_in(&self) -> Result<SignedIn> {
        run(async {
            let code = self.accounts.begin_sign_in().await?;
            self.accounts.finish_sign_in(&code, &Cancel::new()).await
        })
    }

    fn keychain_entry(&self, id: &AccountId) -> Entry {
        let keychain = self.keychain.as_ref().unwrap();
        Entry::new_in_store(keychain, "Obscure", id.as_str()).unwrap()
    }

    fn saved_token(&self, id: &AccountId) -> Option<String> {
        match self.keychain_entry(id).get_secret() {
            Ok(bytes) => Some(String::from_utf8(bytes).unwrap()),
            Err(keyring_core::Error::NoEntry) => None,
            Err(error) => panic!("{error}"),
        }
    }

    fn file(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.dir.path().join(name)).ok()
    }

    fn launch(&self, accounts: &Accounts, id: &AccountId) -> Result<LaunchAccount> {
        run(accounts.launch_account(id))
    }
}

fn open(
    fake: &FakeSignIn,
    dir: &TestDir,
    clock: &Arc<FakeClock>,
    keychain: Option<Arc<CredentialStore>>,
) -> Accounts {
    let client = Client::for_tests(&HOSTS);
    Accounts::open(
        dir.path(),
        keychain,
        client,
        clock.clone(),
        fake.endpoints(),
    )
    .unwrap()
}

/// The ID the first account gets from the fake clock, after one 5-second wait.
fn first_id() -> AccountId {
    AccountId::from_number(FakeClock::default().unix_millis() + 5000)
}

fn platform_error(text: &str) -> Box<dyn std::error::Error + Send + Sync> {
    text.into()
}

#[test]
fn the_client_id_is_obscures_own_and_written_in_one_place() {
    let expected = ["ba1e93e6", "1db4", "40c3", "a43a", "2b38ed56f1a3"].join("-");
    assert_eq!(CLIENT_ID, expected);

    let mut found = Vec::new();
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut folders = vec![crates.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let text = fs::read_to_string(&path).unwrap();
                found.extend(text.matches(&expected).map(|_| path.clone()));
            }
        }
    }
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].ends_with(Path::new("auth").join("mod.rs")));

    let setup = Setup::new();
    setup.sign_in().unwrap();
    for target in [DEVICE_CODE, TOKEN] {
        let body = setup.fake.body(target);
        assert!(body.contains(&format!("client_id={expected}")), "{body}");
        assert!(!body.contains("client_secret"), "{body}");
    }
}

#[test]
fn a_device_code_sign_in_runs_the_whole_chain() {
    let setup = Setup::new();
    let code = run(setup.accounts.begin_sign_in()).unwrap();
    assert_eq!(code.user_code, "ABCD-1234");
    assert_eq!(code.verification_uri, "https://www.microsoft.com/link");
    assert_eq!(
        (code.expires_in, code.interval),
        (Duration::from_secs(900), Duration::from_secs(5))
    );
    let body = setup.fake.body(DEVICE_CODE);
    assert!(
        body.contains("scope=XboxLive.signin+offline_access"),
        "{body}"
    );

    let signed_in = run(setup.accounts.finish_sign_in(&code, &Cancel::new())).unwrap();
    assert_eq!(signed_in.saved, Saved::Keychain);
    let account = &signed_in.account;
    assert_eq!((&*account.uuid, &*account.name), (UUID, NAME));
    assert_eq!(
        (account.storage, account.needs_sign_in, account.selected),
        (Storage::Keychain, false, true)
    );
    assert_eq!(setup.clock.slept(), [Duration::from_secs(5)]);

    // Each step got what the previous one gave.
    let fake = &setup.fake;
    let poll = fake.body(TOKEN);
    assert!(
        poll.contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code"),
        "{poll}"
    );
    assert!(
        poll.contains(&format!("device_code=device-{MARK}-code")),
        "{poll}"
    );
    let xbox: Value = serde_json::from_str(&fake.body(XBOX)).unwrap();
    assert_eq!(
        xbox["Properties"]["RpsTicket"],
        format!("d=msaccess-{MARK}-0")
    );
    assert_eq!(xbox["RelyingParty"], "http://auth.xboxlive.com");
    assert_eq!(
        fake.header(XBOX, "x-xbl-contract-version").as_deref(),
        Some("1")
    );
    let xsts: Value = serde_json::from_str(&fake.body(XSTS)).unwrap();
    assert_eq!(
        xsts["Properties"]["UserTokens"],
        json!([format!("xbl-{MARK}")])
    );
    assert_eq!(xsts["RelyingParty"], "rp://api.minecraftservices.com/");
    let login: Value = serde_json::from_str(&fake.body(LOGIN)).unwrap();
    assert_eq!(
        login["identityToken"],
        format!("XBL3.0 x={USER_HASH};xsts-{MARK}")
    );
    for target in [STORE, PROFILE] {
        assert_eq!(
            fake.header(target, "authorization"),
            Some(format!("Bearer mc-{MARK}-0"))
        );
    }
    for target in [DEVICE_CODE, TOKEN, XBOX, XSTS, LOGIN] {
        assert_eq!(fake.header(target, "authorization"), None, "{target}");
    }

    // Only the refresh token is saved, and only in the keychain.
    let id = account.id.clone();
    assert_eq!(
        setup.saved_token(&id).as_deref(),
        Some(&*format!("refresh-{MARK}-0"))
    );
    let listed = setup.file(store::ACCOUNTS_FILE).unwrap();
    assert!(listed.contains(NAME) && !listed.contains(MARK), "{listed}");
    assert_eq!(setup.file(store::TOKENS_FILE), None);

    // The Minecraft token is still fresh, so a launch asks nothing.
    let asked = fake.server.seen().len();
    let launch = setup.launch(&setup.accounts, &id).unwrap();
    assert_eq!(launch.account.access_token, format!("mc-{MARK}-0"));
    assert_eq!(
        (&*launch.account.name, &*launch.account.uuid, launch.warning),
        (NAME, UUID, None)
    );
    assert_eq!(fake.server.seen().len(), asked);

    // Signing in again updates the same account.
    setup.sign_in().unwrap();
    assert_eq!(setup.accounts.list().len(), 1);
    fake.banned_host_untouched();
}

#[test]
fn polling_waits_slows_down_and_stops_when_the_code_expires() {
    let pending = || {
        reply(
            "400 Bad Request",
            json!({ "error": "authorization_pending" }),
        )
    };
    let setup = Setup::new();
    setup
        .fake
        .then(TOKEN, pending())
        .then(
            TOKEN,
            reply("400 Bad Request", json!({ "error": "slow_down" })),
        )
        .then(TOKEN, pending());
    setup.sign_in().unwrap();
    let seconds: Vec<u64> = setup.clock.slept().iter().map(Duration::as_secs).collect();
    assert_eq!(seconds, [5, 5, 10, 10]);

    // A code that runs out after 15 seconds is asked for three times.
    let setup = Setup::new();
    let mut code = default_reply(DEVICE_CODE, 0);
    let mut body: Value = serde_json::from_slice(&code.body).unwrap();
    body["expires_in"] = json!(15);
    code.body = body.to_string().into_bytes();
    setup.fake.then(DEVICE_CODE, code);
    for _ in 0..10 {
        setup.fake.then(TOKEN, pending());
    }
    assert!(matches!(setup.sign_in(), Err(Error::SignInExpired)));
    assert_eq!(setup.fake.count(TOKEN), 3);

    for error in ["expired_token", "bad_verification_code"] {
        let setup = Setup::new();
        setup
            .fake
            .then(TOKEN, reply("400 Bad Request", json!({ "error": error })));
        assert!(
            matches!(setup.sign_in(), Err(Error::SignInExpired)),
            "{error}"
        );
    }

    // A dropped connection is asked again at the next interval.
    // Two different lengths make the answer unreadable, like a cut connection.
    let setup = Setup::new();
    let mut broken = raw("200 OK", b"{}");
    broken.headers = "Content-Length: 99999\r\n".to_owned();
    setup.fake.then(TOKEN, broken);
    setup.sign_in().unwrap();
    assert_eq!(setup.fake.count(TOKEN), 2);
    assert_eq!(setup.clock.slept(), [Duration::from_secs(5); 2]);
}

#[test]
fn a_declined_or_failed_sign_in_saves_nothing() {
    for (body, expected) in [
        (json!({ "error": "authorization_declined" }), "declined"),
        (json!({ "error": "invalid_client" }), "registration"),
        (json!({ "error": "server_error" }), "status 400"),
    ] {
        let setup = Setup::new();
        setup.fake.then(TOKEN, reply("400 Bad Request", body));
        let error = setup.sign_in().unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
        assert!(setup.accounts.list().is_empty());
        assert_eq!(setup.file(store::ACCOUNTS_FILE), None);
        assert_eq!(setup.saved_token(&first_id()), None);
    }
    assert!(matches!(
        {
            let setup = Setup::new();
            setup.fake.then(
                DEVICE_CODE,
                reply("400 Bad Request", json!({ "error": "unauthorized_client" })),
            );
            setup.sign_in()
        },
        Err(Error::AppRegistration)
    ));
}

#[test]
fn cancelling_stops_at_once_even_during_a_request() {
    let setup = Setup::new();
    let code = run(setup.accounts.begin_sign_in()).unwrap();
    let cancel = Cancel::new();
    cancel.cancel();
    let result = run(setup.accounts.finish_sign_in(&code, &cancel));
    assert!(matches!(result, Err(Error::SignInCancelled)));
    assert_eq!(setup.fake.count(TOKEN), 0);

    // Microsoft takes 10 seconds to answer, and the player cancels.
    let mut slow = default_reply(TOKEN, 0);
    slow.delay = Duration::from_secs(10);
    setup.fake.then(TOKEN, slow);
    let cancel = Cancel::new();
    let canceller = cancel.clone();
    let started = Instant::now();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        canceller.cancel();
    });
    let result = run(setup.accounts.finish_sign_in(&code, &cancel));
    assert!(matches!(result, Err(Error::SignInCancelled)));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert!(setup.accounts.list().is_empty());
    assert_eq!(setup.saved_token(&first_id()), None);
}

#[test]
fn an_expired_minecraft_token_is_renewed_and_the_new_refresh_token_saved() {
    let setup = Setup::new();
    let id = setup.sign_in().unwrap().account.id;
    setup.clock.advance(Duration::from_secs(86400 - 4 * 60));

    let launch = setup.launch(&setup.accounts, &id).unwrap();
    assert!(
        setup
            .fake
            .body(TOKEN)
            .contains(&format!("refresh_token=refresh-{MARK}-0"))
    );
    assert!(setup.fake.body(TOKEN).contains("grant_type=refresh_token"));
    assert_eq!(launch.account.access_token, format!("mc-{MARK}-1"));
    assert_eq!(launch.warning, None);
    assert_eq!(
        setup.saved_token(&id).as_deref(),
        Some(&*format!("refresh-{MARK}-1"))
    );

    // After a restart, the saved token is used.
    let accounts = setup.reopen();
    assert_eq!(accounts.list().len(), 1);
    let launch = setup.launch(&accounts, &id).unwrap();
    assert!(
        setup
            .fake
            .body(TOKEN)
            .contains(&format!("refresh_token=refresh-{MARK}-1"))
    );
    assert_eq!(launch.account.access_token, format!("mc-{MARK}-2"));

    // Two launches at once renew once.
    setup.clock.advance(Duration::from_secs(86400));
    let before = setup.fake.count(TOKEN);
    run(async {
        let (a, b) = (accounts.clone(), accounts.clone());
        let (first, second) = (id.clone(), id.clone());
        let one = tokio::spawn(async move {
            a.launch_account(&first)
                .await
                .map(|l| l.account.access_token)
        });
        let two = tokio::spawn(async move {
            b.launch_account(&second)
                .await
                .map(|l| l.account.access_token)
        });
        let (one, two) = (one.await.unwrap().unwrap(), two.await.unwrap().unwrap());
        assert_eq!(one, two);
    });
    assert_eq!(setup.fake.count(TOKEN), before + 1);
}

#[test]
fn a_revoked_refresh_token_means_sign_in_again_without_retrying() {
    for error in ["invalid_grant", "interaction_required", "consent_required"] {
        let setup = Setup::new();
        let id = setup.sign_in().unwrap().account.id;
        setup.clock.advance(Duration::from_secs(2 * 86400));
        setup
            .fake
            .then(TOKEN, reply("400 Bad Request", json!({ "error": error })));
        assert!(
            matches!(setup.launch(&setup.accounts, &id), Err(Error::SignInAgain)),
            "{error}"
        );
        assert_eq!(setup.saved_token(&id), None, "the dead token is deleted");
        let listed = &setup.accounts.list()[0];
        assert!(listed.needs_sign_in);

        // Asked again, nothing is sent.
        let asked = setup.fake.server.seen().len();
        assert!(matches!(
            setup.launch(&setup.accounts, &id),
            Err(Error::SignInAgain)
        ));
        assert!(matches!(
            setup.launch(&setup.reopen(), &id),
            Err(Error::SignInAgain)
        ));
        assert_eq!(setup.fake.server.seen().len(), asked);

        // Signing in again fixes it.
        setup.sign_in().unwrap();
        assert!(!setup.accounts.list()[0].needs_sign_in);
        setup.launch(&setup.accounts, &id).unwrap();
    }

    // A token that is gone from the keychain is the same.
    let setup = Setup::new();
    let id = setup.sign_in().unwrap().account.id;
    setup.keychain_entry(&id).delete_credential().unwrap();
    setup.clock.advance(Duration::from_secs(2 * 86400));
    assert!(matches!(
        setup.launch(&setup.accounts, &id),
        Err(Error::SignInAgain)
    ));
    assert_eq!(setup.fake.count(TOKEN), 1);
}

#[test]
fn each_xbox_refusal_has_a_clear_message() {
    for (code, expected, words) in [
        (
            2_148_916_233u64,
            XboxProblem::NoXboxAccount,
            "no Xbox profile",
        ),
        (
            2_148_916_235,
            XboxProblem::RegionUnavailable,
            "country or region",
        ),
        (2_148_916_238, XboxProblem::ChildNeedsFamily, "family group"),
        (
            2_148_916_229,
            XboxProblem::Restricted,
            "may be a child account",
        ),
        (2_148_916_227, XboxProblem::Banned, "banned"),
        (
            2_148_916_236,
            XboxProblem::AdultVerification,
            "adult verification",
        ),
        (
            2_148_916_237,
            XboxProblem::AdultVerification,
            "adult verification",
        ),
        (2_148_916_234, XboxProblem::TermsNotAccepted, "may mean"),
        (
            2_148_916_262,
            XboxProblem::Other(2_148_916_262),
            "error 2148916262",
        ),
    ] {
        let setup = Setup::new();
        let refusal = json!({
            "Identity": "0",
            "XErr": code,
            "Message": "",
            "Redirect": "https://start.ui.xboxlive.com/AddChildToFamily",
        });
        setup.fake.then(XSTS, reply("401 Unauthorized", refusal));
        let error = setup.sign_in().unwrap_err();
        assert!(
            matches!(error, Error::Xbox(problem) if problem == expected),
            "{code}: {error}"
        );
        assert!(error.to_string().contains(words), "{error}");
        assert!(!error.to_string().contains("start.ui"), "{error}");
        assert!(setup.accounts.list().is_empty());
    }
    // The first Xbox step too, also with the code as text.
    let setup = Setup::new();
    setup.fake.then(
        XBOX,
        reply("400 Bad Request", json!({ "XErr": "2148916233" })),
    );
    assert!(matches!(
        setup.sign_in(),
        Err(Error::Xbox(XboxProblem::NoXboxAccount))
    ));
    // A refusal without a code.
    let setup = Setup::new();
    setup.fake.then(XSTS, raw("401 Unauthorized", b""));
    assert!(matches!(
        setup.sign_in(),
        Err(Error::SignInFailed {
            step: "XSTS",
            status: 401
        })
    ));
}

#[test]
fn ownership_and_profile_decide_whether_the_game_can_be_played() {
    let not_owned = || {
        reply(
            "200 OK",
            json!({ "items": [], "signature": "x", "keyId": "1" }),
        )
    };
    let no_profile = || {
        let body =
            json!({ "path": "/minecraft/profile", "error": "NOT_FOUND", "errorMessage": "x" });
        reply("404 Not Found", body)
    };

    let setup = Setup::new();
    setup
        .fake
        .then(STORE, not_owned())
        .then(PROFILE, no_profile());
    let error = setup.sign_in().unwrap_err();
    assert!(matches!(error, Error::NotOwned));
    assert_eq!(
        error.to_string(),
        "this Microsoft account does not own Minecraft: Java Edition"
    );

    let setup = Setup::new();
    setup.fake.then(PROFILE, no_profile());
    assert!(matches!(setup.sign_in(), Err(Error::NoProfile)));

    // Game Pass: a profile, but nothing from the store.
    let setup = Setup::new();
    setup.fake.then(STORE, not_owned());
    setup.sign_in().unwrap();
}

#[test]
fn a_403_from_minecraft_services_says_mojang_has_not_approved_obscure() {
    let setup = Setup::new();
    let refusal = json!({ "path": "/authentication/login_with_xbox", "errorMessage": "Invalid app registration" });
    setup.fake.then(LOGIN, reply("403 Forbidden", refusal));
    let error = setup.sign_in().unwrap_err();
    assert!(matches!(error, Error::AppNotApproved));
    let message = error.to_string();
    assert!(
        message.contains("Mojang has not approved Obscure"),
        "{message}"
    );
    assert!(
        message.contains("not a problem with your account"),
        "{message}"
    );
    assert!(setup.accounts.list().is_empty());
}

#[test]
fn malformed_and_oversized_answers_are_refused() {
    let huge = vec![b'x'; flow::MAX_ANSWER + 1];
    for target in ALL_STEPS {
        for answer in [
            raw("200 OK", b"not json"),
            raw("200 OK", b"<html><body>Sign in</body></html>"),
            reply("200 OK", json!([1, 2, 3])),
        ] {
            let setup = Setup::new();
            setup.fake.then(target, answer);
            let error = setup.sign_in().unwrap_err();
            assert!(matches!(error, Error::SignInAnswer(_)), "{target}: {error}");
            assert!(setup.accounts.list().is_empty());
        }
        // An empty object is a valid answer only for the store, as "nothing".
        if target != STORE {
            let setup = Setup::new();
            setup.fake.then(target, reply("200 OK", json!({})));
            assert!(
                matches!(setup.sign_in(), Err(Error::SignInAnswer(_))),
                "{target}"
            );
        }
        let setup = Setup::new();
        setup.fake.then(target, raw("200 OK", &huge));
        let error = setup.sign_in().unwrap_err();
        assert!(matches!(error, Error::TooLarge { .. }), "{target}: {error}");
        // An error status is not followed by anything.
        let setup = Setup::new();
        setup.fake.then(
            target,
            raw("500 Internal Server Error", b"<html>oops</html>"),
        );
        let error = setup.sign_in().unwrap_err();
        assert!(
            matches!(error, Error::SignInFailed { status: 500, .. }),
            "{target}: {error}"
        );
    }

    let edit = |target: &str, change: fn(&mut Value)| {
        let setup = Setup::new();
        let mut answer = default_reply(target, 0);
        let mut body: Value = serde_json::from_slice(&answer.body).unwrap();
        change(&mut body);
        answer.body = body.to_string().into_bytes();
        setup.fake.then(target, answer);
        setup.sign_in()
    };
    for address in [
        "http://www.microsoft.com/link",
        "https://evil.example/link",
        "https://aka.ms/link",
        "https://www.microsoft.com.evil.example/link",
        "https://user@www.microsoft.com/link",
        "https://www.microsoft.com:8443/link",
        "javascript:alert(1)",
        "not an address",
    ] {
        let setup = Setup::new();
        let mut answer = default_reply(DEVICE_CODE, 0);
        let mut body: Value = serde_json::from_slice(&answer.body).unwrap();
        body["verification_uri"] = json!(address);
        answer.body = body.to_string().into_bytes();
        setup.fake.then(DEVICE_CODE, answer);
        assert!(
            matches!(setup.sign_in(), Err(Error::UnsafeSignInAddress)),
            "{address}"
        );
    }
    for address in [
        "https://microsoft.com/devicelogin",
        "https://login.live.com/oauth20_remoteconnect.srf",
    ] {
        assert_eq!(flow::check_verification_uri(address).unwrap(), address);
    }
    type Change = fn(&mut Value);
    let cases: [(&str, Change); 9] = [
        (DEVICE_CODE, |v| v["user_code"] = json!("abcd 1234")),
        (DEVICE_CODE, |v| {
            v["user_code"] = json!("ABCD-1234-ABCD-1234")
        }),
        (DEVICE_CODE, |v| v["expires_in"] = json!(0)),
        (TOKEN, |v| v["access_token"] = json!("two words")),
        (TOKEN, |v| v["refresh_token"] = json!("line\r\nbreak")),
        (XSTS, |v| v["DisplayClaims"]["xui"] = json!([])),
        (XSTS, |v| {
            v["DisplayClaims"]["xui"][0]["uhs"] = json!("../x")
        }),
        (PROFILE, |v| v["id"] = json!("not-a-uuid")),
        (PROFILE, |v| v["name"] = json!("Player One")),
    ];
    for (target, change) in cases {
        assert!(
            matches!(edit(target, change), Err(Error::SignInAnswer(_))),
            "{target}"
        );
    }
    // A long lifetime and a slow interval are capped, a missing interval is 5 seconds.
    let setup = Setup::new();
    let mut answer = default_reply(DEVICE_CODE, 0);
    let mut body: Value = serde_json::from_slice(&answer.body).unwrap();
    body["expires_in"] = json!(1_000_000);
    body.as_object_mut().unwrap().remove("interval");
    answer.body = body.to_string().into_bytes();
    setup.fake.then(DEVICE_CODE, answer);
    let code = run(setup.accounts.begin_sign_in()).unwrap();
    assert_eq!(
        (code.expires_in.as_secs(), code.interval.as_secs()),
        (30 * 60, 5)
    );
}

#[test]
fn redirects_are_never_followed_least_of_all_to_banned_hosts() {
    for target in ALL_STEPS {
        for location in [
            "http://mc-heads.net:{port}/steal",
            "http://api.minecraftservices.com:{port}/minecraft/profile",
        ] {
            let setup = Setup::new();
            let location = location.replace("{port}", &setup.fake.server.port.to_string());
            let mut redirect = raw("302 Found", b"");
            redirect.headers = format!("Location: {location}\r\n");
            setup.fake.then(target, redirect);
            let error = setup.sign_in().unwrap_err();
            assert!(
                matches!(error, Error::HttpStatus { status: 302, .. }),
                "{target}: {error}"
            );
            setup.fake.banned_host_untouched();
            assert!(setup.accounts.list().is_empty());
        }
    }
    // A banned host as an endpoint is refused before connecting.
    let fake = FakeSignIn::new();
    let mut endpoints = fake.endpoints();
    endpoints.minecraft = fake.server.url("mc-heads.net/");
    endpoints = endpoints.trimmed();
    let dir = TestDir::new();
    let clock = Arc::new(FakeClock::default());
    let client = Client::for_tests(&HOSTS);
    let accounts =
        Accounts::open(dir.path(), Some(mock_keychain()), client, clock, endpoints).unwrap();
    let result = run(async {
        let code = accounts.begin_sign_in().await?;
        accounts.finish_sign_in(&code, &Cancel::new()).await
    });
    assert!(matches!(result, Err(Error::HostRefused(_))), "{result:?}");
    fake.banned_host_untouched();
}

#[test]
fn without_a_keychain_the_file_is_used_only_when_asked() {
    let setup = Setup::with(None);
    let signed_in = setup.sign_in().unwrap();
    assert_eq!(
        signed_in.saved,
        Saved::StorageUnavailable(StorageProblem::NoKeychain)
    );
    let id = signed_in.account.id.clone();
    assert_eq!(setup.accounts.list()[0].storage, Storage::ThisRunOnly);
    assert_eq!(setup.file(store::TOKENS_FILE), None);
    assert!(!setup.file(store::ACCOUNTS_FILE).unwrap().contains(NAME));
    // It works for this run, renewals included.
    setup.launch(&setup.accounts, &id).unwrap();
    setup.clock.advance(Duration::from_secs(2 * 86400));
    let launch = setup.launch(&setup.accounts, &id).unwrap();
    assert_eq!(launch.warning, None);
    // Declined: after a restart it is gone.
    assert!(setup.reopen().list().is_empty());

    // Accepted: kept in the file only the user may read.
    run(setup.accounts.store_in_file(&id)).unwrap();
    let tokens = setup.file(store::TOKENS_FILE).unwrap();
    assert!(tokens.contains(&format!("refresh-{MARK}-1")), "{tokens}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = setup.dir.path().join(store::TOKENS_FILE);
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let accounts = setup.reopen();
    assert_eq!(accounts.list()[0].storage, Storage::File);
    setup.clock.advance(Duration::from_secs(2 * 86400));
    setup.launch(&accounts, &id).unwrap();
    assert!(
        setup
            .file(store::TOKENS_FILE)
            .unwrap()
            .contains(&format!("refresh-{MARK}-2"))
    );
    // A later sign-in keeps the player's choice.
    let again = run(async {
        let code = accounts.begin_sign_in().await?;
        accounts.finish_sign_in(&code, &Cancel::new()).await
    });
    assert_eq!(again.unwrap().saved, Saved::File);
    assert!(matches!(
        run(accounts.store_in_file(&id)),
        Err(Error::AccountNotFound)
    ));
}

#[test]
fn a_locked_keychain_is_reported_and_never_replaced_by_the_file() {
    let setup = Setup::new();
    let entry = setup.keychain_entry(&first_id());
    let mock: &mock::Cred = entry.as_any().downcast_ref().unwrap();
    mock.set_error(keyring_core::Error::NoStorageAccess(platform_error(
        "locked",
    )));
    let signed_in = setup.sign_in().unwrap();
    assert_eq!(
        signed_in.saved,
        Saved::StorageUnavailable(StorageProblem::KeychainLocked)
    );
    assert_eq!(setup.file(store::TOKENS_FILE), None);
    assert_eq!(setup.saved_token(&first_id()), None);
}

#[test]
fn a_token_larger_than_the_keychain_holds_is_refused_whole() {
    // Windows Credential Manager holds 2560 bytes.
    let big = format!("refresh-{MARK}-{}", "x".repeat(3000 - 15));
    assert_eq!(big.len(), 3000);
    let setup = Setup::new();
    let mut answer = default_reply(TOKEN, 0);
    let mut body: Value = serde_json::from_slice(&answer.body).unwrap();
    body["refresh_token"] = json!(big);
    answer.body = body.to_string().into_bytes();
    setup.fake.then(TOKEN, answer);

    let signed_in = setup.sign_in().unwrap();
    assert_eq!(
        signed_in.saved,
        Saved::StorageUnavailable(StorageProblem::TooLarge { size: 3000 })
    );
    let message = StorageProblem::TooLarge { size: 3000 }.to_string();
    assert!(
        message.contains("3000 bytes") && message.contains("2560"),
        "{message}"
    );
    // Nothing was written, not even part of it.
    assert_eq!(setup.saved_token(&first_id()), None);
    // The player may still keep it, whole, in the file.
    run(setup.accounts.store_in_file(&first_id())).unwrap();
    assert!(setup.file(store::TOKENS_FILE).unwrap().contains(&big));

    let keychain = mock_keychain();
    let id = first_id();
    let exact = Secret("x".repeat(MAX_KEYCHAIN_SECRET));
    store::keychain_save(&keychain, &id, &exact).unwrap();
    let over = Secret("x".repeat(MAX_KEYCHAIN_SECRET + 1));
    let refused = store::keychain_save(&keychain, &id, &over);
    assert_eq!(refused, Err(StorageProblem::TooLarge { size: 2561 }));
    let kept = store::keychain_load(&keychain, &id).unwrap().unwrap();
    assert_eq!(kept.expose().len(), MAX_KEYCHAIN_SECRET);
}

#[test]
fn a_renewed_token_that_cannot_be_saved_keeps_this_run_going_with_a_warning() {
    let setup = Setup::new();
    let id = setup.sign_in().unwrap().account.id;
    setup.clock.advance(Duration::from_secs(2 * 86400));
    // The keychain fails while Microsoft answers the refresh.
    let entry = setup.keychain_entry(&id);
    setup.fake.hook(TOKEN, move || {
        let mock: &mock::Cred = entry.as_any().downcast_ref().unwrap();
        mock.set_error(keyring_core::Error::PlatformFailure(platform_error(
            "failed",
        )));
    });
    let launch = setup.launch(&setup.accounts, &id).unwrap();
    assert_eq!(launch.account.access_token, format!("mc-{MARK}-1"));
    let warning = launch.warning.unwrap();
    assert_eq!(warning, Warning::NotSaved(StorageProblem::KeychainFailed));
    assert!(
        warning.to_string().contains("sign in again next time"),
        "{warning}"
    );
    assert_eq!(
        setup.saved_token(&id).as_deref(),
        Some(&*format!("refresh-{MARK}-0"))
    );

    // The next renewal in this run uses the new token from memory, and saves.
    setup.clock.advance(Duration::from_secs(2 * 86400));
    let launch = setup.launch(&setup.accounts, &id).unwrap();
    assert!(
        setup
            .fake
            .body(TOKEN)
            .contains(&format!("refresh_token=refresh-{MARK}-1"))
    );
    assert_eq!(launch.warning, None);
    assert_eq!(
        setup.saved_token(&id).as_deref(),
        Some(&*format!("refresh-{MARK}-2"))
    );
}

#[test]
fn removing_an_account_deletes_its_saved_token() {
    let setup = Setup::new();
    let id = setup.sign_in().unwrap().account.id;
    assert!(setup.saved_token(&id).is_some());
    run(setup.accounts.remove(&id)).unwrap();
    assert_eq!(setup.saved_token(&id), None);
    assert!(setup.accounts.list().is_empty());
    assert!(setup.reopen().list().is_empty());
    assert!(matches!(
        run(setup.accounts.remove(&id)),
        Err(Error::AccountNotFound)
    ));
    assert!(matches!(
        setup.launch(&setup.accounts, &id),
        Err(Error::AccountNotFound)
    ));

    // From the file.
    let setup = Setup::with(None);
    let id = setup.sign_in().unwrap().account.id;
    run(setup.accounts.store_in_file(&id)).unwrap();
    run(setup.accounts.remove(&id)).unwrap();
    assert_eq!(setup.file(store::TOKENS_FILE), None);
    assert!(setup.reopen().list().is_empty());

    // If the keychain cannot delete it, the account stays.
    let setup = Setup::new();
    let id = setup.sign_in().unwrap().account.id;
    let entry = setup.keychain_entry(&id);
    let mock: &mock::Cred = entry.as_any().downcast_ref().unwrap();
    mock.set_error(keyring_core::Error::NoStorageAccess(platform_error(
        "locked",
    )));
    let error = run(setup.accounts.remove(&id)).unwrap_err();
    assert!(
        matches!(error, Error::Storage(StorageProblem::KeychainLocked)),
        "{error}"
    );
    assert_eq!(setup.accounts.list().len(), 1);
    assert!(setup.saved_token(&id).is_some());
}

#[test]
fn several_accounts_are_listed_and_one_is_selected() {
    let setup = Setup::new();
    let first = setup.sign_in().unwrap().account.id;
    let mut other = default_reply(PROFILE, 0);
    other.body = json!({ "id": "f".repeat(32), "name": "Second" })
        .to_string()
        .into_bytes();
    setup.fake.then(PROFILE, other);
    setup.clock.advance(Duration::from_millis(1));
    let second = setup.sign_in().unwrap().account;
    assert_ne!(second.id, first);
    assert!(!second.selected, "the first account stays selected");
    setup.accounts.select(&second.id).unwrap();
    let listed = setup.reopen().list();
    let selected: Vec<_> = listed
        .iter()
        .filter(|a| a.selected)
        .map(|a| a.name.clone())
        .collect();
    assert_eq!((listed.len(), selected), (2, vec!["Second".to_owned()]));
    assert!(setup.accounts.select(&"zzz".parse().unwrap()).is_err());
    assert!("../x".parse::<AccountId>().is_err());

    // A damaged or newer accounts file is not overwritten.
    fs::write(setup.dir.path().join(store::ACCOUNTS_FILE), b"{ damaged").unwrap();
    let client = Client::for_tests(&HOSTS);
    let reopened = Accounts::open(
        setup.dir.path(),
        None,
        client.clone(),
        setup.clock.clone(),
        setup.fake.endpoints(),
    );
    assert!(reopened.is_err());
    fs::write(
        setup.dir.path().join(store::ACCOUNTS_FILE),
        br#"{"schema": 9}"#,
    )
    .unwrap();
    let reopened = Accounts::open(
        setup.dir.path(),
        None,
        client,
        setup.clock.clone(),
        setup.fake.endpoints(),
    );
    assert!(matches!(reopened, Err(Error::NewerSettings { found: 9 })));
}

#[test]
fn no_token_appears_in_errors_debug_output_or_files() {
    let mut texts = Vec::new();
    let mut failing: Vec<(&str, Reply)> = vec![
        (
            TOKEN,
            reply(
                "400 Bad Request",
                json!({ "error": "authorization_declined" }),
            ),
        ),
        (
            TOKEN,
            raw(
                "200 OK",
                format!("{{\"access_token\": \"{MARK} {MARK}\"").as_bytes(),
            ),
        ),
        (
            XSTS,
            reply(
                "401 Unauthorized",
                json!({ "XErr": 2_148_916_233u64, "Message": MARK }),
            ),
        ),
        (
            LOGIN,
            reply("403 Forbidden", json!({ "errorMessage": MARK })),
        ),
        (
            PROFILE,
            reply("500 Internal Server Error", json!({ "token": MARK })),
        ),
        (
            PROFILE,
            reply("200 OK", json!({ "id": MARK, "name": MARK })),
        ),
    ];
    for (target, answer) in failing.drain(..) {
        let setup = Setup::new();
        setup.fake.then(target, answer);
        let error = setup.sign_in().unwrap_err();
        texts.push(format!("{error} {error:?}"));
    }

    let setup = Setup::new();
    let code = run(setup.accounts.begin_sign_in()).unwrap();
    texts.push(format!("{code:?}"));
    let signed_in = run(setup.accounts.finish_sign_in(&code, &Cancel::new())).unwrap();
    texts.push(format!(
        "{signed_in:?} {:?} {:?}",
        signed_in.account, setup.accounts
    ));
    let launch = setup
        .launch(&setup.accounts, &signed_in.account.id)
        .unwrap();
    texts.push(format!("{launch:?} {:?}", launch.account));
    texts.push(format!("{:?}", Secret(format!("refresh-{MARK}"))));
    texts.push(setup.file(store::ACCOUNTS_FILE).unwrap());
    setup.clock.advance(Duration::from_secs(2 * 86400));
    setup.fake.then(
        TOKEN,
        reply(
            "400 Bad Request",
            json!({ "error": "invalid_grant", "error_description": MARK }),
        ),
    );
    let error = setup
        .launch(&setup.accounts, &signed_in.account.id)
        .unwrap_err();
    texts.push(format!("{error} {error:?}"));

    for text in &texts {
        assert!(!text.contains(MARK), "{text}");
        assert!(!text.contains(NAME) || text.starts_with('{'), "{text}");
    }
    assert_eq!(format!("{code:?}"), "DeviceCode { .. }");
    assert_eq!(format!("{:?}", launch.account), "Account { .. }");
}

/// Uses the real keychain of the system running it, with a throwaway entry
/// that is deleted afterwards. Run by hand with
/// `cargo test -p obscure-core -- --ignored real_keychain`.
#[test]
#[ignore = "uses this system's real keychain"]
fn real_keychain_saves_reads_and_deletes_a_throwaway_entry() {
    struct Cleanup(Arc<CredentialStore>, AccountId);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = store::keychain_delete(&self.0, &self.1);
        }
    }

    let keychain = os_keychain().expect("a keychain");
    let id = AccountId::from_number(crate::clock::SystemClock.unix_millis());
    let id: AccountId = format!("test{id}").parse().unwrap();
    let _cleanup = Cleanup(keychain.clone(), id.clone());

    let secret = Secret("throwaway-test-value".to_owned());
    store::keychain_save(&keychain, &id, &secret).unwrap();
    let read = store::keychain_load(&keychain, &id).unwrap().unwrap();
    assert_eq!(read.expose(), secret.expose());
    // The largest token Obscure saves fits, as bytes.
    let largest = Secret("y".repeat(MAX_KEYCHAIN_SECRET));
    store::keychain_save(&keychain, &id, &largest).unwrap();
    assert_eq!(
        store::keychain_load(&keychain, &id)
            .unwrap()
            .unwrap()
            .expose()
            .len(),
        MAX_KEYCHAIN_SECRET
    );
    // Windows' own limit, past Obscure's check.
    #[cfg(windows)]
    {
        let entry = Entry::new_in_store(&keychain, "Obscure", id.as_str()).unwrap();
        let result = entry.set_secret(&[b'z'; 3000]);
        assert!(
            matches!(result, Err(keyring_core::Error::TooLong(_, 2560))),
            "{result:?}"
        );
    }
    store::keychain_delete(&keychain, &id).unwrap();
    assert!(store::keychain_load(&keychain, &id).unwrap().is_none());
}
