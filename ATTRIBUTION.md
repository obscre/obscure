# Attribution

Obscure is licensed under GPL-3.0-only. This file lists every file or function adapted from another project.

## OneLauncher

- Source: <https://github.com/Polyfrost/OneLauncher>
- License: GPL-3.0-only (the same text as [LICENSE](LICENSE))
- Copyright: `Copyright (C) 2023~CURRENT  Polyfrost and Contributors`

| Obscure file | Adapted from | Commit | What was adapted |
|---|---|---|---|
| `crates/obscure-core/src/hash.rs` | `packages/polyio/src/hash.rs` | `54c013f995e5b0bcad392789d17b8754576690fa` | Checksum types, streaming hasher, file hashing |
| `crates/obscure-core/src/file.rs` | `packages/polyio/src/file.rs` | `54c013f995e5b0bcad392789d17b8754576690fa` | Atomic writes through a temporary file in the same folder |
| `crates/obscure-core/src/archive.rs` | `packages/polyio/src/archive.rs` | `54c013f995e5b0bcad392789d17b8754576690fa` | Filtered zip extraction with a size limit |
| `crates/obscure-core/src/net/client.rs` | `packages/oneclient_net/src/service.rs` | `54c013f995e5b0bcad392789d17b8754576690fa` | Client setup, parallel request limit, `Retry-After` handling |
| `crates/obscure-core/src/net/download.rs` | `packages/oneclient_net/src/download.rs` | `54c013f995e5b0bcad392789d17b8754576690fa` | Verified downloads and the rules for retrying them |
| `crates/obscure-core/src/launch/arguments.rs` | `packages/oneclient_mc/src/arguments.rs` | `54c013f995e5b0bcad392789d17b8754576690fa` | Building the classpath, JVM arguments, and game arguments |
| `crates/obscure-core/src/install/java.rs` | `packages/oneclient_java/src/vendors/mojang.rs` | `54c013f995e5b0bcad392789d17b8754576690fa` | Reading Mojang's list of Java runtimes and their files |
| `crates/obscure-core/src/auth/flow.rs` | `packages/oneclient_auth/src/msa.rs`, `error.rs` | `54c013f995e5b0bcad392789d17b8754576690fa` | The device code polling loop, the Xbox Live, XSTS, and Minecraft request shapes, the refresh errors that mean signing in again, and the table of Xbox error codes. The browser flow, offline accounts, username logging, logging of full answers, and Sentry were left out. |
| `crates/obscure-core/src/modrinth/api.rs` | `packages/oneclient_content/src/packages/provider/modrinth.rs` | `54c013f995e5b0bcad392789d17b8754576690fa` | Search facets and the shapes of Modrinth's search, project, and version answers. The API key option and all tracking were left out. |

## Design references (no code copied)

These shaped Obscure's design. No code was copied from them, so their files carry no notice.

| Obscure file | Reference | Project and license | What was used |
|---|---|---|---|
| `crates/obscure-core/src/task/mod.rs` | `packages/app-lib/src/install/model.rs`, `control.rs` | Modrinth App (`modrinth/code`), GPL-3.0-only | The task model: an ID, a state, progress, and an error message for each job, and cancelling |
| `crates/obscure-core/src/auth/mod.rs` | `packages/oneclient_auth/src/service.rs`, `store.rs` | OneLauncher (`Polyfrost/OneLauncher`, commit `54c013f995e5b0bcad392789d17b8754576690fa`), GPL-3.0-only | One renewal at a time per account, because Microsoft replaces the refresh token on every use; keeping an account listed when its sign-in must be renewed |
| `crates/obscure-core/src/task/mod.rs` | `packages/oneclient_events/src/progress.rs` | OneLauncher (`Polyfrost/OneLauncher`, commit `54c013f995e5b0bcad392789d17b8754576690fa`), GPL-3.0-only | Ending a task automatically when its work stops unexpectedly |
