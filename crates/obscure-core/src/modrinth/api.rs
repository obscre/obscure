// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors
//
// Adapted from OneLauncher, packages/oneclient_content/src/packages/provider/modrinth.rs
// Copyright (C) 2023~CURRENT  Polyfrost and Contributors
// See ATTRIBUTION.md. The API key option and all tracking were left out.

//! What Obscure asks Modrinth's public API, and the parts of its answers it uses.

use serde::Deserialize;

/// A search. Every filter is optional.
#[derive(Clone, Debug, Default)]
pub struct Search {
    pub query: String,
    /// For example "mod", "resourcepack", or "shader".
    pub project_type: Option<String>,
    pub game_version: Option<String>,
    /// Any of these.
    pub loaders: Vec<String>,
    /// All of these.
    pub categories: Vec<String>,
    pub sort: Sort,
    pub offset: u32,
    /// 20 if zero, and at most 100.
    pub limit: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Relevance,
    Downloads,
    Follows,
    Newest,
    Updated,
}

impl Search {
    pub(super) fn query_pairs(&self) -> Vec<(&'static str, String)> {
        // Modrinth's facets: every group must match, and any value in a group.
        let mut groups: Vec<Vec<String>> = Vec::new();
        if let Some(kind) = &self.project_type {
            groups.push(vec![format!("project_type:{kind}")]);
        }
        if let Some(version) = &self.game_version {
            groups.push(vec![format!("versions:{version}")]);
        }
        if !self.loaders.is_empty() {
            let loaders = self
                .loaders
                .iter()
                .map(|loader| format!("categories:{loader}"));
            groups.push(loaders.collect());
        }
        for category in &self.categories {
            groups.push(vec![format!("categories:{category}")]);
        }
        let index = match self.sort {
            Sort::Relevance => "relevance",
            Sort::Downloads => "downloads",
            Sort::Follows => "follows",
            Sort::Newest => "newest",
            Sort::Updated => "updated",
        };
        let limit = match self.limit {
            0 => 20,
            limit => limit.min(100),
        };
        let mut pairs = vec![
            ("query", self.query.clone()),
            ("index", index.to_owned()),
            ("offset", self.offset.to_string()),
            ("limit", limit.to_string()),
        ];
        if !groups.is_empty() {
            let facets = serde_json::to_string(&groups).unwrap_or_default();
            pairs.push(("facets", facets));
        }
        pairs
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct SearchPage {
    pub hits: Vec<Hit>,
    pub offset: u32,
    pub limit: u32,
    pub total_hits: u32,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Hit {
    pub project_id: String,
    pub project_type: String,
    pub slug: String,
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub categories: Vec<String>,
    /// Minecraft versions.
    #[serde(default)]
    pub versions: Vec<String>,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub follows: u64,
    /// Load only from `cdn.modrinth.com`.
    pub icon_url: Option<String>,
    #[serde(default)]
    pub date_modified: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Project {
    pub id: String,
    pub slug: String,
    pub project_type: String,
    pub title: String,
    pub description: String,
    /// Markdown. Images in it load only from `cdn.modrinth.com`.
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub loaders: Vec<String>,
    #[serde(default)]
    pub game_versions: Vec<String>,
    pub icon_url: Option<String>,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub updated: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ProjectVersion {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub version_number: String,
    /// "release", "beta", or "alpha".
    pub version_type: String,
    #[serde(default)]
    pub loaders: Vec<String>,
    #[serde(default)]
    pub game_versions: Vec<String>,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
    #[serde(default)]
    pub files: Vec<VersionFile>,
    #[serde(default)]
    pub date_published: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Dependency {
    pub version_id: Option<String>,
    pub project_id: Option<String>,
    pub file_name: Option<String>,
    pub dependency_type: DependencyType,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DependencyType {
    Required,
    Optional,
    Incompatible,
    Embedded,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Deserialize)]
pub struct VersionFile {
    #[serde(default)]
    pub hashes: FileHashes,
    pub url: String,
    pub filename: String,
    #[serde(default)]
    pub primary: bool,
    pub size: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct FileHashes {
    pub sha1: Option<String>,
    pub sha512: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Category {
    pub name: String,
    pub project_type: String,
    #[serde(default)]
    pub header: String,
}
