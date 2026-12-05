// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

use std::fs;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use super::*;
use crate::clock::FakeClock;
use crate::launch::rules::tests::ALL;
use crate::testing::TestDir;

fn open(dir: &TestDir) -> Instances {
    let root = dir.path().join("instances");
    Instances::open(&root, Os::Windows, Arc::new(FakeClock::default())).unwrap()
}

fn ok(listed: Vec<std::result::Result<Instance, Unreadable>>) -> Vec<Instance> {
    listed.into_iter().map(|entry| entry.unwrap()).collect()
}

static NO: AtomicBool = AtomicBool::new(false);

#[test]
fn instances_are_created_listed_saved_and_renamed() {
    let dir = TestDir::new();
    let instances = open(&dir);
    // The clock stands still, so both are created in the same millisecond.
    let a = instances.create("Survival", "1.21.4").unwrap();
    let b = instances.create("survival", "26.3").unwrap();
    assert_ne!(a.id(), b.id());
    assert_eq!(a.folder(), instances.root().join(a.id().as_str()));
    assert_eq!(a.id().as_str(), "mywpiww0");

    let mut listed = ok(instances.list().unwrap());
    assert_eq!(
        listed.iter().map(|i| &*i.settings.name).collect::<Vec<_>>(),
        ["Survival", "survival"]
    );

    let first = &mut listed[0];
    first.settings.memory = Memory {
        min_mb: Some(1024),
        max_mb: 4096,
    };
    first.settings.jvm_arguments = vec!["-XX:+UseG1GC".to_owned()];
    instances.save(first).unwrap();
    let renamed = instances.rename(a.id(), "  Hard\u{202E}core\n ").unwrap();
    let loaded = instances.load(a.id()).unwrap();
    assert_eq!(loaded.settings.name, "Hardcore");
    assert_eq!(loaded.settings.memory.max_mb, 4096);
    assert_eq!(loaded.settings, renamed.settings);
}

#[test]
fn helper_folders_are_inside_the_instance() {
    let dir = TestDir::new();
    let mut instance = open(&dir).create("A", "1.21.4").unwrap();
    instance.settings.icon = Some("icon.png".to_owned());
    let folder = instance.folder().to_path_buf();
    assert_eq!(instance.screenshots_dir(), folder.join("screenshots"));
    assert_eq!(instance.logs_dir(), folder.join("logs"));
    assert_eq!(instance.natives_dir(), folder.join("natives"));
    assert_eq!(instance.icon_path(), Some(folder.join("icon.png")));
}

#[test]
fn names_lose_control_and_direction_characters() {
    for (name, cleaned) in [
        ("Survival", Some("Survival")),
        ("  Café 日本 🎮 ", Some("Café 日本 🎮")),
        ("evil\u{202E}gnp.exe", Some("evilgnp.exe")),
        (
            "a\u{2066}b\u{2069}c\u{200F}d\u{200E}e\u{061C}f\u{202A}g",
            Some("abcdefg"),
        ),
        ("line\nbreak\ttab\u{7}", Some("linebreaktab")),
        ("", None),
        (" \u{202E}\n ", None),
        (&"a".repeat(MAX_NAME), Some(&*"a".repeat(MAX_NAME))),
        (&"a".repeat(MAX_NAME + 1), None),
    ] {
        assert_eq!(clean_name(name).ok().as_deref(), cleaned, "{name:?}");
    }
    let dir = TestDir::new();
    assert!(open(&dir).create("\u{202E}", "1.21.4").is_err());
}

#[test]
fn settings_are_validated() {
    let dir = TestDir::new();
    let instances = open(&dir);
    let instance = instances.create("A", "1.21.4").unwrap();
    let absolute = std::env::temp_dir().join("java");
    for (change, valid) in [
        (
            Box::new(|_: &mut Settings| {}) as Box<dyn Fn(&mut Settings)>,
            true,
        ),
        (
            Box::new(|s| {
                s.memory = Memory {
                    min_mb: Some(4096),
                    max_mb: 2048,
                }
            }),
            false,
        ),
        (
            Box::new(|s| {
                s.memory = Memory {
                    min_mb: Some(2048),
                    max_mb: 2048,
                }
            }),
            true,
        ),
        (Box::new(|s| s.memory.max_mb = 100), false),
        (Box::new(|s| s.memory.max_mb = 300_000), false),
        (Box::new(|s| s.memory.min_mb = Some(10)), false),
        (Box::new(|s| s.icon = Some("icon.png".to_owned())), true),
        (Box::new(|s| s.icon = Some("a/icon.png".to_owned())), false),
        (Box::new(|s| s.icon = Some("a\\icon.png".to_owned())), false),
        (Box::new(|s| s.icon = Some("..".to_owned())), false),
        (Box::new(|s| s.icon = Some("con.png".to_owned())), false),
        (
            Box::new(|s| {
                s.window = Some(Window {
                    width: 0,
                    height: 600,
                })
            }),
            false,
        ),
        (
            Box::new(|s| {
                s.window = Some(Window {
                    width: 854,
                    height: 480,
                })
            }),
            true,
        ),
        (Box::new(|s| s.java = Some("java".into())), false),
        (Box::new(move |s| s.java = Some(absolute.clone())), true),
        (
            Box::new(|s| s.jvm_arguments = vec!["a\0b".to_owned()]),
            false,
        ),
        (Box::new(|s| s.minecraft = String::new()), false),
        (Box::new(|s| s.name = "a\u{202E}b".to_owned()), false),
    ] {
        let mut copy = instance.clone();
        change(&mut copy.settings);
        let saved = instances.save(&copy);
        assert_eq!(saved.is_ok(), valid, "{:?}", copy.settings);
        if !valid {
            assert!(matches!(saved, Err(Error::InvalidSettings(_))));
        }
    }
}

