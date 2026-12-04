// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! The network allowlist. CLAUDE.md and docs/SPEC.md say what may be on it, and
//! any new host needs approval there first.

use reqwest::Url;

use crate::{Error, Result};

/// Which hosts a request may contact. Every redirect is checked as well.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Default,
    /// Only for a modpack install the user started.
    ModpackInstall,
}

const DEFAULT_HOSTS: &[&str] = &[
    // Microsoft and Xbox sign-in
    "login.microsoftonline.com",
    "user.auth.xboxlive.com",
    "xsts.auth.xboxlive.com",
    // Minecraft profiles, skins, and capes
    "api.minecraftservices.com",
    "textures.minecraft.net",
    // Game files and Java runtimes
    "launcher.mojang.com",
    "launchermeta.mojang.com",
    "libraries.minecraft.net",
    "piston-data.mojang.com",
    "piston-meta.mojang.com",
    "resources.download.minecraft.net",
    // Modrinth
    "api.modrinth.com",
    "cdn.modrinth.com",
    // Mod loaders
    "files.minecraftforge.net",
    "maven.fabricmc.net",
    "maven.minecraftforge.net",
    "maven.neoforged.net",
    "maven.quiltmc.org",
    "meta.fabricmc.net",
    "meta.quiltmc.org",
];

const MODPACK_HOSTS: &[&str] = &[
    "github.com",
    "gitlab.com",
    "raw.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

impl Profile {
    /// Allows only plain HTTPS addresses on a listed host.
    pub(super) fn check(self, url: &Url) -> Result<()> {
        let plain_https = url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none();
        if plain_https {
            self.check_host(url)
        } else {
            Err(refused(url))
        }
    }

    pub(super) fn check_host(self, url: &Url) -> Result<()> {
        // `Url` has already lowercased the host.
        let host = url.host_str().unwrap_or_default();
        let allowed = DEFAULT_HOSTS.contains(&host)
            || (self == Self::ModpackInstall && MODPACK_HOSTS.contains(&host));
        if allowed { Ok(()) } else { Err(refused(url)) }
    }
}

/// Names only the host, because the rest of a URL can hold private values.
fn refused(url: &Url) -> Error {
    Error::HostRefused(url.host_str().unwrap_or_default().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allows(profile: Profile, url: &str) -> bool {
        profile.check(&url.parse().unwrap()).is_ok()
    }

    #[test]
    fn github_and_gitlab_are_only_for_modpack_installs() {
        for host in DEFAULT_HOSTS {
            let url = format!("https://{host}/file");
            assert!(allows(Profile::Default, &url), "{host}");
            assert!(allows(Profile::ModpackInstall, &url), "{host}");
        }
        for host in MODPACK_HOSTS {
            let url = format!("https://{host}/file");
            assert!(!allows(Profile::Default, &url), "{host}");
            assert!(allows(Profile::ModpackInstall, &url), "{host}");
        }
    }

    #[test]
    fn banned_hosts_are_refused() {
        for host in [
            "mc-heads.net",
            "api.mcsrvstat.us",
            "launcher-meta.modrinth.com",
            "api.azul.com",
            "o1.ingest.us.sentry.io",
            "api.intercom.io",
            "api.stripe.com",
            "api.adoptium.net",
        ] {
            let url = format!("https://{host}/");
            assert!(!allows(Profile::Default, &url), "{host}");
            assert!(!allows(Profile::ModpackInstall, &url), "{host}");
        }
    }

    #[test]
    fn lookalike_and_unusual_addresses_are_refused() {
        for url in [
            "http://cdn.modrinth.com/",
            "ftp://cdn.modrinth.com/",
            "file:///C:/secret.txt",
            "https://cdn.modrinth.com:8443/",
            "https://user@cdn.modrinth.com/",
            "https://:password@cdn.modrinth.com/",
            "https://cdn.modrinth.com./",
            "https://cdn.modrinth.com.example.com/",
            "https://cdn.modrinth.com@example.com/",
            "https://example.com/cdn.modrinth.com",
            "https://other.cdn.modrinth.com/",
            "https://modrinth.com/",
            "https://127.0.0.1/",
            "https://[::1]/",
        ] {
            assert!(!allows(Profile::ModpackInstall, url), "{url}");
        }
        assert!(allows(Profile::Default, "https://CDN.Modrinth.com:443/"));
    }
}
