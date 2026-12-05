# Obscure

A lightweight, fully native Minecraft: Java Edition launcher, written in Rust for Windows, macOS, and Linux. ARM Linux is not supported yet, because Mojang ships no ARM Linux build of the game's native library.

**Obscure is in early development and cannot launch the game yet.** The plan is in [docs/SPEC.md](docs/SPEC.md).

## Promises

- **No telemetry.** Obscure collects nothing about you: no analytics, crash reports, or device IDs. Crashes are written to local log files only.
- **No ads.** No advertising, sponsored content, or affiliate links.
- **No Obscure account.** The only sign-in is Microsoft, which Minecraft requires.

## What Obscure connects to

Obscure only connects when you start something or when the game needs it. The code refuses every host that is not listed here, including after a redirect.

| Purpose | Hosts |
|---|---|
| Microsoft sign-in | `login.microsoftonline.com`, `user.auth.xboxlive.com`, `xsts.auth.xboxlive.com` |
| Minecraft profile, skins, and capes | `api.minecraftservices.com`, `textures.minecraft.net` |
| Game files and Java | `launcher.mojang.com`, `launchermeta.mojang.com`, `libraries.minecraft.net`, `piston-data.mojang.com`, `piston-meta.mojang.com`, `resources.download.minecraft.net` |
| Mods and modpacks | `api.modrinth.com`, `cdn.modrinth.com` |
| Mod loaders | `files.minecraftforge.net`, `maven.fabricmc.net`, `maven.minecraftforge.net`, `maven.neoforged.net`, `maven.quiltmc.org`, `meta.fabricmc.net`, `meta.quiltmc.org` |
| Only while installing a modpack | `github.com`, `gitlab.com`, `raw.githubusercontent.com`, `release-assets.githubusercontent.com` |

Every request identifies itself only as `Obscure/<version>`. Once Minecraft is running, it makes its own connections. Minecraft's own telemetry setting is outside Obscure's control.

### Requests for mods and mod loaders

Obscure sends no API key, cookie, or account token to Modrinth, Fabric, or Quilt. It limits itself to Modrinth's published rate limit and waits when Modrinth asks it to.

| Request | When |
|---|---|
| `api.modrinth.com/v2/search` with your search text and filters | When you search |
| `api.modrinth.com/v2/project/<id>`, `/v2/projects`, `/v2/project/<id>/version` (filtered by your instance's Minecraft version and loader), `/v2/version/<id>`, `/v2/versions`, `/v2/tag/category` | When you open a project or install a mod, to choose a version and its dependencies |
| `cdn.modrinth.com/data/...` | When you install or update a mod. Every file is checked against its SHA-512 hash. |
| `api.modrinth.com/v2/version_files/update` (see below) | Only when you check for updates |
| `meta.fabricmc.net/v2/versions/loader/<minecraft>` and `meta.quiltmc.org/v3/versions/loader/<minecraft>` | When you choose a loader version |
| `meta.fabricmc.net` or `meta.quiltmc.org`, `.../versions/loader/<minecraft>/<loader>/profile/json` | Once, when you install an instance with that loader. The profile is saved and reused. |
| `maven.fabricmc.net` or `maven.quiltmc.org`: the loader's libraries, and the published `.sha512` file of any library the profile gives no hash for | Once, when you install an instance with that loader |

Obscure requests no other Modrinth path. In particular, it never calls Modrinth's analytics, surveys, announcements, or friends services.

**The update check** sends one request per 50 mods, with a body like this:

```json
{"hashes":["<sha1 of each mod file>"],"algorithm":"sha1","loaders":["fabric"],"game_versions":["1.21.4"]}
```

By default, the hashes are only those of mods Obscure installed from Modrinth and that have not changed since. Mods you added by hand are sent only if you ask for them to be checked too. Modrinth can tell from these hashes which mods are in the instance, which is how the check works. The request contains nothing else about you or your computer.

### Requests for sign-in

Sign-in uses Microsoft's device code: Obscure shows a short code and a Microsoft address, and you enter the code there on any device. Never enter a code that someone else gave you. Sign-in requests are never redirected, and tokens are never put in an address.

| Request | When |
|---|---|
| `login.microsoftonline.com/consumers/oauth2/v2.0/devicecode`, with Obscure's client ID and the scopes `XboxLive.signin offline_access` | When you start a sign-in |
| `login.microsoftonline.com/consumers/oauth2/v2.0/token`, at the interval Microsoft gives (5 seconds or more) | While Obscure waits for you to enter the code, for at most the code's lifetime |
| The same address, with the saved refresh token | Before a launch, when the Minecraft token has less than five minutes left |
| `user.auth.xboxlive.com/user/authenticate`, then `xsts.auth.xboxlive.com/xsts/authorize` | After you sign in, and at each of those renewals |
| `api.minecraftservices.com/authentication/login_with_xbox`, `/entitlements/mcstore`, and `/minecraft/profile` | The same: to get the Minecraft token, check that the account owns Minecraft: Java Edition, and read your player name and UUID |

Only Microsoft's refresh token is saved, in your system's keychain: Credential Manager on Windows, the keychain on macOS, and the Secret Service on Linux. If there is none, Obscure asks before keeping it in a file only your user account can read. Otherwise the sign-in lasts until Obscure closes.

### Proxies

If the `HTTPS_PROXY` or `ALL_PROXY` environment variable is set, Obscure connects through that proxy, except for hosts in `NO_PROXY`. It ignores the proxy in your system settings. The list above still applies.

## License

[GPL-3.0-only](LICENSE). Code adapted from other projects is listed in [ATTRIBUTION.md](ATTRIBUTION.md).

Obscure is not an official Minecraft product. It is not affiliated with Mojang, Microsoft, Modrinth, or Polyfrost.
