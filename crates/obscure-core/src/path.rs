// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! Joining paths that come from archives and manifests, and checking the
//! folders that game files go into.

use std::path::{Path, PathBuf};

use crate::launch::Os;
use crate::{Error, Result};

/// Windows cannot start Java from a longer path, or the game in a longer folder,
/// even when long paths are turned on.
pub(crate) const MAX_WINDOWS_PATH: usize = 259;

/// The length Windows counts.
pub(crate) fn windows_length(path: &Path) -> usize {
    path.to_string_lossy().encode_utf16().count()
}

/// Checks a folder that game files or instances will go into, leaving `room`
/// characters for what goes inside it.
///
/// On Windows, Java cannot open files whose path has characters outside the
/// system's code page. Any non-ASCII character is refused there, which is
/// stricter than needed, but exact without asking Windows.
pub fn check_game_folder(folder: &Path, os: Os, room: usize) -> Result<()> {
    if os != Os::Windows {
        return Ok(());
    }
    if !folder.to_string_lossy().is_ascii() {
        return Err(Error::FolderNotAscii);
    }
    if windows_length(folder) + room > MAX_WINDOWS_PATH {
        return Err(Error::PathTooLong);
    }
    Ok(())
}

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

pub(crate) fn is_safe_name(name: &str) -> bool {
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
    fn game_folders_are_checked_only_where_java_needs_it() {
        use crate::launch::rules::tests::ALL;

        let long = format!("C:\\{}", "a".repeat(250));
        for (folder, room, windows_ok) in [
            ("C:\\Obscure", 0, true),
            ("C:\\Users\\Jürgen\\Obscure", 0, false),
            ("C:\\Users\\日本\\Obscure", 0, false),
            (&*long, 6, true),
            (&*long, 7, false),
        ] {
            for platform in ALL {
                let result = check_game_folder(Path::new(folder), platform.os, room);
                let ok = platform.os != Os::Windows || windows_ok;
                assert_eq!(result.is_ok(), ok, "{folder} {platform:?}");
            }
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
