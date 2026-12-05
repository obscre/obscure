// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! Installs a Minecraft version and the Java runtime it needs.

mod game;
mod java;

use std::fs;
use std::io;
use std::path::{Path, PathBuf, absolute};
use std::sync::Arc;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::task::spawn_blocking;

use self::game::{AssetIndex, Game};
use self::java::{Runtime, RuntimeList};
use crate::archive::extract_zip;
use crate::file::{remove_abandoned, write_atomic};
use crate::launch::{Arch, Os, Platform, Version};
use crate::loader::{self, Loader, LoaderSources};
use crate::net::{Client, Download, Profile, Progress};
use crate::path::{MAX_WINDOWS_PATH, safe_join, windows_length};
use crate::{Error, Result};

/// Where Mojang's lists and assets, and the loaders' lists, are. Every other
/// address comes from them.
pub(crate) struct Sources {
    pub versions: String,
    pub runtimes: String,
    pub assets: String,
    pub loaders: LoaderSources,
}

impl Sources {
    pub(crate) fn mojang() -> Self {
        Self {
            versions: "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json".to_owned(),
            runtimes: "https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json".to_owned(),
            assets: "https://resources.download.minecraft.net".to_owned(),
            loaders: LoaderSources::official(),
        }
    }
}

const SHARED_FOLDERS: [&str; 6] = [
    "assets",
    "java",
    "libraries",
    "lists",
    "loaders",
    "versions",
];

/// Mojang's lists are well under 1 MB.
const MAX_LIST: usize = 16 << 20;
/// The largest set of natives is 24 MB.
const MAX_NATIVES: u64 = 256 << 20;
/// The longest path in the natives folder, with room for what the game adds.
pub(crate) const NATIVES_ROOM: usize = 100;

/// Everything needed to launch. All paths are absolute.
#[derive(Debug)]
pub struct Installed {
    pub version: Version,
    /// Its `arch` is that of the Java runtime.
    pub platform: Platform,
    pub java: PathBuf,
    pub assets_dir: PathBuf,
    pub libraries_dir: PathBuf,
    pub natives_dir: PathBuf,
    pub client_jar: PathBuf,
    pub log_config: Option<PathBuf>,
}

