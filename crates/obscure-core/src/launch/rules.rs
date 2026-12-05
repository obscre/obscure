// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! Mojang's rules for which libraries and arguments apply where.

use std::collections::HashMap;

use serde::Deserialize;
use serde::de::IgnoredAny;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Windows,
    MacOs,
    Linux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arch {
    X86_64,
    Aarch64,
}

/// What the game runs on. `arch` is that of the Java runtime, which can differ
/// from the computer's: older versions run emulated on Apple Silicon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Platform {
    pub os: Os,
    pub arch: Arch,
}

impl Platform {
    /// The platform this launcher was built for.
    #[must_use]
    pub const fn current() -> Self {
        let os = if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Linux
        };
        let arch = if cfg!(target_arch = "aarch64") {
            Arch::Aarch64
        } else {
            Arch::X86_64
        };
        Self { os, arch }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct Rule {
    action: Action,
    os: Option<OsRule>,
    #[serde(default)]
    features: HashMap<String, bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Action {
    Allow,
    Disallow,
}

#[derive(Debug, Deserialize)]
struct OsRule {
    name: Option<String>,
    arch: Option<String>,
    version: Option<String>,
    /// Conditions this code does not know. They never match.
    #[serde(flatten)]
    unknown: HashMap<String, IgnoredAny>,
}

/// The last matching rule decides. Without rules, everything is allowed.
pub(crate) fn allowed(rules: &[Rule], platform: Platform, custom_resolution: bool) -> bool {
    let matching = rules
        .iter()
        .rfind(|rule| rule.matches(platform, custom_resolution));
    match matching {
        Some(rule) => rule.action == Action::Allow,
        None => rules.is_empty(),
    }
}

impl Rule {
    fn matches(&self, platform: Platform, custom_resolution: bool) -> bool {
        // Every other feature is off: demo mode, quick play, and unknown ones.
        let is_on = |feature: &str| feature == "has_custom_resolution" && custom_resolution;

        self.os.as_ref().is_none_or(|os| os.matches(platform))
            && self
                .features
                .iter()
                .all(|(name, wanted)| is_on(name) == *wanted)
    }
}

impl OsRule {
    fn matches(&self, platform: Platform) -> bool {
        let os = match platform.os {
            Os::Windows => "windows",
            Os::MacOs => "osx",
            Os::Linux => "linux",
        };
        // Mojang only uses "x86", which means 32-bit and is never supported.
        let arch = match platform.arch {
            Arch::X86_64 => "x86_64",
            Arch::Aarch64 => "arm64",
        };
        // Mojang uses two patterns. This one is Windows 10 and 11, the only
        // versions Rust programs run on. The other is macOS 10.5, from 2007.
        let version = |pattern: &str| platform.os == Os::Windows && pattern == r"^10\.";

        self.name.as_ref().is_none_or(|name| name == os)
            && self.arch.as_ref().is_none_or(|name| name == arch)
            && self.version.as_ref().is_none_or(|pattern| version(pattern))
            && self.unknown.is_empty()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub const ALL: [Platform; 6] = {
        const fn on(os: Os, arch: Arch) -> Platform {
            Platform { os, arch }
        }
        [
            on(Os::Windows, Arch::X86_64),
            on(Os::Windows, Arch::Aarch64),
            on(Os::MacOs, Arch::X86_64),
            on(Os::MacOs, Arch::Aarch64),
            on(Os::Linux, Arch::X86_64),
            on(Os::Linux, Arch::Aarch64),
        ]
    };

    /// Whether the rules allow something on each platform, in the order of `ALL`.
    fn on_all(rules: &str) -> [u8; 6] {
        let rules: Vec<Rule> = serde_json::from_str(rules).unwrap();
        ALL.map(|platform| allowed(&rules, platform, false).into())
    }

    #[test]
    fn rules_pick_the_right_platforms() {
        for (rules, expected) in [
            // Windows x86_64, aarch64; macOS x86_64, aarch64; Linux x86_64, aarch64
            (r#"[]"#, [1, 1, 1, 1, 1, 1]),
            (r#"[{"action":"allow"}]"#, [1, 1, 1, 1, 1, 1]),
            (r#"[{"action":"disallow"}]"#, [0, 0, 0, 0, 0, 0]),
            (
                r#"[{"action":"allow","os":{"name":"windows"}}]"#,
                [1, 1, 0, 0, 0, 0],
            ),
            (
                r#"[{"action":"allow","os":{"name":"osx"}}]"#,
                [0, 0, 1, 1, 0, 0],
            ),
            (
                r#"[{"action":"allow","os":{"name":"linux"}}]"#,
                [0, 0, 0, 0, 1, 1],
            ),
            (
                r#"[{"action":"allow"},{"action":"disallow","os":{"name":"osx"}}]"#,
                [1, 1, 0, 0, 1, 1],
            ),
            // The last matching rule wins.
            (
                r#"[{"action":"disallow","os":{"name":"osx"}},{"action":"allow"}]"#,
                [1, 1, 1, 1, 1, 1],
            ),
            (
                r#"[{"action":"allow","os":{"arch":"x86"}}]"#,
                [0, 0, 0, 0, 0, 0],
            ),
            (
                r#"[{"action":"allow","os":{"arch":"arm64"}}]"#,
                [0, 1, 0, 1, 0, 1],
            ),
            (
                r#"[{"action":"allow","os":{"name":"windows","version":"^10\\."}}]"#,
                [1, 1, 0, 0, 0, 0],
            ),
            (
                r#"[{"action":"allow"},{"action":"disallow","os":{"name":"osx","version":"^10\\.5\\.\\d$"}}]"#,
                [1, 1, 1, 1, 1, 1],
            ),
            // A condition this code does not know.
            (
                r#"[{"action":"allow","os":{"name":"windows","new":{"min":"1"}}}]"#,
                [0, 0, 0, 0, 0, 0],
            ),
        ] {
            assert_eq!(on_all(rules), expected, "{rules}");
        }
    }

    #[test]
    fn only_custom_resolution_can_be_on() {
        for feature in [
            "is_demo_user",
            "has_custom_resolution",
            "has_quick_plays_support",
            "is_quick_play_singleplayer",
            "is_quick_play_multiplayer",
            "is_quick_play_realms",
            "something_new",
        ] {
            let json = format!(r#"[{{"action":"allow","features":{{"{feature}":true}}}}]"#);
            let rules: Vec<Rule> = serde_json::from_str(&json).unwrap();
            let is_resolution = feature == "has_custom_resolution";
            for platform in ALL {
                assert!(!allowed(&rules, platform, false), "{feature}");
                assert_eq!(allowed(&rules, platform, true), is_resolution, "{feature}");
            }
        }
    }
}
