// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors
//
// Adapted from OneLauncher, packages/oneclient_java/src/vendors/mojang.rs
// Copyright (C) 2023~CURRENT  Polyfrost and Contributors
// See ATTRIBUTION.md.

//! Mojang's Java runtimes.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::Source;
use super::game::Game;
use crate::launch::{Arch, Os, Platform};
use crate::net::Download;
use crate::path::safe_join;
use crate::{Error, Result};

/// The available runtimes, by platform and name.
#[derive(Deserialize)]
pub(super) struct RuntimeList(HashMap<String, HashMap<String, Vec<ListedRuntime>>>);

#[derive(Deserialize)]
struct ListedRuntime {
    manifest: Source,
}

impl RuntimeList {
    /// On ARM, the Intel runtime is used if the version or Mojang's runtimes do
    /// not support ARM. Windows and macOS emulate it.
    pub fn choose(&self, game: &Game, computer: Platform) -> Result<(Platform, Source)> {
        let intel = Platform {
            arch: Arch::X86_64,
            ..computer
        };
        let native = match game.has_arm_natives(computer.os) {
            true => computer,
            false => intel,
        };
        let find = |platform| {
            let runtimes = self.0.get(platform_name(platform))?.get(game.java())?;
            Some((platform, runtimes.first()?.manifest.clone()))
        };
        find(native)
            .or_else(|| find(intel))
            .ok_or_else(|| Error::NotOffered(game.java().to_owned()))
    }
}

/// Mojang's name for a platform.
fn platform_name(platform: Platform) -> &'static str {
    match (platform.os, platform.arch) {
        (Os::Windows, Arch::X86_64) => "windows-x64",
        (Os::Windows, Arch::Aarch64) => "windows-arm64",
        (Os::MacOs, Arch::X86_64) => "mac-os",
        (Os::MacOs, Arch::Aarch64) => "mac-os-arm64",
        (Os::Linux, _) => "linux",
    }
}

pub(super) fn folder(root: &Path, platform: Platform, name: &str) -> Result<PathBuf> {
    safe_join(&root.join("java").join(platform_name(platform)), name)
}

/// The program that starts the game.
pub(super) fn program(folder: &Path, os: Os) -> PathBuf {
    folder.join(match os {
        // Unlike java.exe, this one does not open a console window.
        Os::Windows => "bin/javaw.exe",
        Os::MacOs => "jre.bundle/Contents/Home/bin/java",
        Os::Linux => "bin/java",
    })
}

/// The files of one runtime.
#[derive(Deserialize)]
pub(super) struct Runtime {
    files: BTreeMap<String, Entry>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Entry {
    File {
        downloads: FileDownloads,
        #[serde(default)]
        executable: bool,
    },
    Link {
        target: String,
    },
    /// Folders are created for their files.
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct FileDownloads {
    raw: Source,
}

impl Runtime {
    pub fn downloads(&self, folder: &Path) -> Result<Vec<Download>> {
        let mut files = Vec::new();
        for (path, entry) in &self.files {
            if let Entry::File { downloads, .. } = entry {
                files.push(downloads.raw.download(safe_join(folder, path)?)?);
            }
        }
        Ok(files)
    }

    /// Makes programs executable and creates links, once the files are in place.
    pub fn finish(&self, folder: &Path) -> Result<()> {
        for (path, entry) in &self.files {
            match entry {
                Entry::File {
                    executable: true, ..
                } => make_executable(&safe_join(folder, path)?)?,
                Entry::Link { target } => {
                    check_link(path, target)?;
                    link(target, &safe_join(folder, path)?)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// Refuses a link that leaves the runtime's folder.
fn check_link(path: &str, target: &str) -> Result<()> {
    let mut parts: Vec<_> = path.split('/').collect();
    parts.pop();
    let mut rest = target;
    while let Some(parent) = rest.strip_prefix("../") {
        parts
            .pop()
            .ok_or_else(|| Error::UnsafePath(target.to_owned()))?;
        rest = parent;
    }
    // Also refuses absolute targets and any other "..".
    safe_join(Path::new(""), rest)?;
    Ok(())
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    Ok(std::fs::set_permissions(
        path,
        std::fs::Permissions::from_mode(0o755),
    )?)
}

#[cfg(unix)]
fn link(target: &str, path: &Path) -> Result<()> {
    if std::fs::read_link(path).is_ok_and(|current| current == Path::new(target)) {
        return Ok(());
    }
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    if path.symlink_metadata().is_ok() {
        std::fs::remove_file(path)?;
    }
    Ok(std::os::unix::fs::symlink(target, path)?)
}

/// Windows has no such permission, and its runtimes contain no links.
#[cfg(not(unix))]
fn make_executable(_: &Path) -> Result<()> {
    Ok(())
}

#[cfg(not(unix))]
fn link(_: &str, _: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_cannot_leave_the_runtime() {
        for (path, target, is_safe) in [
            ("lib/a", "b", true),
            ("lib/server/a", "../a", true),
            ("lib/server/a", "../../a", true),
            ("lib/server/a", "../../../a", false),
            ("a", "../a", false),
            ("a", "/etc/passwd", false),
            ("lib/a", "b/../../../c", false),
        ] {
            assert_eq!(check_link(path, target).is_ok(), is_safe, "{path} {target}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn finishing_sets_permissions_and_creates_links() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let dir = crate::testing::TestDir::new();
        fs::write(dir.path().join("java"), b"java").unwrap();
        let runtime = r#"{ "files": {
            "java": { "type": "file", "executable": true,
                "downloads": { "raw": { "url": "", "sha1": "" } } },
            "lib/link": { "type": "link", "target": "../java" }
        } }"#;
        let runtime: Runtime = serde_json::from_str(runtime).unwrap();
        for _ in 0..2 {
            runtime.finish(dir.path()).unwrap();
            assert_eq!(fs::read(dir.path().join("lib/link")).unwrap(), b"java");
            let java = fs::metadata(dir.path().join("java")).unwrap();
            assert_eq!(java.permissions().mode() & 0o777, 0o755);
        }
    }
}
