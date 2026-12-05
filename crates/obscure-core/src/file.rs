// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors
//
// Adapted from OneLauncher, packages/polyio/src/file.rs
// Copyright (C) 2023~CURRENT  Polyfrost and Contributors
// See ATTRIBUTION.md.

//! Files that appear complete or not at all.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::Result;
use crate::hash::{Algorithm, hash_file, verify_file};

/// Keeps concurrent writes in one folder off the same temporary file.
static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A file being written under a temporary name next to its destination.
/// Dropping it without calling [`commit`](Self::commit) deletes it.
pub struct PendingFile {
    // Declared before `temp` so it is closed before it is deleted.
    file: File,
    temp: TempPath,
    dest: PathBuf,
}

struct TempPath(PathBuf);

impl Drop for TempPath {
    fn drop(&mut self) {
        // After a commit there is nothing left to remove.
        let _ = fs::remove_file(&self.0);
    }
}

impl PendingFile {
    /// Creates missing parent folders.
    pub fn create(dest: &Path) -> Result<Self> {
        Self::create_with(dest, false)
    }

    fn create_with(dest: &Path, private: bool) -> Result<Self> {
        // The same folder, because a rename cannot cross drives.
        let folder = dest.parent().unwrap_or(Path::new(""));
        fs::create_dir_all(folder)?;

        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = TempPath(folder.join(format!(".obscure-{}-{n}.tmp", std::process::id())));
        let file = match private {
            true => create_private(&temp.0)?,
            false => File::create(&temp.0)?,
        };
        Ok(Self {
            file,
            temp,
            dest: dest.to_path_buf(),
        })
    }

    /// Moves the file into place, replacing any existing one.
    pub fn commit(self) -> Result<()> {
        let Self { file, temp, dest } = self;
        drop(file);
        fs::rename(&temp.0, dest)?;
        Ok(())
    }

    /// Like [`commit`](Self::commit), but leaves an identical file alone, because
    /// Windows cannot replace one that a running game has loaded.
    pub fn commit_if_changed(self) -> Result<()> {
        let hash = hash_file(&self.temp.0, Algorithm::Sha1)?;
        if verify_file(&self.dest, &hash).is_ok() {
            return Ok(());
        }
        self.commit()
    }
}

impl Write for PendingFile {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.file.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// Also forces the data to disk first, so it survives a power cut.
pub fn write_atomic(dest: &Path, data: &[u8]) -> Result<()> {
    let mut pending = PendingFile::create(dest)?;
    pending.write_all(data)?;
    pending.file.sync_all()?;
    pending.commit()
}

/// Like [`write_atomic`], for a file only the user may read. On Unix the file
/// is created with mode 0600 before anything is written to it. On Windows it
/// has the permissions of the folder it is in, which in the user's profile
/// allow only the user, administrators, and the system.
pub fn write_private(dest: &Path, data: &[u8]) -> Result<()> {
    let mut pending = PendingFile::create_with(dest, true)?;
    pending.write_all(data)?;
    pending.file.sync_all()?;
    pending.commit()
}

#[cfg(unix)]
fn create_private(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn create_private(path: &Path) -> io::Result<File> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

/// Far longer than writing any file takes.
const ABANDONED_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// Deletes the temporary files that killed processes left in a folder.
pub fn remove_abandoned(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            remove_abandoned(&entry.path());
        } else if name.starts_with(".obscure-") && name.ends_with(".tmp") {
            let modified = entry.metadata().and_then(|data| data.modified());
            let age = modified.ok().and_then(|time| time.elapsed().ok());
            if age.is_some_and(|age| age > ABANDONED_AFTER) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;
    use crate::testing::TestDir;

    #[test]
    fn creates_folders_replaces_files_and_leaves_nothing_behind() {
        let dir = TestDir::new();
        let path = dir.path().join("a/b/settings.json");
        write_atomic(&path, b"old").unwrap();
        write_atomic(&path, b"new").unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn only_old_temporary_files_are_removed() {
        let dir = TestDir::new();
        for (name, hours, stays) in [
            ("a/.obscure-1-1.tmp", 25, false),
            ("a/.obscure-1-2.tmp", 23, true),
            ("a/mod.jar", 25, true),
        ] {
            let path = dir.path().join(name);
            write_atomic(&path, b"half").unwrap();
            let file = File::options().write(true).open(&path).unwrap();
            let age = Duration::from_secs(hours * 60 * 60);
            file.set_modified(SystemTime::now() - age).unwrap();
            drop(file);
            remove_abandoned(dir.path());
            assert_eq!(path.exists(), stays, "{name}");
        }
    }

    #[test]
    fn an_abandoned_write_keeps_the_old_file() {
        let dir = TestDir::new();
        let path = dir.path().join("settings.json");
        write_atomic(&path, b"old").unwrap();

        let mut pending = PendingFile::create(&path).unwrap();
        pending.write_all(b"half").unwrap();
        drop(pending);

        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn private_files_replace_and_are_only_for_the_user() {
        let dir = TestDir::new();
        let path = dir.path().join("secret.json");
        fs::write(&path, b"old").unwrap();
        write_private(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
