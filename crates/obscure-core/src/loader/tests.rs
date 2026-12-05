// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::json;

use super::*;
use crate::hash::{Algorithm, Hasher};
use crate::launch::rules::tests::ALL;
use crate::launch::{Account, LaunchOptions, Os, Version, launch_arguments};
use crate::testing::{Server, TestDir, run, send};

pub(crate) const HOSTS: [&str; 6] = [
    "meta.fabricmc.net",
    "maven.fabricmc.net",
    "meta.quiltmc.org",
    "maven.quiltmc.org",
    // Banned: they must never be contacted.
    "launcher-meta.modrinth.com",
    "mc-heads.net",
];

type Files = Arc<Mutex<HashMap<String, (String, String, Vec<u8>)>>>;

/// A stand-in for the Fabric and Quilt servers. Fabric offers loader
/// "0.16.9" and Quilt "0.27.1" for Minecraft `minecraft`.
pub(crate) struct FakeLoaders {
    pub server: Server,
    files: Files,
}

pub(crate) fn sha(algorithm: Algorithm, data: &[u8]) -> String {
    let mut hasher = Hasher::new(algorithm);
    hasher.update(data);
    hasher.finish().to_string()
}

impl FakeLoaders {
    pub(crate) fn new(minecraft: &str) -> Self {
        let files: Files = Arc::default();
        let served = files.clone();
        let server = Server::start(move |target, _, stream| {
            let file = served.lock().unwrap().get(target).cloned();
            match file {
                Some((status, headers, body)) => send(stream, &status, &headers, &body),
                None => send(stream, "404 Not Found", "", b""),
            }
        });
        let fake = Self { server, files };
        fake.publish(minecraft);
        fake
    }

    pub(crate) fn put(&self, target: &str, body: &[u8]) {
        self.reply(target, "200 OK", "", body);
    }

    pub(crate) fn reply(&self, target: &str, status: &str, headers: &str, body: &[u8]) {
        let file = (status.to_owned(), headers.to_owned(), body.to_vec());
        self.files.lock().unwrap().insert(target.to_owned(), file);
    }

    pub(crate) fn maven(&self, host: &str) -> String {
        self.server.url(&format!("{host}/"))
    }