/// Installs a version, and Fabric or Quilt if `loader` names one, into
/// `instance`. Everything but natives and the sounds of very old versions is
/// shared, and goes into `root`.
///
/// Run it again to resume or repair an install. If nothing is missing or
/// damaged, it makes no network requests.
///
/// Dropping the future stops the install, but extraction already under way
/// finishes first. `on_progress` is dropped only once nothing is left running,
/// so a caller can wait for that before retrying.
#[allow(clippy::too_many_arguments)]
pub async fn install(
    client: &Client,
    id: &str,
    loader: Option<&Loader>,
    computer: Platform,
    root: &Path,
    instance: &Path,
    on_progress: impl Fn(Progress) + Send + Sync + 'static,
) -> Result<Installed> {
    let sources = Sources::mojang();
    install_from(
        &sources,
        client,
        id,
        loader,
        computer,
        root,
        instance,
        on_progress,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn install_from(
    sources: &Sources,
    client: &Client,
    id: &str,
    loader: Option<&Loader>,
    computer: Platform,
    root: &Path,
    instance: &Path,
    on_progress: impl Fn(Progress) + Send + Sync + 'static,
) -> Result<Installed> {
    if computer.os == Os::Linux && computer.arch == Arch::Aarch64 {
        return Err(Error::ArmLinux);
    }
    let (root, instance) = (absolute(root)?, absolute(instance)?);
    let fetch = |file| client.download_all(Profile::Default, vec![file], |_| {});

    let list = root.join("lists/versions.json");
    let source = find(client, &sources.versions, &list, |list: &VersionList| {
        let version = list.versions.iter().find(|version| version.id == id);
        let version = version.ok_or_else(|| Error::NotOffered(id.to_owned()))?;
        Ok(version.file.clone())
    });
    let path = safe_join(&root.join("versions"), &format!("{id}.json"))?;
    fetch(source.await?.download(path.clone())?).await?;
    let json = fs::read(path)?;
    let mut version = Version::from_json(&json)?;
    let game: Game = serde_json::from_slice(&json)?;

    // Checked before anything large is downloaded.
    let mut loader_files = Vec::new();
    if let Some(loader) = loader {
        let (profile, files) = loader::prepare(&sources.loaders, client, loader, id, &root).await?;
        version = version.with_loader(profile.patch()?);
        loader_files = files;
    }

    let path = game.asset_index_path(&root)?;
    fetch(game.asset_index.file.download(path.clone())?).await?;
    let assets: AssetIndex = serde_json::from_slice(&fs::read(path)?)?;

    let list = root.join("lists/runtimes.json");
    let choose = |list: &RuntimeList| list.choose(&game, computer);
    let (platform, source) = find(client, &sources.runtimes, &list, choose).await?;
    let java_dir = java::folder(&root, platform, game.java())?;
    let path = java_dir.with_extension("json");
    fetch(source.download(path.clone())?).await?;
    let runtime: Runtime = serde_json::from_slice(&fs::read(path)?)?;

    let natives_dir = instance.join("natives");
    let (mut files, natives) = game.downloads(platform, &root)?;
    files.extend(assets.downloads(&game.asset_index.id, &sources.assets, &root, &instance)?);
    files.extend(runtime.downloads(&java_dir)?);
    if platform.os == Os::Windows {
        check_lengths(&files, &natives_dir)?;
        check_lengths(&loader_files, &natives_dir)?;
    }
    // A few small files, so they need no progress of their own.
    client
        .download_all(Profile::Loaders, loader_files, |_| {})
        .await?;
    let on_progress = Arc::new(on_progress);
    let report = on_progress.clone();
    client
        .download_all(Profile::Default, files, move |update| report(update))
        .await?;

    let (java, natives_dest) = (java::program(&java_dir, platform.os), natives_dir.clone());
    let finish = spawn_blocking(move || -> Result<PathBuf> {
        // Keeps the callback alive until this ends, even if the install is dropped.
        let _running = on_progress;
        // The game starts in the instance's folder, even if nothing is extracted.
        fs::create_dir_all(&natives_dest)?;
        for jar in natives {
            extract_zip(&jar, &natives_dest, MAX_NATIVES, |name| {
                !name.starts_with("META-INF/")
            })?;
        }
        runtime.finish(&java_dir)?;
        for folder in SHARED_FOLDERS {
            remove_abandoned(&root.join(folder));
        }
        for folder in ["natives", "resources"] {
            remove_abandoned(&instance.join(folder));
        }
        Ok(root)
    });
    let root = finish.await.map_err(io::Error::other)??;

    Ok(Installed {
        version,
        platform,
        java,
        assets_dir: root.join("assets"),
        libraries_dir: root.join("libraries"),
        natives_dir,
        client_jar: game.client_path(&root)?,
        log_config: game.log_config_path(&root)?,
    })
}

#[derive(Deserialize)]
struct VersionList {
    versions: Vec<ListedVersion>,
}

#[derive(Deserialize)]
struct ListedVersion {
    id: String,
    #[serde(flatten)]
    file: Source,
}

/// A file as Mojang's JSON describes it.
#[derive(Clone, Debug, Deserialize)]
struct Source {
    url: String,
    sha1: String,
    size: Option<u64>,
}

impl Source {
    fn download(&self, dest: PathBuf) -> Result<Download> {
        Ok(Download {
            url: self.url.clone(),
            dest,
            checksum: self.sha1.parse()?,
            size: self.size,
        })
    }
}

/// Looks in one of Mojang's lists. The saved copy is only replaced if it is
/// missing, damaged, or lacks what is needed.
async fn find<T: DeserializeOwned, U>(
    client: &Client,
    url: &str,
    saved: &Path,
    pick: impl Fn(&T) -> Result<U>,
) -> Result<U> {
    if let Ok(json) = fs::read(saved)
        && let Ok(list) = serde_json::from_slice(&json)
        && let Ok(found) = pick(&list)
    {
        return Ok(found);
    }
    let json = client
        .fetch_unverified(Profile::Default, url, MAX_LIST)
        .await?;
    let found = pick(&serde_json::from_slice(&json)?)?;
    write_atomic(saved, &json)?;
    Ok(found)
}

fn check_lengths(files: &[Download], natives_dir: &Path) -> Result<()> {
    let longest = files.iter().map(|file| windows_length(&file.dest)).max();
    let natives = windows_length(natives_dir) + NATIVES_ROOM;
    if longest.max(Some(natives)) > Some(MAX_WINDOWS_PATH) {
        return Err(Error::PathTooLong);
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
