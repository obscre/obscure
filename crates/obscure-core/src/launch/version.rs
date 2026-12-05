// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! The parts of Mojang's version JSON that launching needs.

use std::collections::HashSet;

use serde::Deserialize;

use super::rules::Rule;
use crate::Result;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub(super) id: String,
    #[serde(rename = "type")]
    pub(super) kind: String,
    pub(super) main_class: String,
    /// The name of the asset index.
    pub(super) assets: String,
    pub(super) libraries: Vec<Library>,
    /// Minecraft 1.13 and newer.
    #[serde(default)]
    pub(super) arguments: Arguments,
    /// Minecraft 1.12.2 and older.
    pub(super) minecraft_arguments: Option<String>,
    #[serde(default)]
    pub(super) logging: Logging,
}

impl Version {
    pub fn from_json(json: &[u8]) -> Result<Self> {
        Ok(serde_json::from_slice(json)?)
    }

    /// Adds a mod loader. Its libraries come first, and replace Minecraft's own
    /// copy of the same library: two copies of ASM stop Fabric and Quilt from
    /// starting. Its JVM arguments come after Minecraft's.
    pub(crate) fn with_loader(mut self, patch: LoaderPatch) -> Self {
        let replaced: HashSet<String> = patch
            .libraries
            .iter()
            .map(|(name, _)| library_key(name))
            .collect();
        self.libraries
            .retain(|library| !replaced.contains(&library_key(&library.name)));
        let mut libraries: Vec<Library> = patch
            .libraries
            .into_iter()
            .map(|(name, path)| Library {
                name,
                downloads: LibraryDownloads {
                    artifact: Some(Artifact { path }),
                },
                rules: Vec::new(),
            })
            .collect();
        libraries.append(&mut self.libraries);
        self.libraries = libraries;
        self.id = patch.id;
        self.main_class = patch.main_class;
        let jvm = patch.jvm.into_iter().map(Argument::Always);
        self.arguments.jvm.extend(jvm);
        self
    }
}

/// What a mod loader's profile adds to a version. It has been checked already.
pub(crate) struct LoaderPatch {
    pub id: String,
    pub main_class: String,
    pub jvm: Vec<String>,
    /// Maven coordinates and the path in the libraries folder.
    pub libraries: Vec<(String, String)>,
}

/// Group, artifact, and classifier, without the version.
fn library_key(name: &str) -> String {
    let (name, _) = name.split_once('@').unwrap_or((name, ""));
    let mut parts: Vec<&str> = name.split(':').collect();
    if parts.len() >= 3 {
        parts.remove(2);
    }
    parts.join(":")
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct Arguments {
    #[serde(default)]
    pub game: Vec<Argument>,
    #[serde(default)]
    pub jvm: Vec<Argument>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum Argument {
    Always(String),
    Conditional { rules: Vec<Rule>, value: OneOrMany },
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

#[derive(Debug, Deserialize)]
pub(super) struct Library {
    /// Maven coordinates.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub downloads: LibraryDownloads,
    #[serde(default)]
    pub rules: Vec<Rule>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct LibraryDownloads {
    /// Missing for libraries that hold only native files.
    pub artifact: Option<Artifact>,
}

#[derive(Debug, Deserialize)]
pub(super) struct Artifact {
    pub path: String,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct Logging {
    pub client: Option<ClientLogging>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ClientLogging {
    pub argument: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libraries_are_the_same_whatever_their_version() {
        assert_eq!(library_key("org.ow2.asm:asm:9.6"), "org.ow2.asm:asm");
        assert_eq!(library_key("org.ow2.asm:asm:9.7.1"), "org.ow2.asm:asm");
        assert_eq!(
            library_key("org.lwjgl:lwjgl:3.3.3:natives-windows"),
            "org.lwjgl:lwjgl:natives-windows"
        );
        assert_eq!(library_key("a:b:1@zip"), "a:b");
    }
}
