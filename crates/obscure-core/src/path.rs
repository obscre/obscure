// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! Joining paths that come from archives and manifests.

use std::path::{Path, PathBuf};

use crate::{Error, Result};

/// Joins a `/`-separated path onto `base`, refusing anything that could end up
/// outside it. The Windows rules apply everywhere, so a path is either safe on
/// every system or refused on every system.
pub fn safe_join(base: &Path, relative: &str) -> Result<PathBuf> {
    if !relative.split('/').all(is_safe_name) {
        return Err(Error::UnsafePath(relative.to_owned()));
    }
    let mut path = base.to_path_buf();
    path.extend(relative.split('/'));
    Ok(path)
}

fn is_safe_name(name: &str) -> bool {
    // An empty name means an absolute path or a doubled slash. Windows drops
    // trailing dots and spaces, and this also covers `.` and `..`.
    !name.is_empty()
        && !name.ends_with(['.', ' '])
        && !name.contains(|c: char| matches!(c, '\\' | ':') || c.is_control())
        && !is_windows_device(name)
}

/// Windows opens a device for these names, even with an extension.
fn is_windows_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end().to_ascii_uppercase();
    let port = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));

    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || port.is_some_and(|port| {
        let mut chars = port.chars();
        matches!(chars.next(), Some('0'..='9' | '¹' | '²' | '³')) && chars.next().is_none()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_paths_are_joined() {
        let base = Path::new("base");
        for path in ["a.txt", "a/b/c.jar", ".hidden", "a..b", "company.txt"] {
            assert_eq!(safe_join(base, path).unwrap(), base.join(path), "{path}");
        }
    }

    #[test]
    fn paths_that_could_escape_are_refused() {
        for path in [
            "",
            "/",
            "/etc/passwd",
            "..",
            "../a",
            "a/../../b",
            "a/./b",
            "a//b",
            "a/",
            "..\\a",
            "a\\..\\..\\b",
            "C:/a",
            "C:a",
            "\\\\server\\share",
            "a.txt:stream",
            "a/.. /b",
            "a/.../b",
            "a\0b",
            "NUL",
            "con.txt",
            "a/COM1.log",
            "lpt²",
        ] {
            assert!(
                matches!(
                    safe_join(Path::new("base"), path),
                    Err(Error::UnsafePath(_))
                ),
                "{path:?}"
            );
        }
    }
}
