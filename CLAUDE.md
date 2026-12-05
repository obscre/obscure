# Obscure

A lightweight, fully native Rust Minecraft: Java Edition launcher.
Look from OneClient, features from the Modrinth App, lightness in the spirit of Prism Launcher.
Full spec: `docs/SPEC.md`. If this file and the spec disagree, ask before proceeding.

## Non-negotiable principles

1. **No telemetry.** No analytics, no usage statistics, no crash or error reporting services, no install or device IDs. Crashes go to local log files only.
2. **No ads.** No advertising, sponsored content, promotions, or affiliate links.
3. **No Obscure account.** The only login is Microsoft, required to launch the game. No offline accounts.
4. **No webview.** Native Rust UI only. Do not add `tauri`, `wry`, or any webview dependency.
5. **Zero bloat.** If a feature is not needed to install, configure, or launch Minecraft, do not build it. Do not add features that are not in the spec without asking.
6. **Nothing runs when idle.** No polling, no background network calls. When the launcher is open and doing nothing, CPU and network usage should be near zero.

## Network allowlist

Obscure may only contact these, and only when the user triggers it or when needed to play:

- Microsoft, Xbox, and Minecraft Services (sign-in, skins, capes)
- Mojang version manifest and CDN (game files, libraries, assets)
- Modrinth public API (browse and download content)
- Mojang's Java runtimes (only if a runtime is missing), from `launchermeta.mojang.com`, `piston-meta.mojang.com`, and `piston-data.mojang.com`. Do not use Adoptium or GitHub for Java.
- Official mod loader servers: Fabric, Quilt, Forge, NeoForge
- The project release page (manual update check by default)
- `github.com`, `release-assets.githubusercontent.com` (GitHub's download redirect), `raw.githubusercontent.com`, and `gitlab.com`, only during a modpack install the user started

Any new endpoint requires explicit approval and an update to `docs/SPEC.md` and the README.
The Modrinth API User-Agent is generic: app name and version only, nothing per-user.

- **Modpack installs:** before installing, show the user which hosts the pack will contact. Verify every file against the hashes in the `.mrpack`. Pack files may come only from `cdn.modrinth.com` and the four hosts above. Block every other host.
- **Images in mod descriptions:** load only from `cdn.modrinth.com`. Everything else shows a placeholder.
- **Player heads:** draw them from the skin texture.
- **Banned hosts:** `mc-heads.net`, `api.mcsrvstat.us`, `launcher-meta.modrinth.com`, `api.azul.com`, and any Sentry, Intercom, or Stripe host.

## Architecture

- Cargo workspace.
  - `obscure-core`: auth, manifests, downloads, Java management, mod loaders, launch command, Modrinth client, instances, task queue.
  - `obscure-cli`: thin CLI over the core, used for testing before any UI exists.
  - UI crate: added later, when asked. It uses **Freya**, pinned to exactly `=0.5.4` with the `engine` feature (see `docs/SPIKE.md`). Do not add Freya or any other UI dependency to `Cargo.toml` before then. Slint and iced are not used.
  - Modals use real backdrop blur.
- `obscure-core` must never depend on any UI crate or UI toolkit.
- Long operations (installs, updates, duplication, downloads) are tasks in one queue with ID, type, name, state, progress, and timestamp. UI progress updates are throttled to about 10 per second.

## Platforms

Obscure supports Windows, macOS, and Linux, each on x86_64 and aarch64, except that Minecraft cannot be installed on aarch64 Linux for now: Mojang ships no ARM Linux build of LWJGL, the game's native library. Every piece of code must still build and pass its tests on all six.

- Never rely on path case, and use only portable path handling. Test case-insensitive name collisions where they can happen.
- Test platform-specific rules for natives and Java for every operating system and CPU, not only the one running the tests.
- `cargo deny check` must cover all six targets.
- CI runs fmt, clippy, test, and deny on all three systems. No workflow step may send project, user, or token data anywhere. Steps may download dependencies and packages.

## Memory rules

- Target: stay near OneClient's footprint, roughly 40 to 60 MB. The Freya spike measured about 36 MB idle and about 69 MB after scrolling a full screenshots grid.
- Virtualize long lists. Never hold full-size images in memory: use cached thumbnails (about 400 px) for visible items only.
- Build modals, the skin preview, and the task panel when opened. Free them when closed.
- One shared `reqwest` client with `rustls`. Keep Tokio worker threads low.

## Reference repos and licensing

Obscure is **GPL-3.0-only** and open source. Reference code lives **outside this repo** (or in a gitignored `reference/` folder):

- OneClient: `Polyfrost/OneLauncher` (GPL-3.0). Source for the look and for launcher logic.
- Modrinth App: `modrinth/code` (GPL-3.0 for the app; **check each package's own LICENSE**). Source for features and Rust backend logic.

Rules when using them:

- Read them freely. Copy code only deliberately, and keep the original copyright and license headers on copied files.
- Record every copied file or module in `ATTRIBUTION.md` with its source repo, path, and license.
- When copying, strip analytics, crash reporting, ads, accounts, and anything tied to Tauri.
- Never copy branding: names, logos, icons, mascot art, or preset names. Modrinth's branding is all rights reserved.
- Do not copy from Modrinth's `apps/labrinth`, `apps/frontend`, or unlicensed crates (listed in `docs/AUDIT.md`).
- Do not reuse any font, icon, or image from the reference repos unless its license is verified as GPL-compatible and recorded in ATTRIBUTION.md. The pixel fonts in both repos currently fail this check, so use a new OFL pixel font and new icons.
- Do not reuse Modrinth's Microsoft client ID.
- The Vue/web UI in those repos is a design reference only. Rewrite it natively; do not translate it line by line.

## Commands

```
cargo build --workspace
cargo test --workspace
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check
cargo audit
```

Run `fmt`, `clippy`, `test`, and `cargo deny check` before saying a task is done. `cargo deny check` must pass: it bans analytics, crash-reporting, and webview crates (see `deny.toml`).

## Working style

- Start each task by stating the plan briefly, then make small, reviewable changes.
- Do not add a dependency without saying why. Prefer fewer, smaller dependencies.
- If something is ambiguous or touches a principle above, ask instead of guessing.
- Never add `Co-Authored-By`, "Generated with", or `Claude-Session` lines to a commit message.
- Never log usernames, tokens, full error responses, or other personal data such as paths containing usernames.
