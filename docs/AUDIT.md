> Note: This is the original audit, kept as a record. Where it differs from CLAUDE.md or docs/SPEC.md (for example on Java sources and font reuse), those two files win.

# Reference repo audit

Audited on December 3, 2026, by reading source. Licenses of external crates (`interfrost`, `freya`, `plusrenderer`) were looked up on crates.io and GitHub. Nothing was built or run, and neither repo was modified.

| Repo | Commit |
|---|---|
| `Polyfrost/OneLauncher` (OneClient) | `54c013f9` |
| `modrinth/code` | `d0eb74ef` |

Paths in the OneLauncher section are relative to that repo, and likewise for Modrinth. "Not verified" marks anything the source alone could not settle.

## Summary

1. **OneClient no longer uses Tauri.** It is fully native Rust, with a UI built on [Freya](https://github.com/freya-rs/freya) (MIT, Skia-based). Its backend has no UI dependency. It is the better source for `obscure-core`.
2. **Modrinth's backend is one large crate.** Tauri is an optional feature there, so it can be left out. The real problem is a global `State` and SQLite database used almost everywhere, plus a build that needs Gradle.
3. **Several Modrinth crates have no license.** Do not copy from them (see [Modrinth licensing](#5-licensing-1)).
4. **Both apps report on users by default.** OneClient uses Sentry and keeps a connection open to its own servers. Modrinth uses its own analytics, Sentry, and ads. Two of Modrinth's reports do not check its telemetry setting.
5. **Both apps get mod loader data from their own servers.** Those servers are not on Obscure's allowlist. Forge and NeoForge support is therefore the largest piece of new work.
6. **The pixel font cannot be reused safely.** OneClient's has no license file, and Modrinth's is CC BY-SA 3.0.

### Decisions needed from you

| # | Question | Why it matters |
|---|---|---|
| 1 | May modpack installs download from `github.com`, `raw.githubusercontent.com`, and `gitlab.com`? | A `.mrpack` file can link to files outside Modrinth's CDN. OneClient allows these hosts when sharing instances, but I found no host check in either app's `.mrpack` import. Without them, some modpacks will not install fully. Obscure should block every other host. |
| 2 | Should images in mod descriptions load from any website? | Both apps allow it, which reveals the user's IP address to third parties. I suggest loading only from `cdn.modrinth.com`. |
| 3 | Should Freya join Slint and iced as a UI option? **Decided: yes.** The toolkit itself is still undecided. | OneClient's look already exists in it, so its components could be adapted. Its memory use was not measured. |
| 4 | Is Obscure `GPL-3.0-only`? | Code from both repos is GPL-3.0-only, so a build that includes it cannot be offered as "or later". |

---

# OneLauncher (OneClient)

## 1. Structure

All crates live in `packages/`. There are about 184,000 lines of Rust, of which about 116,000 are the UI.

| Crate | What it does |
|---|---|
| `oneclient_app` | Freya desktop UI, updater, translations |
| `oneclient_core` | Launching, crash diagnosis, settings, storage, importing from other launchers, Sentry |
| `oneclient_auth` | Microsoft, Xbox, and Minecraft sign-in, and the account store |
| `oneclient_mc` | Game manifests, downloads, natives, launch arguments, skins and capes |
| `oneclient_net` | HTTP client: retries, throttling, caching, verified downloads |
| `oneclient_java` | Finds, checks, and installs Java |
| `oneclient_content` | Modrinth and CurseForge clients, modpacks, Polyfrost bundles |
| `oneclient_cluster` | Instances ("clusters"), their settings, logs, worlds, screenshots |
| `oneclient_db` | SQLite access |
| `oneclient_events` | Event bus, progress, prompts |
| `oneclient_common` | Shared types, paths, constants |
| `polyio` | File, archive, and hashing helpers |
| `oneclient_polyplus` | Poly+ client: friends, chat, parties, cosmetics |
| `oneclient_discord` | Discord status |
| `oneclient_macro` | UI macros |

## 2. Tauri coupling

**None.** No Tauri or wry package appears in `Cargo.lock`. The only link is `cargo-packager`, a packaging tool derived from Tauri's bundler.

What limits reuse is coupling to Polyfrost's own services and database:

| Area | Where | Reusable on its own? |
|---|---|---|
| Auth | `oneclient_auth` | Yes. Needs `common`, `events`, `net`, `polyio`. |
| Downloads | `oneclient_net`, `oneclient_mc` | Yes. No database. |
| Java | `oneclient_java` | Yes. Storage is behind a trait. |
| Progress | `oneclient_events` | Yes, but it has no task history or queue. |
| Instances | `oneclient_cluster` | Partly. Needs SQLite. |
| Launching | `oneclient_core/src/game/launch.rs` | No. Tied to `LauncherState`, bundles, and Discord. |
| Mods and modpacks | `oneclient_content` | Partly. Needs SQLite and bundles. |

## 3. Telemetry, ads, and accounts

No advertising network was found. Everything below must be left out.

| What | Where |
|---|---|
| **Sentry crash reporting**, on by default | `packages/oneclient_core/src/reporting.rs`, `logger.rs`, `error.rs`, `settings/launcher.rs:139`; started in `packages/oneclient_app/src/main.rs:266`; address in `packages/oneclient_common/src/constants.rs:25` |
| Sentry packages | `Cargo.toml:43-52`, `packages/oneclient_core/Cargo.toml:45-46` |
| Sentry markers in log calls (`sentry = false`) | `packages/oneclient_auth/src/msa.rs:817`, `packages/oneclient_core/src/clusters/prepare.rs:98` |
| Sentry symbol upload in CI | `.github/workflows/oneclient_release.yml`, `oneclient_nightly.yml`, `.github/scripts/install-sentry-cli.sh` |
| **Poly+ account session**: signs in with the Minecraft account and pings every 30 seconds | `packages/oneclient_polyplus/` (all), started in `packages/oneclient_app/src/events.rs:594` |
| Poly+ cloud sync and sharing | `packages/oneclient_core/src/sync/`, `sharing/` |
| Paid cosmetics, wardrobe, friends, chat | `packages/oneclient_app/src/view/app/wardrobe/`, `components/lobby/`, `components/cosmetic_bundle.rs`, `chat.rs` |
| Poly+ mod treated as "essential" | `packages/oneclient_app/src/essential.rs` |
| Terms and consent gate | `packages/oneclient_common/src/consent.rs`, `packages/oneclient_core/src/tos.rs` |
| Discord status, on by default | `packages/oneclient_discord/` |

**Local only:** `packages/oneclient_core/src/game/analytics.rs` and `session.rs` calculate playtime statistics in the local database. I found no upload in them. The spec cuts these screens anyway, except total hours. One of those screens does load server icons from `api.mcsrvstat.us`, which reveals which servers someone plays on (`packages/oneclient_app/src/view/app/analytics/servers.rs:425`).

**Other conflicts with Obscure's principles**

- Startup triggers many network calls: service checks, translations, Poly+, bundles, crash data, and an update check (`packages/oneclient_app/src/events.rs:590-628`, `packages/oneclient_core/src/state.rs:130`).
- Auth code records usernames in its logs (`packages/oneclient_auth/src/msa.rs:349`, `service.rs:197`, `store.rs`) and logs full error responses (`msa.rs:817`).
- Offline accounts are supported (`packages/oneclient_auth/src/offline.rs`). Obscure only allows Microsoft sign-in.

## 4. Network endpoints

### On the allowlist

| Domain | Purpose |
|---|---|
| `login.microsoftonline.com`, `user.auth.xboxlive.com`, `xsts.auth.xboxlive.com` | Sign-in |
| `api.minecraftservices.com`, `api.mojang.com`, `sessionserver.mojang.com`, `textures.minecraft.net` | Profile, skins, capes |
| `launchermeta.mojang.com`, `libraries.minecraft.net`, `resources.download.minecraft.net` | Game files, Mojang's Java |
| `api.modrinth.com`, `cdn.modrinth.com` | Mods and modpacks |
| `api.adoptium.net` | Java |

### Not on the allowlist

| Domain | Purpose | Action |
|---|---|---|
| `meta.polyfrost.org` | All loader data, and game versions | **Replace** with Mojang and the official loader servers |
| `data-v2.polyfrost.org`, `plus.polyfrost.org`, `status.polyfrost.org`, `translations.r2.polyfrost.org` | Bundles, accounts, status, translations | Remove |
| `*.ingest.us.sentry.io` | Crash reports | Remove |
| `cp.cloudflare.com` | Connection check | Remove |
| `api.curseforge.com`, `*.forgecdn.net` | CurseForge | Remove |
| `raw.githubusercontent.com` | Crash data (a SkyClient address is also defined but appears unused) | Remove |
| `api.mclo.gs` | Log sharing, from an upload button | Remove |
| `api.mcsrvstat.us` | Server icons | Remove |
| Hosts named in a modpack | The importer uses the links in the modpack. I found no host check in `mrpack.rs`. The host list in `packages/oneclient_content/src/modpacks/share.rs:41` covers instance sharing. | **Decision 1** |
| Any public host | Images in descriptions (`packages/oneclient_core/src/images/mod.rs:369`) | **Decision 2** |
| `i.ytimg.com` | YouTube thumbnails in descriptions. The videos open in the user's browser. | Remove |
| `aka.ms`, `api.azul.com`, `corretto.aws`, `corretto.github.io`, `api.bell-sw.com`, `download.oracle.com` | Other Java vendors | Remove, keep Adoptium |
| `github.com/Polyfrost/OneLauncher` | Updates and changelog | Replace with Obscure's release page |

Adoptium's download links usually lead to GitHub. That comes from general knowledge, not this code, so confirm it and list the host explicitly.

## 5. Licensing

| Item | License | Copy? |
|---|---|---|
| All 15 crates | GPL-3.0-only | Yes, with attribution |
| `packages/oneclient_auth/src/diagnostics.rs` | Adapted from Modrinth, GPL-3.0 | Yes, credit both |
| `packages/oneclient_content/src/packages/fabric_version.rs` | Ported from Fabric Loader. The header names no license. | Check Fabric Loader's license first |
| GameMode code listed in `ATTRIBUTION.md` | BSD-3-Clause and MIT | Keep the notices if copied |
| `interfrost` (external crate) | MIT, Apache-2.0, or a custom license, your choice | Usable, but its data comes from Polyfrost's server |
| `plusrenderer` (external, player model) | GPL-3.0 | Yes, but `deny.toml` blocks git dependencies |
| Poppins, JetBrains Mono fonts | SIL OFL 1.1 | Yes, keep `OFL.txt` |
| **`packages/oneclient_app/assets/fonts/Minecraft/`** | No license file. Font metadata says only "Free for Commercial Use" (Jacob Debono, 2017). | **No** |
| `packages/oneclient_app/assets/icons/` | No source or license stated | **No** |
| `packages/oneclient_app/assets/logo.svg`, `packages/oneclient_app/icons/` | Polyfrost branding, all rights reserved | **No** |
| `assets/backgrounds/`, `steve.png`, `alex.png` (in `oneclient_app`) | Appear to be Mojang artwork | **No** |

The branding paths in `ATTRIBUTION.md` are out of date and point to folders that no longer exist. Treat every logo and background as restricted.

Also do not reuse the Microsoft client ID, CurseForge key, or Discord ID in `packages/oneclient_common/src/constants.rs`.

---

# Modrinth App

## 1. Structure

| Crate | What it does | Relevant? |
|---|---|---|
| `packages/app-lib` (`theseus`) | The app's backend: instances, installs, auth, launching, skins | **Yes** |
| `apps/app` (`theseus_gui`) | Tauri shell, ads, updater | Reference only |
| `packages/minecraft-meta-manifest` | Types for game and loader manifests | Reference only |
| `packages/modrinth-content-management` | Content install, diff, and icon logic shared with Modrinth's server | Reference only |
| `packages/modrinth-skin-rendering` | Draws player skins on the CPU | Reference only |
| `packages/modrinth-sandbox` | Runs Minecraft in a sandbox | Not in the spec |
| `packages/path-util`, `packages/serde-binhum` | Small helpers used by the app | No |
| `packages/ariadne` | Shared IDs and messages for Modrinth's services | No |
| `packages/async-minecraft-ping` | Server status ping | Not in the spec |
| `packages/modrinth-app-analytics-sdk`, `-types` | Analytics | **Never** |
| `apps/app-playground` | Developer test program | No |
| `apps/meta-generator`, `packages/minecraft-meta-model` | Server that builds loader manifests | Reference only |
| `apps/labrinth` | Modrinth's website API | No |
| `packages/modrinth-util`, `modrinth-log`, `component-derive`, `xredis`, `toasty`, `sqlx-tracing`, `muralpay`, `neverbounce` | Server-side code | No |

## 2. Tauri coupling

`apps/app` is entirely Tauri. In `app-lib`, Tauri is an optional feature that is off by default:

| Area | Tauri use in `packages/app-lib/src` |
|---|---|
| Progress and events | `event/mod.rs`, `event/emit.rs`: the main link. Without Tauri, events go nowhere. |
| Install tasks | `install/events.rs:206`: sending updates only |
| Launching | `launcher/mod.rs:1377`: minimizing the window only |
| Running games | `state/process.rs`: sending log lines to the UI (`:900`, `:917`) and restoring the window when the game closes (`:1179`) |
| Instances | One event in `api/instance/synced_options/game_options/locales/mod.rs:108` |
| Auth, downloads, Java, skins | None |

**It is still not practical to reuse as a library:**

- `State::get` is called 269 times across 64 files, and most features also need the SQLite database.
- Starting it also starts analytics, the friends connection, Discord, and background loops that run every 10 seconds and 10 minutes (`state/mod.rs:166-272`).
- Its build runs Gradle to compile Java helpers (`build.rs`).
- It depends on the analytics crate and on unlicensed crates.

Copy individual functions instead.

## 3. Telemetry, ads, and accounts

| What | Where |
|---|---|
| **Analytics**, on by default, with a unique installation ID | `packages/modrinth-app-analytics-sdk/`, `packages/modrinth-app-analytics-types/`, `packages/app-lib/src/state/app_analytics.rs`, `packages/app-lib/src/api/analytics.rs`, migration `20261124120000_app-analytics.sql` |
| Analytics calls inside useful code | `packages/app-lib/src/api/instance/run.rs`, `install/runner.rs`, `api/minecraft_auth.rs`, `api/mr_auth.rs`, `state/minecraft_auth.rs` |
| **Playtime upload**: sends playtime for each installed mod after every session. Does not check the telemetry setting. | `packages/app-lib/src/api/instance/run.rs:341-408`, called from `state/process.rs:1150` |
| **Server play upload**: sends the Minecraft username when launching a Modrinth server project. Does not check the telemetry setting. | `packages/app-lib/src/api/instance/run.rs:231-275` |
| **Download details header** (`modrinth-download-meta`): reason, game version, loader, parent project | `packages/app-lib/src/util/fetch.rs:29` and `:966` |
| **Sentry** in the frontend | `apps/app-frontend/src/helpers/error-reporting.ts` |
| **Ads** in a separate webview, with tracking prevention switched off on Windows | `apps/app/src/api/ads.rs`, `ads_occlusion_*.rs`, `ads-consent/`, `apps/app/capabilities/ads.json`, `apps/app-frontend/src/helpers/ads.js` |
| Promotions | `apps/app-frontend/src/app/shell/sidebar/promotion.vue`, `App.vue:1318` |
| Surveys (Tally), news, announcements | `apps/app-frontend/src/components/ui/SurveyPopup.vue`, `features/news/`, `App.vue:807` |
| Support chat and payments (Intercom, Stripe) | Allowed in `apps/app/tauri.conf.json` |
| **Modrinth account**, whose login is attached to API and CDN requests | `packages/app-lib/src/state/mr_auth.rs`, `api/mr_auth.rs`, `util/fetch.rs:960` |
| Friends connection | `packages/app-lib/src/state/friends.rs` |
| Shared instances | `packages/app-lib/src/api/instance/shared/`, `install/shared_instance.rs` |
| Discord status | `packages/app-lib/src/state/discord.rs` |

## 4. Network endpoints

### On the allowlist

| Domain | Purpose |
|---|---|
| `login.live.com`, `device.auth.xboxlive.com`, `sisu.xboxlive.com`, `xsts.auth.xboxlive.com` | Sign-in |
| `api.minecraftservices.com`, `sessionserver.mojang.com`, `textures.minecraft.net` | Profile, skins, capes |
| `libraries.minecraft.net`, `resources.download.minecraft.net` | Game files |
| `piston-meta.mojang.com` | Version manifest. Defined in `packages/minecraft-meta-manifest/src/minecraft.rs:26`, but direct use by the app is not verified. |
| `api.modrinth.com` (`/v2`, `/v3`), `cdn.modrinth.com` | Mods and modpacks |

Being on an allowed domain is not enough. These paths on `api.modrinth.com` must never be called: `/analytics/*`, `/v2/surveys`, `/appCriticalAnnouncement.json`, and the `wss://` friends connection.

### Not on the allowlist

| Domain | Purpose | Action |
|---|---|---|
| `launcher-meta.modrinth.com` | All game version and loader data | **Replace** with Mojang and the official loader servers |
| `api.azul.com` | Java | Replace with Adoptium |
| `modrinth.com` | Ads page, news | Remove |
| `launcher-files.modrinth.com` | Updates, images | Replace with Obscure's release page |
| `shared-instances.modrinth.com`, `archon.modrinth.com` | Sharing, hosting | Remove |
| `mc-heads.net` | Player head images | Remove, draw heads from the skin texture |
| `api.mclo.gs` | Log sharing | Remove |
| `*.sentry.io`, `*.intercom.io`, `*.stripe.com`, `tally.so` | Reporting, support, payments, surveys | Remove |
| `fill.papermc.io`, `api.purpurmc.org` | Server software | Remove |
| Hosts named in a modpack | `app-lib` passes on the links in the modpack. I found no host check in `install_mrpack.rs`. | **Decision 1** |
| Any HTTPS host | Images, as allowed by `tauri.conf.json` | **Decision 2** |

## 5. Licensing

The root `COPYING.md` says each package has its own license. There is no license for the whole repo.

| Folder | License | Copy? |
|---|---|---|
| `packages/app-lib` | GPL-3.0-only per its `COPYING.md`. The `LICENSE` file it links to is missing. | Yes, record the `COPYING.md` text |
| `apps/app`, `apps/app-frontend`, `packages/ui`, `packages/assets`, `packages/utils`, `packages/moderation` | GPL-3.0 | Yes, except branding |
| `packages/modrinth-sandbox`, `packages/async-minecraft-ping` | MIT or Apache-2.0 | Yes |
| `packages/toasty`, `sqlx-tracing`, `muralpay`, `neverbounce` | MIT | Not needed |
| `packages/api-client` | LGPL-3.0 | Not needed |
| `apps/labrinth`, `apps/frontend` | **AGPL-3.0** | **No** |
| `minecraft-meta-manifest`, `minecraft-meta-model`, `modrinth-content-management`, `modrinth-skin-rendering`, `path-util`, `ariadne`, `serde-binhum`, `modrinth-util`, `modrinth-log`, `component-derive`, `xredis`, both analytics crates (all in `packages/`), `apps/meta-generator`, `apps/app-playground` | **None stated** | **No**, unless Modrinth confirms a license |

Files with different terms inside folders you can copy from:

| File | Terms |
|---|---|
| `packages/app-lib/src/util/redactions.rs` | Partly from mclogs (MIT, Aternos). Copy the notice in `THIRD_PARTY.md`. |
| `packages/assets/branding/`, `packages/ui/src/components/brand/`, `ModrinthServersIcon.vue`, `apps/app/icons/` | Modrinth branding, all rights reserved |
| `packages/assets/external/`, `MedalBackgroundImage.vue` | Owned by other companies |
| `apps/app-frontend/src/assets/font/minecraft_font.ttf` | CC BY-SA 3.0, not GPL-compatible |
| `packages/app-lib/src/api/minecraft_skins/assets/` | Contains Mojang's default skins |

Do not copy the Microsoft client ID in `packages/app-lib/src/state/minecraft_auth.rs:973`. I recognize it as the official Minecraft Launcher's ID, which this code does not state.

---

# 6. Reuse recommendation

**Reuse** means copy with little change. **Adapt** means copy parts and strip or restructure them. **Rewrite** means write new code, using theirs as a reference only.

"OL" is OneLauncher and "MR" is Modrinth. OL paths are in `packages/`, MR paths in `packages/app-lib/src/`.

## Core

| Feature | Verdict | Source and reason |
|---|---|---|
| File and hashing helpers | **Reuse** | OL `polyio`. Standalone. Take only the functions you need. |
| HTTP and downloads | **Adapt** | OL `oneclient_net`. Has retries and verified downloads. Remove the CurseForge key, consent gate, and status checks. Merge its two HTTP clients into one. |
| Microsoft sign-in | **Adapt** | OL `oneclient_auth`. Uses the standard Microsoft sign-in, so it fits Obscure's own client ID. Remove offline accounts and username logging. MR's version depends on a client ID you cannot use. |
| Game versions and files | **Adapt** | OL `oneclient_mc/src/install.rs`. Take the file planning and downloads, and read versions directly from Mojang. |
| Launch arguments | **Adapt** | OL `oneclient_mc/src/arguments.rs`. Well tested and needs no database. |
| Starting and tracking the game | **Rewrite** | Both versions are tied to their app's state. Use OL `oneclient_core/src/game/process.rs` as a guide. |
| Fabric and Quilt | **Rewrite** | Small. Use the official servers directly. |
| Forge and NeoForge | **Rewrite** | **Largest new piece.** Modrinth's server unpacks the installers, and Polyfrost's appears to do the same. Obscure must do it locally. The step that runs the installer's processors can be adapted from OL `oneclient_core/src/clusters/prepare.rs:400`. |
| Java | **Adapt** | OL `oneclient_java`. Keep detection, installation, and Adoptium. Remove six other vendors. Compile `JavaInfo.class` from its source instead of copying the binary. |
| Modrinth API | **Adapt** | OL `oneclient_content/src/packages/provider/modrinth.rs`. No account or tracking header, unlike MR `util/fetch.rs`. Remove the API key option. |
| Modpacks (`.mrpack`) | **Adapt** | OL `oneclient_content/src/modpacks/mrpack.rs` for reading. Rewrite the installer, which is tied to bundles and SQLite. |
| Instances | **Rewrite** | Both need SQLite and carry features Obscure does not have. I suggest one settings file per instance. |
| Task queue | **Rewrite** | OL has progress but no history. MR `install/` has the right model (ID, state, progress, errors) but is tied to its database. Use that model and the automatic cleanup in OL `oneclient_events/src/progress.rs`. |
| Log redaction | **Adapt** | MR `util/redactions.rs` or OL `oneclient_cluster/src/logs/parse.rs`. Supports the rule on personal data in logs. |

## Features in the spec

| Feature | Verdict | Source and reason |
|---|---|---|
| Look and layout | **Rewrite** | If you choose Freya as the toolkit, this becomes **adapt** for OL `oneclient_app` components. Otherwise they are a design reference. Use a new OFL pixel font and new icons. |
| Instance configuration | **Rewrite** | MR's version is Vue. Design reference only. |
| Content list | **Rewrite** | The table is UI work. For update checks, follow the hash lookups in OL's Modrinth client. |
| Skins and capes | **Adapt** | OL `oneclient_mc/src/profile.rs` already covers upload, arm style, and capes. Design the selector after MR. |
| 3D skin preview | **Rewrite** | Start with a flat preview. `plusrenderer` (GPL-3.0) is an option later, but OneClient also uses it for cosmetics. MR's renderer has no license. |
| Screenshots | **Adapt** | OL `oneclient_cluster/src/screenshots/` is small and already makes thumbnails. Extend it to all instances. MR's `create_thumbnail` (`apps/app/src/api/thumbnails.rs`) shows how to cache them on disk. |
| Settings | **Rewrite** | UI work. Leave out account and privacy sections. |
| Account menu | **Rewrite** | UI work, based on OL's `account_switcher.rs`. |
| Downloads panel and running status | **Rewrite** | UI work on top of the new task queue. |

## Before copying anything

1. Register Obscure's Azure app and request Mojang's approval. Sign-in cannot work without it.
2. Create `ATTRIBUTION.md` and record each copied file as it lands.
3. Ask Modrinth about the unlicensed crates only if you want one. This plan does not need them.

## Limits of this audit

- Hosts were found by searching the source and configuration. Links returned by a server at runtime, such as loader library locations, do not appear. The spec's packet capture check is still needed.
- Licenses of indirect dependencies were not checked. `cargo deny` will cover those Obscure adopts.
- License conclusions are a technical reading, not legal advice.
