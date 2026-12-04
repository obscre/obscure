// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

use crate::hash::Checksum;

pub type Result<T> = std::result::Result<T, Error>;

/// Messages never include full paths, because those can contain the user's name.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),

    #[error("archive error: {0}")]
    Zip(#[from] zip::result::ZipError),

    #[error("the archive unpacks to more than {limit} bytes")]
    ArchiveTooLarge { limit: u64 },

    #[error("unsafe path refused: {0:?}")]
    UnsafePath(String),

    #[error("not a SHA-1 or SHA-512 hash")]
    InvalidChecksum,

    #[error("the file's hash is {actual}, expected {expected}")]
    HashMismatch {
        expected: Checksum,
        actual: Checksum,
    },
}
