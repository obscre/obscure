// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! The settings file of an instance.

use std::fmt;
use std::fs;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::file::write_atomic;
use crate::loader::Loader;
use crate::path::safe_join;
use crate::{Error, Result};

/// The version of the settings format. Files from a newer one are refused,
/// because saving them would drop what this version does not know.
///
/// Schema 2 gave `loader` its form. Schema 1 files are read as instances
/// without a loader, and saved as schema 2.
pub const SCHEMA: u32 = 2;
pub(super) const FILE: &str = "instance.json";

pub const MAX_NAME: usize = 128;
const MEMORY_MB: RangeInclusive<u32> = 256..=262_144;
const WINDOW: RangeInclusive<u32> = 100..=16_384;
pub(super) const MAX_ID: usize = 16;

/// Lowercase letters and digits only, so it is safe as a folder name and two
/// can never differ only by case.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct InstanceId(String);

impl InstanceId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Base 36, so a time in milliseconds takes 8 characters.
    pub(super) fn from_number(mut number: u64) -> Self {
        let mut digits = Vec::new();
        loop {
            digits.push(char::from_digit((number % 36) as u32, 36).unwrap_or('0'));
            number /= 36;
            if number == 0 {
                break;
            }
        }
        Self(digits.into_iter().rev().collect())
    }
}

impl TryFrom<String> for InstanceId {
    type Error = Error;

    fn try_from(id: String) -> Result<Self> {
        let valid = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
        if id.is_empty() || id.len() > MAX_ID || !id.chars().all(valid) {
            return Err(Error::UnsafePath(id));
        }
        Ok(Self(id))
    }
}

impl FromStr for InstanceId {
    type Err = Error;

    fn from_str(id: &str) -> Result<Self> {
        id.to_owned().try_into()
    }
}

impl From<InstanceId> for String {
    fn from(id: InstanceId) -> Self {
        id.0
    }
}

impl fmt::Display for InstanceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub schema: u32,
    /// The folder's name decides the ID. This copy is only for people reading
    /// the file.
    pub id: InstanceId,
    pub name: String,
    /// The Minecraft version ID.
    pub minecraft: String,
    /// Fabric or Quilt, if the instance uses one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loader: Option<Loader>,
    /// A file name in the instance's folder.
    #[serde(default)]
    pub icon: Option<String>,
    /// The Java program to use instead of Mojang's runtime.
    #[serde(default)]
    pub java: Option<PathBuf>,
    #[serde(default)]
    pub memory: Memory,
    #[serde(default)]
    pub jvm_arguments: Vec<String>,
    /// Minecraft's default when missing.
    #[serde(default)]
    pub window: Option<Window>,
    /// Seconds since 1970.
    #[serde(default)]
    pub last_played: Option<u64>,
    #[serde(default)]
    pub playtime_seconds: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    pub min_mb: Option<u32>,
    pub max_mb: u32,
}

impl Default for Memory {
    fn default() -> Self {
        Self {
            min_mb: None,
            max_mb: 2048,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    pub width: u32,
    pub height: u32,
}

impl Settings {
    pub(super) fn new(id: InstanceId, name: String, minecraft: String) -> Self {
        Self {
            schema: SCHEMA,
            id,
            name,
            minecraft,
            loader: None,
            icon: None,
            java: None,
            memory: Memory::default(),
            jvm_arguments: Vec::new(),
            window: None,
            last_played: None,
            playtime_seconds: 0,
        }
    }

    pub fn check(&self) -> Result<()> {
        let invalid = |problem| Err(Error::InvalidSettings(problem));
        if clean_name(&self.name)? != self.name {
            return invalid("the name contains control or direction characters");
        }
        if self.minecraft.is_empty() || self.minecraft.contains(char::is_control) {
            return invalid("the Minecraft version is not valid");
        }
        if let Some(loader) = &self.loader {
            loader.check()?;
        }
        if let Some(icon) = &self.icon
            && (icon.contains(['/', '\\']) || safe_join(Path::new(""), icon).is_err())
        {
            return invalid("the icon must be a plain file name");
        }
        if self.java.as_ref().is_some_and(|java| !java.is_absolute()) {
            return invalid("the Java program must be a full path");
        }
        let Memory { min_mb, max_mb } = self.memory;
        if !MEMORY_MB.contains(&max_mb) || min_mb.is_some_and(|min| !MEMORY_MB.contains(&min)) {
            return invalid("memory must be between 256 MB and 256 GB");
        }
        if min_mb.is_some_and(|min| min > max_mb) {
            return invalid("the minimum memory is above the maximum");
        }
        if self
            .jvm_arguments
            .iter()
            .any(|argument| argument.contains('\0'))
        {
            return invalid("a JVM argument contains a null character");
        }
        if let Some(Window { width, height }) = self.window
            && !(WINDOW.contains(&width) && WINDOW.contains(&height))
        {
            return invalid("the window size must be between 100 and 16384 pixels");
        }
        Ok(())
    }
}

/// Control characters and the characters that change the direction of text,
/// which can make a name look like something else.
pub(crate) fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Removes control characters and the characters that change the direction of
/// text, which can make a name look like something else.
pub fn clean_name(name: &str) -> Result<String> {
    let name: String = name.chars().filter(|c| !is_hidden(*c)).collect();
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::InvalidSettings("the name is empty"));
    }
    if name.chars().count() > MAX_NAME {
        return Err(Error::InvalidSettings(
            "the name is longer than 128 characters",
        ));
    }
    Ok(name.to_owned())
}

pub(super) fn read(folder: &Path, id: &InstanceId) -> Result<Settings> {
    #[derive(Deserialize)]
    struct Schema {
        schema: u32,
        loader: Option<serde::de::IgnoredAny>,
    }

    let json = fs::read(folder.join(FILE))?;
    let Schema { schema, loader } = serde_json::from_slice(&json)?;
    if schema > SCHEMA {
        return Err(Error::NewerSettings { found: schema });
    }
    // Schema 1 only had a placeholder, which nothing wrote.
    if schema < 2 && loader.is_some() {
        return Err(Error::InvalidSettings(
            "a schema 1 file cannot name a loader",
        ));
    }
    let mut settings: Settings = serde_json::from_slice(&json)?;
    settings.id = id.clone();
    settings.schema = SCHEMA;
    settings.check()?;
    Ok(settings)
}

pub(super) fn write(folder: &Path, settings: &Settings) -> Result<()> {
    settings.check()?;
    write_atomic(&folder.join(FILE), &serde_json::to_vec_pretty(settings)?)
}
