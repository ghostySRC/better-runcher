# Better Runcher

A fast, lightweight mod launcher built in Rust specifically for **Total War: SHOGUN 2** using your Steam Workshop subscriptions.

Built as a focused alternative to heavier multi-game launchers: starts in milliseconds, reads only `.pack` headers instead of parsing entire archives, and launches `shogun2.exe` directly so it bypasses CA's 2023 mod menu (which breaks custom maps and certain Workshop mods).

## Features

- **Shogun 2 Only, Workshop First** — Automatically locates your Steam library, `appworkshop_34330.acf`, and `workshop\content\34330\` via the Windows Registry.
- **Instant Startup** — Reads only the 8-byte `PFH` header per `.pack` file to classify `Mod` vs `Movie` packs, and syncs missing Workshop titles/descriptions in the background via the Steam Web API.
- **Direct Game Launch** — Syncs enabled Workshop `.pack` files into `data/` (via hardlink/copy), writes `%APPDATA%\The Creative Assembly\Shogun2\scripts\user.script.txt`, and launches `shogun2.exe` directly with `SteamAppId=34330`.
- **Load Order & Filtering** — Search by name, `.pack` filename, or Workshop ID; toggle mods; reorder load order with `▲`/`▼`; inspect mod metadata and live `user.script.txt` output.
- **Built-in `_legacy.bin` Extractor (v0.3.0)** — Decompresses legacy Workshop mods and map archives directly into `data/` or `Shogun2/maps/`.
- **Clean Vanilla / Multiplayer Launch (v0.3.0)** — One-click **Launch Vanilla (MP)** launches unmodded Shogun 2 without losing your saved modlist or load order.
- **GitHub Update Checker & Patch Notes (v0.3.0)** — Checks GitHub Releases for newer builds and includes in-app patch notes.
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
