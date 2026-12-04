# Obscure

A lightweight, fully native Rust Minecraft: Java Edition launcher.
Look from OneClient, features from the Modrinth App, lightness in the spirit of Prism Launcher.
Full spec: `docs/SPEC.md`. If this file and the spec disagree, ask before proceeding.

## Non-negotiable principles

1. **No telemetry.** No analytics, no usage statistics, no crash or error reporting services, no install or device IDs. Crashes go to local log files only.
2. **No ads.** No advertising, sponsored content, promotions, or affiliate links.
3. **No Obscure account.** The only login is Microsoft, required to launch the game.
4. **No webview.** Native Rust UI only. Do not add `tauri`, `wry`, or any webview dependency.
5. **Zero bloat.** If a feature is not needed to install, configure, or launch Minecraft, do not build it. Do not add features that are not in the spec without asking.
6. **Nothing runs when idle.** No polling, no background network calls. When the launcher is open and doing nothing, CPU and network usage should be near zero.

## Network allowlist

Obscure may only contact these, and only when the user triggers it or when needed to play:

- Microsoft, Xbox, and Minecraft Services (sign-in, skins, capes)
- Mojang version manifest and CDN (game files, libraries, assets)
- Modrinth public API (browse and download content)
- A public Java distribution such as Adoptium (only if a runtime is missing)
- Official mod loader servers: Fabric, Quilt, Forge, NeoForge
- The project release page (manual update check by default)

Any new endpoint requires explicit approval and an update to `docs/SPEC.md` and the README.
The Modrinth API User-Agent is generic: app name and version only, nothing per-user.

## Architecture

- Cargo workspace.
  - `obscure-core`: auth, manifests, downloads, Java management, mod loaders, launch command, Modrinth client, instances, task queue.
  - `obscure-cli`: thin CLI over the core, used for testing before any UI exists.
  - UI crate: added later. The toolkit (Slint or iced) is **undecided**, so do not pick one without being asked.
- `obscure-core` must never depend on any UI crate or UI toolkit.
- Long operations (installs, updates, duplication, downloads) are tasks in one queue with ID, type, name, state, progress, and timestamp. UI progress updates are throttled to about 10 per second.

## Memory rules

- Virtualize long lists. Never hold full-size images in memory: use cached thumbnails (about 400 px) for visible items only.
- Build modals, the skin preview, and the task panel when opened. Free them when closed.
- One shared `reqwest` client with `rustls`. Keep Tokio worker threads low.

## Reference repos and licensing

Obscure is **GPL-3.0** and open source. Reference code lives **outside this repo** (or in a gitignored `reference/` folder):

- OneClient: `Polyfrost/OneLauncher` (GPL-3.0). Source for the look and for launcher logic.
- Modrinth App: `modrinth/code` (GPL-3.0 for the app; **check each package's own LICENSE**). Source for features and Rust backend logic.

Rules when using them:

- Read them freely. Copy code only deliberately, and keep the original copyright and license headers on copied files.
- Record every copied file or module in `ATTRIBUTION.md` with its source repo, path, and license.
- When copying, strip analytics, crash reporting, ads, accounts, and anything tied to Tauri.
- Never copy branding: names, logos, icons, mascot art, or preset names. Modrinth's branding is all rights reserved.
- Do not reuse fonts or assets without checking their license first.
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
- Never add logging that records personal data (account names, tokens, paths containing usernames) to logs a user might share. Redact tokens always.
