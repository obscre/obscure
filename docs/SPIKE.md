# Freya vs Slint for Obscure

**Recommendation: Freya.** Memory is close to a tie once both draw the same way, so it doesn't decide this. Freya wins on build time (about half) and on the screenshots grid, which was the hardest screen in Slint. Its main risk is that it is pre-1.0.

## Measurements

Release builds, 1280x800 window, fake data, Windows 10, RTX 3070 Ti, Ryzen 7 5800X. Memory is **Private Working Set in MB**, median of 3 runs (6 for Freya). Lower is better.

| | Freya 0.5.4 | Slint 1.19.1, Skia on OpenGL | Slint, Skia default (Direct3D) | Slint, FemtoVG |
|---|---|---|---|---|
| Idle on the table | **36.5** | 37.8 | 98.3 | 44.4 |
| Settings modal open | **53.0** | 54.0 | 100.2 | 74.5 |
| Modal closed again | **53.2** | 54.0 | 100.1 | 74.5 |
| Task panel open, progress updating | **56.0** | 56.9 | 100.1 | 79.2 |
| Screenshots grid | **65.2** | 68.0 | 104.0 | 82.5 |
| After scrolling the whole grid | **69.3** | 81.5 | 107.1 | 101.6 |
| Idle CPU | 0% | 0% | 0% | 0% |
| CPU with task panel open | 0.19% | 0.10% | 0.14% | 0.16% |
| GPU memory, idle on the table | 25.9 | 26.4 | 102.3 | 26.0 |
| Release exe size | 20.5 MB | 17.3 MB | 17.3 MB | **9.7 MB** |
| Clean release build | **115 s** | about 250 s | 251 s | 200 s |

Every number is in `measurements.csv`. CPU is the share of the whole machine, as Task Manager shows it.

**Is the modal's memory freed?** The modal is destroyed on close in both toolkits, but the memory stays with the process instead of going back to Windows. It doesn't look like a leak: over 30 open/close cycles it levelled off (Freya 35 → 51 → 54 MB, Slint on OpenGL 38 → 54 → 59 MB, FemtoVG 45 → 76 → 84 MB).

**Task panel closed:** CPU went back to 0%, which fits nothing being redrawn. I did not count frames directly.

**Caveats**
- One of six Freya runs and one of three Slint OpenGL runs used much more memory than the others (up to 109 MB and 119 MB). I don't know why. The medians ignore them.
- Scrolling the mod table, one run each: Freya 35 → 47 MB, Slint Direct3D 98 → 102 MB, FemtoVG 44 → 53 MB. Slint on OpenGL was not tested.
- Thumbnails were usually already cached on disk, so the runs mostly don't include the cost of making them.
- Build times may include downloading prebuilt Skia.

## How each toolkit did

| | Freya | Slint |
|---|---|---|
| Real backdrop blur | Yes | Yes, with Skia and FemtoVG (the docs say Skia only) |
| Virtualized table | Easy: `VirtualScrollView` with a fixed row height | Easy: `ListView` does it automatically |
| Virtualized grid | Easy: one row of 3 thumbnails per list item | Harder, see below |

**Lines of UI code** (no blanks or comments; Slint is `.slint` + Rust)

| Screen | Freya | Slint |
|---|---|---|
| Content table | 63 | 49 + 30 = 79 |
| Settings modal | 72 | 48 |
| Task panel | 47 | 32 |
| Screenshots grid | 60 | 23 + 56 = 79 |
| Window, navigation, theme | 92 | 88 + 20 = 108 |
| **Total** | **334** | **346** |

### Awkward or broken: Freya
- The built-in `ProgressBar` animates for 500 ms after every change, which would keep redrawing at 10 updates a second. I drew a plain bar instead.
- Image types aren't in the usual import and need the `engine` feature.
- It's pre-1.0 and 0.6 is already in alpha, so expect API changes when you upgrade.

### Awkward or broken: Slint
- **Skia defaults to Direct3D on Windows, which cost about 60 MB more here.** Getting the OpenGL numbers took the `renderer-skia-opengl` feature and `SLINT_BACKEND=winit-skia-opengl`.
- Slint asks for a thumbnail when its row appears but doesn't say when the row goes away. I had to write the cleanup myself, and my first version left thumbnails blank. It keeps up to 18 thumbnails either side of the last one requested, slightly more than is visible.
- Text columns wobbled between rows until I set their minimum and preferred widths to 0.
- UI code is in a separate language, so data and callbacks have to be wired up in Rust.

## Why Freya
1. Its memory was lowest or tied in every state, though mostly by a small margin.
2. Clean builds take about half as long.
3. Loading and dropping thumbnails is simple, because each one is a component that cleans up after itself.
4. OneLauncher, another Minecraft launcher, is built on this exact version and uses blurred popups too.

**Choose Slint instead** if a stable 1.x API matters more than build speed. Use Skia on OpenGL, not the default. Obscure is GPLv3, so Slint's GPL option should fit. Freya is MIT.

If you go with Freya, pin the exact version as OneLauncher does, and plan for the 0.6 upgrade.

## Run it yourself

```powershell
cd C:\dev\spike\spike-freya; cargo run --release
```

```powershell
cd C:\dev\spike\spike-slint; cargo run --release
```

`measure.ps1` re-runs the measurements by launching an app with `--demo`. Everything here is throwaway, and the `target*` and `thumb-cache` folders can be deleted.
