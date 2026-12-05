// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! Instances: one folder each, holding the game's files and one settings file.

mod settings;

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf, absolute};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

pub(crate) use self::settings::is_hidden;
pub use self::settings::{InstanceId, MAX_NAME, Memory, SCHEMA, Settings, Window, clean_name};
use crate::clock::Clock;
use crate::content::{self, Conflict};
use crate::install::NATIVES_ROOM;
use crate::launch::Os;
use crate::loader::Loader;
use crate::net::Progress;
use crate::path::check_game_folder;
use crate::{Error, Result};

/// What an instance folder needs below the root: its name and the natives.
const INSTANCE_ROOM: usize = 1 + settings::MAX_ID + "/natives".len() + NATIVES_ROOM;
/// Not copied when duplicating: they belong to the original's past sessions.
const NOT_COPIED: [&str; 3] = ["natives", "logs", "crash-reports"];
/// Hidden folders being copied or deleted start with this.
const HIDDEN: &str = ".obscure-";
/// Far longer than copying an instance takes.
const ABANDONED_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// The instances in one folder. Clones share which instances are busy.
#[derive(Clone)]
pub struct Instances {
    shared: Arc<Shared>,
}

struct Shared {
    root: PathBuf,
    clock: Arc<dyn Clock>,
    /// How many tasks are queued or running for each instance.
    busy: Mutex<HashMap<InstanceId, usize>>,
}

#[derive(Clone, Debug)]
pub struct Instance {
    pub settings: Settings,
    folder: PathBuf,
}

impl Instance {
    pub fn id(&self) -> &InstanceId {
        &self.settings.id
    }

    /// Also the game's folder.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn screenshots_dir(&self) -> PathBuf {
        self.folder.join("screenshots")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.folder.join("logs")
    }

    pub fn mods_dir(&self) -> PathBuf {
        self.folder.join("mods")
    }

    pub fn natives_dir(&self) -> PathBuf {
        self.folder.join("natives")
    }

    pub fn icon_path(&self) -> Option<PathBuf> {
        let icon = self.settings.icon.as_ref()?;
        Some(self.folder.join(icon))
    }
}

/// An instance whose settings could not be read.
#[derive(Debug)]
pub struct Unreadable {
    pub id: InstanceId,
    pub error: Error,
}

impl Instances {
    /// Creates the folder if needed. `os` decides which folder names Java can use.
    pub fn open(root: &Path, os: Os, clock: Arc<dyn Clock>) -> Result<Self> {
        let root = absolute(root)?;
        check_game_folder(&root, os, INSTANCE_ROOM)?;
        fs::create_dir_all(&root)?;
        Ok(Self {
            shared: Arc::new(Shared {
                root,
                clock,
                busy: Mutex::default(),
            }),
        })
    }

    pub fn root(&self) -> &Path {
        &self.shared.root
    }

    fn folder(&self, id: &InstanceId) -> PathBuf {
        self.shared.root.join(id.as_str())
    }

    pub fn create(&self, name: &str, minecraft: &str) -> Result<Instance> {
        let name = clean_name(name)?;
        let settings = Settings::new(InstanceId::from_number(0), name, minecraft.to_owned());
        settings.check()?;
        self.remove_abandoned();
        let (id, folder) = self.new_folder("")?;
        let instance = Instance {
            settings: Settings { id, ..settings },
            folder,
        };
        if let Err(error) = settings::write(&instance.folder, &instance.settings) {
            let _ = fs::remove_dir_all(&instance.folder);
            return Err(error);
        }
        Ok(instance)
    }

