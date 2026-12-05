// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! Builds the arguments that start Minecraft.

mod arguments;
pub(crate) mod rules;
mod version;

pub use arguments::{Account, LaunchArguments, LaunchOptions, launch_arguments};
pub use rules::{Arch, Os, Platform};
pub(crate) use version::LoaderPatch;
pub use version::Version;
