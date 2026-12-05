# Obscure: Project Spec

A lightweight, fully native Rust Minecraft launcher with OneClient's look, Modrinth's features, and Prism-level lightness. Status as of December 3, 2026: concept and design settled, nothing built yet.

## Principles

1. **Zero bloat.** If a feature is not needed to install, configure, or launch Minecraft, it is cut.
2. **No telemetry.** Obscure never collects, sends, or stores analytics about its users.
3. **No ads.** No advertising, sponsored content, or promotional placements, in any form.
4. **No Obscure account.** Nothing to sign up for. The only login is Microsoft, which is required to launch the game. There are no offline accounts.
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
- Usernames, tokens, or full error responses in log files.

### What Obscure does connect to

Every network call is either needed to play or started by the user. The complete list is published in the README and kept current.

| Purpose | Endpoint type | When |
|---|---|---|
| Microsoft, Xbox, and Minecraft sign-in | Microsoft and Mojang auth services | When the user signs in or refreshes a session |
| Game versions, libraries, and assets | Mojang's version manifest and CDN, including `launcher.mojang.com` for older versions | When installing or launching an instance |
| Skins and capes | Mojang's Minecraft Services API | When the user opens the skin selector or saves a skin |
| Mod and modpack browsing and downloads | Modrinth's public API | When the user browses or installs content |
| Java runtimes | Mojang's Java runtimes, from `launchermeta.mojang.com`, `piston-meta.mojang.com`, and `piston-data.mojang.com` | Only if the instance needs a runtime that is not installed |
| Mod loaders | Official Fabric, Quilt, Forge, or NeoForge servers | When the user installs a loader |
| Modpack files hosted outside Modrinth | `github.com`, `release-assets.githubusercontent.com` (GitHub's download redirect), `raw.githubusercontent.com`, and `gitlab.com` | Only during a modpack install the user started |
| Launcher updates | The project's release page | Manual check by default |

Notes on this table:

- The exact host list is enforced in code, in `crates/obscure-core/src/net/policy.rs`, and it applies to every redirect too.
- Modrinth's API terms ask apps to send a User-Agent that identifies them. Obscure sends a fixed, generic one (app name and version only), with no per-user value.
- Anything that contacts a third party, such as the update check, is either user-initiated or clearly disclosed and off until the user turns it on.
- Before installing a modpack, Obscure shows which hosts it will contact. Every file is verified against the hashes in the `.mrpack`, and pack files may come only from `cdn.modrinth.com` and the four hosts above. Every other host is blocked.
- Images in mod descriptions load only from `cdn.modrinth.com`. Everything else shows a placeholder.
- Player heads are drawn from the skin texture, not fetched from a service.
- These hosts are banned: `mc-heads.net`, `api.mcsrvstat.us`, `launcher-meta.modrinth.com`, `api.azul.com`, and any Sentry, Intercom, or Stripe host.
- On `api.modrinth.com`, only the API paths Obscure uses are allowed, checked after `..` and `%2e` segments are resolved. Every other path is refused, including after a redirect. This keeps Modrinth's analytics, surveys, announcements, and friends services out by construction.
- Fabric and Quilt loader profiles, and the Maven `.sha512` files used for libraries the profile gives no hash for, are fetched over HTTPS from the official meta and Maven hosts only. A profile is refused, before anything downloads, if it names a library on any other host, adds game arguments, or adds a JVM argument outside a short allowlist (see decision 16).
- The mod update check sends the SHA-1 hashes of mod files, with the instance's loader and Minecraft version. By default these are only files Obscure installed from Modrinth that have not changed since. The README shows the exact request.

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
- **UI toolkit: Freya**, pinned to exactly `=0.5.4` (the version OneLauncher uses) with the `engine` feature. Slint and iced are not used. The spike results are in `docs/SPIKE.md`. Freya is added to `Cargo.toml` only when the UI crate is created.
- **Sign-in and tokens (decided):** Microsoft's device code sign-in, with Obscure's own client ID `ba1e93e6-1db4-40c3-a43a-2b38ed56f1a3` (a public client, no secret). Only the Microsoft refresh token is saved, in the OS keychain: Credential Manager on Windows, the login keychain on macOS, and the Secret Service (through libdbus) on Linux. Access tokens stay in memory.
  - Obscure never falls back to a file by itself. When no keychain works, sign-in reports that the token could not be stored, and the token goes into a file only the user may read (mode 0600 on Unix, the profile folder's permissions on Windows) only if the player agrees. Otherwise the sign-in lasts until Obscure closes.
  - Tokens over 2560 bytes, the Windows Credential Manager limit, are refused by the keychain on every system, never cut short.
  - If Microsoft's new refresh token cannot be saved, the session keeps working for that run, and the player is warned to sign in again next time.
- **Java version:** Obscure uses the version Mojang lists for each Minecraft version. Minecraft 1.6.1 to 1.6.4 and some old snapshots list none, so Obscure uses Java 8 for them.
- **Sources:**
  - **OneClient** for the look (GPL-3.0, Rust backend, repository named OneLauncher).
  - **Modrinth App** for features and its Rust backend (GPL-3.0, Tauri and Vue, so the Vue UI is a design reference, not reusable code).
  - **Prism Launcher** as a model for lightness only. It is native C++, so there is no code to reuse.

## Platforms

Obscure supports Windows, macOS, and Linux, each on x86_64 and aarch64, except that Minecraft cannot be installed on aarch64 Linux for now: Mojang ships no ARM Linux build of LWJGL, the game's native library. Every piece of code must still build and pass its tests on all six.

- Code never relies on path case and uses only portable path handling. Case-insensitive name collisions are tested where they can happen.
- Platform-specific rules for natives and Java are tested for every operating system and CPU.
- `cargo deny check` covers all six targets.
- GitHub Actions runs fmt, clippy, test, and deny on all three systems. No workflow step sends project, user, or token data anywhere. Steps may download dependencies and packages.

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

- **Target:** stay near OneClient's footprint, roughly 40 to 60 MB. The Freya spike measured about 36 MB idle and about 69 MB after scrolling a full screenshots grid (Private Working Set).
- Task Manager figures for Tauri apps are misleading, because the UI runs in separate webview processes. Compare the whole process tree by Private Working Set.
- Screenshots use small cached thumbnails (about 400 px) loaded only for visible items. Full-size images are never held in memory.
- Lists are virtualized.
- Modals, the skin preview, and the task panel are built when opened and freed when closed.
- No polling. When idle, Obscure does nothing.
- Keep Tokio's worker thread count low, and use a single shared `reqwest` client with `rustls`.

## Legal

- OneClient and the Modrinth App are both GPL-3.0, so **Obscure is GPL-3.0-only and open source.** Keep copyright and attribution notices on any copied code.
- Check each package's own LICENSE before copying from it. Some parts of the Modrinth repository carry different licenses. Nothing is copied from `apps/labrinth`, `apps/frontend`, or the unlicensed Modrinth crates listed in `docs/AUDIT.md`.
- Remove all third-party names, logos, and artwork. Modrinth's branding is all rights reserved, and OneClient's name and presets are theirs.
- Do not reuse any font, icon, or image from the reference repos unless its license is verified as GPL-compatible and recorded in ATTRIBUTION.md. The pixel fonts in both repos currently fail this check, so use a new OFL pixel font and new icons.
- Obscure needs its own Azure app registration for Microsoft sign-in, and Mojang approves new apps. Do not reuse another launcher's client ID, including the one in Modrinth's code. Apply early.

## Open decisions

1. **UI toolkit (resolved):** Freya `=0.5.4`. Slint and iced are not used.
2. **Core audit:** check how cleanly OneClient's and Modrinth's Rust cores separate from Tauri, and find accounts, ads, analytics, and crash reporting to remove.
3. **3D skin preview:** a wgpu model, or a flat front and back preview first.
4. **Modal blur (resolved):** real backdrop blur, which worked in the Freya spike.
5. **Failed-task badge:** quiet by default, or a badge on the download icon.
6. **Update checks:** manual only, or an opt-in automatic check.
7. **Java source (resolved):** Mojang's own Java runtimes. Adoptium and GitHub are not used for Java.
8. **Java gaps:** Mojang's runtimes do not cover every system.
   - ARM Linux has no Mojang runtime. See decision 14.
   - Apple Silicon and ARM Windows need the Intel runtime under emulation for Minecraft 1.18.2 and older, and for a few later test versions without ARM natives.
   - 32-bit systems stop at Minecraft 1.20.4 on Windows and 1.16.5 on Linux.
9. **Memory outliers:** one of six Freya spike runs used far more memory than the others (up to about 109 MB), and the cause is unknown. Investigate once the real UI exists.
10. **Freya on macOS and Linux:** verify its behavior and memory there, including Wayland and X11, once the real UI exists. The spike measured Windows only.
11. **Release packaging and signing:** decide how to package and sign releases on each platform.
   - On macOS, the keychain lets only the app that saved an item read it without asking. An unsigned build counts as a new app after every update, so macOS will ask the player to allow access to the saved sign-in again. Signing releases avoids that.
12. **Non-ASCII folders on Windows:** Java could not load files from a folder whose name uses characters outside the system's language, such as a Japanese username on an English system. Java 8 and Java 25 both failed, so this affects where game files can be stored. Characters inside the system's code page, such as "café" on an English system, worked.
   - For now, Obscure refuses game and instance folders with any non-ASCII character on Windows, with a clear error. This is stricter than needed, but exact without unsafe code.
   - The default data folder must not depend on a non-ASCII username: when the user folder's path is not ASCII, the default must be somewhere else. Decide where with the UI.
   - A proper check against the system code page is a later option.
13. **Long classpaths:** above 24,000 characters on Windows, Obscure passes the classpath in the `CLASSPATH` variable instead of `-cp`. This was measured on Windows only. Verify Forge and NeoForge launches with it when mod loaders are added.
14. **Minecraft on ARM Linux:** unsupported for now. Mojang ships neither a Java runtime nor LWJGL for it, in any version, so installing stops with a clear error. Supporting it would need LWJGL from a host that is not on the network allowlist.
15. **Refreshing Java runtimes:** Obscure keeps the runtime it first installed, so it misses Mojang's later security updates. Decide when to look for a newer one, without any background network calls.
16. **JVM arguments from modpacks and loaders:** JVM arguments that come from a modpack must never be applied silently. Decide how the user reviews and accepts them when modpack installs are added.
   - Fabric and Quilt profiles already follow a strict rule: only the JVM arguments that real profiles contain are accepted (`-XX:+UnlockDiagnosticVMOptions`, `-XX:-UseBASE64Intrinsics`, and `-DFabricMcEmu= net.minecraft.client.main.Main `). Anything else refuses the profile. `-javaagent`, `-agentpath`, `-agentlib`, and `-Xbootclasspath` are always refused, whatever their case. Extend the list only when a real profile needs it, and use the same review for Forge and NeoForge.
17. **Unused loader libraries:** loader profiles and libraries are shared between instances and kept when no instance uses them any more. Decide when and how to clean them up, without scanning in the background.
18. **Next content types:** resource packs and shaders are the next content types after mods. They need their own folders, file rules, and update checks.
19. **Duplicate mods from dependencies (known limit):** a mod added by hand has no Modrinth record, so a dependency install cannot tell that it is already there and may install a second copy. Decide whether to identify hand-added mods, for example by their hash, before installing dependencies.
20. **Browser sign-in:** add Microsoft's browser sign-in (authorization code with PKCE and a loopback redirect) next to the device code. It needs no new host, since the page opens in the player's browser. Decide whether the UI offers both at once.
21. **Two Obscure processes and one refresh token (known limit):** Microsoft replaces the refresh token on every renewal. Renewals are serialized within one process, but two processes renewing the same account at once, for example the launcher and the CLI, can each use the same token, and the loser's saved token may stop working, so that account must sign in again. Decide whether to lock across processes.

## Suggested build order

1. `obscure-core` with a CLI: auth, manifests, downloads, and launch.
2. Modrinth API client and instance management.
3. Task queue.
4. UI shell: navigation, instance list, and the content table.
5. Modals: instance configuration and settings.
6. Skin and cape selector, then the screenshots view.
7. Polish: theming with both logo variants, animation, and memory tuning.
8. Release checks: network audit, idle test, and licensing review.
