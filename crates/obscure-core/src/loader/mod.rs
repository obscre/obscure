// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! Fabric and Quilt, from their official servers only.
//!
//! A loader's profile names its libraries and adds JVM arguments. Both are
//! checked before anything is downloaded: libraries may come only from the
//! two loaders' Maven servers, and only the JVM arguments the real profiles
//! use are accepted (open decision 16).

use std::cmp::Ordering;
use std::fmt;
use std::fs;
use std::path::Path;
use std::str::FromStr;

use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::file::write_atomic;
use crate::hash::Checksum;
use crate::launch::LoaderPatch;
use crate::net::{Client, Download, Profile};
use crate::path::safe_join;
use crate::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoaderKind {
    Fabric,
    Quilt,
}

impl LoaderKind {
    /// The name Modrinth and the settings file use.
    pub fn id(self) -> &'static str {
        match self {
            Self::Fabric => "fabric",
            Self::Quilt => "quilt",
        }
    }

    /// The Modrinth loaders whose mods this loader runs, best first. Quilt also
    /// runs most Fabric mods.
    pub fn runs(self) -> &'static [&'static str] {
        match self {
            Self::Fabric => &["fabric"],
            Self::Quilt => &["quilt", "fabric"],
        }
    }

    fn main_class_prefix(self) -> &'static str {
        match self {
            Self::Fabric => "net.fabricmc.loader.",
            Self::Quilt => "org.quiltmc.loader.",
        }
    }
}

impl fmt::Display for LoaderKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Fabric => "Fabric",
            Self::Quilt => "Quilt",
        })
    }
}

impl FromStr for LoaderKind {
    type Err = Error;

    fn from_str(name: &str) -> Result<Self> {
        match name.to_ascii_lowercase().as_str() {
            "fabric" => Ok(Self::Fabric),
            "quilt" => Ok(Self::Quilt),
            _ => Err(Error::InvalidSettings("the loader must be Fabric or Quilt")),
        }
    }
}

/// The loader an instance uses.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Loader {
    pub kind: LoaderKind,
    pub version: String,
}

impl Loader {
    pub fn check(&self) -> Result<()> {
        match is_plain_version(&self.version) {
            true => Ok(()),
            false => Err(Error::InvalidSettings("the loader version is not valid")),
        }
    }
}

/// Letters, digits, and `.+_-`, starting with a letter or digit.
fn is_plain_version(version: &str) -> bool {
    (1..=64).contains(&version.len())
        && version.starts_with(|c: char| c.is_ascii_alphanumeric())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '_' | '-'))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoaderVersion {
    pub version: String,
    /// Without a `-beta` or similar suffix.
    pub stable: bool,
}

/// Where the loaders' version lists are.
pub(crate) struct LoaderSources {
    pub fabric: String,
    pub quilt: String,
}

impl LoaderSources {
    pub(crate) fn official() -> Self {
        Self {
            fabric: "https://meta.fabricmc.net/v2".to_owned(),
            quilt: "https://meta.quiltmc.org/v3".to_owned(),
        }
    }

    fn url(&self, kind: LoaderKind, segments: &[&str]) -> Result<String> {
        let base = match kind {
            LoaderKind::Fabric => &self.fabric,
            LoaderKind::Quilt => &self.quilt,
        };
        let mut url = Url::parse(base).map_err(|_| Error::InvalidUrl)?;
        // Each segment is escaped, so a version cannot add a path of its own.
        url.path_segments_mut()
            .map_err(|_| Error::InvalidUrl)?
            .pop_if_empty()
            .extend(segments);
        Ok(url.into())
    }
}

/// The real lists are under 1 MB.
const MAX_LIST: usize = 8 << 20;
/// The real profiles are under 4 KB.
const MAX_PROFILE: usize = 1 << 20;
const MAX_HASH_FILE: usize = 256;
const MAX_LIBRARIES: usize = 100;

/// The only hosts a loader's libraries may come from.
const LIBRARY_HOSTS: [&str; 2] = ["maven.fabricmc.net", "maven.quiltmc.org"];

