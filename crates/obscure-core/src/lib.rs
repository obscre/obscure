// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! The launcher's core. It never depends on a UI toolkit.

#![forbid(unsafe_code)]

pub mod archive;
pub mod auth;
pub mod clock;
pub mod content;
mod error;
pub mod file;
pub mod hash;
pub mod install;
pub mod instance;
pub mod launch;
pub mod loader;
pub mod modrinth;
pub mod net;
pub mod path;
#[cfg(test)]
mod real_tests;
pub mod task;
#[cfg(test)]
mod testing;

pub use error::{Error, Result};
