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
    /// Modrinth's API and file server only.
    Modrinth,
    /// The official Fabric and Quilt servers only.
    Loaders,
    /// Microsoft, Xbox, and Minecraft sign-in only.
    SignIn,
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

const MODRINTH_HOSTS: &[&str] = &["api.modrinth.com", "cdn.modrinth.com"];

const SIGN_IN_HOSTS: &[&str] = &[
    "login.microsoftonline.com",
    "user.auth.xboxlive.com",
    "xsts.auth.xboxlive.com",
    "api.minecraftservices.com",
];

/// The only paths Obscure requests on the sign-in hosts, under any profile.
const SIGN_IN_PATHS: &[(&str, &str)] = &[
    (
        "login.microsoftonline.com",
        "/consumers/oauth2/v2.0/devicecode",
    ),
    ("login.microsoftonline.com", "/consumers/oauth2/v2.0/token"),
    ("user.auth.xboxlive.com", "/user/authenticate"),
    ("xsts.auth.xboxlive.com", "/xsts/authorize"),
    (
        "api.minecraftservices.com",
        "/authentication/login_with_xbox",
    ),
    ("api.minecraftservices.com", "/entitlements/mcstore"),
    ("api.minecraftservices.com", "/minecraft/profile"),
];

pub(crate) const LOADER_HOSTS: &[&str] = &[
    "maven.fabricmc.net",
    "maven.quiltmc.org",
    "meta.fabricmc.net",
    "meta.quiltmc.org",
];

/// The only addresses Obscure requests from Modrinth's API. Anything else,
/// such as `/analytics`, `/v2/surveys`, or `/appCriticalAnnouncement.json`, is
/// refused before connecting.
const MODRINTH_PATHS: &[&[Segment]] = {
    use Segment::{Id, Word};
    &[
        &[Word("v2"), Word("search")],
        &[Word("v2"), Word("project"), Id],
        &[Word("v2"), Word("project"), Id, Word("version")],
        &[Word("v2"), Word("projects")],
        &[Word("v2"), Word("version"), Id],
        &[Word("v2"), Word("versions")],
        &[Word("v2"), Word("version_files"), Word("update")],
        &[Word("v2"), Word("tag"), Word("category")],
    ]
};

enum Segment {
    Word(&'static str),
    /// A project or version ID, or a project's slug.
    Id,
}

impl Segment {
    fn matches(&self, segment: &str) -> bool {
        match self {
            Self::Word(word) => segment == *word,
            Self::Id => is_modrinth_id(segment),
        }
    }
}

/// Letters, digits, `-`, and `_`. Percent signs are refused, so an encoded
/// slash or dot cannot reach the server.
pub(crate) fn is_modrinth_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

fn check_modrinth_path(url: &Url) -> Result<()> {
    // `Url` has already resolved `.` and `..`, also when written as `%2e`.
    let segments: Vec<&str> = url.path().split('/').skip(1).collect();
    let known = MODRINTH_PATHS.iter().any(|path| {
        path.len() == segments.len()
            && path
                .iter()
                .zip(&segments)
                .all(|(rule, segment)| rule.matches(segment))
    });
    match known && url.fragment().is_none() {
        true => Ok(()),
        false => Err(Error::PathRefused(
            url.host_str().unwrap_or_default().to_owned(),
        )),
    }
}

/// No query either: sign-in sends everything in the body.
fn check_sign_in_path(host: &str, url: &Url) -> Result<()> {
    let known = SIGN_IN_PATHS.contains(&(host, url.path()));
    match known && url.query().is_none() && url.fragment().is_none() {
        true => Ok(()),
        false => Err(Error::PathRefused(host.to_owned())),
    }
}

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
        let allowed = match self {
            Self::Default => DEFAULT_HOSTS.contains(&host),
            Self::ModpackInstall => DEFAULT_HOSTS.contains(&host) || MODPACK_HOSTS.contains(&host),
            Self::Modrinth => MODRINTH_HOSTS.contains(&host),
            Self::Loaders => LOADER_HOSTS.contains(&host),
            Self::SignIn => SIGN_IN_HOSTS.contains(&host),
        };
        if !allowed {
            return Err(refused(url));
        }
        if host == "api.modrinth.com" {
            check_modrinth_path(url)?;
        }
        if SIGN_IN_HOSTS.contains(&host) {
            check_sign_in_path(host, url)?;
        }
        Ok(())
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
            let url = format!("https://{host}{}", allowed_path(host));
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
    fn modrinth_and_loader_downloads_stay_on_their_own_hosts() {
        for host in ["api.modrinth.com", "cdn.modrinth.com"] {
            let url = format!("https://{host}/v2/search");
            assert!(allows(Profile::Modrinth, &url), "{host}");
            assert!(!allows(Profile::Loaders, &url), "{host}");
        }
        for host in LOADER_HOSTS {
            let url = format!("https://{host}/file.jar");
            assert!(allows(Profile::Loaders, &url), "{host}");
            assert!(!allows(Profile::Modrinth, &url), "{host}");
        }
        for host in [
            "piston-data.mojang.com",
            "github.com",
            "maven.minecraftforge.net",
        ] {
            let url = format!("https://{host}/file");
            assert!(!allows(Profile::Modrinth, &url), "{host}");
            assert!(!allows(Profile::Loaders, &url), "{host}");
        }
    }

