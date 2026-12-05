// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! The mods in an instance, and which of them Obscure installed.
//!
//! The `mods` folder decides what exists. `content.json` next to it records,
//! for each file Obscure installed, where it came from, so nothing needs a
//! database. A disabled mod keeps its name with `.disabled` added, which the
//! game ignores, and keeps its record. A file without a record was added by
//! hand. A record whose file is gone is dropped on the next write.

mod name;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::task::spawn_blocking;

pub use self::name::clean_file_name;
use crate::archive::{ZipLimits, read_zip_files};
use crate::file::{remove_abandoned, write_atomic};
use crate::hash::{Algorithm, Checksum, hash_file};
use crate::instance::{Instance, InstanceId, Instances};
use crate::loader::Loader;
use crate::modrinth::{ModFile, Target};
use crate::net::{Client, Download, Profile, Progress};
use crate::{Error, Result};

pub const FILE: &str = "content.json";
const SCHEMA: u32 = 1;
const DISABLED: &str = ".disabled";
/// No real mod comes close.
pub(crate) const MAX_MOD_SIZE: u64 = 512 << 20;

/// What Obscure knows about a file it installed from Modrinth.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub project_id: String,
    pub version_id: String,
    pub title: String,
    pub version_number: String,
    /// Of the file as installed, computed locally.
    pub sha1: String,
    pub sha512: String,
    pub size: u64,
    /// What the Modrinth version supports, so a loader change can be checked
    /// without asking Modrinth.
    pub loaders: Vec<String>,
    pub game_versions: Vec<String>,
    /// Whether the user asked for it, rather than it coming as a dependency.
    pub requested: bool,
    /// Seconds since 1970.
    pub installed: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Manifest {
    schema: u32,
    /// By file name without `.disabled`.
    #[serde(default)]
    mods: BTreeMap<String, Record>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mod {
    /// The name on disk, with `.disabled` if it is disabled.
    pub file_name: String,
    /// The name without `.disabled`.
    pub name: String,
    pub enabled: bool,
    pub size: u64,
    pub origin: Origin,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Installed by Obscure and unchanged, as far as its size shows.
    Modrinth(Record),
    /// Installed by Obscure, but the file was replaced since.
    Changed(Record),
    Hand,
}

impl Origin {
    /// The record, if the file is still the one Obscure installed.
    pub fn record(&self) -> Option<&Record> {
        match self {
            Self::Modrinth(record) => Some(record),
            _ => None,
        }
    }
}

fn mods_dir(instance: &Instance) -> PathBuf {
    instance.mods_dir()
}

fn read_manifest(folder: &Path) -> Result<Manifest> {
    let json = match fs::read(folder.join(FILE)) {
        Ok(json) => json,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Manifest::default()),
        Err(error) => return Err(error.into()),
    };
    #[derive(Deserialize)]
    struct Schema {
        schema: u32,
    }
    // A damaged file only loses the records: the mods stay, as hand-added.
    let Ok(Schema { schema }) = serde_json::from_slice(&json) else {
        return Ok(Manifest::default());
    };
    if schema > SCHEMA {
        return Err(Error::NewerSettings { found: schema });
    }
    let mut manifest: Manifest = serde_json::from_slice(&json).unwrap_or_default();
    // Names are only ever looked up, never joined to a path, but a record
    // under a name no mod file can have is dropped all the same.
    manifest
        .mods
        .retain(|name, _| clean_file_name(name).is_ok_and(|clean| clean == *name));
    Ok(manifest)
}

fn write_manifest(instance: &Instance, mut manifest: Manifest) -> Result<()> {
    let present: HashSet<String> = files(&mods_dir(instance))?
        .into_iter()
        .map(|file| file.name)
        .collect();
    manifest.mods.retain(|name, _| present.contains(name));
    manifest.schema = SCHEMA;
    write_atomic(
        &instance.folder().join(FILE),
        &serde_json::to_vec_pretty(&manifest)?,
    )
}

struct OnDisk {
    file_name: String,
    name: String,
    enabled: bool,
    size: u64,
}