#[test]
fn damaged_settings_do_not_hide_other_instances() {
    let dir = TestDir::new();
    let instances = open(&dir);
    let good = instances.create("Good", "1.21.4").unwrap();
    let mut broken = Vec::new();
    for content in [
        &b"{ not json"[..],
        br#"{"schema": 99, "something": "new"}"#,
        br#"{"schema": 1, "id": "x", "name": "", "minecraft": "1.0"}"#,
    ] {
        let instance = instances.create("Broken", "1.21.4").unwrap();
        fs::write(instance.folder().join("instance.json"), content).unwrap();
        broken.push(instance.id().clone());
    }
    let missing = instances.create("Missing file", "1.21.4").unwrap();
    fs::remove_file(missing.folder().join("instance.json")).unwrap();
    // Not instances: a hidden folder, a name that is not an ID, and a file.
    for folder in [".obscure-copy-x", "Not An Id", "UPPER"] {
        fs::create_dir(instances.root().join(folder)).unwrap();
    }
    fs::write(instances.root().join("tasks.json"), b"{}").unwrap();

    let listed = instances.list().unwrap();
    assert_eq!(listed.len(), 5);
    assert_eq!(listed[0].as_ref().unwrap().id(), good.id());
    let errors: Vec<_> = listed[1..]
        .iter()
        .map(|entry| entry.as_ref().unwrap_err())
        .collect();
    assert_eq!(
        errors.iter().map(|e| e.id.clone()).collect::<Vec<_>>()[..3],
        broken
    );
    assert!(matches!(errors[0].error, Error::Json(_)));
    assert!(matches!(
        errors[1].error,
        Error::NewerSettings { found: 99 }
    ));
    assert!(matches!(errors[2].error, Error::InvalidSettings(_)));
    assert!(matches!(errors[3].error, Error::Io(_)));
}

#[test]
fn a_settings_file_names_its_own_folder_and_an_interrupted_save_keeps_the_old_one() {
    let dir = TestDir::new();
    let instances = open(&dir);
    let a = instances.create("A", "1.21.4").unwrap();
    // A folder copied by hand still has the original's ID inside.
    let copy = instances.root().join("zzzz");
    fs::create_dir(&copy).unwrap();
    fs::copy(a.folder().join("instance.json"), copy.join("instance.json")).unwrap();
    assert_eq!(
        instances
            .load(&"zzzz".parse().unwrap())
            .unwrap()
            .id()
            .as_str(),
        "zzzz"
    );

    let mut pending = crate::file::PendingFile::create(&a.folder().join("instance.json")).unwrap();
    std::io::Write::write_all(&mut pending, b"{ half").unwrap();
    drop(pending);
    assert_eq!(instances.load(a.id()).unwrap().settings.name, "A");
    assert_eq!(fs::read_dir(a.folder()).unwrap().count(), 1);
}

