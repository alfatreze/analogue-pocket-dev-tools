# Analogue Pocket Dev Tools

Cross-platform desktop app (Tauri 2 + Svelte + Rust), CLI (`apdt`), and **Model Context Protocol (MCP) server** (`apdt mcp`) for **Analogue Pocket** openFPGA core authoring, package editing, openFPGA Library publishing, monochrome `.bin` conversion, and Tau Alpha diagnostics.

Extracted from [Tau Omega](https://github.com/alfatreze/Tau-Omega) so consumer multi-system library management and Analogue Pocket developer/diagnostic workflows stay focused and independent.

## Features

- **Package Studio & Editor:** Open any core `.zip`, unpacked folder, or installed core on an SD card; manually edit every metadata field, framework flag (`Dock`, `Analog Out`, `Link Port`, `Sleep`, `Cartridge Adapter`), platform descriptor, `info.txt`, artwork, and config JSON (`data.json`, `interact.json`, `video.json`, `audio.json`, `input.json`) alongside a live **openFPGA Library Card Preview**, then export a linted `.zip`.
- **First-Class GitHub OAuth (Device Flow) & openFPGA Library Submission:** Sign in directly with your own GitHub account via **OAuth Device Flow** (RFC 8628 — zero client secret required, shared between Desktop & `apdt` CLI/MCP in `0600` storage), **GitHub CLI (`gh`) session detection**, or a Personal Access Token; pre-verify your public repo, latest release assets, or repo file path; and submit a formatted `[New Core]` issue directly to `openfpga-library/analogue-pocket`.
- **Built-in MCP Server (`apdt mcp`):** Connect Claude Code, Antigravity, Cursor, or any MCP client over stdio to scaffold cores, bit-reverse `.rbf` -> `.rbf_r` bitstreams, edit packages, run official pre-flight lint checks, convert `.bin` artwork, inspect SD cards, decode `TAUD1`/TPG reports, and validate/submit cores without writing custom Python scripts.
- **Pocket Monochrome `.bin` Image Converter:** Convert PNG or JPEG images (`contain`, `cover`, or `stretch`) to Analogue Pocket monochrome 16bpp `.bin` bitmaps (`Cores/<id>/icon.bin` at `36x36` / `2,592 B` and `Platforms/_images/<platform>.bin` at `521x165` / `171,930 B`), batch-convert files, and inspect/export `.bin` files back to PNG.
- **Core Builder:** Convert raw `.rbf` Quartus bitstreams into byte-reversed `.rbf_r` cores from an installed or zip template, update `core.json` / icons / extra assets, lint against Pocket limits, and emit installable zips.
- **Builds, Check, Results & Diagnostics:** Track build series, inspect card installations and "not in menu" symptoms, decode `TAUD1` QR / `TPG` screenshots and `interact_persist.json`, collect offline diagnostic zips, and toggle `.omega-role` Real vs Test cards.

## GitHub OAuth Device Flow Setup

`Analogue Pocket Dev Tools` uses GitHub OAuth Device Flow (RFC 8628), which works cleanly in desktop/CLI apps without embedding any OAuth client secret:

1. Create or reuse a GitHub OAuth App (`https://github.com/settings/applications/new`) with **Enable Device Flow** checked.
2. Provide the public Client ID using any of:
   - In-app **Sign in with GitHub (OAuth)** one-time Client ID setup (saved locally)
   - `apdt auth login --client-id <CLIENT_ID> --save-client-id`
   - Runtime env `APDT_GITHUB_OAUTH_CLIENT_ID=<CLIENT_ID>`
   - GitHub Actions repository variable `vars.APDT_GITHUB_OAUTH_CLIENT_ID` for automated builds in `.github/workflows/release.yml`
3. Shared credential storage lives at `com.alfatreze.analogue-pocket-dev-tools` (`$APPDATA` on Windows, `~/Library/Application Support` on macOS, `$XDG_CONFIG_HOME` on Linux, or `APDT_CONFIG_DIR`).

## Built-in MCP Server (`apdt mcp`)

Add to your MCP client configuration (also copyable from the **MCP Server** button in the app sidebar):

```json
{
  "mcpServers": {
    "analogue-pocket-dev-tools": {
      "command": "apdt",
      "args": ["mcp"]
    }
  }
}
```

### Exposed MCP Capabilities

- **18 Tools:** `pocket_reverse_bitstream`, `pocket_plan_build`, `pocket_build_core`, `pocket_package_scaffold`, `pocket_package_open`, `pocket_package_edit_save`, `pocket_lint_package`, `pocket_convert_image`, `pocket_decode_bin`, `pocket_check_card`, `pocket_card_install_plan`, `pocket_card_role`, `pocket_decode_screenshot_report`, `pocket_read_persisted_settings`, `pocket_collect_diagnostics`, `pocket_builds_list`, `pocket_openfpga_validate_submission`, `pocket_openfpga_submit` (requires `confirm: true`).
- **3 Resources:** `apdt://specs/pocket-limits`, `apdt://specs/library-platforms`, `apdt://specs/openfpga-submission`.
- **2 Prompts:** `build-and-lint-core`, `prepare-openfpga-submission`.

## CLI (`apdt`)

```bash
apdt mcp
apdt auth <status|login|logout> [--client-id ID] [--save-client-id] [--json]
apdt scaffold <dest-dir|zip> --author A --shortname S --platform P [--rbf file] [--json]
apdt reverse-rbf <src.rbf> <dest.rbf_r> [--json]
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

## Installation

Pre-built Desktop App installers and standalone `apdt` CLI/MCP binaries are published on [GitHub Releases](https://github.com/alfatreze/analogue-pocket-dev-tools/releases):

- **Desktop App:** `.dmg` (macOS Apple Silicon & Intel), `.msi` / `-setup.exe` (Windows x64), `.AppImage` / `.deb` (Linux x64).
- **CLI & MCP Server (`apdt`):** `apdt-macos-arm64.tar.gz`, `apdt-macos-x64.tar.gz`, `apdt-windows-x64.zip`, `apdt-linux-x64.tar.gz` — extract `apdt` (or `apdt.exe`) onto your `PATH`.
- **Build from source:** `cargo build --release --package apdt-cli` (outputs `target/release/apdt`).

## Cross-Platform & License

- Supported hosts: **macOS** (Apple Silicon & Intel), **Windows** (`x86_64`), **Linux** (`x86_64`).
- Licensed under the **MIT License** (`LICENSE`).
