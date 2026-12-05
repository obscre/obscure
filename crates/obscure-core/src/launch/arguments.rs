// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors
//
// Adapted from OneLauncher, packages/oneclient_mc/src/arguments.rs
// Copyright (C) 2023~CURRENT  Polyfrost and Contributors
// See ATTRIBUTION.md.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use super::rules::{Os, Platform, Rule, allowed};
use super::version::{Argument, OneOrMany, Version};
use crate::path::safe_join;
use crate::{Error, Result};

/// The signed-in player.
pub struct Account {
    pub name: String,
    /// Without dashes.
    pub uuid: String,
    pub access_token: String,
}

/// All paths must be absolute.
pub struct LaunchOptions {
    pub account: Account,
    pub game_dir: PathBuf,
    pub assets_dir: PathBuf,
    pub libraries_dir: PathBuf,
    pub natives_dir: PathBuf,
    pub client_jar: PathBuf,
    /// The logging configuration the version asks for. For older versions it is
    /// part of Mojang's fix for the Log4Shell vulnerability.
    pub log_config: Option<PathBuf>,
    pub resolution: Option<(u32, u32)>,
    pub max_memory_mb: u32,
}

pub struct LaunchArguments {
    args: Vec<Arg>,
    classpath_variable: Option<String>,
}

struct Arg {
    text: String,
    /// Holds the player's name, ID, or access token.
    is_private: bool,
}

/// Their debug output is empty, so that the access token, the player's name, and
/// folders cannot end up in a log.
macro_rules! hide_debug_output {
    ($($name:ident),+) => {
        $(impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        })+
    };
}
hide_debug_output!(Account, LaunchOptions, LaunchArguments);

impl LaunchArguments {
    pub fn start(&self, java: &Path, game_dir: &Path) -> Result<Child> {
        Ok(self.command(java, game_dir).spawn()?)
    }

    /// The arguments, with everything about the player hidden. They still
    /// contain folders, so do not log them.
    pub fn without_player(&self) -> impl Iterator<Item = &str> {
        self.args.iter().map(|arg| match arg.is_private {
            true => "<hidden>",
            false => &arg.text,
        })
    }

    /// Must stay private: the debug output of `Command` shows every argument.
    fn command(&self, java: &Path, game_dir: &Path) -> Command {
        let mut command = Command::new(java);
        command.current_dir(game_dir);
        command.args(self.args.iter().map(|arg| &arg.text));
        if let Some(classpath) = &self.classpath_variable {
            command.env("CLASSPATH", classpath);
        }
        command
    }
}

/// Windows limits a whole command line to 32,767 characters. This leaves 8,767
/// for the access token, folders, and other arguments.
const MAX_CLASSPATH_ARGUMENT: usize = 24_000;

/// Whether to pass the classpath in the `CLASSPATH` variable instead of `-cp`.
///
/// Java 8 and Java 25 both accepted 200,000 characters that way, but this was
/// measured on Windows only. Forge and NeoForge launches must be verified with
/// the variable when mod loaders are added.
fn needs_classpath_variable(os: Os, classpath: &str) -> bool {
    os == Os::Windows && classpath.len() > MAX_CLASSPATH_ARGUMENT
}

pub fn launch_arguments(
    version: &Version,
    platform: Platform,
    options: &LaunchOptions,
) -> Result<LaunchArguments> {
    let is_allowed = |rules: &[Rule]| allowed(rules, platform, options.resolution.is_some());
    let classpath = classpath(version, platform, options, is_allowed)?;
    let use_variable = needs_classpath_variable(platform.os, &classpath);

    let mut jvm = select(&version.arguments.jvm, is_allowed);
    if !jvm.contains(&"${classpath}") {
        // Minecraft 1.12.2 and older leave these to the launcher.
        let legacy = [
            "-Djava.library.path=${natives_directory}",
            "-cp",
            "${classpath}",
        ];
        jvm.splice(0..0, legacy);
    }
    if use_variable {
        jvm.retain(|argument| !matches!(*argument, "-cp" | "${classpath}"));
    }
    if options.log_config.is_some() {
        jvm.extend(version.logging.client.iter().map(|log| &*log.argument));
    }

    let mut game = Vec::new();
    if let Some(legacy) = &version.minecraft_arguments {
        // Split before filling in values, because folders can contain spaces.
        game.extend(legacy.split_whitespace());
        if options.resolution.is_some() {
            game.extend(["--width", "${resolution_width}"]);
            game.extend(["--height", "${resolution_height}"]);
        }
    }
    game.extend(select(&version.arguments.game, is_allowed));

    let memory = format!("-Xmx{}M", options.max_memory_mb);
    let templates = [&*memory].into_iter().chain(jvm);
    let templates = templates.chain([&*version.main_class]).chain(game);
    let args = templates.map(|template| {
        let value = |name: &str| placeholder(name, version, options, &classpath);
        Ok(Arg {
            text: fill(template, value)?,
            is_private: template.contains("${auth_"),
        })
    });
    let args = args.collect::<Result<_>>()?;
    Ok(LaunchArguments {
        args,
        classpath_variable: use_variable.then_some(classpath),
    })
}