/// Every JVM argument found in the real Fabric and Quilt profiles, checked in
/// December 2026 for every stable Minecraft version they support. Anything
/// else is refused until the user can review it (open decision 16).
const ALLOWED_JVM_ARGUMENTS: [&str; 3] = [
    "-XX:+UnlockDiagnosticVMOptions",
    "-XX:-UseBASE64Intrinsics",
    "-DFabricMcEmu= net.minecraft.client.main.Main ",
];

/// Load code into Java before the game starts. Never accepted from a profile.
const NEVER_ALLOWED: [&str; 4] = ["-javaagent", "-agentpath", "-agentlib", "-xbootclasspath"];

/// The loader versions available for a Minecraft version, newest first.
pub async fn versions(
    client: &Client,
    kind: LoaderKind,
    minecraft: &str,
) -> Result<Vec<LoaderVersion>> {
    versions_from(&LoaderSources::official(), client, kind, minecraft).await
}

pub(crate) async fn versions_from(
    sources: &LoaderSources,
    client: &Client,
    kind: LoaderKind,
    minecraft: &str,
) -> Result<Vec<LoaderVersion>> {
    #[derive(Deserialize)]
    struct Entry {
        loader: Listed,
    }
    #[derive(Deserialize)]
    struct Listed {
        version: String,
    }

    let not_offered = || not_offered(kind, minecraft);
    let url = sources.url(kind, &["versions", "loader", minecraft])?;
    let json = match client
        .fetch_unverified(Profile::Loaders, &url, MAX_LIST)
        .await
    {
        Err(Error::HttpStatus {
            status: 400 | 404, ..
        }) => return Err(not_offered()),
        result => result?,
    };
    let entries: Vec<Entry> = serde_json::from_slice(&json)?;
    let mut versions: Vec<_> = entries
        .into_iter()
        .map(|entry| entry.loader.version)
        .filter(|version| is_plain_version(version))
        .map(|version| LoaderVersion {
            stable: !version.contains('-'),
            version,
        })
        .collect();
    // Quilt's list is in no particular order.
    versions.sort_by(|a, b| compare_versions(&b.version, &a.version));
    match versions.is_empty() {
        true => Err(not_offered()),
        false => Ok(versions),
    }
}

/// Orders `0.9 < 0.10 < 0.20.0-beta.2 < 0.20.0-beta.10 < 0.20.0`. A `+build`
/// suffix is ignored.
fn compare_versions(a: &str, b: &str) -> Ordering {
    fn parts(text: &str) -> Vec<std::result::Result<u64, &str>> {
        text.split('.')
            .map(|part| part.parse().map_err(|_| part))
            .collect()
    }
    let (a_core, a_pre) = split_version(a);
    let (b_core, b_pre) = split_version(b);
    parts(a_core)
        .cmp(&parts(b_core))
        .then_with(|| match (a_pre, b_pre) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => parts(a).cmp(&parts(b)),
        })
}

fn split_version(version: &str) -> (&str, Option<&str>) {
    let version = version.split('+').next().unwrap_or_default();
    match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    }
}

fn not_offered(kind: LoaderKind, minecraft: &str) -> Error {
    Error::LoaderNotOffered {
        kind: kind.to_string(),
        minecraft: minecraft.to_owned(),
    }
}

