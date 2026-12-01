# Analogue Pocket Dev Tools

Cross-platform desktop app (Tauri 2 + Svelte + Rust) and CLI (`apdt`) for **Analogue Pocket** openFPGA core authoring, package editing, openFPGA Library publishing, monochrome `.bin` conversion, and Tau Alpha diagnostics.

Extracted from [Tau Omega](https://github.com/alfatreze/Tau-Omega) so consumer multi-system library management and Analogue Pocket developer/diagnostic workflows stay focused and independent.

## Features

- **Package Studio & Editor:** Open any core `.zip`, unpacked folder, or installed core on an SD card; manually edit every metadata field, framework flag (`Dock`, `Analog Out`, `Link Port`, `Sleep`, `Cartridge Adapter`), platform descriptor, `info.txt`, artwork, and config JSON (`data.json`, `interact.json`, `video.json`, `audio.json`, `input.json`) alongside a live **openFPGA Library Card Preview**, then export a linted `.zip`.
- **Direct openFPGA Library Submission & GitHub Account Linking:** Link your own GitHub account via **GitHub CLI (`gh`) session detection**, a local **Personal Access Token** (`0600` config storage), or **OAuth Device Flow** (RFC 8628); pre-verify your public repo, latest release assets, or repo file path; and submit a formatted `[New Core]` issue directly to `openfpga-library/analogue-pocket` (or launch the pre-filled submission form in your browser).
- **Pocket Monochrome `.bin` Image Converter:** Convert PNG or JPEG images (`contain`, `cover`, or `stretch`) to Analogue Pocket monochrome 16bpp `.bin` bitmaps (`Cores/<id>/icon.bin` at `36x36` / `2,592 B` and `Platforms/_images/<platform>.bin` at `521x165` / `171,930 B`), batch-convert files, and inspect/export `.bin` files back to PNG.
- **Core Builder:** Convert raw `.rbf` Quartus bitstreams into byte-reversed `.rbf_r` cores from an installed or zip template, update `core.json` / icons / extra assets, lint against Pocket limits, and emit installable zips.
- **Builds & Carry:** Browse build folders, track series numbers, remove older test builds cleanly, and carry per-core assets forward.
- **Check & Results:** Scan SD card installations, diagnose "installed, not in menu" symptoms, decode `TAUD1` QR and `TPG` pixel-grid check screenshots, diff test runs, and export Markdown run notes.
- **Diagnostics & Card Roles:** Decode `interact_persist.json`, collect card/firmware/index telemetry into verified diagnostic zips without uploading anything, and toggle Real vs Test (`.omega-role`) SD card safeguards.

## CLI (`apdt`)

```bash
apdt convert-image <src> <dest.bin> [--slot icon|platform] [--fit contain|cover|stretch] [--json]
apdt decode-bin <src.bin> <dest.png> [--json]
apdt lint <package.zip|core-dir> [--json]
apdt check-card <card-root> [--json]
apdt report-code <screenshot.png> [--json]
apdt settings <interact_persist.json> [--json]
apdt screenshots <card-root> [--json]
apdt role <card-root> [real|test] [--json]
apdt diag <card-root> [dest-dir] [--limit N] [--json]
apdt validate-submit <owner/repo> [--title NAME] [--asset-filter REGEX] [--content-path PATH] [--json]
```

## Cross-Platform & License

- Supported hosts: **macOS** (Apple Silicon & Intel), **Windows** (`x86_64`), **Linux** (`x86_64`).
- Licensed under the **MIT License** (`LICENSE`).
