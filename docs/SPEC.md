# Obscure: Project Spec

A lightweight, fully native Rust Minecraft launcher with OneClient's look, Modrinth's features, and Prism-level lightness. Status as of December 3, 2026: concept and design settled, nothing built yet.

## Principles

1. **Zero bloat.** If a feature is not needed to install, configure, or launch Minecraft, it is cut.
2. **No telemetry.** Obscure never collects, sends, or stores analytics about its users.
3. **No ads.** No advertising, sponsored content, or promotional placements, in any form.
4. **No Obscure account.** Nothing to sign up for. The only login is Microsoft, which is required to launch the game.
5. **Native and light.** No webview. Memory is spent only on what is on screen.

## Identity

- **Name:** Obscure (not "Obscure Client" or "Obscure Launcher").
- **Logo:** the offset-arc "O". Use the black version on light backgrounds and the white version on dark UI. Generate the full icon set (ICO, ICNS, and PNGs at 32, 128, 256, and 512 px) from the 2048 px source.

## No telemetry, no ads: requirements

This is a hard requirement, not a setting. Obscure ships without any code path that collects usage data, so there is nothing to switch off.

### What this rules out

- Analytics of any kind, including anonymous usage statistics.
- Crash or error reporting services. OneClient has an opt-out crash reporting toggle, and Obscure has no equivalent. Crashes are written to local log files only, and the user can choose to share them.
- Advertising, sponsored placements, and affiliate links. The Modrinth App shows ads to free users, and none of that code or its network calls is carried over.
- Unique install or device identifiers.
- Silent background network calls.

### What Obscure does connect to

Every network call is either needed to play or started by the user. The complete list is published in the README and kept current.

| Purpose | Endpoint type | When |
|---|---|---|
| Microsoft, Xbox, and Minecraft sign-in | Microsoft and Mojang auth services | When the user signs in or refreshes a session |
| Game versions, libraries, and assets | Mojang's version manifest and CDN | When installing or launching an instance |
| Skins and capes | Mojang's Minecraft Services API | When the user opens the skin selector or saves a skin |
| Mod and modpack browsing and downloads | Modrinth's public API | When the user browses or installs content |
| Java runtimes | A public Java distribution such as Adoptium | Only if the instance needs a runtime that is not installed |
| Mod loaders | Official Fabric, Quilt, Forge, or NeoForge servers | When the user installs a loader |
| Launcher updates | The project's release page | Manual check by default |

Two notes on this table:

- Modrinth's API terms ask apps to send a User-Agent that identifies them. Obscure sends a fixed, generic one (app name and version only), with no per-user value.
- Anything that contacts a third party, such as the update check, is either user-initiated or clearly disclosed and off until the user turns it on.

### How to keep it true

- **Dependency audit.** Before adopting any OneClient or Modrinth code, search for and remove analytics and crash-reporting crates and any ad or telemetry modules. Run `cargo tree` and `cargo deny` in CI to catch these from coming back.
- **Network audit.** Run the launcher behind a proxy or packet capture and check that it only contacts endpoints in the table above. Repeat before every release.
- **Idle test.** With the launcher open and nothing running, there should be no network traffic and near-zero CPU.
- **Policy in the repo.** State the no-telemetry and no-ads commitments in the README and the license notes, so contributors cannot add them quietly.

## Architecture

- **Fully native Rust, no webview.** A launcher is mostly networking and process management, so this is feasible.
- **Two layers:**
  - `obscure-core`: Microsoft auth, version manifests, downloads, Java management, mod loaders, launch command building, Modrinth API client, instance management, and a task queue.
  - A UI crate on top of it. The core stays UI-agnostic and is testable from a CLI first.
