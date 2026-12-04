// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! A thin command line over `obscure-core`, for testing.

#![forbid(unsafe_code)]

use std::path::Path;
use std::process::ExitCode;

use obscure_core::Result;
use obscure_core::hash::{Algorithm, hash_file};

const USAGE: &str = "usage: obscure-cli hash <file>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    let result = match args[..] {
        ["hash", file] => hash(Path::new(file)),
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
