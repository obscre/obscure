// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! File names from Modrinth are untrusted.

use crate::instance::is_hidden;
use crate::path::is_safe_name;
use crate::{Error, Result};

const MAX_FILE_NAME: usize = 128;

/// Makes a mod's file name safe on every system, or refuses it.
///
/// Control and text-direction characters are removed. Other non-ASCII
/// characters become `_`, because Java on Windows cannot always open such
/// files (open decision 12). Separators, `:` and the other characters Windows
/// forbids, leading dots, trailing dots and spaces, Windows device names, and
/// names that do not end in `.jar` are refused.
pub fn clean_file_name(name: &str) -> Result<String> {
    let refuse = || {
        Err(Error::InvalidFileName(
            name.chars().take(MAX_FILE_NAME).collect(),
        ))
    };
    let clean: String = name
        .chars()
        .filter(|c| !is_hidden(*c))
        .map(|c| if c.is_ascii() { c } else { '_' })
        .collect();
    let forbidden = |c: char| matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|');
    if clean.is_empty()
        || clean.len() > MAX_FILE_NAME
        || clean.contains(forbidden)
        || clean.starts_with(['.', ' '])
        || !is_safe_name(&clean)
        || !clean.to_ascii_lowercase().ends_with(".jar")
        || clean.len() == ".jar".len()
    {
        return refuse();
    }
    Ok(clean)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_file_names_are_cleaned_or_refused() {
        for (name, clean) in [
            (
                "sodium-fabric-0.6.13+mc1.21.4.jar",
                "sodium-fabric-0.6.13+mc1.21.4.jar",
            ),
            ("Mod Menu (1.0).JAR", "Mod Menu (1.0).JAR"),
            ("mod\u{202E}raj.exe.jar", "modraj.exe.jar"),
            ("caf\u{e9}.jar", "caf_.jar"),
            ("\u{65e5}\u{672c}.jar", "__.jar"),
            ("tab\there.jar", "tabhere.jar"),
        ] {
            assert_eq!(clean_file_name(name).unwrap(), clean, "{name:?}");
        }
        for name in [
            "",
            ".jar",
            "mod.zip",
            "mod.jar.exe",
            "mod.jar.disabled",
            "../mod.jar",
            "..\\mod.jar",
            "mods/mod.jar",
            "C:mod.jar",
            "C:\\Windows\\mod.jar",
            "/etc/mod.jar",
            ".hidden.jar",
            " mod.jar",
            "mod.jar.",
            "mod.jar ",
            "CON.jar",
            "con.jar",
            "NUL.jar",
            "COM1.jar",
            "lpt9.jar",
            "AUX .jar",
            "mod?.jar",
            "mod*.jar",
            "mod|x.jar",
            "mod<x>.jar",
            "mod\"x.jar",
            "\u{202E}",
        ] {
            assert!(clean_file_name(name).is_err(), "{name:?}");
        }
        let long = format!("{}.jar", "a".repeat(200));
        assert!(clean_file_name(&long).is_err());
    }
}