    fn publish(&self, minecraft: &str) {
        let fabric = self.maven("maven.fabricmc.net");
        let quilt = self.maven("maven.quiltmc.org");
        let asm = b"asm 9.7.1".as_slice();
        let loader = b"fabric loader".as_slice();
        self.put(
            "maven.fabricmc.net/org/ow2/asm/asm/9.7.1/asm-9.7.1.jar",
            asm,
        );
        let path = "net/fabricmc/fabric-loader/0.16.9/fabric-loader-0.16.9.jar";
        self.put(&format!("maven.fabricmc.net/{path}"), loader);
        let hash = sha(Algorithm::Sha512, loader);
        self.put(
            &format!("maven.fabricmc.net/{path}.sha512"),
            hash.as_bytes(),
        );
        let path = "org/quiltmc/quilt-loader/0.27.1/quilt-loader-0.27.1.jar";
        self.put(&format!("maven.quiltmc.org/{path}"), b"quilt loader");
        let hash = format!(
            "{}  quilt-loader-0.27.1.jar\n",
            sha(Algorithm::Sha512, b"quilt loader")
        );
        self.put(&format!("maven.quiltmc.org/{path}.sha512"), hash.as_bytes());

        // Shaped like the real profiles: some libraries with hashes, some without.
        let profile = json!({
            "id": format!("fabric-loader-0.16.9-{minecraft}"),
            "inheritsFrom": minecraft,
            "releaseTime": "2026-12-05T06:00:09+0000",
            "type": "release",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "arguments": { "game": [], "jvm": [
                "-XX:+UnlockDiagnosticVMOptions",
                "-XX:-UseBASE64Intrinsics",
                "-DFabricMcEmu= net.minecraft.client.main.Main ",
            ] },
            "libraries": [
                {
                    "name": "org.ow2.asm:asm:9.7.1", "url": fabric,
                    "md5": "x", "sha1": sha(Algorithm::Sha1, asm),
                    "sha256": "x", "sha512": sha(Algorithm::Sha512, asm), "size": asm.len(),
                },
                { "name": "net.fabricmc:fabric-loader:0.16.9", "url": fabric },
            ],
        });
        let target =
            format!("meta.fabricmc.net/v2/versions/loader/{minecraft}/0.16.9/profile/json");
        self.put(&target, profile.to_string().as_bytes());
        let list = json!([
            { "loader": { "separator": ".", "build": 1, "maven": "x", "version": "0.16.9", "stable": true } },
            { "loader": { "version": "0.17.0-beta.1", "stable": false } },
            { "loader": { "version": "../../evil", "stable": true } },
        ]);
        let target = format!("meta.fabricmc.net/v2/versions/loader/{minecraft}");
        self.put(&target, list.to_string().as_bytes());

        let profile = json!({
            "id": format!("quilt-loader-0.27.1-{minecraft}"),
            "inheritsFrom": minecraft,
            "type": "release",
            "mainClass": "org.quiltmc.loader.impl.launch.knot.KnotClient",
            "arguments": { "game": [], "jvm": [
                "-XX:+UnlockDiagnosticVMOptions", "-XX:-UseBASE64Intrinsics",
            ] },
            "libraries": [
                { "name": "org.ow2.asm:asm:9.7.1", "url": fabric },
                { "name": "org.quiltmc:quilt-loader:0.27.1", "url": quilt },
            ],
        });
        let target = format!("meta.quiltmc.org/v3/versions/loader/{minecraft}/0.27.1/profile/json");
        self.put(&target, profile.to_string().as_bytes());
        self.put(
            "maven.fabricmc.net/org/ow2/asm/asm/9.7.1/asm-9.7.1.jar.sha512",
            sha(Algorithm::Sha512, asm).as_bytes(),
        );
        let target = format!("meta.quiltmc.org/v3/versions/loader/{minecraft}");
        let list = json!([
            { "loader": { "maven": "x", "version": "0.27.0-beta.1" } },
            { "loader": { "maven": "x", "version": "0.26.4" } },
            { "loader": { "maven": "x", "version": "0.27.1" } },
        ]);
        self.put(&target, list.to_string().as_bytes());
    }

    pub(crate) fn sources(&self) -> LoaderSources {
        LoaderSources {
            fabric: self.server.url("meta.fabricmc.net/v2"),
            quilt: self.server.url("meta.quiltmc.org/v3"),
        }
    }

    /// Changes the Fabric profile for `minecraft` before it is fetched.
    pub(crate) fn edit_profile(&self, minecraft: &str, edit: impl FnOnce(&mut Value)) {
        let target =
            format!("meta.fabricmc.net/v2/versions/loader/{minecraft}/0.16.9/profile/json");
        let mut files = self.files.lock().unwrap();
        let file = files.get_mut(&target).unwrap();
        let mut profile: Value = serde_json::from_slice(&file.2).unwrap();
        edit(&mut profile);
        file.2 = profile.to_string().into_bytes();
    }

    fn banned_hosts_untouched(&self) {
        for seen in self.server.seen() {
            assert!(
                !seen.starts_with("launcher-meta") && !seen.starts_with("mc-heads"),
                "{seen}"
            );
        }
    }
}

pub(crate) fn client() -> Client {
    Client::for_tests(&HOSTS)
}

fn fabric() -> Loader {
    Loader {
        kind: LoaderKind::Fabric,
        version: "0.16.9".to_owned(),
    }
}

fn quilt() -> Loader {
    Loader {
        kind: LoaderKind::Quilt,
        version: "0.27.1".to_owned(),
    }
}

fn prepare_with(
    fake: &FakeLoaders,
    loader: &Loader,
    root: &Path,
) -> Result<(LoaderProfile, Vec<Download>)> {
    run(prepare(&fake.sources(), &client(), loader, "1.21.4", root))
}

