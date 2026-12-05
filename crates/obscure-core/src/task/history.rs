// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Obscure contributors

//! The file that keeps finished tasks between runs.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{MAX_HISTORY, TaskInfo};
use crate::Result;
use crate::file::write_atomic;

const SCHEMA: u32 = 1;

#[derive(Serialize, Deserialize)]
struct History {
    schema: u32,
    tasks: Vec<TaskInfo>,
}

/// A missing, damaged, or newer file gives an empty history: it is only a
/// convenience, and is replaced when the next task finishes.
pub(super) fn load(path: &Path) -> Vec<TaskInfo> {
    let history = fs::read(path).ok();
    let history = history.and_then(|json| serde_json::from_slice::<History>(&json).ok());
    let Some(History {
        schema: SCHEMA,
        tasks,
    }) = history
    else {
        return Vec::new();
    };
    let mut tasks: Vec<_> = tasks
        .into_iter()
        .filter(|task| task.state.is_finished())
        .collect();
    tasks.drain(..tasks.len().saturating_sub(MAX_HISTORY));
    tasks
}

pub(super) fn save(path: &Path, tasks: &[TaskInfo]) -> Result<()> {
    let tasks = tasks.to_vec();
    let json = serde_json::to_vec_pretty(&History {
        schema: SCHEMA,
        tasks,
    })?;
    write_atomic(path, &json)
}
