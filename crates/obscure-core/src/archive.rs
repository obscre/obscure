// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors
//
// Adapted from OneLauncher, packages/polyio/src/archive.rs
// Copyright (C) 2023~CURRENT  Polyfrost and Contributors
// See ATTRIBUTION.md.

//! Zip extraction.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;

use zip::ZipArchive;

use crate::file::PendingFile;
use crate::path::safe_join;
use crate::{Error, Result};

/// Extracts the files whose names `wanted` accepts, up to `max_bytes` in total.
///
/// If any of them has an unsafe path, is a link, or has the same name as another
/// when case is ignored, nothing is written. Empty folders are not created, and
/// files already extracted are left alone.
/// This blocks, so call it off the async threads.
pub fn extract_zip(
    archive: &Path,
    dest: &Path,
    max_bytes: u64,
    wanted: impl Fn(&str) -> bool,
) -> Result<()> {
    let mut zip = ZipArchive::new(BufReader::new(File::open(archive)?))?;

    let mut targets = Vec::new();
    let mut names = HashSet::new();
    for index in 0..zip.len() {
        let entry = zip.by_index_raw(index)?;
        let name = entry.name()?;
        if entry.is_dir() || !wanted(&name) {
            continue;
        }
        // Names differing only by case are one file on Windows and macOS.
        if !entry.is_file() || !names.insert(name.to_lowercase()) {
            return Err(Error::UnsafePath(name.into_owned()));
        }
        targets.push((index, safe_join(dest, &name)?));
    }

    let mut remaining = max_bytes;
    for (index, path) in targets {
        let mut file = PendingFile::create(&path)?;
        // Counts real bytes, because the size an archive declares can be false.
        let mut entry = zip.by_index(index)?.take(remaining.saturating_add(1));
        let written = io::copy(&mut entry, &mut file)?;
        remaining = remaining
            .checked_sub(written)
            .ok_or(Error::TooLarge { limit: max_bytes })?;
        file.commit_if_changed()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime};

    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use super::*;
    use crate::testing::TestDir;

    fn make_zip(dir: &TestDir, files: &[(&str, &[u8])], link: Option<&str>) -> PathBuf {
        let path = dir.path().join("test.zip");
        let mut zip = ZipWriter::new(File::create(&path).unwrap());
        let options = SimpleFileOptions::default();
        for (name, data) in files {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        if let Some(name) = link {
            zip.add_symlink(name, "../outside", options).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    #[test]
    fn extracts_only_wanted_files() {
        let dir = TestDir::new();
        let zip = make_zip(&dir, &[("a/b.dll", b"lib"), ("META-INF/X", b"x")], None);
        let out = dir.path().join("out");
        extract_zip(&zip, &out, 100, |name| !name.starts_with("META-INF/")).unwrap();

        assert_eq!(fs::read(out.join("a/b.dll")).unwrap(), b"lib");
        assert!(!out.join("META-INF").exists());
    }

    #[test]
    fn only_changed_files_are_written_again() {
        let dir = TestDir::new();
        let zip = make_zip(&dir, &[("same", b"1"), ("damaged", b"2")], None);
        let extract = || extract_zip(&zip, dir.path(), 100, |_| true).unwrap();
        extract();
        let same = dir.path().join("same");
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        let file = File::options().write(true).open(&same).unwrap();
        file.set_modified(old).unwrap();
        drop(file);
        fs::write(dir.path().join("damaged"), b"x").unwrap();
        extract();

        assert_eq!(fs::metadata(&same).unwrap().modified().unwrap(), old);
        assert_eq!(fs::read(dir.path().join("damaged")).unwrap(), b"2");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn a_path_outside_the_folder_stops_everything() {
        let dir = TestDir::new();
        for name in ["../evil.txt", "/evil.txt", "..\\evil.txt", "C:/evil.txt"] {
            let zip = make_zip(&dir, &[("good.txt", b"ok"), (name, b"bad")], None);
            let out = dir.path().join("out");
            let result = extract_zip(&zip, &out, 100, |_| true);

            assert!(matches!(result, Err(Error::UnsafePath(_))), "{name}");
            assert!(!out.exists(), "{name}");
            assert!(!dir.path().join("evil.txt").exists(), "{name}");
        }
    }

    #[test]
    fn names_that_differ_only_by_case_are_refused() {
        let dir = TestDir::new();
        let zip = make_zip(&dir, &[("a/Mod.jar", b"1"), ("A/mod.jar", b"2")], None);
        let out = dir.path().join("out");
        let result = extract_zip(&zip, &out, 100, |_| true);

        assert!(matches!(result, Err(Error::UnsafePath(_))));
        assert!(!out.exists());
    }

    #[test]
    fn links_are_refused() {
        let dir = TestDir::new();
        let zip = make_zip(&dir, &[], Some("link"));
        let result = extract_zip(&zip, &dir.path().join("out"), 100, |_| true);
        assert!(matches!(result, Err(Error::UnsafePath(_))));
    }

    #[test]
    fn the_size_limit_covers_all_files_together() {
        let dir = TestDir::new();
        let zip = make_zip(&dir, &[("a", &[0; 600]), ("b", &[0; 600])], None);

        extract_zip(&zip, &dir.path().join("exact"), 1200, |_| true).unwrap();
        let small = dir.path().join("small");
        let result = extract_zip(&zip, &small, 1199, |_| true);
        assert!(matches!(result, Err(Error::TooLarge { .. })));
        // The file that crossed the limit leaves nothing behind.
        assert_eq!(fs::read_dir(&small).unwrap().count(), 1);
    }
}
