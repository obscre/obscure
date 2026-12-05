// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! The launcher's core. It never depends on a UI toolkit.

#![forbid(unsafe_code)]

pub mod archive;
mod error;
pub mod file;
pub mod hash;
pub mod install;
pub mod launch;
pub mod net;
pub mod path;
#[cfg(test)]
mod testing;

pub use error::{Error, Result};
