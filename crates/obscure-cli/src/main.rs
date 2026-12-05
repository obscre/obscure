// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! A thin command line over `obscure-core`, for testing.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf, absolute};
use std::process::ExitCode;

use obscure_core::Result;
use obscure_core::hash::{Algorithm, hash_file};
use obscure_core::install::{self, Installed};
use obscure_core::launch::{Account, LaunchOptions, Platform, Version, launch_arguments};
use obscure_core::net::{Client, Download, Profile, Progress};

const USAGE: &str = "usage:
  obscure-cli hash <file>
  obscure-cli download <url> <file> <sha1 or sha512>
  obscure-cli args <version.json>
  obscure-cli install <version> <folder>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    let result = match args[..] {
        ["hash", file] => hash(Path::new(file)),
        ["download", url, file, hash] => download(url, Path::new(file), hash),
        ["args", file] => args_of(Path::new(file)),
        ["install", version, folder] => install(version, Path::new(folder)),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(error) = result {
        eprintln!("error: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn hash(file: &Path) -> Result<()> {
    println!("SHA-1    {}", hash_file(file, Algorithm::Sha1)?);
    println!("SHA-512  {}", hash_file(file, Algorithm::Sha512)?);
    Ok(())
}

fn download(url: &str, dest: &Path, hash: &str) -> Result<()> {
    let file = Download {
        url: url.to_owned(),
        dest: dest.to_path_buf(),
        checksum: hash.parse()?,
        size: None,
    };
    run(
        Client::new()?.download_all(Profile::Default, vec![file], |progress| {
            eprintln!("{} bytes", progress.bytes);
        }),
    )
}

fn run<T>(future: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(future)
}

fn args_of(version: &Path) -> Result<()> {
    let version = Version::from_json(&std::fs::read(version)?)?;
    let dir = std::env::current_dir()?;
    let installed = Installed {
        version,
        platform: Platform::current(),
        java: dir.join("java"),
        assets_dir: dir.join("assets"),
        libraries_dir: dir.join("libraries"),
        natives_dir: dir.join("natives"),
        client_jar: dir.join("client.jar"),
        log_config: Some(dir.join("log.xml")),
    };
    show_args(installed, dir.join("game"))
}

fn install(version: &str, folder: &Path) -> Result<()> {
    let game_dir = absolute(folder.join("instances").join(version))?;
    let client = Client::new()?;
    let installed = run(install::install(
        &client,
        version,
        Platform::current(),
        folder,
        &game_dir,
        |Progress {
             files,
             total_files,
             bytes,
             total_bytes,
         }| {
            let (bytes, total) = (bytes >> 20, total_bytes >> 20);
            eprint!("\r{files}/{total_files} files, {bytes}/{total} MB ");
        },
    ))?;
    eprintln!();
    println!("{}", installed.java.display());
    show_args(installed, game_dir)
}

/// Shows how a version would be started here, without the player's details.
fn show_args(installed: Installed, game_dir: PathBuf) -> Result<()> {
    let options = LaunchOptions {
        account: Account {
            name: "Player".to_owned(),
            uuid: "0".repeat(32),
            access_token: "token".to_owned(),
        },
        game_dir,
        assets_dir: installed.assets_dir,
        libraries_dir: installed.libraries_dir,
        natives_dir: installed.natives_dir,
        client_jar: installed.client_jar,
        log_config: installed.log_config,
        resolution: None,
        max_memory_mb: 2048,
    };
    let arguments = launch_arguments(&installed.version, installed.platform, &options)?;
    for argument in arguments.without_player() {
        println!("{argument}");
    }
    Ok(())
}