/// A loader's version profile. Once saved, every library has a hash.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LoaderProfile {
    pub id: String,
    pub inherits_from: String,
    pub main_class: String,
    #[serde(default)]
    pub arguments: ProfileArguments,
    /// Never accepted. Only here so that a profile with them is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minecraft_arguments: Option<Value>,
    pub libraries: Vec<ProfileLibrary>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct ProfileArguments {
    #[serde(default)]
    pub game: Vec<Value>,
    #[serde(default)]
    pub jvm: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ProfileLibrary {
    /// Maven coordinates: `group:artifact:version[:classifier][@extension]`.
    pub name: String,
    /// The Maven server.
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha512: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

impl LoaderProfile {
    /// Refuses anything the real profiles do not contain.
    pub fn check(&self, kind: LoaderKind, minecraft: &str) -> Result<()> {
        let refuse = |what: String| Err(Error::LoaderRefused(what.chars().take(120).collect()));
        if self.inherits_from != minecraft {
            return refuse(format!(
                "Minecraft {:?} instead of {minecraft:?}",
                self.inherits_from
            ));
        }
        if !self
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '_' | '-'))
            || !(1..=128).contains(&self.id.len())
        {
            return refuse(format!("the version name {:?}", self.id));
        }
        let is_class_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '$');
        if !self.main_class.starts_with(kind.main_class_prefix())
            || !self.main_class.chars().all(is_class_char)
            || self.main_class.len() > 256
        {
            return refuse(format!("the main class {:?}", self.main_class));
        }
        for argument in &self.arguments.jvm {
            check_jvm_argument(argument)?;
        }
        if !self.arguments.game.is_empty() || self.minecraft_arguments.is_some() {
            return refuse("game arguments".to_owned());
        }
        if self.libraries.len() > MAX_LIBRARIES {
            return refuse("too many libraries".to_owned());
        }
        for library in &self.libraries {
            maven_path(&library.name)?;
            library_host(library)?;
            library.checksum().transpose()?;
        }
        Ok(())
    }

    /// The libraries to download into `root`'s shared libraries folder.
    pub fn downloads(&self, root: &Path) -> Result<Vec<Download>> {
        let folder = root.join("libraries");
        let mut files = Vec::new();
        for library in &self.libraries {
            let path = maven_path(&library.name)?;
            let checksum = library.checksum().transpose()?;
            files.push(Download {
                url: library.url(&path)?,
                dest: safe_join(&folder, &path)?,
                checksum: checksum.ok_or(Error::InvalidChecksum)?,
                size: library.size,
            });
        }
        Ok(files)
    }

    /// What launching adds to the Minecraft version.
    pub fn patch(&self) -> Result<LoaderPatch> {
        let libraries = self.libraries.iter().map(|library| {
            let path = maven_path(&library.name)?;
            Ok((library.name.clone(), path))
        });
        let jvm = self.arguments.jvm.iter().filter_map(Value::as_str);
        Ok(LoaderPatch {
            id: self.id.clone(),
            main_class: self.main_class.clone(),
            jvm: jvm.map(str::to_owned).collect(),
            libraries: libraries.collect::<Result<_>>()?,
        })
    }
}

fn check_jvm_argument(argument: &Value) -> Result<()> {
    let refuse = |what: &str| {
        let what: String = what.chars().take(100).collect();
        Err(Error::LoaderRefused(format!("the JVM argument {what:?}")))
    };
    let Some(argument) = argument.as_str() else {
        return refuse("with conditions");
    };
    let lowercase = argument.trim_start().to_ascii_lowercase();
    if NEVER_ALLOWED
        .iter()
        .any(|banned| lowercase.starts_with(banned))
    {
        return refuse(argument);
    }
    match ALLOWED_JVM_ARGUMENTS.contains(&argument) {
        true => Ok(()),
        false => refuse(argument),
    }
}

impl ProfileLibrary {
    fn checksum(&self) -> Option<Result<Checksum>> {
        let hash = self.sha512.as_ref().or(self.sha1.as_ref())?;
        Some(hash.parse())
    }

    fn url(&self, path: &str) -> Result<String> {
        let base = library_host(self)?;
        Ok(format!("{}{path}", base.as_str()))
    }
}

/// The library's Maven server, which must be one of the loaders' own.
fn library_host(library: &ProfileLibrary) -> Result<Url> {
    let url = library.url.as_deref().unwrap_or_default();
    let mut url = Url::parse(url).map_err(|_| {
        Error::LoaderRefused(format!(
            "the library {:?} without a known server",
            library.name
        ))
    })?;
    let host = url.host_str().unwrap_or_default().to_owned();
    if !LIBRARY_HOSTS.contains(&host.as_str()) || url.query().is_some() {
        return Err(Error::LoaderRefused(format!("libraries from {host:?}")));
    }
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(url)
}

