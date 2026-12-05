// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

use std::collections::HashMap;
use std::io::{Cursor, Write};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::*;
use crate::hash::{Algorithm, Hasher};
use crate::launch::rules::tests::ALL;
use crate::testing::{Server, TestDir, run, send};

const HOST: &str = "piston-data.mojang.com";
const WINDOWS: Platform = ALL[0];
const ARM_LINUX: Platform = ALL[5];

/// A stand-in for Mojang's servers, with one small version called "test".
pub(crate) struct Mojang {
    server: Server,
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    dir: TestDir,
}

impl Mojang {
    pub(crate) fn new() -> Self {
        Self::with_natives(0)
    }

    /// Adds this many more native files, to make extraction take a while.
    pub(crate) fn with_natives(extra: usize) -> Self {
        let files = Arc::new(Mutex::new(HashMap::<String, Vec<u8>>::new()));
        let served = files.clone();
        let server = Server::start(move |target, _, stream| {
            let body = served.lock().unwrap().get(target).cloned();
            match body {
                Some(body) => send(stream, "200 OK", "", &body),
                None => send(stream, "404 Not Found", "", b""),
            }
        });
        let mojang = Self {
            server,
            files,
            dir: TestDir::new(),
        };
        mojang.publish(extra);
        mojang
    }

    /// Puts a file on the server and describes it the way Mojang does.
    fn add(&self, path: &str, data: &[u8]) -> Value {
        let target = format!("{HOST}/{path}");
        let mut hasher = Hasher::new(Algorithm::Sha1);
        hasher.update(data);
        let file = json!({
            "url": self.server.url(&target),
            "sha1": hasher.finish().to_string(),
            "size": data.len(),
        });
        self.files.lock().unwrap().insert(target, data.to_vec());
        file
    }

    fn publish(&self, extra_natives: usize) {
        let with = |mut file: Value, key: &str, value: &str| {
            file[key] = value.into();
            file
        };
        let mut jar = ZipWriter::new(Cursor::new(Vec::new()));
        for name in ["lwjgl.dll", "META-INF/MANIFEST.MF"] {
            jar.start_file(name, SimpleFileOptions::default()).unwrap();
            jar.write_all(b"native").unwrap();
        }
        for n in 0..extra_natives {
            jar.start_file(format!("more/{n}.dll"), SimpleFileOptions::default())
                .unwrap();
            jar.write_all(b"native").unwrap();
        }
        let natives = self.add("natives", &jar.finish().unwrap().into_inner());

        let asset = self.add("asset", b"sound");
        let hash = asset["sha1"].as_str().unwrap();
        self.add(&format!("{}/{hash}", &hash[..2]), b"sound");
        let assets = json!({ "objects": { "sounds/a.ogg": { "hash": hash, "size": 5 } } });

        let version = json!({
            "id": "test", "type": "release", "mainClass": "Main", "assets": "1",
            "downloads": { "client": self.add("client", b"client") },
            "assetIndex": with(self.add("index", assets.to_string().as_bytes()), "id", "1"),
            "logging": { "client": {
                "argument": "-Dlog=${path}",
                "file": with(self.add("log", b"log"), "id", "log.xml"),
            } },
            "libraries": [{
                "name": "org.lwjgl.lwjgl:lwjgl-platform:2.9.0",
                "natives": { "windows": "natives-windows-${arch}" },
                "downloads": {
                    "artifact": with(self.add("library", b"library"), "path", "a/library.jar"),
                    "classifiers": {
                        "natives-windows-64": with(natives, "path", "a/natives.jar"),
                    },
                },
            }],
        });
        let version = with(
            self.add("version", version.to_string().as_bytes()),
            "id",
            "test",
        );
        self.add(
            "versions",
            json!({ "versions": [version] }).to_string().as_bytes(),
        );

        let java = json!({ "files": {
            "bin": { "type": "directory" },
            "bin/javaw.exe": {
                "type": "file", "executable": true,
                "downloads": { "raw": self.add("java", b"java") },
            },
        } });
        let java = self.add("runtime", java.to_string().as_bytes());
        let java = json!({ "jre-legacy": [{ "manifest": java }] });
        self.add(
            "runtimes",
            json!({ "windows-x64": java }).to_string().as_bytes(),
        );
    }

