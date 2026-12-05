// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! The fixtures are written by hand in Mojang's format.

use std::ffi::OsStr;

use super::super::rules::tests::ALL;
use super::super::{Arch, Os};
use super::*;

const MODERN: &str = include_str!("../fixtures/modern.json");
const LEGACY: &str = include_str!("../fixtures/legacy.json");
const LINUX: Platform = Platform {
    os: Os::Linux,
    arch: Arch::X86_64,
};

fn options() -> LaunchOptions {
    LaunchOptions {
        account: Account {
            name: "Player".to_owned(),
            uuid: "0123".to_owned(),
            // Looks like a placeholder, but values are never filled in again.
            access_token: "secret${x}".to_owned(),
        },
        game_dir: "my games".into(),
        assets_dir: "assets".into(),
        libraries_dir: "libs".into(),
        natives_dir: "natives".into(),
        client_jar: "client.jar".into(),
        log_config: None,
        resolution: None,
        max_memory_mb: 2048,
    }
}

fn build(json: &str, platform: Platform, options: &LaunchOptions) -> Result<LaunchArguments> {
    launch_arguments(
        &Version::from_json(json.as_bytes()).unwrap(),
        platform,
        options,
    )
}

fn args(json: &str, platform: Platform, options: &LaunchOptions) -> Vec<String> {
    build(json, platform, options)
        .unwrap()
        .args
        .into_iter()
        .map(|arg| arg.text)
        .collect()
}

/// The path as this system writes it.
fn native(path: &str) -> String {
    path.split('/').collect::<PathBuf>().display().to_string()
}

fn has(args: &[String], wanted: &str) -> bool {
    args.iter().any(|arg| arg == wanted)
}

#[test]
fn modern_versions() {
    let first = native("libs/org/example/first/1.0/first-1.0.jar");
    let gl = native("libs/org/example/gl/1.0/gl-1.0-natives-linux.jar");
    let expected = [
        "-Xmx2048M",
        "-Djava.library.path=natives",
        "-Dminecraft.launcher.brand=Obscure",
        "-cp",
        &format!("{first}:{gl}:client.jar"),
        "net.minecraft.client.main.Main",
        "--username",
        "Player",
        "--version",
        "modern-test",
        "--gameDir",
        "my games",
        "--assetsDir",
        "assets",
        "--assetIndex",
        "42",
        "--uuid",
        "0123",
        "--accessToken",
        "secret${x}",
        "--clientId",
        "",
        "--xuid",
        "",
        "--versionType",
        "release",
    ];
    assert_eq!(args(MODERN, LINUX, &options()), expected);
}