/// Prepares and downloads, as an install does.
fn install(fake: &FakeLoaders, loader: &Loader, root: &Path) -> Result<LoaderProfile> {
    let (profile, files) = prepare_with(fake, loader, root)?;
    run(client().download_all(Profile::Loaders, files, |_| {}))?;
    Ok(profile)
}

#[test]
fn maven_names_become_safe_paths() {
    for (name, path) in [
        (
            "org.ow2.asm:asm:9.7.1",
            "org/ow2/asm/asm/9.7.1/asm-9.7.1.jar",
        ),
        (
            "org.quiltmc:quilt-json5:1.0.4+final",
            "org/quiltmc/quilt-json5/1.0.4+final/quilt-json5-1.0.4+final.jar",
        ),
        ("a.b:c:1:natives-linux", "a/b/c/1/c-1-natives-linux.jar"),
        ("a:b:1@zip", "a/b/1/b-1.zip"),
    ] {
        assert_eq!(maven_path(name).unwrap(), path);
    }
    for name in [
        "",
        "a:b",
        "a:b:c:d:e",
        "a/../..:b:1",
        "a:..:1",
        "a:b:..",
        "a:b:1:../x",
        "a:b:1@../x",
        "..:b:1",
        "a..b:c:1",
        "C\\x:b:1",
        "a:CON:1",
        "a:b:1 ",
        "a:b:1:x\u{0}",
    ] {
        assert!(maven_path(name).is_err(), "{name:?}");
    }
}

fn real_profile() -> LoaderProfile {
    serde_json::from_value(json!({
        "id": "fabric-loader-0.16.9-1.21.4",
        "inheritsFrom": "1.21.4",
        "releaseTime": "2026-12-05T06:00:09+0000",
        "time": "2026-12-05T06:00:09+0000",
        "type": "release",
        "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
        "arguments": { "game": [], "jvm": [
            "-XX:+UnlockDiagnosticVMOptions",
            "-XX:-UseBASE64Intrinsics",
            "-DFabricMcEmu= net.minecraft.client.main.Main ",
        ] },
        "libraries": [
            { "name": "net.fabricmc:intermediary:1.21.4", "url": "https://maven.fabricmc.net/" },
            { "name": "org.quiltmc:hashed:1.21.4", "url": "https://maven.quiltmc.org/repository/release/" },
        ],
    }))
    .unwrap()
}

#[test]
fn profiles_shaped_like_the_real_ones_are_accepted() {
    real_profile().check(LoaderKind::Fabric, "1.21.4").unwrap();
    let mut quilt = real_profile();
    quilt.main_class = "org.quiltmc.loader.impl.launch.knot.KnotClient".to_owned();
    quilt.arguments.jvm.truncate(2);
    quilt.check(LoaderKind::Quilt, "1.21.4").unwrap();
    // The old main class of Fabric loaders before 0.12.
    let mut old = real_profile();
    old.main_class = "net.fabricmc.loader.launch.knot.KnotClient".to_owned();
    old.check(LoaderKind::Fabric, "1.21.4").unwrap();
}

#[test]
fn only_the_jvm_arguments_of_real_profiles_are_accepted() {
    let check = |argument: Value| {
        let mut profile = real_profile();
        profile.arguments.jvm.push(argument);
        profile.check(LoaderKind::Fabric, "1.21.4")
    };
    for allowed in ALLOWED_JVM_ARGUMENTS {
        check(json!(allowed)).unwrap();
    }
    for refused in [
        "-javaagent:/tmp/agent.jar",
        "-javaagent",
        "-JAVAAGENT:agent.jar",
        " -javaagent:agent.jar",
        "-agentpath:/tmp/libagent.so",
        "-agentlib:jdwp=transport=dt_socket,server=y,address=5005",
        "-Xbootclasspath/a:/tmp/evil.jar",
        "-Xbootclasspath/p:evil.jar",
        "-XBOOTCLASSPATH:evil.jar",
        "-Dfabric.addMods=/tmp/evil",
        "-Djava.library.path=/tmp",
        "-cp",
        "-Xmx100G",
        "-XX:+UnlockDiagnosticVMOptions ",
        "-DFabricMcEmu= evil.Main ",
        "",
    ] {
        let error = check(json!(refused)).unwrap_err();
        assert!(matches!(error, Error::LoaderRefused(_)), "{refused:?}");
    }
    // An argument that only applies under some conditions.
    let conditional = json!({ "rules": [{ "action": "allow" }], "value": "-javaagent:a.jar" });
    assert!(matches!(check(conditional), Err(Error::LoaderRefused(_))));
    let conditional = json!({ "rules": [], "value": "-XX:-UseBASE64Intrinsics" });
    assert!(matches!(check(conditional), Err(Error::LoaderRefused(_))));
}

