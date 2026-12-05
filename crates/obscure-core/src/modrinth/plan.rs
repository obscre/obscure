// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! Choosing versions, resolving dependencies, and finding updates.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{DependencyType, Modrinth, ProjectVersion, Target};
use crate::content::{self, MAX_MOD_SIZE, Origin, check_cdn, clean_file_name};
use crate::instance::Instance;
use crate::{Error, Result};

/// How deep dependencies of dependencies are followed.
const MAX_DEPTH: usize = 32;
/// Files in one install, dependencies included.
const MAX_FILES: usize = 100;

/// One file to install. Plain data, so an install can be retried later.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModFile {
    pub project_id: String,
    pub version_id: String,
    pub title: String,
    pub version_number: String,
    /// Already cleaned.
    pub file_name: String,
    /// On `cdn.modrinth.com`.
    pub url: String,
    pub sha512: String,
    pub size: u64,
    pub loaders: Vec<String>,
    pub game_versions: Vec<String>,
    /// Whether the user asked for it, rather than it coming as a dependency.
    pub requested: bool,
    /// A file in `mods` this one takes the place of.
    #[serde(default)]
    pub replaces: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallPlan {
    pub target: Target,
    /// The project asked for first, then its dependencies.
    pub files: Vec<ModFile>,
    /// Optional dependencies, which are not installed.
    pub optional: Vec<Suggestion>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub project_id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModUpdate {
    /// The file in `mods` now.
    pub current: String,
    /// What replaces it. Its `replaces` is `current`.
    pub file: ModFile,
}

/// Whether a version lists the game version and a loader that runs on it.
pub(crate) fn compatible(version: &ProjectVersion, target: &Target) -> bool {
    let runs = target.loader.runs();
    version.game_versions.contains(&target.minecraft)
        && version
            .loaders
            .iter()
            .any(|loader| runs.contains(&loader.as_str()))
}

/// The best version for `target`: releases before betas before alphas, then
/// the newest. For Quilt, a Quilt build wins over a Fabric one published at
/// the same time.
pub fn pick<'a>(versions: &'a [ProjectVersion], target: &Target) -> Option<&'a ProjectVersion> {
    let rank = |version: &ProjectVersion| match version.version_type.as_str() {
        "release" => 0,
        "beta" => 1,
        "alpha" => 2,
        _ => 3,
    };
    let preferred = target.loader.runs()[0];
    let native =
        |version: &ProjectVersion| version.loaders.iter().any(|loader| loader == preferred);
    // Modrinth's times are all UTC, so the first 19 characters sort correctly.
    let time = |version: &'a ProjectVersion| version.date_published.get(..19).unwrap_or_default();
    versions
        .iter()
        .filter(|version| compatible(version, target))
        .min_by(|a, b| {
            rank(a)
                .cmp(&rank(b))
                .then_with(|| time(b).cmp(time(a)))
                .then_with(|| native(b).cmp(&native(a)))
        })
}

/// The file of a version to install, with every value checked.
pub(crate) fn mod_file(version: &ProjectVersion, title: &str, requested: bool) -> Result<ModFile> {
    let file = version.files.iter().find(|file| file.primary);
    let file = file.or(version.files.first());
    let file = file.ok_or_else(|| Error::InvalidFileName(String::new()))?;
    check_cdn(&file.url)?;
    let sha512 = file
        .hashes
        .sha512
        .as_deref()
        .ok_or(Error::InvalidChecksum)?;
    let sha512 = content::sha512(sha512)?.to_string();
    if file.size > MAX_MOD_SIZE {
        return Err(Error::TooLarge {
            limit: MAX_MOD_SIZE,
        });
    }
    Ok(ModFile {
        project_id: version.project_id.clone(),
        version_id: version.id.clone(),
        title: title.to_owned(),
        version_number: version.version_number.clone(),
        file_name: clean_file_name(&file.filename)?,
        url: file.url.clone(),
        sha512,
        size: file.size,
        loaders: version.loaders.clone(),
        game_versions: version.game_versions.clone(),
        requested,
        replaces: None,
    })
}

