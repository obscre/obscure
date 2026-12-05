// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! Checks against the real Modrinth, Fabric, Quilt, and Mojang servers.
//!
//! They are ignored by default, so CI never runs them. Run them by hand with
//! `cargo test -p obscure-core -- --ignored real_`. They write only to new
//! folders in the system's temporary folder, which are deleted afterwards.

use std::sync::Arc;

use serde::Deserialize;

use crate::clock::SystemClock;
use crate::content;
use crate::instance::Instances;
use crate::launch::rules::tests::ALL;
use crate::launch::{Account, LaunchOptions, Os, Platform, Version, launch_arguments};
use crate::loader::{self, Loader, LoaderKind, LoaderSources};
use crate::modrinth::{Modrinth, Search, Target};
use crate::net::{Client, Profile};
use crate::testing::{TestDir, run};

fn modrinth() -> Modrinth {
    Modrinth::new(Client::new().unwrap(), Arc::new(SystemClock))
}

#[test]
#[ignore = "talks to Modrinth"]
fn real_modrinth_search_plan_install_and_update_check() {
    let dir = TestDir::new();
    let modrinth = modrinth();
    let search = Search {
        query: "iris".to_owned(),
        project_type: Some("mod".to_owned()),
        game_version: Some("1.21.4".to_owned()),
        loaders: vec!["fabric".to_owned()],
        ..Search::default()
    };
    let page = run(modrinth.search(&search)).unwrap();
    assert!(page.hits.iter().any(|hit| hit.slug == "iris"), "{page:?}");

    let instances = Instances::open(
        &dir.path().join("instances"),
        Platform::current().os,
        Arc::new(SystemClock),
    )
    .unwrap();
    let instance = instances.create("Real", "1.21.4").unwrap();
    let loader = Loader {
        kind: LoaderKind::Fabric,
        version: "0.16.9".to_owned(),
    };
    let (instance, _) = instances.set_loader(instance.id(), Some(loader)).unwrap();
    let plan = run(modrinth.plan_install(&instance, "iris", None)).unwrap();
    let names: Vec<_> = plan.files.iter().map(|file| &*file.file_name).collect();
    eprintln!("plan: {names:?}, optional: {:?}", plan.optional);
    assert!(
        plan.files.iter().any(|file| file.title == "Sodium"),
        "{names:?}"
    );
    let target = Target::of(&instance.settings).unwrap();
    let client = Client::new().unwrap();
    run(content::install_files(
        &client,
        &instances,
        &instance,
        &target,
        plan.files,
        |_| {},
    ))
    .unwrap();
    let listed = content::list(&instance).unwrap();
    assert!(
        listed
            .iter()
            .all(|installed| installed.origin.record().is_some())
    );

    // Sends the hashes of the files just installed.
    let updates = run(modrinth.check_updates(&instance, false)).unwrap();
    eprintln!(
        "updates: {:?}",
        updates
            .iter()
            .map(|u| &u.file.file_name)
            .collect::<Vec<_>>()
    );
    let conflicts = content::conflicts(&instance, "1.21.4", None).unwrap();
    assert_eq!(conflicts.len(), listed.len());
}

#[derive(Deserialize)]
struct Manifest {
    versions: Vec<Listed>,
}

#[derive(Deserialize)]
struct Listed {
    id: String,
    url: String,
}

fn vanilla(client: &Client, id: &str) -> Version {
    let url = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
    let manifest = run(client.fetch_unverified(Profile::Default, url, 16 << 20)).unwrap();
    let manifest: Manifest = serde_json::from_slice(&manifest).unwrap();
    let listed = manifest
        .versions
        .iter()
        .find(|version| version.id == id)
        .unwrap();
    let json = run(client.fetch_unverified(Profile::Default, &listed.url, 16 << 20)).unwrap();
    Version::from_json(&json).unwrap()
}

#[test]
#[ignore = "talks to Fabric, Quilt, and Mojang"]
fn real_loader_profiles_pass_the_checks_and_merge_on_every_platform() {
    let client = Client::new().unwrap();
    let sources = LoaderSources::official();
    for kind in [LoaderKind::Fabric, LoaderKind::Quilt] {
        for minecraft in ["1.14.4", "1.16.5", "1.20.1", "1.21.4"] {
            let dir = TestDir::new();
            let versions = run(loader::versions_from(&sources, &client, kind, minecraft)).unwrap();
            let newest = versions.iter().find(|version| version.stable).unwrap();
            let loader = Loader {
                kind,
                version: newest.version.clone(),
            };
            let (profile, files) = run(loader::prepare(
                &sources,
                &client,
                &loader,
                minecraft,
                dir.path(),
            ))
            .unwrap();
            run(client.download_all(Profile::Loaders, files, |_| {})).unwrap();

            let version = vanilla(&client, minecraft).with_loader(profile.patch().unwrap());
            let root = std::path::absolute(dir.path()).unwrap();
            let options = LaunchOptions {
                account: Account {
                    name: "Player".to_owned(),
                    uuid: "0".repeat(32),
                    access_token: "token".to_owned(),
                },
                game_dir: root.join("game"),
                assets_dir: root.join("assets"),
                libraries_dir: root.join("libraries"),
                natives_dir: root.join("natives"),
                client_jar: root.join("client.jar"),
                log_config: None,
                resolution: None,
                max_memory_mb: 2048,
            };
            for platform in ALL {
                let arguments = launch_arguments(&version, platform, &options).unwrap();
                let args: Vec<&str> = arguments.without_player().collect();
                let classpath = args[args.iter().position(|arg| *arg == "-cp").unwrap() + 1];
                let separator = if platform.os == Os::Windows { ';' } else { ':' };
                // org.ow2.asm:asm, which Minecraft 1.21.4 also ships, must be there once.
                let asm = classpath
                    .split(separator)
                    .filter_map(|entry| entry.rsplit(['/', '\\']).next())
                    .filter(|name| {
                        name.strip_prefix("asm-")
                            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
                    })
                    .count();
                assert_eq!(asm, 1, "{kind:?} {minecraft} {platform:?}");
                let main = args
                    .iter()
                    .filter(|arg| arg.ends_with("knot.KnotClient"))
                    .count();
                assert_eq!(main, 1, "{kind:?} {minecraft} {platform:?}");
            }
            eprintln!(
                "{kind:?} {} for {minecraft}: {} libraries",
                loader.version,
                profile.libraries.len()
            );
        }
    }
}

#[test]
#[ignore = "talks to Fabric"]
fn real_fabric_reports_versions_it_does_not_support() {
    let client = Client::new().unwrap();
    let error = run(loader::versions(&client, LoaderKind::Fabric, "1.12.2")).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Fabric is not available for Minecraft 1.12.2"
    );
}
