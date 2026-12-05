// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! The files a Minecraft version needs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::Source;
use crate::hash::Checksum;
use crate::launch::rules::{Rule, allowed};
use crate::launch::{Os, Platform};
use crate::net::Download;
use crate::path::safe_join;
use crate::{Error, Result};

/// The parts of the version JSON that installing needs.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Game {
    id: String,
    downloads: GameDownloads,
    pub asset_index: NamedFile,
    java_version: Option<JavaVersion>,
    libraries: Vec<Library>,
    #[serde(default)]
    logging: Logging,
}

#[derive(Deserialize)]
struct GameDownloads {
    client: Source,
}

#[derive(Deserialize)]
pub(super) struct NamedFile {
    pub id: String,
    #[serde(flatten)]
    pub file: Source,
}

#[derive(Deserialize)]
struct JavaVersion {
    component: String,
}

#[derive(Deserialize)]
struct Library {
    name: String,
    downloads: LibraryDownloads,
    /// Minecraft 1.18.2 and older: the classifier of the natives for each system.
    #[serde(default)]
    natives: HashMap<String, String>,
    #[serde(default)]
    rules: Vec<Rule>,
}

#[derive(Deserialize)]
struct LibraryDownloads {
    artifact: Option<LibraryFile>,
    #[serde(default)]
    classifiers: HashMap<String, LibraryFile>,
}

#[derive(Deserialize)]
struct LibraryFile {
    path: String,
    #[serde(flatten)]
    file: Source,
}

#[derive(Default, Deserialize)]
struct Logging {
    client: Option<ClientLogging>,
}

#[derive(Deserialize)]
struct ClientLogging {
    file: NamedFile,
}

impl Game {
    /// The name of the Java runtime. Minecraft 1.6.1 to 1.6.4 and some old
    /// snapshots list none, and need Java 8.
    pub fn java(&self) -> &str {
        let java = self.java_version.as_ref();
        java.map_or("jre-legacy", |java| &java.component)
    }

    /// Whether the game can run on ARM without emulation.
    pub fn has_arm_natives(&self, os: Os) -> bool {
        let suffix = match os {
            Os::Windows => ":natives-windows-arm64",
            Os::MacOs => ":natives-macos-arm64",
            Os::Linux => return false,
        };
        let mut names = self.libraries.iter().map(|library| &library.name);
        names.any(|name| name.starts_with("org.lwjgl:lwjgl:") && name.ends_with(suffix))
    }

    pub fn asset_index_path(&self, root: &Path) -> Result<PathBuf> {
        let name = format!("{}.json", self.asset_index.id);
        safe_join(&root.join("assets/indexes"), &name)
    }

    pub fn client_path(&self, root: &Path) -> Result<PathBuf> {
        safe_join(&root.join("versions"), &format!("{}.jar", self.id))
    }

    pub fn log_config_path(&self, root: &Path) -> Result<Option<PathBuf>> {
        let config = self.logging.client.as_ref();
        config
            .map(|config| safe_join(&root.join("assets/log_configs"), &config.file.id))
            .transpose()
    }

    /// The client, libraries, and logging configuration, and which of the
    /// libraries hold natives to extract.
    pub fn downloads(
        &self,
        platform: Platform,
        root: &Path,
    ) -> Result<(Vec<Download>, Vec<PathBuf>)> {
        let mut files = vec![self.downloads.client.download(self.client_path(root)?)?];
        if let (Some(config), Some(path)) = (&self.logging.client, self.log_config_path(root)?) {
            files.push(config.file.file.download(path)?);
        }

        let libraries_dir = root.join("libraries");
        let os = match platform.os {
            Os::Windows => "windows",
            Os::MacOs => "osx",
            Os::Linux => "linux",
        };
        let mut natives = Vec::new();
        let used = |library: &&Library| allowed(&library.rules, platform, false);
        for library in self.libraries.iter().filter(used) {
            if let Some(artifact) = &library.downloads.artifact {
                let path = safe_join(&libraries_dir, &artifact.path)?;
                files.push(artifact.file.download(path)?);
            }
            if let Some(name) = library.natives.get(os) {
                let name = name.replace("${arch}", "64");
                let native = library.downloads.classifiers.get(&name);
                let native = native.ok_or(Error::NotOffered(name))?;
                let path = safe_join(&libraries_dir, &native.path)?;
                files.push(native.file.download(path.clone())?);
                natives.push(path);
            }
        }
        Ok((files, natives))
    }
}

#[derive(Deserialize)]
pub(super) struct AssetIndex {
    objects: HashMap<String, Asset>,
    /// Minecraft 1.6 to 1.7.2: the game looks for assets under their real names.
    #[serde(default, rename = "virtual")]
    is_virtual: bool,
    /// Before Minecraft 1.6: in the instance's `resources` folder.
    #[serde(default)]
    map_to_resources: bool,
}

#[derive(Deserialize)]
struct Asset {
    hash: String,
    size: u64,
}

impl AssetIndex {
    pub fn downloads(
        &self,
        id: &str,
        url: &str,
        root: &Path,
        instance: &Path,
    ) -> Result<Vec<Download>> {
        let named = if self.map_to_resources {
            Some(instance.join("resources"))
        } else if self.is_virtual {
            Some(safe_join(&root.join("assets/virtual"), id)?)
        } else {
            None
        };
        let objects = root.join("assets/objects");
        let download = |(name, asset): (&String, &Asset)| {
            let checksum: Checksum = asset.hash.parse()?;
            let hash = checksum.to_string();
            let object = format!("{}/{hash}", &hash[..2]);
            Ok(Download {
                url: format!("{url}/{object}"),
                dest: match &named {
                    Some(folder) => safe_join(folder, name)?,
                    None => safe_join(&objects, &object)?,
                },
                checksum,
                size: Some(asset.size),
            })
        };
        self.objects.iter().map(download).collect()
    }
}