fn no_version(project: &str, target: &Target) -> Error {
    Error::NoCompatibleVersion {
        project: project.to_owned(),
        minecraft: target.minecraft.clone(),
        loader: target.describe_loader(),
    }
}

impl Modrinth {
    /// What installing a mod into `instance` needs: the mod, at `version` or
    /// the best one, and every required dependency not installed yet. Nothing
    /// is downloaded. Give the result's files to an install task.
    pub async fn plan_install(
        &self,
        instance: &Instance,
        project: &str,
        version: Option<&str>,
    ) -> Result<InstallPlan> {
        let target = Target::of(&instance.settings)?;
        let installed = content::installed_projects(instance)?;
        let root = self.project(project).await?;
        if root.project_type != "mod" {
            return Err(Error::NotAMod(root.project_type));
        }
        let chosen = match version {
            Some(id) => {
                let chosen = self.version(id).await?;
                let fits = chosen.project_id == root.id && compatible(&chosen, &target);
                fits.then_some(chosen)
                    .ok_or_else(|| no_version(&root.title, &target))?
            }
            None => {
                let versions = self.versions(&root.id, Some(&target)).await?;
                let chosen = pick(&versions, &target).cloned();
                chosen.ok_or_else(|| no_version(&root.title, &target))?
            }
        };

        let mut planned = vec![chosen.clone()];
        let mut seen: HashSet<String> = HashSet::from([root.id.clone()]);
        let mut optional: Vec<String> = Vec::new();
        let mut incompatible: Vec<(String, String)> = Vec::new();
        let mut level = vec![chosen];
        for depth in 0.. {
            let mut wanted: Vec<(Option<String>, Option<String>)> = Vec::new();
            for version in &level {
                for dependency in &version.dependencies {
                    let project = dependency.project_id.clone();
                    let known = |project: &String| {
                        installed.contains_key(project) || seen.contains(project)
                    };
                    match dependency.dependency_type {
                        DependencyType::Required => match &project {
                            Some(project) if known(project) => {}
                            Some(project) => {
                                seen.insert(project.clone());
                                wanted.push((Some(project.clone()), dependency.version_id.clone()));
                            }
                            None if dependency.version_id.is_some() => {
                                wanted.push((None, dependency.version_id.clone()));
                            }
                            None => {}
                        },
                        DependencyType::Optional => {
                            if let Some(project) = project
                                && !known(&project)
                                && !optional.contains(&project)
                            {
                                optional.push(project);
                            }
                        }
                        DependencyType::Incompatible => {
                            if let Some(project) = project {
                                incompatible.push((version.project_id.clone(), project));
                            }
                        }
                        DependencyType::Embedded | DependencyType::Unknown => {}
                    }
                }
            }
            if wanted.is_empty() {
                break;
            }
            if depth >= MAX_DEPTH || planned.len() + wanted.len() > MAX_FILES {
                return Err(Error::TooManyDependencies);
            }

            let pinned: Vec<String> = wanted
                .iter()
                .filter_map(|(_, version)| version.clone())
                .collect();
            let pinned: HashMap<String, ProjectVersion> = match pinned.is_empty() {
                true => HashMap::new(),
                false => self
                    .versions_by_id(&pinned)
                    .await?
                    .into_iter()
                    .map(|v| (v.id.clone(), v))
                    .collect(),
            };
            let mut next = Vec::new();
            for (project, version) in wanted {
                let found = version.and_then(|id| pinned.get(&id));
                let project = match project {
                    Some(project) => project,
                    // A dependency named only by its version.
                    None => {
                        let Some(found) = found else { continue };
                        let project = found.project_id.clone();
                        if installed.contains_key(&project) || !seen.insert(project.clone()) {
                            continue;
                        }
                        project
                    }
                };
                let fits = found.filter(|v| v.project_id == project && compatible(v, &target));
                let chosen = match fits {
                    Some(version) => version.clone(),
                    None => {
                        let versions = self.versions(&project, Some(&target)).await?;
                        pick(&versions, &target)
                            .cloned()
                            .ok_or_else(|| no_version(&project, &target))?
                    }
                };
                if !planned
                    .iter()
                    .any(|planned| planned.project_id == chosen.project_id)
                {
                    next.push(chosen);
                }
            }
            planned.extend(next.iter().cloned());
            level = next;
        }

        // Titles, and that every dependency is a mod.
        let mut ids: Vec<String> = planned.iter().map(|v| v.project_id.clone()).collect();
        ids.extend(optional.iter().cloned());
        ids.extend(incompatible.iter().map(|(_, other)| other.clone()));
        ids.sort();
        ids.dedup();
        let projects = self.projects(&ids).await?;
        let title = |id: &str| {
            let project = projects.iter().find(|project| project.id == id);
            project.map_or_else(|| id.to_owned(), |project| project.title.clone())
        };
        for version in &planned[1..] {
            let project = projects
                .iter()
                .find(|project| project.id == version.project_id);
            if let Some(project) = project.filter(|project| project.project_type != "mod") {
                return Err(Error::NotAMod(project.project_type.clone()));
            }
        }
        let planned_ids: HashSet<&str> = planned.iter().map(|v| v.project_id.as_str()).collect();
        for (by, other) in &incompatible {
            if installed.contains_key(other) || planned_ids.contains(other.as_str()) {
                return Err(Error::IncompatibleMods(title(by), title(other)));
            }
        }

        let mut files = Vec::new();
        for (n, version) in planned.iter().enumerate() {
            let mut file = mod_file(version, &title(&version.project_id), n == 0)?;
            file.replaces = installed.get(&version.project_id).cloned();
            files.push(file);
        }
        content::check_files(&files)?;
        let optional = optional
            .into_iter()
            .filter(|project| !planned_ids.contains(project.as_str()))
            .map(|project| Suggestion {
                title: title(&project),
                project_id: project,
            })
            .collect();
        Ok(InstallPlan {
            target,
            files,
            optional,
        })
    }