/// `group:artifact:version[:classifier][@extension]` as a path in a Maven
/// repository. Every part must be a safe file name.
pub(crate) fn maven_path(name: &str) -> Result<String> {
    let unsafe_name = || Error::UnsafePath(name.to_owned());
    let (coordinates, extension) = name.split_once('@').unwrap_or((name, "jar"));
    let parts: Vec<&str> = coordinates.split(':').collect();
    let (group, artifact, version, classifier) = match parts.as_slice() {
        [group, artifact, version] => (group, artifact, version, String::new()),
        [group, artifact, version, classifier] => {
            (group, artifact, version, format!("-{classifier}"))
        }
        _ => return Err(unsafe_name()),
    };
    if [group, artifact, version]
        .iter()
        .any(|part| part.contains('/'))
        || classifier.contains('/')
        || extension.contains('/')
    {
        return Err(unsafe_name());
    }
    let group = group.replace('.', "/");
    let path = format!("{group}/{artifact}/{version}/{artifact}-{version}{classifier}.{extension}");
    safe_join(Path::new(""), &path).map_err(|_| unsafe_name())?;
    Ok(path)
}

/// Fetches, checks, and saves a loader's profile, and lists its libraries.
/// A saved profile is used again without asking the server.
pub(crate) async fn prepare(
    sources: &LoaderSources,
    client: &Client,
    loader: &Loader,
    minecraft: &str,
    root: &Path,
) -> Result<(LoaderProfile, Vec<Download>)> {
    loader.check()?;
    let kind = loader.kind;
    let folder = root.join("loaders").join(kind.id());
    let saved = safe_join(&folder, &format!("{minecraft}/{}.json", loader.version))?;

    if let Ok(json) = fs::read(&saved)
        && let Ok(profile) = serde_json::from_slice::<LoaderProfile>(&json)
        && profile.check(kind, minecraft).is_ok()
        && let Ok(files) = profile.downloads(root)
    {
        return Ok((profile, files));
    }

    let segments = [
        "versions",
        "loader",
        minecraft,
        &loader.version,
        "profile",
        "json",
    ];
    let url = sources.url(kind, &segments)?;
    let json = match client
        .fetch_unverified(Profile::Loaders, &url, MAX_PROFILE)
        .await
    {
        Err(Error::HttpStatus {
            status: 400 | 404, ..
        }) => return Err(not_offered(kind, minecraft)),
        result => result?,
    };
    let mut profile: LoaderProfile = serde_json::from_slice(&json)?;
    profile.check(kind, minecraft)?;
    for library in &mut profile.libraries {
        if library.checksum().is_none() {
            library.sha512 = Some(published_hash(client, library).await?);
        }
    }
    let files = profile.downloads(root)?;
    write_atomic(&saved, &serde_json::to_vec_pretty(&profile)?)?;
    Ok((profile, files))
}

/// The SHA-512 the Maven server publishes next to a library that the profile
/// gives no hash for. Like the profile itself, it is protected by HTTPS only.
async fn published_hash(client: &Client, library: &ProfileLibrary) -> Result<String> {
    let url = library.url(&maven_path(&library.name)?)? + ".sha512";
    let text = client
        .fetch_unverified(Profile::Loaders, &url, MAX_HASH_FILE)
        .await?;
    let text = String::from_utf8_lossy(&text);
    let hash = text.split_whitespace().next().unwrap_or_default();
    let checksum: Checksum = hash.parse()?;
    match checksum.algorithm() {
        crate::hash::Algorithm::Sha512 => Ok(checksum.to_string()),
        crate::hash::Algorithm::Sha1 => Err(Error::InvalidChecksum),
    }
}

#[cfg(test)]
pub(crate) mod tests;