/// Mod files: `.jar` and `.jar.disabled`, not hidden, not links.
fn files(folder: &Path) -> Result<Vec<OnDisk>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        let Ok(file_name) = entry.file_name().into_string() else {
            continue;
        };
        if file_name.starts_with('.') || !entry.file_type()?.is_file() {
            continue;
        }
        let (name, enabled) = match file_name.strip_suffix(DISABLED) {
            Some(name) => (name.to_owned(), false),
            None => (file_name.clone(), true),
        };
        if name.to_ascii_lowercase().ends_with(".jar") {
            let size = entry.metadata()?.len();
            found.push(OnDisk {
                file_name,
                name,
                enabled,
                size,
            });
        }
    }
    found.sort_by_key(|file| (file.name.to_lowercase(), file.file_name.clone()));
    Ok(found)
}

/// Every mod file in the instance. Reads no file's contents.
pub fn list(instance: &Instance) -> Result<Vec<Mod>> {
    let manifest = read_manifest(instance.folder())?;
    let mods = files(&mods_dir(instance))?.into_iter().map(|file| {
        let origin = match manifest.mods.get(&file.name) {
            Some(record) if record.size == file.size => Origin::Modrinth(record.clone()),
            Some(record) => Origin::Changed(record.clone()),
            None => Origin::Hand,
        };
        Mod {
            file_name: file.file_name,
            name: file.name,
            enabled: file.enabled,
            size: file.size,
            origin,
        }
    });
    Ok(mods.collect())
}

/// The Modrinth projects installed and unchanged, with the file each is in.
pub(crate) fn installed_projects(instance: &Instance) -> Result<HashMap<String, String>> {
    let mods = list(instance)?.into_iter().filter_map(|installed| {
        let project = installed.origin.record()?.project_id.clone();
        Some((project, installed.file_name))
    });
    Ok(mods.collect())
}

/// A mod file and its SHA-1, read from disk.
pub(crate) struct Hashed {
    pub installed: Mod,
    pub sha1: String,
}

/// Hashes every mod file. This reads them all, so it runs on a blocking thread.
pub(crate) async fn hash_all(instance: &Instance) -> Result<Vec<Hashed>> {
    let instance = instance.clone();
    let hashed = spawn_blocking(move || -> Result<Vec<Hashed>> {
        let folder = mods_dir(&instance);
        let mods = list(&instance)?.into_iter().map(|installed| {
            let sha1 = hash_file(&folder.join(&installed.file_name), Algorithm::Sha1)?;
            let mut installed = installed;
            // The size can match a replaced file. The hash decides.
            if let Origin::Modrinth(record) = &installed.origin
                && record.sha1 != sha1.to_string()
            {
                installed.origin = Origin::Changed(record.clone());
            }
            Ok(Hashed {
                installed,
                sha1: sha1.to_string(),
            })
        });
        mods.collect()
    });
    hashed.await.map_err(io::Error::other)?
}

/// Enables or disables a mod by renaming it. Refused while a task is queued or
/// running for the instance.
pub fn set_enabled(
    instances: &Instances,
    id: &InstanceId,
    file_name: &str,
    enabled: bool,
) -> Result<()> {
    instances.while_idle(id, || {
        let instance = instances.load(id)?;
        let name = base_name(file_name)?;
        let folder = mods_dir(&instance);
        let (on, off) = (folder.join(&name), folder.join(format!("{name}{DISABLED}")));
        let (from, to) = if enabled { (off, on) } else { (on, off) };
        if !from.is_file() {
            return match to.is_file() {
                true => Ok(()),
                false => Err(Error::ModNotFound(name)),
            };
        }
        if to.exists() {
            return Err(Error::NameTaken(name));
        }
        fs::rename(from, to)?;
        Ok(())
    })
}

/// Deletes a mod file, enabled or disabled, and its record.
pub fn remove(instances: &Instances, id: &InstanceId, file_name: &str) -> Result<()> {
    instances.while_idle(id, || {
        let instance = instances.load(id)?;
        let manifest = read_manifest(instance.folder())?;
        let name = base_name(file_name)?;
        let folder = mods_dir(&instance);
        let mut found = false;
        for path in [folder.join(&name), folder.join(format!("{name}{DISABLED}"))] {
            if path.is_file() {
                fs::remove_file(path)?;
                found = true;
            }
        }
        if !found {
            return Err(Error::ModNotFound(name));
        }
        write_manifest(&instance, manifest)
    })
}

/// The name without `.disabled`, which must be a plain mod file name.
fn base_name(file_name: &str) -> Result<String> {
    let name = file_name.strip_suffix(DISABLED).unwrap_or(file_name);
    match clean_file_name(name) {
        Ok(clean) if clean == name => Ok(clean),
        _ => Err(Error::InvalidFileName(file_name.to_owned())),
    }
}