    /// Every instance, in the order they were created. One that cannot be read
    /// does not stop the others from being listed.
    pub fn list(&self) -> Result<Vec<std::result::Result<Instance, Unreadable>>> {
        let mut ids = Vec::new();
        for entry in fs::read_dir(&self.shared.root)? {
            let entry = entry?;
            let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            // Other folders, including hidden ones, are not instances.
            let id = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse().ok());
            if let (true, Some(id)) = (is_folder, id) {
                ids.push(id);
            }
        }
        ids.sort_by(|a: &InstanceId, b| (a.as_str().len(), a).cmp(&(b.as_str().len(), b)));
        Ok(ids
            .into_iter()
            .map(|id| self.load(&id).map_err(|error| Unreadable { id, error }))
            .collect())
    }

    pub fn load(&self, id: &InstanceId) -> Result<Instance> {
        let folder = self.folder(id);
        let settings = settings::read(&folder, id)?;
        Ok(Instance { settings, folder })
    }

    /// Replaces the settings file in one step.
    pub fn save(&self, instance: &Instance) -> Result<()> {
        let folder = self.folder(instance.id());
        if !folder.is_dir() {
            return Err(io::Error::from(io::ErrorKind::NotFound).into());
        }
        settings::write(&folder, &instance.settings)
    }

    pub fn rename(&self, id: &InstanceId, name: &str) -> Result<Instance> {
        let busy = self.busy();
        refuse_if_busy(&busy, id)?;
        let mut instance = self.load(id)?;
        instance.settings.name = clean_name(name)?;
        self.save(&instance)?;
        Ok(instance)
    }

    /// Copies an instance, including its worlds, configuration, and mods. The
    /// copy gets a new ID, and its play time starts from zero.
    ///
    /// This blocks. It stops soon after `cancel` is set, and leaves nothing
    /// behind when it does.
    pub fn duplicate(
        &self,
        source: &InstanceId,
        name: &str,
        cancel: &AtomicBool,
        on_progress: impl Fn(Progress),
    ) -> Result<Instance> {
        refuse_if_busy(&self.busy(), source)?;
        self.duplicate_now(source, name, cancel, on_progress)
    }

    /// For the task queue, which already marked the source as busy.
    pub(crate) fn duplicate_now(
        &self,
        source: &InstanceId,
        name: &str,
        cancel: &AtomicBool,
        on_progress: impl Fn(Progress),
    ) -> Result<Instance> {
        let original = self.load(source)?;
        let name = clean_name(name)?;
        self.remove_abandoned();
        let (id, temp) = self.new_folder(HIDDEN)?;
        let temp = RemoveOnDrop(Some(temp));
        let folder = temp.path();

        let files = list_files(original.folder(), folder)?;
        let mut progress = Progress {
            total_files: files.iter().filter(|file| !file.is_folder).count(),
            total_bytes: files.iter().map(|file| file.size).sum(),
            ..Progress::default()
        };
        on_progress(progress);
        for file in files {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            match file.size {
                _ if file.is_folder => fs::create_dir_all(&file.to)?,
                size => {
                    fs::copy(&file.from, &file.to)?;
                    progress.files += 1;
                    progress.bytes += size;
                }
            }
            on_progress(progress);
        }

        let settings = Settings {
            id: id.clone(),
            name,
            last_played: None,
            playtime_seconds: 0,
            ..original.settings
        };
        settings::write(folder, &settings)?;
        let dest = self.folder(&id);
        fs::rename(folder, &dest)?;
        temp.keep();
        Ok(Instance {
            settings,
            folder: dest,
        })
    }

    /// Deletes an instance and everything in it, for good. Only a real folder
    /// directly inside the root is deleted, never a link.
    pub fn delete(&self, id: &InstanceId) -> Result<()> {
        let folder = self.folder(id);
        let refused = || Error::UnsafePath(id.to_string());
        let busy = self.busy();
        refuse_if_busy(&busy, id)?;
        let kind = fs::symlink_metadata(&folder)?.file_type();
        if !kind.is_dir() || kind.is_symlink() {
            return Err(refused());
        }
        let root = fs::canonicalize(&self.shared.root)?;
        if fs::canonicalize(&folder)?.parent() != Some(&root) {
            return Err(refused());
        }
        // Hidden first, so a half-deleted instance is never listed.
        let hidden = self.hidden_name(&format!("deleted-{id}"));
        fs::rename(&folder, &hidden)?;
        drop(busy);
        fs::remove_dir_all(hidden)?;
        Ok(())
    }

    /// Sets or removes the instance's loader, and returns the enabled mods that
    /// will not load with it, so the UI can warn. Call
    /// [`content::conflicts`](crate::content::conflicts) first to warn before
    /// anything changes. Refused while a task is queued or running for it.
    pub fn set_loader(
        &self,
        id: &InstanceId,
        loader: Option<Loader>,
    ) -> Result<(Instance, Vec<Conflict>)> {
        self.while_idle(id, || {
            let mut instance = self.load(id)?;
            let conflicts =
                content::conflicts(&instance, &instance.settings.minecraft, loader.as_ref())?;
            instance.settings.loader = loader;
            self.save(&instance)?;
            Ok((instance, conflicts))
        })
    }

    /// Runs `work` while no task can be queued for the instance, if it has none.
    /// For quick changes only, because every instance waits meanwhile.
    pub(crate) fn while_idle<T>(
        &self,
        id: &InstanceId,
        work: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let busy = self.busy();
        refuse_if_busy(&busy, id)?;
        let result = work();
        drop(busy);
        result
    }

    pub(crate) fn unix_millis(&self) -> u64 {
        self.shared.clock.unix_millis()
    }

    /// Marks an instance as having a task queued or running, until the guard
    /// is dropped. With `alone`, refuses if it already has one.
    pub(crate) fn mark_busy(&self, id: &InstanceId, alone: bool) -> Result<Busy> {
        let mut busy = self.busy();
        if alone {
            refuse_if_busy(&busy, id)?;
        }
        *busy.entry(id.clone()).or_default() += 1;
        Ok(Busy {
            instances: self.clone(),
            id: id.clone(),
        })
    }

    fn busy(&self) -> MutexGuard<'_, HashMap<InstanceId, usize>> {
        let busy = self.shared.busy.lock();
        busy.unwrap_or_else(PoisonError::into_inner)
    }

    /// Creates a new folder named after a new ID, with `prefix` before it.
    fn new_folder(&self, prefix: &str) -> Result<(InstanceId, PathBuf)> {
        let start = self.shared.clock.unix_millis();
        for n in 0..1000 {
            let id = InstanceId::from_number(start + n);
            let folder = self.shared.root.join(format!("{prefix}{id}"));
            if self.folder(&id).exists() {
                continue;
            }
            match fs::create_dir(&folder) {
                Ok(()) => return Ok((id, folder)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(io::Error::from(io::ErrorKind::AlreadyExists).into())
    }

    fn hidden_name(&self, name: &str) -> PathBuf {
        let time = self.shared.clock.unix_millis();
        self.shared.root.join(format!("{HIDDEN}{name}-{time}"))
    }

    /// Deletes what a killed copy or delete left behind.
    fn remove_abandoned(&self) {
        let entries = fs::read_dir(&self.shared.root).into_iter().flatten();
        for entry in entries.flatten() {
            let is_hidden = entry.file_name().to_string_lossy().starts_with(HIDDEN);
            let modified = entry.metadata().and_then(|data| data.modified());
            let age = modified.ok().and_then(|time| time.elapsed().ok());
            if is_hidden && age.is_some_and(|age| age > ABANDONED_AFTER) {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

fn refuse_if_busy(busy: &HashMap<InstanceId, usize>, id: &InstanceId) -> Result<()> {
    match busy.get(id) {
        Some(_) => Err(Error::InstanceBusy),
        None => Ok(()),
    }
}

pub(crate) struct Busy {
    instances: Instances,
    id: InstanceId,
}

impl Drop for Busy {
    fn drop(&mut self) {
        let mut busy = self.instances.busy();
        if let Some(count) = busy.get_mut(&self.id) {
            *count -= 1;
            if *count == 0 {
                busy.remove(&self.id);
            }
        }
    }
}

struct RemoveOnDrop(Option<PathBuf>);

impl RemoveOnDrop {
    fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or(Path::new(""))
    }

    fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        if let Some(folder) = &self.0 {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

struct Copy {
    from: PathBuf,
    to: PathBuf,
    size: u64,
    is_folder: bool,
}

/// Folders before their contents. Links are skipped, so nothing outside the
/// instance is copied into it.
fn list_files(from: &Path, to: &Path) -> Result<Vec<Copy>> {
    let mut files = Vec::new();
    let mut folders = vec![(from.to_path_buf(), to.to_path_buf(), true)];
    while let Some((from, to, is_top)) = folders.pop() {
        for entry in fs::read_dir(&from)? {
            let entry = entry?;
            let name = entry.file_name();
            let kind = entry.file_type()?;
            let skipped = is_top && NOT_COPIED.iter().any(|skip| name == *skip);
            if skipped || kind.is_symlink() {
                continue;
            }
            let (from, to) = (entry.path(), to.join(&name));
            if kind.is_dir() {
                files.push(Copy {
                    from: from.clone(),
                    to: to.clone(),
                    size: 0,
                    is_folder: true,
                });
                folders.push((from, to, false));
            } else if kind.is_file() {
                let size = entry.metadata()?.len();
                files.push(Copy {
                    from,
                    to,
                    size,
                    is_folder: false,
                });
            }
        }
    }
    Ok(files)
}

#[cfg(test)]
mod tests;
