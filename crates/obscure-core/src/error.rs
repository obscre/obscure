// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

use std::time::Duration;

use crate::hash::Checksum;

pub type Result<T> = std::result::Result<T, Error>;

/// Messages never include full paths, because those can contain the user's name.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),

    #[error("archive error: {0}")]
    Zip(#[from] zip::result::ZipError),

    #[error("the data is larger than the {limit} bytes allowed")]
    TooLarge { limit: u64 },

    #[error("archive refused: {0}")]
    ArchiveRefused(&'static str),

    #[error("unsafe path refused: {0:?}")]
    UnsafePath(String),

    #[error("the folder name is not valid Unicode")]
    PathNotUnicode,

    #[error("unexpected data: {0}")]
    Json(#[from] serde_json::Error),

    #[error("no value for the placeholder {0:?}")]
    UnresolvedPlaceholder(String),

    #[error("Mojang does not offer {0:?}")]
    NotOffered(String),

    #[error("Minecraft does not run on ARM Linux yet: Mojang ships no ARM Linux build of LWJGL")]
    ArmLinux,

    #[error("a file's path would be longer than Windows allows: choose a shorter folder")]
    PathTooLong,

    #[error(
        "Java cannot use folders with non-ASCII characters on Windows: choose a folder such as C:\\Obscure"
    )]
    FolderNotAscii,

    #[error("invalid instance settings: {0}")]
    InvalidSettings(&'static str),

    #[error("these instance settings are from a newer version of Obscure (schema {found})")]
    NewerSettings { found: u32 },

    #[error("a task is still queued or running for this instance")]
    InstanceBusy,

    #[error("cancelled")]
    Cancelled,

    #[error("only failed or cancelled tasks can be retried")]
    NotRetryable,

    #[error("not a SHA-1 or SHA-512 hash")]
    InvalidChecksum,

    #[error("the file's hash is {actual}, expected {expected}")]
    HashMismatch {
        expected: Checksum,
        actual: Checksum,
    },

    #[error("network error: {}", root_cause(.0))]
    Http(#[source] reqwest::Error),

    #[error("the server answered with status {status}")]
    HttpStatus {
        status: u16,
        retry_after: Option<Duration>,
    },

    #[error("refused to contact {0:?}, which is not an allowed HTTPS address")]
    HostRefused(String),

    #[error("invalid web address")]
    InvalidUrl,

    #[error("too many redirects")]
    TooManyRedirects,

    #[error("refused to request this address on {0:?}")]
    PathRefused(String),

    #[error("{0:?} is not a valid Modrinth ID")]
    InvalidId(String),

    #[error("no version of {project:?} works with Minecraft {minecraft} and {loader}")]
    NoCompatibleVersion {
        project: String,
        minecraft: String,
        loader: String,
    },

    #[error("{0:?} cannot be installed together with {1:?}")]
    IncompatibleMods(String, String),

    #[error("the mod needs more dependencies than Obscure allows")]
    TooManyDependencies,

    #[error("only mods can be installed for now, and this is a {0}")]
    NotAMod(String),

    #[error("install Fabric or Quilt in this instance first")]
    NoLoader,

    #[error("{kind} is not available for Minecraft {minecraft}")]
    LoaderNotOffered { kind: String, minecraft: String },

    #[error("the loader profile asks for something Obscure does not allow: {0}")]
    LoaderRefused(String),

    #[error("unsafe file name refused: {0:?}")]
    InvalidFileName(String),

    #[error("another file already uses the name {0:?}")]
    NameTaken(String),

    #[error("no mod file named {0:?} in this instance")]
    ModNotFound(String),

    #[error("the instance's Minecraft version or loader changed: look for the mod again")]
    InstanceChanged,

    // Sign-in. None of these carry a token, a name, or a server's answer.
    #[error("the sign-in code expired before it was used: start again")]
    SignInExpired,

    #[error("the sign-in was declined")]
    SignInDeclined,

    #[error("the sign-in was cancelled")]
    SignInCancelled,

    #[error("the saved sign-in is no longer valid: sign in again")]
    SignInAgain,

    #[error("{0}")]
    Xbox(crate::auth::XboxProblem),

    #[error("this Microsoft account does not own Minecraft: Java Edition")]
    NotOwned,

    #[error(
        "this account has no Minecraft player name yet: choose one at minecraft.net, then sign in again"
    )]
    NoProfile,

    #[error(
        "Mojang has not approved Obscure for Minecraft sign-in yet, so signing in is not possible for now. This is not a problem with your account."
    )]
    AppNotApproved,

    #[error("Microsoft refused Obscure's app registration for this sign-in")]
    AppRegistration,

    #[error("sign-in failed at the {step} step (status {status})")]
    SignInFailed { step: &'static str, status: u16 },

    #[error("unexpected answer at the {0} step of sign-in")]
    SignInAnswer(&'static str),

    #[error("the sign-in address is not a Microsoft address, so it is not shown")]
    UnsafeSignInAddress,

    #[error("there is no such account")]
    AccountNotFound,

    #[error("the saved sign-in cannot be used: {0}")]
    Storage(crate::auth::StorageProblem),
}

impl From<reqwest::Error> for Error {
    /// Drops the URL, because download links can contain access tokens.
    fn from(error: reqwest::Error) -> Self {
        Self::Http(error.without_url())
    }
}

/// The outer messages only say that a request failed, not why.
fn root_cause(error: &reqwest::Error) -> String {
    let mut cause: &dyn std::error::Error = error;
    while let Some(source) = cause.source() {
        cause = source;
    }
    cause.to_string()
}