    /// Asks Modrinth for newer versions of the instance's mods. Only call this
    /// when the user asks: it sends the SHA-1 of each mod file checked.
    ///
    /// Only files Obscure installed from Modrinth, and that are unchanged, are
    /// checked, unless `include_unknown` is set, which also sends the hashes of
    /// files added by hand or changed. Nothing else is sent: no file names,
    /// paths, or anything about the instance but its game version and loader.
    pub async fn check_updates(
        &self,
        instance: &Instance,
        include_unknown: bool,
    ) -> Result<Vec<ModUpdate>> {
        let target = Target::of(&instance.settings)?;
        let hashed = content::hash_all(instance).await?;
        let checked: Vec<_> = hashed
            .iter()
            .filter(|local| include_unknown || local.installed.origin.record().is_some())
            .collect();
        let hashes: Vec<String> = checked.iter().map(|local| local.sha1.clone()).collect();
        if hashes.is_empty() {
            return Ok(Vec::new());
        }
        let latest = self.latest_for_hashes(&hashes, &target).await?;

        let mut found = Vec::new();
        for local in checked {
            let Some(version) = latest.get(&local.sha1) else {
                continue;
            };
            let current = match &local.installed.origin {
                Origin::Modrinth(record) => version.id == record.version_id,
                _ => version
                    .files
                    .iter()
                    .any(|file| file.hashes.sha1.as_deref() == Some(&local.sha1)),
            };
            if current || !compatible(version, &target) {
                continue;
            }
            found.push((local, version));
        }
        let ids: Vec<String> = found
            .iter()
            .map(|(_, version)| version.project_id.clone())
            .collect();
        let projects = match ids.is_empty() {
            true => Vec::new(),
            false => self.projects(&ids).await?,
        };
        let mut updates = Vec::new();
        for (local, version) in found {
            let project = projects
                .iter()
                .find(|project| project.id == version.project_id);
            let title = project.map_or(version.name.as_str(), |project| &project.title);
            let requested = local
                .installed
                .origin
                .record()
                .is_none_or(|record| record.requested);
            let mut file = mod_file(version, title, requested)?;
            file.replaces = Some(local.installed.file_name.clone());
            updates.push(ModUpdate {
                current: local.installed.file_name.clone(),
                file,
            });
        }
        content::check_files(
            &updates
                .iter()
                .map(|update| update.file.clone())
                .collect::<Vec<_>>(),
        )?;
        Ok(updates)
    }
}
