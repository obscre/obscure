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