#[test]
fn anything_else_unusual_in_a_profile_is_refused() {
    type Edit = fn(&mut LoaderProfile);
    let edits: [(&str, Edit); 11] = [
        ("game argument", |p| {
            p.arguments.game.push(json!("--gameDir"))
        }),
        ("legacy arguments", |p| {
            p.minecraft_arguments = Some(json!("--x"))
        }),
        ("other version", |p| p.inherits_from = "1.21.3".to_owned()),
        ("main class of the other loader", |p| {
            p.main_class = "org.quiltmc.loader.impl.launch.knot.KnotClient".to_owned()
        }),
        ("main class used as an option", |p| {
            p.main_class = "-javaagent:a.jar".to_owned()
        }),
        ("main class with a space", |p| {
            p.main_class = "net.fabricmc.loader.Main -javaagent:a.jar".to_owned()
        }),
        ("odd version name", |p| p.id = "a b".to_owned()),
        ("library from Mojang", |p| {
            p.libraries[0].url = Some("https://libraries.minecraft.net/".to_owned())
        }),
        ("library from a banned host", |p| {
            p.libraries[0].url = Some("https://mc-heads.net/".to_owned())
        }),
        ("library without a server", |p| p.libraries[0].url = None),
        ("library with a bad hash", |p| {
            p.libraries[0].sha1 = Some("xyz".to_owned())
        }),
    ];
    for (what, edit) in edits {
        let mut profile = real_profile();
        edit(&mut profile);
        assert!(
            profile.check(LoaderKind::Fabric, "1.21.4").is_err(),
            "{what}"
        );
    }
    let mut profile = real_profile();
    profile.libraries[0].url = Some("https://maven.fabricmc.net.example.com/".to_owned());
    let error = profile.check(LoaderKind::Fabric, "1.21.4").unwrap_err();
    assert!(
        error.to_string().contains("maven.fabricmc.net.example.com"),
        "{error}"
    );
}

#[test]
fn loader_versions_are_listed_and_missing_ones_reported() {
    let fake = FakeLoaders::new("1.21.4");
    let sources = fake.sources();
    let list = run(versions_from(
        &sources,
        &client(),
        LoaderKind::Fabric,
        "1.21.4",
    ))
    .unwrap();
    let expected = [("0.17.0-beta.1", false), ("0.16.9", true)];
    let expected = expected.map(|(version, stable)| LoaderVersion {
        version: version.to_owned(),
        stable,
    });
    assert_eq!(list, expected);
    // Quilt's list comes in no order.
    let list = run(versions_from(
        &sources,
        &client(),
        LoaderKind::Quilt,
        "1.21.4",
    ))
    .unwrap();
    let list: Vec<_> = list.iter().map(|v| v.version.as_str()).collect();
    assert_eq!(list, ["0.27.1", "0.27.0-beta.1", "0.26.4"]);

    // What the real servers send for a version they do not support.
    fake.put("meta.fabricmc.net/v2/versions/loader/1.12.2", b"[]");
    fake.reply(
        "meta.fabricmc.net/v2/versions/loader/1.12.2/0.16.9/profile/json",
        "400 Bad Request",
        "",
        b"no mappings version found for 1.12.2",
    );
    let error = run(versions_from(
        &sources,
        &client(),
        LoaderKind::Fabric,
        "1.12.2",
    ))
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Fabric is not available for Minecraft 1.12.2"
    );
    let dir = TestDir::new();
    let error = run(prepare(
        &sources,
        &client(),
        &fabric(),
        "1.12.2",
        dir.path(),
    ))
    .unwrap_err();
    assert!(matches!(error, Error::LoaderNotOffered { .. }), "{error}");
    let error = run(versions_from(&sources, &client(), LoaderKind::Quilt, "1.0")).unwrap_err();
    assert!(matches!(error, Error::LoaderNotOffered { .. }), "{error}");
    fake.banned_hosts_untouched();
}

