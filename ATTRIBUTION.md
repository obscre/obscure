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
