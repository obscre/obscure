// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors
//
// Adapted from OneLauncher, packages/polyio/src/archive.rs
// Copyright (C) 2023~CURRENT  Polyfrost and Contributors
// See ATTRIBUTION.md.

//! Zip extraction, and reading small files from a zip without extracting it.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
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

/// Caps for reading an archive nobody vouched for, such as a mod added by hand.
#[derive(Clone, Copy, Debug)]
pub struct ZipLimits {
    /// The size of the archive file.
    pub max_file: u64,
    /// The number of entries in its directory.
    pub max_entries: u64,
    /// The size of its directory, which is read into memory whole.
    pub max_directory: u64,
    /// The real uncompressed bytes of the files read, all together.
    pub max_bytes: u64,
}

/// The fixed part of the "end of central directory" record.
const END_RECORD: usize = 22;
const END_SIGNATURE: [u8; 4] = [b'P', b'K', 5, 6];
const MAX_COMMENT: usize = 0xFFFF;

/// Reads the files named in `wanted` into memory, without writing anything.
///
/// Names missing from the archive, and entries that are not plain files, are
/// left out. The archive's size and the number and size of its directory
/// entries are checked before the directory is parsed. The bytes are counted
/// as they are decompressed, because the size an archive declares can be
/// false. This blocks, so call it off the async threads.
pub fn read_zip_files(
    archive: &Path,
    limits: ZipLimits,
    wanted: &[&str],
) -> Result<HashMap<String, Vec<u8>>> {
    let mut file = File::open(archive)?;
    let size = file.metadata()?.len();
    if size > limits.max_file {
        return Err(Error::TooLarge {
            limit: limits.max_file,
        });
    }
    check_directory(&mut file, size, limits)?;
    file.rewind()?;
    let mut zip = ZipArchive::new(BufReader::new(file))?;
    // In case the zip reader found another directory than the check did.
    if zip.len() as u64 > limits.max_entries {
        return Err(Error::ArchiveRefused("too many entries"));
    }

    let mut found = HashMap::new();
    let mut remaining = limits.max_bytes;
    for name in wanted {
        let Some(index) = zip.index_for_name(name) else {
            continue;
        };
        let mut entry = zip.by_index(index)?;
        if !entry.is_file() {
            continue;
        }
        let mut data = Vec::new();
        (&mut entry)
            .take(remaining.saturating_add(1))
            .read_to_end(&mut data)?;
        remaining = remaining
            .checked_sub(data.len() as u64)
            .ok_or(Error::TooLarge {
                limit: limits.max_bytes,
            })?;
        found.insert((*name).to_owned(), data);
    }
    Ok(found)
}

/// Reads the entry count and directory size from the end of the archive,
/// searching from the end as zip readers do. Zip64 archives are refused: an
/// archive within the limits never needs that format.
fn check_directory(file: &mut File, size: u64, limits: ZipLimits) -> Result<()> {
    let refuse = |why| Err(Error::ArchiveRefused(why));
    let tail_len = size.min((END_RECORD + MAX_COMMENT) as u64);
    if tail_len < END_RECORD as u64 {
        return refuse("not a zip archive");
    }
    file.seek(SeekFrom::Start(size - tail_len))?;
    let mut tail = vec![0; tail_len as usize];
    file.read_exact(&mut tail)?;
    let Some(start) = (0..=tail.len() - END_RECORD)
        .rev()
        .find(|&at| tail[at..at + 4] == END_SIGNATURE)
    else {
        return refuse("not a zip archive");
    };
    let record = &tail[start..start + END_RECORD];
    let entries = u16::from_le_bytes([record[10], record[11]]);
    let directory = u32::from_le_bytes([record[12], record[13], record[14], record[15]]);
    if entries == u16::MAX || directory == u32::MAX {
        return refuse("zip64 archives are not read");
    }
    if u64::from(entries) > limits.max_entries {
        return refuse("too many entries");
    }
    if u64::from(directory) > limits.max_directory {
        return refuse("the directory is too large");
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

    const LIMITS: ZipLimits = ZipLimits {
        max_file: 1 << 20,
        max_entries: 10,
        max_directory: 4096,
        max_bytes: 1000,
    };

    #[test]
    fn only_wanted_plain_files_are_read() {
        let dir = TestDir::new();
        let zip = make_zip(&dir, &[("a.json", b"{}"), ("b.json", b"b")], Some("c.json"));
        let found = read_zip_files(&zip, LIMITS, &["a.json", "c.json", "missing"]).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found["a.json"], b"{}");
        // Reading writes nothing.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_decompression_bomb_stops_at_the_byte_limit() {
        let dir = TestDir::new();
        let zeros = vec![0; 64 << 20];
        let zip = make_zip(&dir, &[("fabric.mod.json", &zeros)], None);
        // 64 MiB packed into well under the file limit.
        assert!(fs::metadata(&zip).unwrap().len() < LIMITS.max_file);
        let result = read_zip_files(&zip, LIMITS, &["fabric.mod.json"]);
        assert!(matches!(result, Err(Error::TooLarge { limit: 1000 })));

        // The same, with the sizes in both headers claiming 10 bytes: only
        // the real bytes count, so at most the limit is ever held.
        let mut bytes = fs::read(&zip).unwrap();
        let mut patched = 0;
        for (signature, offset) in [(*b"PK\x03\x04", 22), (*b"PK\x01\x02", 24)] {
            let at = bytes.windows(4).position(|w| w == signature).unwrap();
            bytes[at + offset..at + offset + 4].copy_from_slice(&10u32.to_le_bytes());
            patched += 1;
        }
        assert_eq!(patched, 2);
        fs::write(&zip, &bytes).unwrap();
        if let Ok(found) = read_zip_files(&zip, LIMITS, &["fabric.mod.json"]) {
            assert!(found["fabric.mod.json"].len() <= 1000);
        }

        // The limit covers all files together.
        let zip = make_zip(&dir, &[("a", &[1; 600]), ("b", &[2; 600])], None);
        let result = read_zip_files(&zip, LIMITS, &["a", "b"]);
        assert!(matches!(result, Err(Error::TooLarge { .. })));
        assert_eq!(
            read_zip_files(&zip, LIMITS, &["a"]).unwrap()["a"].len(),
            600
        );
    }

    #[test]
    fn large_archives_and_directories_are_refused_before_parsing() {
        let dir = TestDir::new();
        let refused = |path: &Path, limits| read_zip_files(path, limits, &["a"]).unwrap_err();

        let big = make_zip(&dir, &[("a", &[7; 4096])], None);
        let limits = ZipLimits {
            max_file: 100,
            ..LIMITS
        };
        assert!(matches!(
            refused(&big, limits),
            Error::TooLarge { limit: 100 }
        ));

        let names: Vec<String> = (0..11).map(|n| format!("f{n}")).collect();
        let files: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"x"[..])).collect();
        let many = make_zip(&dir, &files, None);
        assert!(matches!(
            refused(&many, LIMITS),
            Error::ArchiveRefused("too many entries")
        ));

        let long_name = "n".repeat(300);
        let wide = make_zip(&dir, &[(long_name.as_str(), b"x")], None);
        let limits = ZipLimits {
            max_directory: 200,
            ..LIMITS
        };
        assert!(matches!(
            refused(&wide, limits),
            Error::ArchiveRefused("the directory is too large")
        ));

        for junk in [&b""[..], b"PK", &[0; 5000]] {
            let path = dir.path().join("junk.jar");
            fs::write(&path, junk).unwrap();
            assert!(matches!(
                refused(&path, LIMITS),
                Error::ArchiveRefused("not a zip archive")
            ));
        }
    }
}