#[test]
fn duplicating_copies_the_game_files_into_a_fresh_instance() {
    let dir = TestDir::new();
    let instances = open(&dir);
    let mut original = instances.create("Original", "1.21.4").unwrap();
    original.settings.last_played = Some(1_700_000_000);
    original.settings.playtime_seconds = 3600;
    original.settings.icon = Some("icon.png".to_owned());
    instances.save(&original).unwrap();
    let folder = original.folder();
    for (path, content) in [
        ("saves/World/level.dat", "world"),
        ("config/mod.toml", "config"),
        ("mods/a.jar", "mod"),
        ("icon.png", "icon"),
        ("natives/lwjgl.dll", "native"),
        ("logs/latest.log", "log"),
        ("crash-reports/crash.txt", "crash"),
        ("saves/World/logs/kept.txt", "nested"),
    ] {
        fs::create_dir_all(folder.join(path).parent().unwrap()).unwrap();
        fs::write(folder.join(path), content).unwrap();
    }
    fs::create_dir_all(folder.join("saves/Empty/region")).unwrap();

    let reports = Mutex::new(Vec::new());
    let copy = instances
        .duplicate(original.id(), "Copy", &NO, |p| {
            reports.lock().unwrap().push(p)
        })
        .unwrap();
    assert_ne!(copy.id(), original.id());
    assert_eq!(copy.settings.name, "Copy");
    assert_eq!(copy.settings.last_played, None);
    assert_eq!(copy.settings.playtime_seconds, 0);
    assert_eq!(copy.settings.icon.as_deref(), Some("icon.png"));
    assert_eq!(instances.load(copy.id()).unwrap().settings, copy.settings);
    for path in [
        "saves/World/level.dat",
        "config/mod.toml",
        "mods/a.jar",
        "icon.png",
        "saves/World/logs/kept.txt",
    ] {
        assert_eq!(
            fs::read(folder.join(path)).unwrap(),
            fs::read(copy.folder().join(path)).unwrap(),
            "{path}"
        );
    }
    assert!(copy.folder().join("saves/Empty/region").is_dir());
    for path in ["natives", "logs", "crash-reports"] {
        assert!(!copy.folder().join(path).exists(), "{path}");
    }
    let last = *reports.lock().unwrap().last().unwrap();
    assert_eq!((last.files, last.total_files), (6, 6));
    assert_eq!(
        instances
            .load(original.id())
            .unwrap()
            .settings
            .playtime_seconds,
        3600
    );
}

#[test]
fn a_cancelled_duplicate_leaves_nothing_and_old_leftovers_are_removed() {
    let dir = TestDir::new();
    let instances = open(&dir);
    let original = instances.create("Original", "1.21.4").unwrap();
    fs::write(original.folder().join("options.txt"), "x").unwrap();
    let cancel = AtomicBool::new(true);
    let result = instances.duplicate(original.id(), "Copy", &cancel, |_| {});
    assert!(matches!(result, Err(Error::Cancelled)));
    assert_eq!(fs::read_dir(instances.root()).unwrap().count(), 1);

    // A copy that a killed process left a day ago.
    let old = instances.root().join(".obscure-abandoned");
    fs::create_dir(&old).unwrap();
    let time = std::time::SystemTime::now() - Duration::from_secs(25 * 60 * 60);
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        // Windows opens a folder only with this flag.
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let mut options = fs::File::options();
        options.write(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
        options.open(&old).unwrap()
    };
    #[cfg(not(windows))]
    let file = fs::File::open(&old).unwrap();
    file.set_modified(time).unwrap();
    drop(file);
    let recent = instances.root().join(".obscure-recent");
    fs::create_dir(&recent).unwrap();
    instances.create("New", "1.21.4").unwrap();
    assert!(recent.exists());
    assert!(!old.exists());
}

#[test]
fn a_new_copy_never_reuses_a_hidden_folder_still_in_use() {
    let dir = TestDir::new();
    let instances = open(&dir);
    // The clock stands still, so IDs are tried in order from the same start.
    let original = instances.create("Original", "1.21.4").unwrap();
    let next = format!("{}1", &original.id().as_str()[..7]);
    let busy = instances.root().join(format!(".obscure-{next}"));
    fs::create_dir(&busy).unwrap();
    fs::write(busy.join("being-removed"), b"x").unwrap();

    let copy = instances
        .duplicate(original.id(), "Copy", &NO, |_| {})
        .unwrap();
    assert_ne!(copy.id().as_str(), next);
    assert!(busy.join("being-removed").is_file());
    let again = instances
        .duplicate(original.id(), "Again", &NO, |_| {})
        .unwrap();
    assert_ne!(again.id(), copy.id());
}

#[test]
fn delete_removes_only_real_instance_folders() {
    let dir = TestDir::new();
    let instances = open(&dir);
    let a = instances.create("A", "1.21.4").unwrap();
    fs::create_dir_all(a.folder().join("saves/World")).unwrap();
    instances.delete(a.id()).unwrap();
    assert!(!a.folder().exists());
    assert_eq!(fs::read_dir(instances.root()).unwrap().count(), 0);
    assert!(matches!(instances.delete(a.id()), Err(Error::Io(_))));

    for id in [
        "",
        "..",
        "../x",
        "/etc",
        "C:",
        "a/b",
        "a\\b",
        "UPPER",
        ".obscure-x",
        "a b",
        "aaaaaaaaaaaaaaaaa",
    ] {
        assert!(id.parse::<InstanceId>().is_err(), "{id:?}");
    }
    // A file where an instance folder would be.
    fs::write(instances.root().join("file"), b"x").unwrap();
    assert!(matches!(
        instances.delete(&"file".parse().unwrap()),
        Err(Error::UnsafePath(_))
    ));
}

