// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! The parts of Mojang's version JSON that launching needs.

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
