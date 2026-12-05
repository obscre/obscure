// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

use std::io::{Cursor, Write};

use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::*;
use crate::loader::LoaderKind;
use crate::modrinth::tests::{FakeModrinth, setup};
use crate::testing::{TestDir, run};

/// Installs Sodium from the fake Modrinth, so it has a real record.
fn with_sodium(dir: &TestDir) -> (Instances, Instance) {
    let fake = FakeModrinth::new();
    let (instances, instance) = setup(dir, Some(LoaderKind::Fabric), "1.21.4");
    let modrinth = fake.modrinth();
    let plan = run(modrinth.plan_install(&instance, "sodium", Some("sodium02"))).unwrap();
    let client = crate::modrinth::tests::client();
    run(install_files(
        &client,
        &instances,
        &instance,
        &plan.target,
        plan.files,
        |_| {},
    ))
    .unwrap();
    (instances, instance)
}

fn jar(entries: &[&str]) -> Vec<u8> {
    let mut jar = ZipWriter::new(Cursor::new(Vec::new()));
    for name in entries {
        jar.start_file(*name, SimpleFileOptions::default()).unwrap();
        jar.write_all(b"{}").unwrap();
    }
    jar.finish().unwrap().into_inner()
}

fn origins(instance: &Instance) -> Vec<(String, bool, &'static str)> {
    let listed = list(instance).unwrap().into_iter();
    let describe = |installed: Mod| {
        let origin = match installed.origin {
            Origin::Modrinth(_) => "modrinth",
            Origin::Changed(_) => "changed",
            Origin::Hand => "hand",
        };
        (installed.file_name, installed.enabled, origin)
    };
    listed.map(describe).collect()
}

#[test]
fn disabling_and_enabling_keep_the_record_and_removing_drops_it() {
    let dir = TestDir::new();
    let (instances, instance) = with_sodium(&dir);
    let id = instance.id();
    fs::write(instance.mods_dir().join("hand.jar"), b"by hand").unwrap();
    fs::write(instance.mods_dir().join("notes.txt"), b"not a mod").unwrap();
    fs::write(instance.mods_dir().join(".obscure-1-2.tmp"), b"half").unwrap();
    assert_eq!(
        origins(&instance),
        [
            ("hand.jar".to_owned(), true, "hand"),
            ("sodium-0.2.jar".to_owned(), true, "modrinth")
        ]
    );

    set_enabled(&instances, id, "sodium-0.2.jar", false).unwrap();
    // Already disabled: nothing to do.
    set_enabled(&instances, id, "sodium-0.2.jar.disabled", false).unwrap();
    assert_eq!(
        origins(&instance)[1],
        ("sodium-0.2.jar.disabled".to_owned(), false, "modrinth")
    );
    set_enabled(&instances, id, "sodium-0.2.jar.disabled", true).unwrap();
    assert_eq!(
        origins(&instance)[1],
        ("sodium-0.2.jar".to_owned(), true, "modrinth")
    );

    // Both forms at once are not overwritten.
    fs::write(instance.mods_dir().join("hand.jar.disabled"), b"other").unwrap();
    let error = set_enabled(&instances, id, "hand.jar", false).unwrap_err();
    assert!(matches!(error, Error::NameTaken(_)), "{error}");

    remove(&instances, id, "sodium-0.2.jar").unwrap();
    assert!(!instance.mods_dir().join("sodium-0.2.jar").exists());
    let manifest = read_manifest(instance.folder()).unwrap();
    assert!(manifest.mods.is_empty());
    assert!(matches!(
        remove(&instances, id, "sodium-0.2.jar"),
        Err(Error::ModNotFound(_))
    ));

    for hostile in [
        "../instance.json",
        "..\\x.jar",
        "x.jar/../../y.jar",
        "CON.jar",
        "instance.json",
    ] {
        assert!(
            matches!(
                remove(&instances, id, hostile),
                Err(Error::InvalidFileName(_))
            ),
            "{hostile}"
        );
        assert!(
            set_enabled(&instances, id, hostile, false).is_err(),
            "{hostile}"
        );
    }
    assert!(instance.folder().join("instance.json").is_file());
}

#[test]
fn files_changed_or_deleted_by_hand_lose_their_record() {
    let dir = TestDir::new();
    let (instances, instance) = with_sodium(&dir);
    let sodium = instance.mods_dir().join("sodium-0.2.jar");
    fs::write(&sodium, b"a different, longer file").unwrap();
    assert_eq!(origins(&instance)[0].2, "changed");
    // Same size, different contents: only hashing tells.
    fs::write(&sodium, b"sodium 9.9").unwrap();
    assert_eq!(origins(&instance)[0].2, "modrinth");
    let hashed = run(hash_all(&instance)).unwrap();
    assert!(matches!(hashed[0].installed.origin, Origin::Changed(_)));

    fs::remove_file(&sodium).unwrap();
    fs::write(instance.mods_dir().join("hand.jar"), b"by hand").unwrap();
    // The next change writes the records again, without the missing file.
    remove(&instances, instance.id(), "hand.jar").unwrap();
    assert!(read_manifest(instance.folder()).unwrap().mods.is_empty());
}