#[test]
fn legacy_versions() {
    let first = native("libs/org/example/first/1.0/first-1.0.jar");
    let expected = [
        "-Xmx2048M",
        "-Djava.library.path=natives",
        "-cp",
        &format!("{first}:client.jar"),
        "net.minecraft.client.main.Main",
        "Player",
        "token:secret${x}:0123",
        "--gameDir",
        "my games",
        "--assetsDir",
        &native("assets/virtual/legacy"),
        "--userProperties",
        "{}",
        "--userType",
        "msa",
    ];
    assert_eq!(args(LEGACY, LINUX, &options()), expected);

    // Before 1.6, the game looks in its own folder.
    let older = LEGACY.replace(r#""assets": "legacy""#, r#""assets": "pre-1.6""#);
    let resources = native("my games/resources");
    assert!(has(&args(&older, LINUX, &options()), &resources));
}

#[test]
fn every_platform_gets_its_own_arguments_and_libraries() {
    for platform in ALL {
        let args = args(MODERN, platform, &options());
        let (natives, separator) = match platform.os {
            Os::Windows => ("natives-windows", ';'),
            Os::MacOs => ("natives-macos-arm64", ':'),
            Os::Linux => ("natives-linux", ':'),
        };
        let cp = &args[args.iter().position(|arg| arg == "-cp").unwrap() + 1];
        let names: Vec<_> = cp
            .split(separator)
            .map(|entry| entry.rsplit(['/', '\\']).next().unwrap())
            .collect();
        let gl = format!("gl-1.0-{natives}.jar");
        assert_eq!(names, ["first-1.0.jar", &gl, "client.jar"], "{platform:?}");

        let on = |os| platform.os == os;
        assert_eq!(has(&args, "-XstartOnFirstThread"), on(Os::MacOs));
        assert_eq!(
            has(&args, "-XX:HeapDumpPath=test.heapdump"),
            on(Os::Windows)
        );
        assert!(!has(&args, "-Xss1M"));
    }
}

#[test]
fn a_custom_resolution_works_in_both_formats() {
    let options = LaunchOptions {
        resolution: Some((1280, 720)),
        ..options()
    };
    for json in [MODERN, LEGACY] {
        let args = args(json, LINUX, &options);
        assert!(args.ends_with(&["--width", "1280", "--height", "720"].map(str::to_owned)));
        assert!(!has(&args, "--demo") && !has(&args, "--quickPlaySingleplayer"));
    }
}

#[test]
fn the_logging_configuration_is_used_when_there_is_one() {
    let options = LaunchOptions {
        log_config: Some("log.xml".into()),
        ..options()
    };
    let wanted = "-Dlog4j.configurationFile=log.xml";
    assert!(has(&args(MODERN, LINUX, &options), wanted));
    assert!(!has(&args(LEGACY, LINUX, &options), wanted));
}

#[test]
fn an_unresolved_placeholder_is_an_error() {
    for (from, to, name) in [
        ("${version_type}", "${new_thing}", "new_thing"),
        ("${natives_directory}", "${new_thing}", "new_thing"),
        ("${version_type}", "${resolution_width}", "resolution_width"),
        ("${version_type}", "${unclosed", "unclosed"),
    ] {
        let result = build(&MODERN.replace(from, to), LINUX, &options());
        assert!(
            matches!(result, Err(Error::UnresolvedPlaceholder(found)) if found == name),
            "{to}"
        );
    }
}

#[test]
fn a_library_cannot_point_outside_its_folder() {
    let json = MODERN.replace("org/example/first", "../../evil");
    let result = build(&json, LINUX, &options());
    assert!(matches!(result, Err(Error::UnsafePath(_))));
}

#[test]
fn only_a_long_classpath_on_windows_uses_the_variable() {
    let long = "x".repeat(MAX_CLASSPATH_ARGUMENT + 1);
    for Platform { os, .. } in ALL {
        assert!(!needs_classpath_variable(os, &long[1..]), "{os:?}");
        assert_eq!(needs_classpath_variable(os, &long), os == Os::Windows);
    }
}

#[test]
fn both_ways_of_passing_the_classpath() {
    for json in [MODERN, LEGACY] {
        for is_long in [false, true] {
            let mut options = options();
            let length = if is_long { MAX_CLASSPATH_ARGUMENT } else { 10 };
            options.libraries_dir = "x".repeat(length).into();
            let command = build(json, ALL[0], &options)
                .unwrap()
                .command(Path::new("java"), Path::new("game"));

            let is_classpath = |value: &OsStr| value.to_string_lossy().ends_with(";client.jar");
            let variable = command.get_envs().find(|(name, _)| *name == "CLASSPATH");
            assert_eq!(
                variable.is_some_and(|(_, value)| value.is_some_and(is_classpath)),
                is_long
            );
            assert_eq!(command.get_args().any(|arg| arg == "-cp"), !is_long);
            assert_eq!(command.get_args().any(is_classpath), !is_long);
        }
    }
}

#[test]
fn nothing_about_the_player_can_be_printed() {
    let secrets = ["Secret-Name", "secret-uuid", "secret-token"];
    let mut options = options();
    options.account = Account {
        name: secrets[0].to_owned(),
        uuid: secrets[1].to_owned(),
        access_token: secrets[2].to_owned(),
    };
    let java = Path::new("no-such-java");
    let game_dir = Path::new(".");

    for json in [MODERN, LEGACY] {
        let built = build(json, LINUX, &options).unwrap();
        // The game does receive them.
        let sent = format!("{:?}", built.command(java, game_dir));
        assert!(secrets.iter().all(|secret| sent.contains(secret)));

        let start_error = built.start(java, game_dir).unwrap_err();
        let build_error = build(&json.replace("{user_type}", "{new}"), LINUX, &options);
        for printed in [
            format!("{:?} {:#?}", options.account, options.account),
            format!("{options:?} {options:#?}"),
            format!("{built:?} {built:#?}"),
            format!("{start_error} {start_error:?}"),
            format!("{build_error:?}"),
            built.without_player().collect::<Vec<_>>().join(" "),
        ] {
            for secret in secrets {
                assert!(!printed.contains(secret), "{printed}");
            }
        }
    }
}