    pub(crate) fn sources(&self) -> Sources {
        let url = |path: &str| self.server.url(&format!("{HOST}/{path}"));
        let mut sources = Sources::mojang();
        sources.versions = url("versions");
        sources.runtimes = url("runtimes");
        sources.assets = url("").trim_end_matches('/').to_owned();
        sources
    }

    pub(crate) fn client() -> Client {
        Client::for_tests(&[HOST])
    }

    fn install(&self, id: &str, computer: Platform) -> Result<Installed> {
        let sources = self.sources();
        let (root, client) = (self.dir.path(), Self::client());
        let instance = root.join("instance");
        let install = install_from(
            &sources,
            &client,
            id,
            None,
            computer,
            root,
            &instance,
            |_| {},
        );
        run(is_send(install))
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.dir.path().join(path)).unwrap()
    }
}

/// The task queue will run installs on other threads.
fn is_send<T: Send>(value: T) -> T {
    value
}

#[test]
fn a_finished_install_has_everything_and_downloads_nothing_again() {
    let mojang = Mojang::new();
    let installed = mojang.install("test", WINDOWS).unwrap();
    for (path, content) in [
        ("versions/test.jar", "client"),
        ("libraries/a/library.jar", "library"),
        ("assets/log_configs/log.xml", "log"),
        ("java/windows-x64/jre-legacy/bin/javaw.exe", "java"),
        ("instance/natives/lwjgl.dll", "native"),
    ] {
        assert_eq!(mojang.read(path), content, "{path}");
    }
    assert_eq!(fs::read(&installed.java).unwrap(), b"java");
    assert!(!installed.natives_dir.join("META-INF").exists());

    let requests = mojang.server.seen().len();
    mojang.install("test", WINDOWS).unwrap();
    assert_eq!(mojang.server.seen().len(), requests);
}

#[test]
fn the_instance_folder_exists_even_without_natives() {
    let mojang = Mojang::new();
    let target = format!("{HOST}/runtimes");
    let runtimes = String::from_utf8(mojang.files.lock().unwrap()[&target].clone()).unwrap();
    mojang.add(
        "runtimes",
        runtimes.replace("windows-x64", "linux").as_bytes(),
    );
    // The version has natives for Windows only.
    let installed = mojang.install("test", ALL[4]).unwrap();
    assert!(installed.natives_dir.is_dir());
}

#[test]
fn an_interrupted_install_continues_and_damage_is_repaired() {
    let mojang = Mojang::new();
    let client = format!("{HOST}/client");
    let missing = mojang.files.lock().unwrap().remove(&client).unwrap();
    let result = mojang.install("test", WINDOWS);
    assert!(matches!(result, Err(Error::HttpStatus { status: 404, .. })));

    mojang.files.lock().unwrap().insert(client, missing);
    mojang.install("test", WINDOWS).unwrap();
    let version = format!("{HOST}/version");
    let seen = mojang.server.seen();
    assert_eq!(seen.iter().filter(|target| **target == version).count(), 1);

    let damaged = [
        "versions/test.json",
        "versions/test.jar",
        "lists/versions.json",
    ];
    for path in damaged {
        fs::write(mojang.dir.path().join(path), b"damaged").unwrap();
    }
    fs::remove_file(mojang.dir.path().join("instance/natives/lwjgl.dll")).unwrap();
    mojang.install("test", WINDOWS).unwrap();
    assert_eq!(mojang.read("versions/test.jar"), "client");
    assert_eq!(mojang.read("instance/natives/lwjgl.dll"), "native");
    assert_eq!(mojang.server.seen().len(), seen.len() + damaged.len());
}

#[test]
fn a_version_file_must_match_the_hash_in_the_version_list() {
    let mojang = Mojang::new();
    let target = format!("{HOST}/version");
    let mut files = mojang.files.lock().unwrap();
    // Still valid JSON of the same size.
    let json = String::from_utf8(files[&target].clone()).unwrap();
    files.insert(target, json.replace("release", "changed").into_bytes());
    drop(files);

    let result = mojang.install("test", WINDOWS);
    assert!(matches!(
        result,
        Err(Error::HashMismatch { .. } | Error::TooLarge { .. })
    ));
    assert!(!mojang.dir.path().join("versions/test.json").exists());
}

