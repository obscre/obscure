// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! Modrinth's public API: search, project and version lookups, and update
//! checks. No account, no API key, and nothing about the user is sent.
//!
//! Every request goes through [`Profile::Modrinth`], which allows only
//! Modrinth's API and file server, and only the API addresses Obscure uses.

mod api;
mod limit;
mod plan;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Url;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use self::api::{
    Category, Dependency, DependencyType, FileHashes, Hit, Project, ProjectVersion, Search,
    SearchPage, Sort, VersionFile,
};
use self::limit::Limiter;
pub use self::plan::{InstallPlan, ModFile, ModUpdate, Suggestion, pick};
use crate::clock::Clock;
use crate::instance::Settings;
use crate::loader::LoaderKind;
use crate::net::{Client, Profile, is_modrinth_id};
use crate::{Error, Result};

const API: &str = "https://api.modrinth.com";
/// Answers are capped. A filtered version list of a large project is under 1 MB.
const MAX_RESPONSE: usize = 8 << 20;
const MAX_ATTEMPTS: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 500 });
/// Hashes in one update request, which keeps answers well under the cap.
pub const MAX_HASHES: usize = 50;
/// IDs in one lookup request.
const MAX_IDS: usize = 100;

/// The game version and loader content must work with.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Target {
    pub minecraft: String,
    pub loader: LoaderKind,
}

impl Target {
    /// Mods need Fabric or Quilt.
    pub fn of(settings: &Settings) -> Result<Self> {
        let loader = settings.loader.as_ref().ok_or(Error::NoLoader)?;
        Ok(Self {
            minecraft: settings.minecraft.clone(),
            loader: loader.kind,
        })
    }

    fn describe_loader(&self) -> String {
        self.loader.to_string()
    }
}

/// Clones share the rate limit.
#[derive(Clone)]
pub struct Modrinth {
    client: Client,
    api: String,
    limiter: Arc<Limiter>,
}

impl Modrinth {
    pub fn new(client: Client, clock: Arc<dyn Clock>) -> Self {
        Self::with_api(client, clock, API.to_owned())
    }

    pub(crate) fn with_api(client: Client, clock: Arc<dyn Clock>, api: String) -> Self {
        Self {
            client,
            api,
            limiter: Arc::new(Limiter::new(clock)),
        }
    }

    pub async fn search(&self, search: &Search) -> Result<SearchPage> {
        let url = self.url(&["search"], &search.query_pairs())?;
        self.call(&url, None).await
    }

    /// By ID or slug.
    pub async fn project(&self, id: &str) -> Result<Project> {
        let url = self.url(&["project", checked(id)?], &[])?;
        self.call(&url, None).await
    }

    pub async fn projects(&self, ids: &[String]) -> Result<Vec<Project>> {
        let mut projects = Vec::new();
        for ids in ids.chunks(MAX_IDS) {
            let url = self.url(&["projects"], &[("ids", id_list(ids)?)])?;
            projects.extend(self.call::<Vec<Project>>(&url, None).await?);
        }
        Ok(projects)
    }

    /// A project's versions, newest first. With a target, only those that
    /// list its game version and a loader that runs on it.
    pub async fn versions(
        &self,
        project: &str,
        target: Option<&Target>,
    ) -> Result<Vec<ProjectVersion>> {
        let mut query = Vec::new();
        if let Some(target) = target {
            query.push(("loaders", json!(target.loader.runs()).to_string()));
            query.push(("game_versions", json!([target.minecraft]).to_string()));
        }
        let url = self.url(&["project", checked(project)?, "version"], &query)?;
        self.call(&url, None).await
    }

    pub async fn version(&self, id: &str) -> Result<ProjectVersion> {
        let url = self.url(&["version", checked(id)?], &[])?;
        self.call(&url, None).await
    }

    pub async fn versions_by_id(&self, ids: &[String]) -> Result<Vec<ProjectVersion>> {
        let mut versions = Vec::new();
        for ids in ids.chunks(MAX_IDS) {
            let url = self.url(&["versions"], &[("ids", id_list(ids)?)])?;
            versions.extend(self.call::<Vec<ProjectVersion>>(&url, None).await?);
        }
        Ok(versions)
    }

    pub async fn categories(&self) -> Result<Vec<Category>> {
        let url = self.url(&["tag", "category"], &[])?;
        self.call(&url, None).await
    }

    /// The newest version that works with `target` for each file, by the file's
    /// SHA-1. Sends only the hashes, the loaders, and the game version.
    pub(crate) async fn latest_for_hashes(
        &self,
        hashes: &[String],
        target: &Target,
    ) -> Result<HashMap<String, ProjectVersion>> {
        let url = self.url(&["version_files", "update"], &[])?;
        let mut found = HashMap::new();
        for hashes in hashes.chunks(MAX_HASHES) {
            if let Some(hash) = hashes.iter().find(|hash| !is_sha1(hash)) {
                return Err(Error::InvalidId(hash.clone()));
            }
            let body = json!({
                "hashes": hashes,
                "algorithm": "sha1",
                "loaders": target.loader.runs(),
                "game_versions": [target.minecraft],
            });
            let answer: HashMap<String, ProjectVersion> = self.call(&url, Some(&body)).await?;
            found.extend(
                answer
                    .into_iter()
                    .map(|(hash, version)| (hash.to_ascii_lowercase(), version)),
            );
        }
        Ok(found)
    }

    fn url(&self, segments: &[&str], query: &[(&str, String)]) -> Result<String> {
        let mut url = Url::parse(&self.api).map_err(|_| Error::InvalidUrl)?;
        url.path_segments_mut()
            .map_err(|_| Error::InvalidUrl)?
            .pop_if_empty()
            .push("v2")
            .extend(segments);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(url.into())
    }

    /// Waits for its turn, and tries again after Modrinth's rate limit or a
    /// server error.
    async fn call<T: DeserializeOwned>(&self, url: &str, body: Option<&Value>) -> Result<T> {
        let body = body.map(serde_json::to_vec).transpose()?;
        let mut attempt = 1;
        loop {
            let wait = self.limiter.reserve();
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            let result = self
                .client
                .api(Profile::Modrinth, url, body.clone(), MAX_RESPONSE)
                .await;
            let error = match result {
                Ok((data, headers)) => {
                    self.limiter.observe(&headers);
                    return Ok(serde_json::from_slice(&data)?);
                }
                Err(error) => error,
            };
            let backoff = RETRY_DELAY * 2u32.pow(attempt);
            let retry = match &error {
                Error::HttpStatus {
                    status: 429,
                    retry_after,
                } => {
                    self.limiter.pause(retry_after.unwrap_or(backoff));
                    true
                }
                Error::HttpStatus { status: 500.., .. } | Error::Http(_) => {
                    tokio::time::sleep(backoff).await;
                    true
                }
                _ => false,
            };
            if !retry || attempt == MAX_ATTEMPTS {
                return Err(error);
            }
            attempt += 1;
        }
    }
}

fn checked(id: &str) -> Result<&str> {
    match is_modrinth_id(id) {
        true => Ok(id),
        false => Err(Error::InvalidId(id.chars().take(64).collect())),
    }
}

fn id_list(ids: &[String]) -> Result<String> {
    for id in ids {
        checked(id)?;
    }
    Ok(json!(ids).to_string())
}

pub(crate) fn is_sha1(hash: &str) -> bool {
    hash.len() == 40 && hash.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

#[cfg(test)]
pub(crate) mod tests;