#[test]
fn loader_versions_are_sorted_newest_first() {
    let mut versions = [
        "0.20.0-beta.9",
        "0.20.0-beta.10",
        "0.24.0",
        "0.9.1",
        "0.20.0",
        "0.10.0",
        "0.4.0+build.121",
        "0.30.0-beta.2",
        "0.19.5",
    ];
    versions.sort_by(|a, b| compare_versions(b, a));
    assert_eq!(
        versions,
        [
            "0.30.0-beta.2",
            "0.24.0",
            "0.20.0",
            "0.20.0-beta.10",
            "0.20.0-beta.9",
            "0.19.5",
            "0.10.0",
            "0.9.1",
            "0.4.0+build.121"
        ]
    );
}

#[test]
fn a_version_cannot_add_a_path_of_its_own() {
    let sources = LoaderSources::official();
    let url = sources
        .url(LoaderKind::Fabric, &["versions", "loader", "../../x?y#z"])
        .unwrap();
    assert_eq!(
        url,
        "https://meta.fabricmc.net/v2/versions/loader/..%2F..%2Fx%3Fy%23z"
    );
    let loader = Loader {
        kind: LoaderKind::Fabric,
        version: "../1".to_owned(),
    };
    let dir = TestDir::new();
    let fake = FakeLoaders::new("1.21.4");
    assert!(prepare_with(&fake, &loader, dir.path()).is_err());
    assert!(fake.server.seen().is_empty());
}

#[test]
fn libraries_are_installed_with_their_hashes_and_used_again_offline() {
    for loader in [fabric(), quilt()] {
        let (fake, dir) = (FakeLoaders::new("1.21.4"), TestDir::new());
        let profile = install(&fake, &loader, dir.path()).unwrap();
        // Every library got a hash: from the profile, or from the Maven server.
        assert!(
            profile
                .libraries
                .iter()
                .all(|library| library.checksum().is_some())
        );
        for file in profile.downloads(dir.path()).unwrap() {
            crate::hash::verify_file(&file.dest, &file.checksum).unwrap();
        }
        let saved = dir
            .path()
            .join("loaders")
            .join(loader.kind.id())
            .join("1.21.4");
        let saved = saved.join(format!("{}.json", loader.version));
        let saved: LoaderProfile = serde_json::from_slice(&fs::read(saved).unwrap()).unwrap();
        assert_eq!(saved, profile);

        let asked = fake.server.seen().len();
        assert_eq!(install(&fake, &loader, dir.path()).unwrap(), profile);
        assert_eq!(fake.server.seen().len(), asked, "{:?}", loader.kind);
        fake.banned_hosts_untouched();
    }
}

#[test]
fn a_library_from_another_host_stops_the_install_before_any_download() {
    let (fake, dir) = (FakeLoaders::new("1.21.4"), TestDir::new());
    let banned = fake.maven("launcher-meta.modrinth.com");
    fake.edit_profile("1.21.4", |profile| {
        profile["libraries"][1]["url"] = banned.into()
    });
    let error = install(&fake, &fabric(), dir.path()).unwrap_err();
    assert!(
        error.to_string().contains("launcher-meta.modrinth.com"),
        "{error}"
    );
    assert_eq!(fake.server.seen().len(), 1, "only the profile");
    assert!(!dir.path().join("loaders").exists());
    fake.banned_hosts_untouched();
}

