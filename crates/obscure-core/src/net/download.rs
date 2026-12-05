// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors
//
// Adapted from OneLauncher, packages/oneclient_net/src/download.rs
// Copyright (C) 2023~CURRENT  Polyfrost and Contributors
// See ATTRIBUTION.md.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::task::{JoinSet, spawn_blocking};

use super::{Client, Profile};
use crate::file::PendingFile;
use crate::hash::{Checksum, Hasher, verify_file};
use crate::{Error, Result};

const MAX_ATTEMPTS: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 500 });
const REPORT_EVERY: Duration = Duration::from_millis(100);

/// A file to download. There is no way to leave out the hash.
#[derive(Clone, Debug)]
pub struct Download {
    pub url: String,
    pub dest: PathBuf,
    pub checksum: Checksum,
    /// If known, the download stops as soon as it gets larger than this.
    pub size: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Progress {
    pub files: usize,
    pub total_files: usize,
    pub bytes: u64,
    /// Counts only files whose size is known.
    pub total_bytes: u64,
}

impl Client {
    /// Downloads every file, skipping those already in place with the right hash.
    /// A file appears at its destination only once it is complete and verified.
    ///
    /// The first failure cancels the rest, and so does dropping the future.
    /// `on_progress` is called about 10 times per second and once at the end.
    pub async fn download_all(
        &self,
        profile: Profile,
        files: Vec<Download>,
        on_progress: impl Fn(Progress) + Send + Sync + 'static,
    ) -> Result<()> {
        let files = without_duplicates(files)?;
        let tracker = Arc::new(Tracker::new(&files, on_progress));

        let mut tasks = JoinSet::new();
        for file in files {
            // Waiting here keeps the number of tasks small for long lists.
            let slot = self.slot().await;
            let (client, tracker) = (self.clone(), tracker.clone());
            tasks.spawn(async move {
                let _slot = slot;
                client.download(profile, &file, &tracker).await
            });
            while let Some(finished) = tasks.try_join_next() {
                finished.map_err(io::Error::other)??;
            }
        }
        while let Some(finished) = tasks.join_next().await {
            finished.map_err(io::Error::other)??;
        }
        Ok(())
    }

    async fn download(&self, profile: Profile, file: &Download, tracker: &Tracker) -> Result<()> {
        let (dest, checksum) = (file.dest.clone(), file.checksum.clone());
        if blocking(move || Ok(verify_file(&dest, &checksum).is_ok())).await? {
            tracker.update(|progress| {
                progress.files += 1;
                progress.bytes += file.size.unwrap_or(0);
            });
            return Ok(());
        }

        let mut attempt = 1;
        loop {
            let mut received = 0;
            let result = self.fetch(profile, file, tracker, &mut received).await;
            let Err(error) = result else {
                tracker.update(|progress| progress.files += 1);
                return Ok(());
            };
            tracker.update(|progress| progress.bytes -= received);
            if attempt == MAX_ATTEMPTS || !is_temporary(&error) {
                return Err(error);
            }
            tokio::time::sleep(retry_delay(&error, attempt)).await;
            attempt += 1;
        }
    }

    async fn fetch(
        &self,
        profile: Profile,
        file: &Download,
        tracker: &Tracker,
        received: &mut u64,
    ) -> Result<()> {
        let mut response = self.get(profile, &file.url).await?;
        let dest = file.dest.clone();
        let mut pending = blocking(move || PendingFile::create(&dest)).await?;
        let mut hasher = Hasher::new(file.checksum.algorithm());

        while let Some(chunk) = response.chunk().await? {
            let length = chunk.len() as u64;
            *received += length;
            tracker.update(|progress| progress.bytes += length);
            if let Some(limit) = file.size.filter(|size| *received > *size) {
                return Err(Error::TooLarge { limit });
            }
            // Chunks are a few kilobytes, so this is too short to need a thread.
            hasher.update(&chunk);
            pending.write_all(&chunk)?;
        }

        let actual = hasher.finish();
        if actual != file.checksum {
            return Err(Error::HashMismatch {
                expected: file.checksum.clone(),
                actual,
            });
        }
        blocking(move || pending.commit()).await
    }
}

/// Runs file work that can be slow, for example because of a virus scanner.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    spawn_blocking(work).await.map_err(io::Error::other)?
}

/// Manifests can list a file twice. Two different files for one destination are
/// refused, also when the names differ only by case.
fn without_duplicates(files: Vec<Download>) -> Result<Vec<Download>> {
    let mut seen = HashMap::new();
    let mut unique = Vec::with_capacity(files.len());
    for file in files {
        match seen.entry(file.dest.to_string_lossy().to_lowercase()) {
            Entry::Vacant(entry) => {
                entry.insert(file.checksum.clone());
                unique.push(file);
            }
            Entry::Occupied(entry) if *entry.get() == file.checksum => {}
            Entry::Occupied(_) => {
                let name = file.dest.file_name().unwrap_or_default();
                return Err(Error::UnsafePath(name.to_string_lossy().into_owned()));
            }
        }
    }
    Ok(unique)
}

/// Whether trying again could help.
fn is_temporary(error: &Error) -> bool {
    match error {
        Error::Http(_) | Error::HashMismatch { .. } => true,
        Error::HttpStatus { status, .. } => matches!(status, 408 | 429 | 500..),
        _ => false,
    }
}

fn retry_delay(error: &Error, attempt: u32) -> Duration {
    match error {
        Error::HttpStatus {
            retry_after: Some(wait),
            ..
        } => *wait,
        _ => RETRY_DELAY * 2u32.pow(attempt),
    }
}

struct Tracker {
    report: Box<dyn Fn(Progress) + Send + Sync>,
    state: Mutex<(Progress, Option<Instant>)>,
}

impl Tracker {
    fn new(files: &[Download], report: impl Fn(Progress) + Send + Sync + 'static) -> Self {
        let progress = Progress {
            total_files: files.len(),
            total_bytes: files.iter().filter_map(|file| file.size).sum(),
            ..Progress::default()
        };
        Self {
            report: Box::new(report),
            state: Mutex::new((progress, None)),
        }
    }

    fn update(&self, change: impl FnOnce(&mut Progress)) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (progress, last_report) = &mut *state;
        change(progress);
        if progress.files == progress.total_files
            || last_report.is_none_or(|last| last.elapsed() >= REPORT_EVERY)
        {
            *last_report = Some(Instant::now());
            (self.report)(*progress);
        }
    }
}

#[cfg(test)]
mod tests;