#[test]
fn a_damaged_record_file_forgets_and_a_newer_one_is_left_alone() {
    let dir = TestDir::new();
    let (instances, instance) = with_sodium(&dir);
    let file = instance.folder().join(FILE);
    fs::write(&file, b"{ damaged").unwrap();
    assert_eq!(origins(&instance)[0].2, "hand");

    fs::write(&file, br#"{"schema": 99, "mods": {}, "new": true}"#).unwrap();
    assert!(matches!(
        list(&instance),
        Err(Error::NewerSettings { found: 99 })
    ));
    assert!(remove(&instances, instance.id(), "sodium-0.2.jar").is_err());
    assert!(instance.mods_dir().join("sodium-0.2.jar").is_file());
    assert!(fs::read_to_string(&file).unwrap().contains("\"new\""));
}

#[test]
fn a_loader_change_reports_the_mods_that_would_stop_loading() {
    let dir = TestDir::new();
    let (instances, instance) = with_sodium(&dir);
    let mods = instance.mods_dir();
    fs::write(mods.join("fabric-only.jar"), jar(&["fabric.mod.json"])).unwrap();
    fs::write(mods.join("quilt-only.jar"), jar(&["quilt.mod.json"])).unwrap();
    fs::write(
        mods.join("both.jar"),
        jar(&["fabric.mod.json", "quilt.mod.json"]),
    )
    .unwrap();
    fs::write(mods.join("forge.jar"), jar(&["META-INF/mods.toml"])).unwrap();
    fs::write(mods.join("unknown.jar"), b"not a zip").unwrap();
    fs::write(
        mods.join("disabled.jar.disabled"),
        jar(&["META-INF/mods.toml"]),
    )
    .unwrap();
    let fabric = Loader {
        kind: LoaderKind::Fabric,
        version: "0.16.9".to_owned(),
    };
    let quilt = Loader {
        kind: LoaderKind::Quilt,
        version: "0.27.1".to_owned(),
    };
    let found = |minecraft: &str, loader: Option<&Loader>| -> Vec<(String, ConflictReason)> {
        let conflicts = conflicts(&instance, minecraft, loader).unwrap();
        conflicts
            .into_iter()
            .map(|c| (c.file_name, c.reason))
            .collect()
    };
    let wrong = |loaders: &[&str]| {
        ConflictReason::WrongLoader(loaders.iter().map(|l| l.to_string()).collect())
    };
    let named = |name: &str, reason| (name.to_owned(), reason);

    assert_eq!(
        found("1.21.4", Some(&fabric)),
        [
            named("forge.jar", wrong(&["forge"])),
            named("quilt-only.jar", wrong(&["quilt"])),
            named("unknown.jar", ConflictReason::Unknown)
        ]
    );
    // Quilt also runs Fabric mods, and Sodium's version lists Quilt.
    assert_eq!(
        found("1.21.4", Some(&quilt)),
        [
            named("forge.jar", wrong(&["forge"])),
            named("unknown.jar", ConflictReason::Unknown)
        ]
    );
    // Another Minecraft version: Sodium's record does not list it.
    let other = found("1.21.5", Some(&quilt));
    assert!(other.contains(&named(
        "sodium-0.2.jar",
        ConflictReason::WrongMinecraft(vec!["1.21.4".to_owned()])
    )));
    // Without a loader, no enabled mod loads. Disabled ones do not matter.
    let none = found("1.21.4", None);
    assert_eq!(none.len(), 6);
    assert!(none.iter().all(|(name, reason)| *reason == ConflictReason::NoLoader && !name.contains("disabled")));

    // Changing the loader reports the same, and does change it.
    let (changed, conflicts) = instances
        .set_loader(instance.id(), Some(quilt.clone()))
        .unwrap();
    assert_eq!(changed.settings.loader, Some(quilt));
    assert_eq!(conflicts.len(), 2);
    let (changed, conflicts) = instances.set_loader(instance.id(), None).unwrap();
    assert_eq!((changed.settings.loader, conflicts.len()), (None, 6));
    assert_eq!(instances.load(instance.id()).unwrap().settings.loader, None);
}

#[test]
fn a_hand_added_decompression_bomb_is_read_within_the_caps() {
    let dir = TestDir::new();
    let (_, instance) = with_sodium(&dir);
    let mut bomb = ZipWriter::new(Cursor::new(Vec::new()));
    bomb.start_file("fabric.mod.json", SimpleFileOptions::default())
        .unwrap();
    bomb.write_all(&vec![b' '; 64 << 20]).unwrap();
    let bomb = bomb.finish().unwrap().into_inner();
    assert!((bomb.len() as u64) < JAR_LIMITS.max_bytes);
    fs::write(instance.mods_dir().join("bomb.jar"), bomb).unwrap();
    fs::write(
        instance.mods_dir().join("fine.jar"),
        jar(&["fabric.mod.json"]),
    )
    .unwrap();

    let fabric = Loader {
        kind: LoaderKind::Fabric,
        version: "0.16.9".to_owned(),
    };
    // Its metadata is over the byte limit, so its loader is unknown.
    let found = conflicts(&instance, "1.21.4", Some(&fabric)).unwrap();
    let expected = Conflict {
        file_name: "bomb.jar".to_owned(),
        reason: ConflictReason::Unknown,
    };
    assert_eq!(found, [expected]);
}

/// Every file under `root`, except the `mods` folders and the record files.
fn files_outside_mods(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap();
        if path.is_dir() && name != "mods" {
            found.extend(files_outside_mods(&path));
        } else if path.is_file() && name != FILE {
            found.insert(path.clone(), fs::read(&path).unwrap());
        }
    }
    found
}