/// An enabled mod that would not load after a change of loader or version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub file_name: String,
    pub reason: ConflictReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConflictReason {
    /// Without a loader, no mod loads.
    NoLoader,
    /// Made for these loaders.
    WrongLoader(Vec<String>),
    /// Its Modrinth version lists other Minecraft versions.
    WrongMinecraft(Vec<String>),
    /// Added by hand, and its loader cannot be told from the file.
    Unknown,
}

/// The enabled mods that would stop loading with this Minecraft version and
/// loader. Mods from Modrinth are checked against what their version lists.
/// For others, only the loader is checked, from the metadata inside the jar.
/// Nothing is sent anywhere.
pub fn conflicts(
    instance: &Instance,
    minecraft: &str,
    loader: Option<&Loader>,
) -> Result<Vec<Conflict>> {
    let folder = mods_dir(instance);
    let mut found = Vec::new();
    for installed in list(instance)?
        .into_iter()
        .filter(|installed| installed.enabled)
    {
        let conflict = |reason| Conflict {
            file_name: installed.file_name.clone(),
            reason,
        };
        let Some(loader) = loader else {
            found.push(conflict(ConflictReason::NoLoader));
            continue;
        };
        let runs = |names: &[String]| {
            names
                .iter()
                .any(|name| loader.kind.runs().contains(&name.as_str()))
        };
        match &installed.origin {
            Origin::Modrinth(record) if !runs(&record.loaders) => {
                found.push(conflict(ConflictReason::WrongLoader(
                    record.loaders.clone(),
                )));
            }
            Origin::Modrinth(record) if !record.game_versions.iter().any(|v| v == minecraft) => {
                found.push(conflict(ConflictReason::WrongMinecraft(
                    record.game_versions.clone(),
                )));
            }
            Origin::Modrinth(_) => {}
            Origin::Changed(_) | Origin::Hand => {
                let loaders = loaders_in_jar(&folder.join(&installed.file_name));
                match loaders {
                    Some(loaders) if !runs(&loaders) => {
                        found.push(conflict(ConflictReason::WrongLoader(loaders)));
                    }
                    Some(_) => {}
                    None => found.push(conflict(ConflictReason::Unknown)),
                }
            }
        }
    }
    Ok(found)
}

/// The metadata file each loader reads, and the loader.
const METADATA: [(&str, &str); 4] = [
    ("fabric.mod.json", "fabric"),
    ("quilt.mod.json", "quilt"),
    ("META-INF/mods.toml", "forge"),
    ("META-INF/neoforge.mods.toml", "neoforge"),
];

/// Hand-added jars are untrusted. Real metadata files are a few kilobytes.
pub(crate) const JAR_LIMITS: ZipLimits = ZipLimits {
    max_file: MAX_MOD_SIZE,
    max_entries: 65_535,
    max_directory: 16 << 20,
    max_bytes: 1 << 20,
};

/// Which loaders a jar was made for, from the metadata files in it. `None`
/// if it has none, or is not a zip archive within [`JAR_LIMITS`].
fn loaders_in_jar(path: &Path) -> Option<Vec<String>> {
    let names = METADATA.map(|(file, _)| file);
    let found = read_zip_files(path, JAR_LIMITS, &names).ok()?;
    let loaders: Vec<String> = METADATA
        .iter()
        .filter(|(file, _)| found.contains_key(*file))
        .map(|(_, loader)| (*loader).to_owned())
        .collect();
    (!loaders.is_empty()).then_some(loaders)
}

/// Refuses files that could not have come from a plan: unsafe names, other
/// hosts, missing hashes, and two files with one name.
pub(crate) fn check_files(files: &[ModFile]) -> Result<()> {
    let mut names = HashSet::new();
    for file in files {
        if clean_file_name(&file.file_name)? != file.file_name {
            return Err(Error::InvalidFileName(file.file_name.clone()));
        }
        if !names.insert(file.file_name.to_lowercase()) {
            return Err(Error::NameTaken(file.file_name.clone()));
        }
        if let Some(replaced) = &file.replaces {
            base_name(replaced)?;
        }
        check_cdn(&file.url)?;
        sha512(&file.sha512)?;
        if file.size > MAX_MOD_SIZE {
            return Err(Error::TooLarge {
                limit: MAX_MOD_SIZE,
            });
        }
    }
    Ok(())
}