/// The libraries in Mojang's order, then the game itself.
fn classpath(
    version: &Version,
    platform: Platform,
    options: &LaunchOptions,
    is_allowed: impl Fn(&[Rule]) -> bool,
) -> Result<String> {
    let mut entries = Vec::new();
    for library in &version.libraries {
        if let Some(artifact) = &library.downloads.artifact
            && is_allowed(&library.rules)
        {
            let path = text(&safe_join(&options.libraries_dir, &artifact.path)?)?;
            if !entries.contains(&path) {
                entries.push(path);
            }
        }
    }
    entries.push(text(&options.client_jar)?);

    let separator = if platform.os == Os::Windows { ";" } else { ":" };
    Ok(entries.join(separator))
}

fn select(arguments: &[Argument], is_allowed: impl Fn(&[Rule]) -> bool) -> Vec<&str> {
    let mut selected = Vec::new();
    for argument in arguments {
        match argument {
            Argument::Always(value) => selected.push(value.as_str()),
            Argument::Conditional { rules, value } if is_allowed(rules) => match value {
                OneOrMany::One(value) => selected.push(value),
                OneOrMany::Many(values) => selected.extend(values.iter().map(String::as_str)),
            },
            Argument::Conditional { .. } => {}
        }
    }
    selected
}

/// Replaces every `${name}`. Values are never searched for more of them.
fn fill(template: &str, value: impl Fn(&str) -> Result<String>) -> Result<String> {
    let mut filled = String::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once("${") {
        let (name, after) = after
            .split_once('}')
            .ok_or_else(|| Error::UnresolvedPlaceholder(after.to_owned()))?;
        filled += before;
        filled += &value(name)?;
        rest = after;
    }
    Ok(filled + rest)
}

fn placeholder(
    name: &str,
    version: &Version,
    options: &LaunchOptions,
    classpath: &str,
) -> Result<String> {
    let account = &options.account;
    Ok(match (name, options.resolution, &options.log_config) {
        ("auth_player_name", ..) => account.name.clone(),
        ("auth_uuid", ..) => account.uuid.clone(),
        ("auth_access_token", ..) => account.access_token.clone(),
        ("auth_session", ..) => format!("token:{}:{}", account.access_token, account.uuid),
        ("user_type", ..) => "msa".to_owned(),
        ("user_properties", ..) => "{}".to_owned(),
        // Left empty, because the game uses them for telemetry.
        ("clientid" | "auth_xuid", ..) => String::new(),
        ("version_name", ..) => version.id.clone(),
        ("version_type", ..) => version.kind.clone(),
        ("game_directory", ..) => text(&options.game_dir)?,
        ("assets_root", ..) => text(&options.assets_dir)?,
        ("assets_index_name", ..) => version.assets.clone(),
        // The files of this index are in the instance, where older versions look.
        ("game_assets", ..) if version.assets == "pre-1.6" => {
            text(&options.game_dir.join("resources"))?
        }
        ("game_assets", ..) => text(&options.assets_dir.join("virtual").join(&version.assets))?,
        ("natives_directory", ..) => text(&options.natives_dir)?,
        ("classpath", ..) => classpath.to_owned(),
        ("launcher_name", ..) => "Obscure".to_owned(),
        ("launcher_version", ..) => env!("CARGO_PKG_VERSION").to_owned(),
        ("resolution_width", Some((width, _)), _) => width.to_string(),
        ("resolution_height", Some((_, height)), _) => height.to_string(),
        ("path", _, Some(log_config)) => text(log_config)?,
        _ => return Err(Error::UnresolvedPlaceholder(name.to_owned())),
    })
}

fn text(path: &Path) -> Result<String> {
    let text = path.to_str().ok_or(Error::PathNotUnicode)?;
    Ok(text.to_owned())
}

#[cfg(test)]
mod tests;
