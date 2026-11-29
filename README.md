# Better Runcher

[![Latest Release](https://img.shields.io/github/v/release/ghostySRC/better-runcher?style=flat-square)](https://github.com/ghostySRC/better-runcher/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg?style=flat-square)](LICENSE)
[![Built with Rust](https://img.shields.io/badge/Built%20with-Rust-orange.svg?style=flat-square)](https://www.rust-lang.org/)

A fast, lightweight mod launcher built in Rust specifically for **Total War: SHOGUN 2** using your Steam Workshop subscriptions.

Built as a focused alternative to heavier multi-game launchers: starts in milliseconds, reads only `.pack` headers instead of parsing entire archives, and launches `shogun2.exe` directly so it bypasses CA's 2023 mod menu (which breaks custom maps and certain Workshop mods).

## Download & Quick Start

No fluff, just download and run:

1. Download the latest `better-runcher-v*-windows-x64.zip` from the [**Releases page**](https://github.com/ghostySRC/better-runcher/releases/latest) and extract `better-runcher.exe`.
2. Run `better-runcher.exe` (portable—place it anywhere).
3. It automatically detects your Steam library, Shogun 2 install, and Workshop mods. If you already use Runcher, your mod names, load order, and enabled mods are imported on first launch.

> [!NOTE]
> Because the executable is not code-signed, Windows SmartScreen may show a warning on first run. Click **More info → Run anyway** to launch.

## Why Better Runcher?

- **Fixes Broken Custom Maps & Mods** — Bypasses CA's 2023 mod menu by launching `shogun2.exe` directly.
- **Instant Startup** — Reads only 8-byte `.pack` headers instead of parsing entire archives.
- **1-Click Vanilla Multiplayer** — Switch to unmodded Shogun 2 for MP without losing your saved modlist or load order.
- **Built for Modders Too** — Includes a built-in `_legacy.bin` extractor and a fast Steam Workshop uploader.

## Features

- **Shogun 2 Only, Workshop First** — Automatically locates your Steam library, `appworkshop_34330.acf`, and `workshop\content\34330\` via the Windows Registry.
- **Instant Startup** — Reads only the 8-byte `PFH` header per `.pack` file to classify `Mod` vs `Movie` packs, and syncs missing Workshop titles/descriptions in the background via the Steam Web API.
- **Direct Game Launch** — Syncs enabled Workshop `.pack` files into `data/` (via hardlink/copy), writes `%APPDATA%\The Creative Assembly\Shogun2\scripts\user.script.txt`, and launches `shogun2.exe` directly with `SteamAppId=34330`.
- **Load Order & Filtering** — Enabled mods are pinned to the top while preserving load order; search by name, `.pack` filename, or Workshop ID; reorder load order with `▲`/`▼`; inspect mod metadata and live `user.script.txt` output.
- **Crash Tracer & Pack Conflict Scanner (v0.4.0)** — Monitors `shogun2.exe` exits, queries Windows Event Log crash reports, decodes NTSTATUS exit codes & faulting modules, inspects Shogun 2 logs and `.mdmp` dumps, and scans enabled `.pack` file tables for overlapping `db/`, `startpos.esf`, and `script/` conflicts with load-order solutions.
- **In-App Auto-Updater & Patch Notes (v0.4.3)** — Automatically checks GitHub Releases on startup, downloads updates with a live progress bar, swaps the executable in-place, and restarts Better Runcher automatically.
- **Built-in `_legacy.bin` Extractor (v0.3.0)** — Decompresses legacy Workshop mods and map archives directly into `data/` or `Shogun2/maps/`.
- **Clean Vanilla / Multiplayer Launch (v0.3.0)** — One-click **Launch Vanilla (MP)** launches unmodded Shogun 2 without losing your saved modlist or load order.
- **Fast Workshop Uploader (v0.2.0)** — Stage any `.pack` mod or map, pick a preview image, save reusable upload presets, and publish or update directly on the Shogun 2 Steam Workshop via SteamCMD (with 1-click SteamCMD setup).
- **Zero-Friction Migration** — On first run, seeds your existing mod names, enabled state, load order, and legacy `.bin` mappings from Runcher's Shogun 2 config if present.

## Building from Source

Requires [Rust](https://rustup.rs/) (2021 edition) on Windows.

```powershell
git clone https://github.com/ghostySRC/better-runcher.git
cd better-runcher
cargo build --release
```

The compiled binary will be at `target\release\better-runcher.exe`.

## Credits

Created by **ghostySRC**.

If you find this useful and want to support my work:

[![ko-fi](https://ko-fi.com/img/githubbutton_sm.svg)](https://ko-fi.com/ghostyy69)

- **Ko-fi:** [https://ko-fi.com/ghostyy69](https://ko-fi.com/ghostyy69)

## License

[MIT](LICENSE)