    #[test]
    fn only_known_modrinth_api_paths_are_requested() {
        for path in [
            "v2/search?query=a&facets=%5B%5D",
            "v2/project/AANobbMI",
            "v2/project/fabric-api/version?loaders=%5B%22fabric%22%5D",
            "v2/projects?ids=%5B%22a%22%5D",
            "v2/version/c3YkZvne",
            "v2/versions?ids=%5B%22a%22%5D",
            "v2/version_files/update",
            "v2/tag/category",
        ] {
            let url = format!("https://api.modrinth.com/{path}");
            assert!(allows(Profile::Modrinth, &url), "{path}");
            assert!(allows(Profile::Default, &url), "{path}");
        }
        for path in [
            "",
            "analytics",
            "analytics/event",
            "v2/analytics/event",
            "v2/surveys",
            "appCriticalAnnouncement.json",
            "v2/appCriticalAnnouncement.json",
            "v3/project/AANobbMI",
            "V2/search",
            "v2/Search",
            "v2/search/",
            "v2//search",
            "v2/user",
            "v2/version_files",
            "v2/project/a.b",
            "v2/project/AANobbMI/members",
            "v2/version/c3YkZvne#x",
            // Dot segments are resolved first, so these name other addresses.
            "v2/search/../../analytics/event",
            "v2/project/../surveys",
            "v2/project/./../../appCriticalAnnouncement.json",
            "v2/project/%2e%2e/%2e%2e/analytics",
            "v2/project/%2E%2E/surveys",
            "v2/project/.%2e/surveys",
            "v2/project/%2e",
            // Encoded characters never pass as an ID.
            "v2/project/%252e%252e",
            "v2/project/a%2Fb",
            "v2/project/a%2F..%2F..%2Fanalytics",
            "v2/project/%61nalytics/version",
        ] {
            let url = format!("https://api.modrinth.com/{path}");
            assert!(!allows(Profile::Modrinth, &url), "{path}");
            assert!(!allows(Profile::Default, &url), "{path}");
        }
        // The friends connection is a WebSocket.
        assert!(!allows(
            Profile::Modrinth,
            "wss://api.modrinth.com/v2/search"
        ));
        // The file server has no such rule.
        assert!(allows(
            Profile::Modrinth,
            "https://cdn.modrinth.com/data/a/b.jar"
        ));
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
            for profile in PROFILES {
                assert!(!allows(profile, &url), "{host}");
            }
        }
    }

    const PROFILES: [Profile; 5] = [
        Profile::Default,
        Profile::ModpackInstall,
        Profile::Modrinth,
        Profile::Loaders,
        Profile::SignIn,
    ];

    /// A path the host allows: Modrinth's search, which other hosts do not
    /// care about, or a sign-in path.
    fn allowed_path(host: &str) -> &'static str {
        let sign_in = SIGN_IN_PATHS.iter().find(|(known, _)| *known == host);
        sign_in.map_or("/v2/search", |(_, path)| path)
    }

    #[test]
    fn sign_in_stays_on_its_hosts_and_paths() {
        for (host, path) in SIGN_IN_PATHS {
            let url = format!("https://{host}{path}");
            assert!(allows(Profile::SignIn, &url), "{url}");
            assert!(allows(Profile::Default, &url), "{url}");
            assert!(!allows(Profile::Modrinth, &url), "{url}");
            for other in [
                format!("{url}?x=1"),
                format!("{url}#x"),
                format!("{url}/"),
                format!("{url}/x"),
                format!("https://{host}{}", path.to_uppercase()),
                format!("https://{host}/"),
            ] {
                for profile in PROFILES {
                    assert!(!allows(profile, &other), "{other}");
                }
            }
        }
        for url in [
            "https://login.microsoftonline.com/common/oauth2/v2.0/token",
            "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode/../authorize",
            "https://login.microsoftonline.com/consumers/oauth2/v2.0/%74oken",
            "https://api.minecraftservices.com/minecraft/profile/skins",
            "https://user.auth.xboxlive.com/xsts/authorize",
            "https://login.live.com/oauth20_token.srf",
            "https://sisu.xboxlive.com/authorize",
            "https://api.minecraftservices.com/../minecraft/profile/../../player/attributes",
        ] {
            for profile in PROFILES {
                assert!(!allows(profile, url), "{url}");
            }
        }
        for host in [
            "textures.minecraft.net",
            "api.modrinth.com",
            "piston-data.mojang.com",
        ] {
            assert!(
                !allows(Profile::SignIn, &format!("https://{host}/v2/search")),
                "{host}"
            );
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
            for profile in PROFILES {
                assert!(!allows(profile, url), "{url}");
            }
        }
        assert!(allows(Profile::Default, "https://CDN.Modrinth.com:443/"));
    }
}