#[test]
fn hostile_names_in_the_record_file_never_reach_outside_the_mods_folder() {
    let dir = TestDir::new();
    let (instances, instance) = with_sodium(&dir);
    let id = instance.id();
    let file = instance.folder().join(FILE);
    let mut records: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let sodium = records["mods"]["sodium-0.2.jar"].clone();
    let size = sodium["size"].as_u64().unwrap() as usize;
    let hostile = [
        "../instance.json",
        "../outside.jar",
        "..\\outside.jar",
        "../../outside.jar",
        "../../../outside.jar",
        "sub/outside.jar",
        "/outside.jar",
        "C:\\outside.jar",
        "C:outside.jar",
        "x.jar/../../outside.jar",
        "..",
        ".",
        "",
        "CON.jar",
        "con",
        "NUL",
        "outside.jar.",
    ];
    for name in hostile {
        records["mods"][name] = sodium.clone();
    }
    fs::write(&file, serde_json::to_vec(&records).unwrap()).unwrap();
    // Files the hostile names point at, with the size the record expects.
    let decoy = vec![b'd'; size];
    fs::write(instance.folder().join("outside.jar"), &decoy).unwrap();
    fs::write(dir.path().join("outside.jar"), &decoy).unwrap();
    fs::create_dir_all(instance.folder().join("sub")).unwrap();
    fs::write(instance.folder().join("sub").join("outside.jar"), &decoy).unwrap();
    let before = files_outside_mods(dir.path());

    // Every operation on the instance's mods.
    let listed = list(&instance).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].file_name, "sodium-0.2.jar");
    assert_eq!(installed_projects(&instance).unwrap().len(), 1);
    assert_eq!(run(hash_all(&instance)).unwrap().len(), 1);
    for loader in [None, Some(LoaderKind::Fabric), Some(LoaderKind::Quilt)] {
        let loader = loader.map(|kind| Loader {
            kind,
            version: "0.16.9".to_owned(),
        });
        for conflict in conflicts(&instance, "1.21.4", loader.as_ref()).unwrap() {
            assert_eq!(conflict.file_name, "sodium-0.2.jar");
        }
    }
    for name in hostile {
        assert!(
            set_enabled(&instances, id, name, false).is_err(),
            "{name:?}"
        );
        assert!(set_enabled(&instances, id, name, true).is_err(), "{name:?}");
        assert!(remove(&instances, id, name).is_err(), "{name:?}");
    }
    set_enabled(&instances, id, "sodium-0.2.jar", false).unwrap();
    set_enabled(&instances, id, "sodium-0.2.jar.disabled", true).unwrap();
    assert_eq!(files_outside_mods(dir.path()), before);

    // The next write keeps only the real record.
    fs::write(instance.mods_dir().join("hand.jar"), b"by hand").unwrap();
    remove(&instances, id, "hand.jar").unwrap();
    let kept = read_manifest(instance.folder()).unwrap();
    assert_eq!(kept.mods.keys().collect::<Vec<_>>(), ["sodium-0.2.jar"]);
    let written: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(written["mods"].as_object().unwrap().len(), 1);
    assert_eq!(files_outside_mods(dir.path()), before);
}