#[test]
fn a_redirect_to_a_banned_host_is_refused() {
    let (fake, dir) = (FakeLoaders::new("1.21.4"), TestDir::new());
    let banned = fake.server.url("mc-heads.net/asm.jar");
    fake.reply(
        "maven.fabricmc.net/org/ow2/asm/asm/9.7.1/asm-9.7.1.jar",
        "302 Found",
        &format!("Location: {banned}\r\n"),
        b"",
    );
    let error = install(&fake, &fabric(), dir.path()).unwrap_err();
    assert!(
        matches!(error, Error::HostRefused(ref host) if host == "mc-heads.net"),
        "{error}"
    );
    fake.banned_hosts_untouched();
}

#[test]
fn a_library_that_does_not_match_its_hash_is_refused() {
    let (fake, dir) = (FakeLoaders::new("1.21.4"), TestDir::new());
    let path = "net/fabricmc/fabric-loader/0.16.9/fabric-loader-0.16.9.jar";
    fake.put(&format!("maven.fabricmc.net/{path}"), b"something else");
    let error = install(&fake, &fabric(), dir.path()).unwrap_err();
    assert!(matches!(error, Error::HashMismatch { .. }), "{error}");
    assert!(!dir.path().join("libraries").join(path).exists());

    // A published hash file that is not a SHA-512.
    let (fake, dir) = (FakeLoaders::new("1.21.4"), TestDir::new());
    fake.put(
        &format!("maven.fabricmc.net/{path}.sha512"),
        b"<html>nope</html>",
    );
    let error = install(&fake, &fabric(), dir.path()).unwrap_err();
    assert!(matches!(error, Error::InvalidChecksum), "{error}");
    fake.put(&format!("maven.fabricmc.net/{path}.sha512"), &[b'a'; 300]);
    let error = install(&fake, &fabric(), dir.path()).unwrap_err();
    assert!(matches!(error, Error::TooLarge { .. }), "{error}");
}

#[test]
fn oversized_lists_and_profiles_are_refused() {
    let (fake, dir) = (FakeLoaders::new("1.21.4"), TestDir::new());
    let huge = vec![b' '; MAX_PROFILE + 1];
    fake.put(
        "meta.fabricmc.net/v2/versions/loader/1.21.4/0.16.9/profile/json",
        &huge,
    );
    let error = install(&fake, &fabric(), dir.path()).unwrap_err();
    assert!(matches!(error, Error::TooLarge { .. }), "{error}");
    let huge = vec![b' '; MAX_LIST + 1];
    fake.put("meta.fabricmc.net/v2/versions/loader/1.21.4", &huge);
    let sources = fake.sources();
    let error = run(versions_from(
        &sources,
        &client(),
        LoaderKind::Fabric,
        "1.21.4",
    ))
    .unwrap_err();
    assert!(matches!(error, Error::TooLarge { .. }), "{error}");
}

/// A modern version with its own, older ASM, and natives for every system.
fn vanilla() -> Version {
    let library = |name: &str, path: &str| json!({ "name": name, "downloads": { "artifact": { "path": path } } });
    let mut natives = library(
        "org.lwjgl:lwjgl:3.3.3:natives-windows",
        "lwjgl-natives-windows.jar",
    );
    natives["rules"] = json!([{ "action": "allow", "os": { "name": "windows" } }]);
    let json = json!({
        "id": "1.21.4", "type": "release", "mainClass": "net.minecraft.client.main.Main",
        "assets": "19",
        "arguments": {
            "game": ["--version", "${version_name}", "--gameDir", "${game_directory}"],
            "jvm": ["-Djava.library.path=${natives_directory}", "-cp", "${classpath}"],
        },
        "libraries": [
            library("org.ow2.asm:asm:9.6", "org/ow2/asm/asm/9.6/asm-9.6.jar"),
            library("org.lwjgl:lwjgl:3.3.3", "lwjgl.jar"),
            natives,
        ],
    });
    Version::from_json(json.to_string().as_bytes()).unwrap()
}

