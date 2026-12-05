// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! All network access. Nothing else in the launcher may open a connection.

mod client;
mod download;
mod policy;

pub use client::Client;
pub(crate) use client::{Exchange, MAX_RETRY_AFTER};
pub use download::{Download, Progress};
pub use policy::Profile;
pub(crate) use policy::is_modrinth_id;