#[test]
fn unavailable_versions_and_platforms_are_refused() {
    let mojang = Mojang::new();
    let result = mojang.install("test", ARM_LINUX);
    assert!(matches!(result, Err(Error::ArmLinux)));
    assert!(mojang.server.seen().is_empty());

    let result = mojang.install("other", WINDOWS);
    assert!(matches!(result, Err(Error::NotOffered(id)) if id == "other"));
}

#[test]
fn paths_too_long_for_windows_are_refused() {
    let source = Source {
        url: String::new(),
        sha1: "0".repeat(40),
        size: None,
    };
    for (length, fits) in [(259, true), (260, false)] {
        let file = source.download("a".repeat(length).into()).unwrap();
        assert_eq!(check_lengths(&[file], Path::new("")).is_ok(), fits);
    }
    for (length, fits) in [(159, true), (160, false)] {
        assert_eq!(
            check_lengths(&[], Path::new(&"a".repeat(length))).is_ok(),
            fits
        );
    }
}

fn file(path: &str) -> Value {
    json!({ "path": path, "url": "", "sha1": "0".repeat(40), "size": 1 })
}

fn game(java: &str, libraries: Value) -> Game {
    let file = file("");
    let index = json!({ "id": "1", "url": "", "sha1": "0".repeat(40) });
    let game = json!({
        "id": "test", "downloads": { "client": file }, "assetIndex": index,
        "javaVersion": { "component": java }, "libraries": libraries,
    });
    serde_json::from_value(game).unwrap()
}

#[test]
fn every_platform_gets_its_own_libraries_and_natives() {
    let only = |os: &str| json!([{ "action": "allow", "os": { "name": os } }]);
    let library = |path: &str, rules: Value| json!({ "name": path, "rules": rules, "downloads": { "artifact": file(path) } });
    let game = game(
        "jre-legacy",
        json!([
            library("windows.jar", only("windows")),
            library("mac.jar", only("osx")),
            library("linux.jar", only("linux")),
            {
                "name": "natives",
                "natives": { "windows": "w-${arch}", "osx": "m", "linux": "l" },
                "downloads": { "classifiers": {
                    "w-64": file("w64.jar"), "w-32": file("w32.jar"),
                    "m": file("m.jar"), "l": file("l.jar"),
                } },
            },
        ]),
    );
    let expected = [
        ["windows.jar", "w64.jar"],
        ["windows.jar", "w64.jar"],
        ["mac.jar", "m.jar"],
        ["mac.jar", "m.jar"],
        ["linux.jar", "l.jar"],
        ["linux.jar", "l.jar"],
    ];
    for (platform, [library, native]) in ALL.into_iter().zip(expected) {
        let root = Path::new("root");
        let (files, natives) = game.downloads(platform, root).unwrap();
        let files: Vec<_> = files.into_iter().map(|file| file.dest).collect();
        let libraries = root.join("libraries");
        let paths = [library, native].map(|name| libraries.join(name));
        assert_eq!(files[1..], paths, "{platform:?}");
        assert_eq!(natives, paths[1..], "{platform:?}");
    }
}

#[test]
fn arm_computers_use_intel_java_when_arm_is_not_supported() {
    let runtime = json!([{ "manifest": { "url": "", "sha1": "" } }]);
    let intel = json!({ "old": runtime, "new": runtime });
    // Mojang lists runtimes it does not offer as empty.
    let arm = json!({ "old": [], "new": runtime });
    let list: RuntimeList = serde_json::from_value(json!({
        "windows-x64": intel, "windows-arm64": arm,
        "mac-os": intel, "mac-os-arm64": arm, "linux": intel,
    }))
    .unwrap();

    let library = |suffix: &str| json!({ "name": format!("org.lwjgl:lwjgl:3:natives-{suffix}"), "downloads": {} });
    let both = json!([library("windows-arm64"), library("macos-arm64")]);
    let windows = json!([library("windows-arm64")]);
    for (java, libraries, on_arm) in [
        // Whether ARM Windows and Apple Silicon run ARM Java.
        ("new", &both, [true, true]),
        ("new", &windows, [true, false]),
        ("new", &json!([]), [false, false]),
        ("old", &both, [false, false]),
    ] {
        let game = game(java, libraries.clone());
        let chosen = ALL[..5].iter().map(|computer| {
            let (platform, _) = list.choose(&game, *computer).unwrap();
            assert_eq!(platform.os, computer.os);
            platform.arch == Arch::Aarch64
        });
        let expected = [false, on_arm[0], false, on_arm[1], false];
        assert_eq!(chosen.collect::<Vec<_>>(), expected, "{java} {libraries}");
    }
    assert!(list.choose(&game("other", json!([])), WINDOWS).is_err());
}

