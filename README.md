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

### Proxies

If the `HTTPS_PROXY` or `ALL_PROXY` environment variable is set, Obscure connects through that proxy, except for hosts in `NO_PROXY`. It ignores the proxy in your system settings. The list above still applies.

## License

[GPL-3.0-only](LICENSE). Code adapted from other projects is listed in [ATTRIBUTION.md](ATTRIBUTION.md).

Obscure is not an official Minecraft product. It is not affiliated with Mojang, Microsoft, Modrinth, or Polyfrost.
