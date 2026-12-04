// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors
//
// Adapted from OneLauncher, packages/polyio/src/hash.rs
// Copyright (C) 2023~CURRENT  Polyfrost and Contributors
// See ATTRIBUTION.md.

//! SHA-1 and SHA-512 checksums.

use std::fmt::{self, Write as _};
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::str::FromStr;

use sha1::{Digest, Sha1};
use sha2::Sha512;

use crate::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Algorithm {
    Sha1,
    Sha512,
}

/// A well-formed hash, stored as lowercase hex.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checksum {
    algorithm: Algorithm,
    hex: String,
}

impl Checksum {
    #[must_use]
    pub fn algorithm(&self) -> Algorithm {
        self.algorithm
    }
}

/// The algorithm is recognized by the length of the hex string.
impl FromStr for Checksum {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        let hex = text.trim().to_ascii_lowercase();
        let algorithm = match hex.len() {
            40 => Algorithm::Sha1,
            128 => Algorithm::Sha512,
            _ => return Err(Error::InvalidChecksum),
        };
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::InvalidChecksum);
        }
        Ok(Self { algorithm, hex })
    }
}

impl fmt::Display for Checksum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.hex)
    }
}

/// Hashes data as it is written to it.
pub enum Hasher {
    Sha1(Sha1),
    Sha512(Sha512),
}

impl Hasher {
    #[must_use]
    pub fn new(algorithm: Algorithm) -> Self {
        match algorithm {
            Algorithm::Sha1 => Self::Sha1(Sha1::new()),
            Algorithm::Sha512 => Self::Sha512(Sha512::new()),
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        match self {
            Self::Sha1(hasher) => hasher.update(data),
            Self::Sha512(hasher) => hasher.update(data),
        }
    }

    #[must_use]
    pub fn finish(self) -> Checksum {
        match self {
            Self::Sha1(hasher) => Checksum {
                algorithm: Algorithm::Sha1,
                hex: to_hex(&hasher.finalize()),
            },
            Self::Sha512(hasher) => Checksum {
                algorithm: Algorithm::Sha512,
                hex: to_hex(&hasher.finalize()),
            },
        }
    }
}

impl Write for Hasher {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.update(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Reads the whole file, so call it off the async threads.
pub fn hash_file(path: &Path, algorithm: Algorithm) -> Result<Checksum> {
    let mut hasher = Hasher::new(algorithm);
    io::copy(&mut File::open(path)?, &mut hasher)?;
    Ok(hasher.finish())
}

/// Fails unless the file exists and has the expected hash.
pub fn verify_file(path: &Path, expected: &Checksum) -> Result<()> {
    let actual = hash_file(path, expected.algorithm)?;
    if actual == *expected {
        Ok(())
    } else {
        Err(Error::HashMismatch {
            expected: expected.clone(),
            actual,
        })
    }
}

fn to_hex(data: &[u8]) -> String {
    data.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestDir;

    const ABC_SHA1: &str = "a9993e364706816aba3e25717850c26c9cd0d89d";
    const ABC_SHA512: &str = "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a\
                              2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f";

    #[test]
    fn files_match_the_published_test_vectors() {
        let dir = TestDir::new();
        let path = dir.path().join("abc");
        std::fs::write(&path, b"abc").unwrap();

        for hash in [ABC_SHA1, ABC_SHA512] {
            verify_file(&path, &hash.parse().unwrap()).unwrap();
        }
    }

    #[test]
    fn a_changed_or_missing_file_fails() {
        let dir = TestDir::new();
        let path = dir.path().join("abc");
        let expected = ABC_SHA1.parse().unwrap();
        assert!(matches!(verify_file(&path, &expected), Err(Error::Io(_))));

        std::fs::write(&path, b"abd").unwrap();
        assert!(matches!(
            verify_file(&path, &expected),
            Err(Error::HashMismatch { .. })
        ));
    }

    #[test]
    fn case_and_padding_do_not_matter_but_shape_does() {
        let padded = format!("  {}\n", ABC_SHA1.to_uppercase());
        assert_eq!(
            padded.parse::<Checksum>().unwrap(),
            ABC_SHA1.parse().unwrap()
        );
        for bad in ["", "n/a", &ABC_SHA1[1..], &ABC_SHA1.replace('a', "z")] {
            assert!(bad.parse::<Checksum>().is_err(), "{bad:?}");
        }
    }
}
