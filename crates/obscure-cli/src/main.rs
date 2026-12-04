// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! A thin command line over `obscure-core`, for testing.

#![forbid(unsafe_code)]

use std::path::Path;
use std::process::ExitCode;

use obscure_core::Result;
use obscure_core::hash::{Algorithm, hash_file};
use obscure_core::net::{Client, Download, Profile};

const USAGE: &str = "usage:
  obscure-cli hash <file>
  obscure-cli download <url> <file> <sha1 or sha512>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    let result = match args[..] {
        ["hash", file] => hash(Path::new(file)),
        ["download", url, file, hash] => download(url, Path::new(file), hash),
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
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(
        Client::new()?.download_all(Profile::Default, vec![file], |progress| {
            eprintln!("{} bytes", progress.bytes);
        }),
    )
}