#[test]
fn a_loader_is_merged_into_the_version_on_every_platform() {
    let dir = TestDir::new();
    let fake = FakeLoaders::new("1.21.4");
    let (profile, _) = prepare_with(&fake, &fabric(), dir.path()).unwrap();
    let version = vanilla().with_loader(profile.patch().unwrap());
    let root = std::path::absolute(dir.path()).unwrap();
    let libraries = root.join("libraries");
    let options = LaunchOptions {
        account: Account {
            name: "Player".to_owned(),
            uuid: "0".repeat(32),
            access_token: "token".to_owned(),
        },
        game_dir: root.join("game"),
        assets_dir: root.join("assets"),
        libraries_dir: libraries.clone(),
        natives_dir: root.join("natives"),
        client_jar: root.join("client.jar"),
        log_config: None,
        resolution: None,
        max_memory_mb: 2048,
    };
    let jar = |path: &str| -> PathBuf {
        path.split('/')
            .fold(libraries.clone(), |dir, part| dir.join(part))
    };
    for platform in ALL {
        let arguments = launch_arguments(&version, platform, &options).unwrap();
        let args: Vec<&str> = arguments.without_player().collect();
        let separator = if platform.os == Os::Windows { ";" } else { ":" };
        let classpath = args[args.iter().position(|arg| *arg == "-cp").unwrap() + 1];
        let mut expected = vec![
            jar("org/ow2/asm/asm/9.7.1/asm-9.7.1.jar"),
            jar("net/fabricmc/fabric-loader/0.16.9/fabric-loader-0.16.9.jar"),
            jar("lwjgl.jar"),
        ];
        if platform.os == Os::Windows {
            expected.push(jar("lwjgl-natives-windows.jar"));
        }
        expected.push(root.join("client.jar"));
        let expected: Vec<String> = expected
            .iter()
            .map(|path| path.to_str().unwrap().to_owned())
            .collect();
        assert_eq!(classpath, expected.join(separator), "{platform:?}");
        assert!(!classpath.contains("asm-9.6"), "{platform:?}");

        let main = args
            .iter()
            .position(|arg| *arg == "net.fabricmc.loader.impl.launch.knot.KnotClient");
        let main = main.unwrap();
        // Minecraft's JVM arguments, then the loader's, then the main class.
        assert_eq!(
            &args[main - 3..main],
            [
                "-XX:+UnlockDiagnosticVMOptions",
                "-XX:-UseBASE64Intrinsics",
                "-DFabricMcEmu= net.minecraft.client.main.Main ",
            ],
            "{platform:?}"
        );
        assert_eq!(
            &args[main + 1..main + 3],
            ["--version", "fabric-loader-0.16.9-1.21.4"]
        );
        assert!(
            !args.contains(&"net.minecraft.client.main.Main"),
            "{platform:?}"
        );
    }
}

#[test]
fn a_legacy_version_keeps_its_classpath_with_loader_arguments() {
    let json = json!({
        "id": "1.12.2", "type": "release", "mainClass": "net.minecraft.launchwrapper.Launch",
        "assets": "1.12", "minecraftArguments": "--version ${version_name}",
        "libraries": [],
    });
    let version = Version::from_json(json.to_string().as_bytes()).unwrap();
    let version = version.with_loader(LoaderPatch {
        id: "x".to_owned(),
        main_class: "net.fabricmc.loader.impl.launch.knot.KnotClient".to_owned(),
        jvm: vec!["-XX:-UseBASE64Intrinsics".to_owned()],
        libraries: Vec::new(),
    });
    let dir = TestDir::new();
    let root = std::path::absolute(dir.path()).unwrap();
    let options = LaunchOptions {
        account: Account {
            name: "Player".to_owned(),
            uuid: "0".repeat(32),
            access_token: "token".to_owned(),
        },
        game_dir: root.clone(),
        assets_dir: root.clone(),
        libraries_dir: root.clone(),
        natives_dir: root.clone(),
        client_jar: root.join("client.jar"),
        log_config: None,
        resolution: None,
        max_memory_mb: 1024,
    };
    let arguments = launch_arguments(&version, ALL[0], &options).unwrap();
    let args: Vec<&str> = arguments.without_player().collect();
    assert_eq!(args[2], "-cp");
    assert_eq!(args[4], "-XX:-UseBASE64Intrinsics");
}