/// Mod files may come from Modrinth's file server only.
pub(crate) fn check_cdn(url: &str) -> Result<()> {
    let url = reqwest::Url::parse(url).map_err(|_| Error::InvalidUrl)?;
    let host = url.host_str().unwrap_or_default();
    match host == "cdn.modrinth.com" {
        true => Ok(()),
        false => Err(Error::HostRefused(host.to_owned())),
    }
}

pub(crate) fn sha512(hash: &str) -> Result<Checksum> {
    let checksum: Checksum = hash.parse()?;
    match checksum.algorithm() {
        Algorithm::Sha512 => Ok(checksum),
        Algorithm::Sha1 => Err(Error::InvalidChecksum),
    }
}

/// Downloads mods into the instance and records them. A file that replaces
/// another is written in its place, disabled if that one was, and the other
/// is removed afterwards.
pub(crate) async fn install_files(
    client: &Client,
    instances: &Instances,
    instance: &Instance,
    target: &Target,
    files: Vec<ModFile>,
    on_progress: impl Fn(Progress) + Send + Sync + 'static,
) -> Result<()> {
    if Target::of(&instance.settings)? != *target {
        return Err(Error::InstanceChanged);
    }
    check_files(&files)?;
    let folder = mods_dir(instance);
    let present = files_blocking(folder.clone()).await?;

    let replaced: HashSet<String> = files
        .iter()
        .filter_map(|file| Some(base_name(file.replaces.as_ref()?).ok()?.to_lowercase()))
        .collect();
    let taken: HashSet<String> = present
        .iter()
        .map(|file| file.name.to_lowercase())
        .filter(|name| !replaced.contains(name))
        .collect();
    let mut plan = Vec::new();
    for file in files {
        if taken.contains(&file.file_name.to_lowercase()) {
            return Err(Error::NameTaken(file.file_name));
        }
        let old = file.replaces.as_ref().and_then(|replaces| {
            let name = base_name(replaces).ok()?;
            present.iter().find(|present| present.name == name)
        });
        let enabled = old.is_none_or(|old| old.enabled);
        let disk_name = match enabled {
            true => file.file_name.clone(),
            false => format!("{}{DISABLED}", file.file_name),
        };
        let old = old.map(|old| old.file_name.clone());
        plan.push((file, disk_name, old));
    }

    let downloads = plan.iter().map(|(file, disk_name, _)| {
        Ok(Download {
            url: file.url.clone(),
            dest: folder.join(disk_name),
            checksum: sha512(&file.sha512)?,
            size: Some(file.size),
        })
    });
    let downloads = downloads.collect::<Result<Vec<_>>>()?;
    let on_progress = Arc::new(on_progress);
    let report = on_progress.clone();
    client
        .download_all(Profile::Modrinth, downloads, move |update| report(update))
        .await?;

    let (instance, instances) = (instance.clone(), instances.clone());
    let finish = spawn_blocking(move || -> Result<()> {
        // Keeps the callback alive until this ends, even if the task is dropped.
        let _running = on_progress;
        let mut manifest = read_manifest(instance.folder())?;
        let installed = instances.unix_millis() / 1000;
        for (file, disk_name, old) in plan {
            let path = folder.join(&disk_name);
            let sha1 = hash_file(&path, Algorithm::Sha1)?.to_string();
            let size = fs::metadata(&path)?.len();
            if let Some(old) = old.filter(|old| *old != disk_name) {
                match fs::remove_file(folder.join(&old)) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => {
                        return Err(error.into());
                    }
                    _ => {}
                }
                manifest
                    .mods
                    .remove(old.strip_suffix(DISABLED).unwrap_or(&old));
            }
            let record = Record {
                project_id: file.project_id,
                version_id: file.version_id,
                title: file.title,
                version_number: file.version_number,
                sha1,
                sha512: file.sha512,
                size,
                loaders: file.loaders,
                game_versions: file.game_versions,
                requested: file.requested,
                installed,
            };
            manifest.mods.insert(file.file_name, record);
        }
        write_manifest(&instance, manifest)?;
        remove_abandoned(&folder);
        Ok(())
    });
    finish.await.map_err(io::Error::other)?
}

async fn files_blocking(folder: PathBuf) -> Result<Vec<OnDisk>> {
    spawn_blocking(move || files(&folder))
        .await
        .map_err(io::Error::other)?
}

#[cfg(test)]
mod tests;