#[test]
fn assets_go_where_each_version_looks_for_them() {
    let hash = "ab".repeat(20);
    let object = format!("root/assets/objects/ab/{hash}");
    for (flag, expected) in [
        ("other", &*object),
        ("virtual", "root/assets/virtual/1/a/b.ogg"),
        ("map_to_resources", "game/resources/a/b.ogg"),
    ] {
        let index = json!({ "objects": { "a/b.ogg": { "hash": hash, "size": 1 } }, flag: true });
        let index: AssetIndex = serde_json::from_value(index).unwrap();
        let (root, game) = (Path::new("root"), Path::new("game"));
        let files = index.downloads("1", "url", root, game).unwrap();
        assert_eq!(files[0].dest, Path::new(expected));
        assert_eq!(files[0].url, format!("url/ab/{hash}"));
    }
}

fn with_loaders(mojang: &Mojang, loaders: &crate::loader::tests::FakeLoaders) -> (Sources, Client) {
    let mut sources = mojang.sources();
    sources.loaders = loaders.sources();
    let mut hosts = vec![HOST];
    hosts.extend(crate::loader::tests::HOSTS);
    (sources, Client::for_tests(&hosts))
}

#[test]
fn a_loader_is_installed_with_the_game_and_merged_for_launch() {
    use crate::loader::{Loader, LoaderKind};
    let mojang = Mojang::new();
    let loaders = crate::loader::tests::FakeLoaders::new("test");
    let (sources, client) = with_loaders(&mojang, &loaders);
    let root = mojang.dir.path();
    let instance = root.join("instance");
    let fabric = Loader {
        kind: LoaderKind::Fabric,
        version: "0.16.9".to_owned(),
    };
    let install = || {
        let install = install_from(
            &sources,
            &client,
            "test",
            Some(&fabric),
            WINDOWS,
            root,
            &instance,
            |_| {},
        );
        run(install)
    };
    let installed = install().unwrap();
    let version = format!("{:?}", installed.version);
    assert!(
        version.contains("net.fabricmc.loader.impl.launch.knot.KnotClient"),
        "{version}"
    );
    assert!(version.contains("fabric-loader-0.16.9-test"), "{version}");
    let loader_jar = "libraries/net/fabricmc/fabric-loader/0.16.9/fabric-loader-0.16.9.jar";
    assert_eq!(fs::read(root.join(loader_jar)).unwrap(), b"fabric loader");
    assert!(root.join("loaders/fabric/test/0.16.9.json").is_file());
    assert!(root.join("versions/test.jar").is_file());

    // Everything is in place, so nothing is asked again.
    let seen = (mojang.server.seen().len(), loaders.server.seen().len());
    install().unwrap();
    assert_eq!(
        (mojang.server.seen().len(), loaders.server.seen().len()),
        seen
    );
}

#[test]
fn a_refused_loader_profile_stops_the_install_before_the_game_downloads() {
    use crate::loader::{Loader, LoaderKind};
    let mojang = Mojang::new();
    let loaders = crate::loader::tests::FakeLoaders::new("test");
    loaders.edit_profile("test", |profile| {
        profile["arguments"]["jvm"]
            .as_array_mut()
            .unwrap()
            .push("-javaagent:/tmp/agent.jar".into())
    });
    let (sources, client) = with_loaders(&mojang, &loaders);
    let root = mojang.dir.path();
    let fabric = Loader {
        kind: LoaderKind::Fabric,
        version: "0.16.9".to_owned(),
    };
    let instance = root.join("i");
    let install = install_from(
        &sources,
        &client,
        "test",
        Some(&fabric),
        WINDOWS,
        root,
        &instance,
        |_| {},
    );
    let error = run(install).unwrap_err();
    assert!(
        matches!(error, Error::LoaderRefused(ref what) if what.contains("-javaagent")),
        "{error}"
    );
    assert!(!root.join("versions/test.jar").exists());
    assert!(!root.join("libraries").exists());
}
