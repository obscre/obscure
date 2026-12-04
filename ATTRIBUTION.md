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
