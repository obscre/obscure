// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! A thin command line over `obscure-core`, for testing.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf, absolute};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use obscure_core::Result;
use obscure_core::auth::{self, AccountSummary, Accounts, Cancel, Endpoints, Saved, Storage};
use obscure_core::clock::SystemClock;
use obscure_core::content::{self, Origin};
use obscure_core::hash::{Algorithm, hash_file};
use obscure_core::install::{self, Installed};
use obscure_core::instance::{InstanceId, Instances};
use obscure_core::launch::{Account, LaunchOptions, Platform, Version, launch_arguments};
use obscure_core::loader::{self, Loader, LoaderKind};
use obscure_core::modrinth::{Modrinth, Search, Target};
use obscure_core::net::{Client, Download, Profile, Progress};
use obscure_core::task::{Job, Jobs, Queue, TaskInfo, TaskState};

const USAGE: &str = "usage:
  obscure-cli hash <file>
  obscure-cli download <url> <file> <sha1 or sha512>
  obscure-cli args <version.json>
  obscure-cli install <version> <folder>
  obscure-cli instances <folder> list
  obscure-cli instances <folder> create <name> <version>
  obscure-cli instances <folder> rename <id> <name>
  obscure-cli instances <folder> delete <id>
  obscure-cli instances <folder> duplicate <id> <name> [<game folder>]
  obscure-cli instances <folder> install <id> <game folder>
  obscure-cli instances <folder> set-loader <id> <fabric|quilt|none> [<loader version>]
  obscure-cli instances <folder> mods <id> list
  obscure-cli instances <folder> mods <id> add <project> <game folder>
  obscure-cli instances <folder> mods <id> updates [all]
  obscure-cli instances <folder> mods <id> update <game folder> [all]
  obscure-cli instances <folder> mods <id> <enable|disable|remove> <file>
  obscure-cli modrinth search <query> [<minecraft version> [<loader>]]
  obscure-cli loaders <fabric|quilt> <minecraft version>
  obscure-cli accounts <folder> login
  obscure-cli accounts <folder> list
  obscure-cli accounts <folder> remove <id>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    let result = match args[..] {
        ["hash", file] => hash(Path::new(file)),
        ["download", url, file, hash] => download(url, Path::new(file), hash),
        ["args", file] => args_of(Path::new(file)),
        ["install", version, folder] => install(version, Path::new(folder)),
        ["instances", folder, ref command @ ..] => instances(Path::new(folder), command),
        ["modrinth", "search", query, ref filters @ ..] => search(query, filters),
        ["loaders", kind, minecraft] => loaders(kind, minecraft),
        ["accounts", folder, ref command @ ..] => accounts(Path::new(folder), command),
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
        None,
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

fn instances(folder: &Path, command: &[&str]) -> Result<()> {
    let clock = Arc::new(SystemClock);
    let instances = Instances::open(folder, Platform::current().os, clock.clone())?;
    match *command {
        ["list"] => {
            for entry in instances.list()? {
                match entry {
                    Ok(instance) => {
                        let settings = &instance.settings;
                        println!(
                            "{}  {}  ({})",
                            settings.id, settings.name, settings.minecraft
                        );
                    }
                    Err(unreadable) => {
                        println!("{}  unreadable: {}", unreadable.id, unreadable.error)
                    }
                }
            }
        }
        ["create", name, version] => println!("{}", instances.create(name, version)?.id()),
        ["rename", id, name] => drop(instances.rename(&id.parse()?, name)?),
        ["delete", id] => instances.delete(&id.parse()?)?,
        ["duplicate", id, name] => {
            let no = AtomicBool::new(false);
            println!(
                "{}",
                instances.duplicate(&id.parse()?, name, &no, |_| {})?.id()
            );
        }
        ["duplicate", id, name, game] => run_task(
            instances,
            game,
            Job::Duplicate {
                source: id.parse()?,
                name: (*name).to_owned(),
            },
        )?,
        ["install", id, game] => run_task(
            instances,
            game,
            Job::Install {
                instance: id.parse::<InstanceId>()?,
            },
        )?,
        ["set-loader", id, "none"] => show_conflicts(instances.set_loader(&id.parse()?, None)?.1),
        ["set-loader", id, kind, version] => {
            let loader = Loader {
                kind: kind.parse()?,
                version: (*version).to_owned(),
            };
            show_conflicts(instances.set_loader(&id.parse()?, Some(loader))?.1);
        }
        ["mods", id, ref command @ ..] => mods(instances, &id.parse()?, command)?,
        _ => eprintln!("{USAGE}"),
    }
    Ok(())
}

fn show_conflicts(conflicts: Vec<content::Conflict>) {
    for conflict in conflicts {
        println!(
            "will not load: {}  ({:?})",
            conflict.file_name, conflict.reason
        );
    }
}

fn modrinth() -> Result<Modrinth> {
    Ok(Modrinth::new(Client::new()?, Arc::new(SystemClock)))
}

fn mods(instances: Instances, id: &InstanceId, command: &[&str]) -> Result<()> {
    let instance = instances.load(id)?;
    match *command {
        ["list"] => {
            for installed in content::list(&instance)? {
                let origin = match &installed.origin {
                    Origin::Modrinth(record) => {
                        format!("{} {}", record.title, record.version_number)
                    }
                    Origin::Changed(record) => format!("{} (changed)", record.title),
                    Origin::Hand => "added by hand".to_owned(),
                };
                let state = if installed.enabled { "on " } else { "off" };
                println!("{state}  {}  {origin}", installed.file_name);
            }
        }
        ["add", project, game] => {
            let plan = run(modrinth()?.plan_install(&instance, project, None))?;
            for file in &plan.files {
                println!(
                    "install {} {} ({})",
                    file.title, file.version_number, file.file_name
                );
            }
            for suggestion in &plan.optional {
                println!("optional: {}", suggestion.title);
            }
            let job = Job::InstallMods {
                instance: id.clone(),
                target: plan.target,
                files: plan.files,
            };
            run_task(instances, game, job)?;
        }
        ["updates"] | ["updates", "all"] => {
            let updates = run(modrinth()?.check_updates(&instance, command.len() == 2))?;
            for update in updates {
                println!("{} -> {}", update.current, update.file.file_name);
            }
        }
        ["update", game] | ["update", game, "all"] => {
            let updates = run(modrinth()?.check_updates(&instance, command.len() == 3))?;
            if updates.is_empty() {
                println!("everything is up to date");
                return Ok(());
            }
            let job = Job::UpdateMods {
                instance: id.clone(),
                target: Target::of(&instance.settings)?,
                files: updates.into_iter().map(|update| update.file).collect(),
            };
            run_task(instances, game, job)?;
        }
        ["enable", file] => content::set_enabled(&instances, id, file, true)?,
        ["disable", file] => content::set_enabled(&instances, id, file, false)?,
        ["remove", file] => content::remove(&instances, id, file)?,
        _ => eprintln!("{USAGE}"),
    }
    Ok(())
}

fn search(query: &str, filters: &[&str]) -> Result<()> {
    let search = Search {
        query: query.to_owned(),
        project_type: Some("mod".to_owned()),
        game_version: filters.first().map(|version| (*version).to_owned()),
        loaders: filters
            .get(1)
            .map(|loader| (*loader).to_owned())
            .into_iter()
            .collect(),
        ..Search::default()
    };
    let page = run(modrinth()?.search(&search))?;
    for hit in page.hits {
        println!("{}  {}  {}", hit.project_id, hit.slug, hit.title);
    }
    println!("{} results", page.total_hits);
    Ok(())
}

fn loaders(kind: &str, minecraft: &str) -> Result<()> {
    let kind: LoaderKind = kind.parse()?;
    for version in run(loader::versions(&Client::new()?, kind, minecraft))? {
        let stable = if version.stable { "" } else { "  (unstable)" };
        println!("{}{stable}", version.version);
    }
    Ok(())
}

/// Runs one job through the task queue, showing what observers see.
fn run_task(instances: Instances, game: &str, job: Job) -> Result<()> {
    let jobs = Jobs::new(
        Client::new()?,
        Path::new(game),
        Platform::current(),
        instances.clone(),
    )?;
    let history = instances.root().join("tasks.json");
    run(async move {
        let observer = |info: &TaskInfo| match (info.state, info.progress) {
            (TaskState::Running, Some(p)) => {
                eprint!(
                    "\r{}/{} files, {} MB ",
                    p.files,
                    p.total_files,
                    p.bytes >> 20
                );
            }
            (state, _) => eprintln!(
                "\ntask {} {:?}: {state:?} {}",
                info.id.0,
                info.name,
                info.error.as_deref().unwrap_or("")
            ),
        };
        let queue = Queue::new(
            jobs,
            history,
            Arc::new(SystemClock),
            tokio::runtime::Handle::current(),
            observer,
        );
        queue.submit(job)?;
        queue.wait_idle().await;
        Ok(())
    })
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

/// Never prints a token: it only ever has the summary, the code, and errors,
/// none of which hold one.
fn accounts(folder: &Path, command: &[&str]) -> Result<()> {
    let keychain = auth::os_keychain().ok();
    let accounts = Accounts::open(
        folder,
        keychain,
        Client::new()?,
        Arc::new(SystemClock),
        Endpoints::official(),
    )?;
    match command {
        ["login"] => login(&accounts),
        ["list"] => {
            for account in accounts.list() {
                println!("{}", describe(&account));
            }
            Ok(())
        }
        ["remove", id] => run(accounts.remove(&id.parse()?)),
        _ => {
            eprintln!("{USAGE}");
            Ok(())
        }
    }
}

fn login(accounts: &Accounts) -> Result<()> {
    let code = run(accounts.begin_sign_in())?;
    println!(
        "Open {} and enter the code {}",
        code.verification_uri, code.user_code
    );
    println!("Never enter a code that someone else gave you.");
    let signed_in = run(accounts.finish_sign_in(&code, &Cancel::new()))?;
    println!("Signed in: {}", describe(&signed_in.account));
    if let Saved::StorageUnavailable(problem) = signed_in.saved {
        println!("The sign-in was not saved: {problem}.");
        println!("Keep it in a file that only your user account can read? [y/N]");
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if answer.trim().eq_ignore_ascii_case("y") {
            run(accounts.store_in_file(&signed_in.account.id))?;
            println!("Saved in a file.");
        } else {
            println!("Not saved: it lasts until this command ends.");
        }
    }
    Ok(())
}

fn describe(account: &AccountSummary) -> String {
    let storage = match account.storage {
        Storage::Keychain => "keychain",
        Storage::File => "file",
        Storage::ThisRunOnly => "not saved",
    };
    let mut line = format!(
        "{}  {}  {}  {storage}",
        account.id, account.name, account.uuid
    );
    if account.needs_sign_in {
        line += "  (sign in again)";
    }
    if account.selected {
        line += "  (selected)";
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The CLI prints only this line, the code and address, and error messages,
    /// which obscure-core's tests check hold no token.
    #[test]
    fn an_account_is_shown_without_any_token() {
        let account = AccountSummary {
            id: "abc123".parse().unwrap(),
            uuid: "0123456789abcdef0123456789abcdef".to_owned(),
            name: "Player_1".to_owned(),
            storage: Storage::Keychain,
            needs_sign_in: true,
            selected: true,
        };
        assert_eq!(
            describe(&account),
            "abc123  Player_1  0123456789abcdef0123456789abcdef  keychain  (sign in again)  (selected)"
        );
        assert_eq!(format!("{account:?}"), "AccountSummary { .. }");
    }
}