- **UI toolkit: undecided.** Slint is declarative and light. iced gives more control over custom rendering such as the 3D skin preview and background blur.
- **Sources:**
  - **OneClient** for the look (GPL-3.0, Rust backend, repository named OneLauncher).
  - **Modrinth App** for features and its Rust backend (GPL-3.0, Tauri and Vue, so the Vue UI is a design reference, not reusable code).
  - **Prism Launcher** as a model for lightness only. It is native C++, so there is no code to reuse.

## Features

| Area | Decision |
|---|---|
| Look and layout | OneClient style: pixel font, dark navy, blue accent, top navigation |
| Instance configuration | Modrinth's dense layout, shown as a blurred modal instead of a separate page |
| Content list | Modrinth's table: search, filters, enable toggle, update, delete |
| Skins and capes | Modrinth-style selector only: wide or slim arms, drop a skin texture, choose a cape |
| Screenshots | Modrinth's view across all instances, with copy, edit, delete, show folder, and show instance |
| Settings | Modrinth-style modal with sidebar categories, minus any account sections |
| Account menu | OneClient's head dropdown that opens settings, with Stats removed |
| Downloads | Modrinth-style task manager (download icon and dropdown), plus a running-instance status pill |

### Cut from the sources

- Cosmetics store, wardrobe, outfits, and cart (paid cosmetics).
- Friends system.
- Stats and playtime charts. Total hours stay in the instance header.
- Notification bell.
- Modrinth account sign-in and profile settings.
- Crash reporting, analytics, and ads.

## Task manager

- One task queue in `obscure-core`. Modpack installs, mod updates, instance duplication, Java downloads, and game downloads are all tasks.
- Each task has an ID, type, display name, icon, state (queued, running, done, failed), progress, and timestamp.
- Running tasks show live progress. Finished tasks stay in a short history (about the last 50) with per-item delete and Clear all.
- Progress updates reach the UI at about 10 per second, and the panel only redraws while it is open.
- Failed tasks show their error inside the panel. By default there is no badge on the download icon.

## Memory and performance

- Task Manager figures for Tauri apps are misleading, because the UI runs in separate webview processes. Compare the whole process tree by Private Working Set.
- Screenshots use small cached thumbnails (about 400 px) loaded only for visible items. Full-size images are never held in memory.
- Lists are virtualized.
- Modals, the skin preview, and the task panel are built when opened and freed when closed.
- No polling. When idle, Obscure does nothing.
- Keep Tokio's worker thread count low, and use a single shared `reqwest` client with `rustls`.

## Legal

- OneClient and the Modrinth App are both GPL-3.0, so **Obscure is GPL-3.0 and open source.** Keep copyright and attribution notices on any copied code.
- Check each package's own LICENSE before copying from it. Some parts of the Modrinth repository carry different licenses.
- Remove all third-party names, logos, and artwork. Modrinth's branding is all rights reserved, and OneClient's name and presets are theirs.
- Check the license of OneClient's pixel font before reusing it. Replace it if it is not compatible.
- Obscure needs its own Azure app registration for Microsoft sign-in, and Mojang approves new apps. Do not reuse another launcher's client ID. Apply early.

## Open decisions

1. **UI toolkit:** Slint or iced.
2. **Core audit:** check how cleanly OneClient's and Modrinth's Rust cores separate from Tauri, and find accounts, ads, analytics, and crash reporting to remove.
3. **3D skin preview:** a wgpu model, or a flat front and back preview first.
4. **Modal blur:** real backdrop blur, or a dimmed overlay as a fallback.
5. **Failed-task badge:** quiet by default, or a badge on the download icon.
6. **Update checks:** manual only, or an opt-in automatic check.

## Suggested build order

1. `obscure-core` with a CLI: auth, manifests, downloads, and launch.
2. Modrinth API client and instance management.
3. Task queue.
4. UI shell: navigation, instance list, and the content table.
5. Modals: instance configuration and settings.
6. Skin and cape selector, then the screenshots view.
7. Polish: theming with both logo variants, animation, and memory tuning.
8. Release checks: network audit, idle test, and licensing review.
