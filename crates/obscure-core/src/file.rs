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

use crate::Result;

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
        // The same folder, because a rename cannot cross drives.
        let folder = dest.parent().unwrap_or(Path::new(""));
        fs::create_dir_all(folder)?;

        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = TempPath(folder.join(format!(".obscure-{}-{n}.tmp", std::process::id())));
        Ok(Self {
            file: File::create(&temp.0)?,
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

#[cfg(test)]
mod tests {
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
}
