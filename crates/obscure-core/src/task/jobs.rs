// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! The jobs the queue runs.

use std::io;
use std::path::{Path, PathBuf, absolute};
use std::sync::Arc;

use tokio::task::spawn_blocking;

use super::{Control, Job, Runner, Work};
use crate::Result;
use crate::content::install_files;
use crate::install::{Sources, install_from};
use crate::instance::Instances;
use crate::launch::Platform;
use crate::net::Client;
use crate::path::check_game_folder;

/// The longest file Mojang lists is 121 characters below the game folder.
const GAME_ROOM: usize = 140;

/// Everything the real jobs need.
#[derive(Clone)]
pub struct Jobs {
    client: Client,
    game_root: PathBuf,
    computer: Platform,
    instances: Instances,
    sources: Arc<Sources>,
}

impl Jobs {
    /// `game_root` holds the files instances share: libraries, assets, and Java.
    pub fn new(
        client: Client,
        game_root: &Path,
        computer: Platform,
        instances: Instances,
    ) -> Result<Self> {
        let game_root = absolute(game_root)?;
        check_game_folder(&game_root, computer.os, GAME_ROOM)?;
        Ok(Self {
            client,
            game_root,
            computer,
            instances,
            sources: Arc::new(Sources::mojang()),
        })
    }

    pub fn instances(&self) -> &Instances {
        &self.instances
    }

    #[cfg(test)]
    pub(crate) fn with_sources(mut self, sources: Sources) -> Self {
        self.sources = Arc::new(sources);
        self
    }
}

impl Runner for Jobs {
    fn run(&self, job: Job, control: Control) -> Work {
        let jobs = self.clone();
        Box::pin(async move {
            let Control { cancel, progress } = control;
            match job {
                Job::Install { instance } => {
                    let instance = jobs.instances.load(&instance)?;
                    let install = install_from(
                        &jobs.sources,
                        &jobs.client,
                        &instance.settings.minecraft,
                        instance.settings.loader.as_ref(),
                        jobs.computer,
                        &jobs.game_root,
                        instance.folder(),
                        move |update| progress(update),
                    );
                    install.await.map(drop)
                }
                Job::InstallMods {
                    instance,
                    target,
                    files,
                }
                | Job::UpdateMods {
                    instance,
                    target,
                    files,
                } => {
                    let instance = jobs.instances.load(&instance)?;
                    let install = install_files(
                        &jobs.client,
                        &jobs.instances,
                        &instance,
                        &target,
                        files,
                        move |update| progress(update),
                    );
                    install.await
                }
                Job::Duplicate { source, name } => {
                    let copy = spawn_blocking(move || {
                        let instances = &jobs.instances;
                        instances.duplicate_now(&source, &name, &cancel, |update| progress(update))
                    });
                    copy.await.map_err(io::Error::other)?.map(drop)
                }
            }
        })
    }
}