#[test]
fn delete_never_follows_a_link_out_of_the_root() {
    let dir = TestDir::new();
    let instances = open(&dir);
    let outside = dir.path().join("outside");
    fs::create_dir_all(outside.join("saves")).unwrap();
    fs::write(outside.join("instance.json"), b"{}").unwrap();
    let link = instances.root().join("link");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    #[cfg(windows)]
    {
        // A junction needs no special rights, unlike a symbolic link.
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(made.status.success());
    }
    let result = instances.delete(&"link".parse().unwrap());
    assert!(matches!(result, Err(Error::UnsafePath(_))));
    assert!(outside.join("saves").is_dir());
    assert!(outside.join("instance.json").is_file());
    fs::remove_dir(&link).ok();
}

#[test]
fn busy_instances_cannot_be_deleted_renamed_or_copied() {
    let dir = TestDir::new();
    let instances = open(&dir);
    let a = instances.create("A", "1.21.4").unwrap();
    let busy = instances.mark_busy(a.id(), false).unwrap();
    assert!(matches!(instances.delete(a.id()), Err(Error::InstanceBusy)));
    assert!(matches!(
        instances.rename(a.id(), "B"),
        Err(Error::InstanceBusy)
    ));
    let copy = instances.duplicate(a.id(), "B", &NO, |_| {});
    assert!(matches!(copy, Err(Error::InstanceBusy)));
    assert!(matches!(
        instances.mark_busy(a.id(), true),
        Err(Error::InstanceBusy)
    ));
    let second = instances.mark_busy(a.id(), false).unwrap();
    drop(busy);
    assert!(matches!(instances.delete(a.id()), Err(Error::InstanceBusy)));
    drop(second);
    instances.rename(a.id(), "B").unwrap();
    instances.delete(a.id()).unwrap();
}

#[test]
fn the_instances_folder_is_checked_on_every_platform() {
    let dir = TestDir::new();
    for platform in ALL {
        let clock = Arc::new(FakeClock::default());
        let result = Instances::open(&dir.path().join("Łukasz"), platform.os, clock);
        assert_eq!(result.is_ok(), platform.os != Os::Windows, "{platform:?}");
        if platform.os == Os::Windows {
            assert!(matches!(result, Err(Error::FolderNotAscii)));
        }
    }
    let long = dir.path().join("a".repeat(150));
    let result = Instances::open(&long, Os::Windows, Arc::new(FakeClock::default()));
    assert!(matches!(result, Err(Error::PathTooLong)));
}

#[test]
fn schema_1_files_are_read_without_a_loader_and_saved_as_schema_2() {
    let dir = TestDir::new();
    let instances = open(&dir);
    let old = instances.create("Old", "1.21.4").unwrap();
    let file = old.folder().join("instance.json");
    let schema_1 = format!(
        r#"{{"schema": 1, "id": "{}", "name": "Old", "minecraft": "1.21.4"}}"#,
        old.id()
    );
    fs::write(&file, &schema_1).unwrap();
    let loaded = instances.load(old.id()).unwrap();
    assert_eq!(
        (loaded.settings.schema, &loaded.settings.loader),
        (2, &None)
    );
    instances.save(&loaded).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved["schema"], 2);

    // The schema 1 placeholder was never written, so it is not guessed at.
    let placeholder = schema_1.replace("\"Old\",", "\"Old\", \"loader\": \"fabric\",");
    fs::write(&file, placeholder).unwrap();
    assert!(matches!(
        instances.load(old.id()),
        Err(Error::InvalidSettings(_))
    ));

    let loader = Loader {
        kind: crate::loader::LoaderKind::Quilt,
        version: "0.27.1".to_owned(),
    };
    fs::write(&file, &schema_1).unwrap();
    let (changed, _) = instances
        .set_loader(old.id(), Some(loader.clone()))
        .unwrap();
    assert_eq!(changed.settings.loader.as_ref(), Some(&loader));
    let saved = fs::read_to_string(&file).unwrap();
    assert!(
        saved.contains(r#""kind": "quilt""#) && saved.contains(r#""version": "0.27.1""#),
        "{saved}"
    );
    assert_eq!(
        instances.load(old.id()).unwrap().settings.loader,
        Some(loader)
    );

    for version in ["", "../1", "1 2", "-1", "1/2", &"9".repeat(65)] {
        let mut settings = changed.settings.clone();
        settings.loader = Some(Loader {
            kind: crate::loader::LoaderKind::Fabric,
            version: version.to_owned(),
        });
        assert!(settings.check().is_err(), "{version:?}");
    }
    let unknown = saved.replace("quilt", "forge");
    fs::write(&file, unknown).unwrap();
    assert!(instances.load(old.id()).is_err());
}
