# Analogue Pocket Dev Tools

Cross-platform desktop app, `apdt` CLI, and built-in MCP server for authoring, testing, debugging, and publishing **Analogue Pocket** openFPGA cores.

> **Developer Reference:** See [`docs/CLI_AND_MCP.md`](docs/CLI_AND_MCP.md) for complete documentation of every `apdt` CLI subcommand, flag, environment variable, MCP transport/security rule, resource, prompt, and all **35 MCP tools**.

## Download & Install

Pre-built installers and standalone CLI binaries are available on [GitHub Releases](https://github.com/alfatreze/analogue-pocket-dev-tools/releases):

- **Desktop App:** `.dmg` (macOS Apple Silicon & Intel), `.msi` / `-setup.exe` (Windows x64), `.AppImage` / `.deb` (Linux x64)
- **CLI & MCP (`apdt`):** `apdt-macos-arm64.tar.gz`, `apdt-macos-x64.tar.gz`, `apdt-windows-x64.zip`, `apdt-linux-x64.tar.gz` — extract `apdt` (or `apdt.exe`) onto your `PATH`
- **Build from source:** `cargo build --release --package apdt-cli` (outputs `target/release/apdt`)

### macOS First Launch

The macOS build uses an ad-hoc signature and has no Apple notarization (the Windows and Linux installers are unsigned):

- After dragging **Analogue Pocket Dev Tools.app** to **Applications** and opening it once, go to **System Settings → Privacy & Security** and click **Open Anyway**.
- If macOS reports that the app *"is damaged and can't be opened"*, clear the download quarantine flag once and open normally:

```bash
xattr -cr "/Applications/Analogue Pocket Dev Tools.app"
```

## What's Included

- **Package Editor:** Open any core `.zip`, unpacked folder, or SD card core. Edit metadata, hardware capabilities (`Dock`, `Analog Out`, `Link Port`, `Sleep`, cartridge adapter), artwork, ecosystem metadata (`updaters.json`, `instance-packager.json`), raw `.rbf` -> `.rbf_r` replacement bitstreams, and config JSON files alongside a live **openFPGA Library** card preview, then save `.zip`, export to Builds, or submit to `openfpga-library/analogue-pocket` from the **Export** tab.
- **Image Converter:** Convert PNG or JPEG artwork (`contain`, `cover`, `stretch`) into Analogue Pocket 16bpp monochrome `.bin` assets (`Cores/<id>/icon.bin` at `36x36` or `Platforms/_images/<platform>.bin` at `521x165`), batch convert folders, or inspect and export `.bin` files back to PNG.
- **Builds:** Manage build series, track versions, carry forward assets, and install builds directly to a Pocket SD card with backups.
- **Check:** Validate packages and installed cores on an SD card before booting on hardware, and diagnose common "not in menu" issues.
- **Diagnostics:** Scan `/System/Logs` and `/Memories/Screenshots`, decode `TAUD1` QR / `TPG` test reports, inspect `interact_persist.json`, export offline diagnostic `.zip` bundles, and mark cards as Real or Test (`.omega-role`).
- **MCP & Skill:** Built-in Streamable HTTP MCP server (`http://127.0.0.1:41737/mcp`) plus the bundled `analogue-pocket-dev` skill and knowledge base (`http://127.0.0.1:41737/skill/SKILL.md`), with GitHub auto-updates, `/learn` PR capture, one-click AI client config, LAN Bearer auth, and optional background tray mode.
- **Built-in Auto-Updates:** Automatically checks GitHub Releases for new desktop versions (also accessible anytime from the sidebar footer or tray menu **Check for Updates…**), verifies `SHA256SUMS.txt` and bundle signatures, and updates & relaunches in-place.

## Connect AI Agents (MCP & Skill)

### Option 1: Live Desktop App (Zero Config)

While **Analogue Pocket Dev Tools** is open (or running in the menu bar), it exposes the MCP server and skill docs automatically:

- **MCP HTTP Endpoint:** `http://127.0.0.1:41737/mcp` (localhost-only Origin checks; automatic Bearer token auth when exposed on LAN)
- **Skill Markdown (`SKILL.md`):** `http://127.0.0.1:41737/skill/SKILL.md`

One-click setup buttons for supported local clients and skill folders are available inside the **MCP & Skill** tab.

### Option 2: Local `apdt` CLI (stdio)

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

Or run the standalone HTTP server from the terminal: `apdt mcp --http [--port 41737] [--lan] [--token SECRET]`.

The MCP server implements MCP `2025-06-18` (with `2025-03-26` and `2024-11-05` fallback) and exposes **35 tools**, **5 resources**, **2 resource templates**, and **5 prompts**. See the full tool schemas, HTTP endpoints, security model, and client snippets in [`docs/CLI_AND_MCP.md`](docs/CLI_AND_MCP.md#2-mcp-architecture-transports--security).

## CLI Quick Reference

```bash
apdt mcp [--http] [--port N] [--lan] [--token SECRET]
apdt auth <status|login|logout> [--client-id ID] [--save-client-id] [--json]
apdt scaffold <dest-dir|zip> --author A --shortname S --platform P [--rbf file] [--json]
apdt reverse-rbf <src.rbf> <dest.rbf_r> [--json]
apdt convert-image <src> <dest.bin> [--slot icon|platform] [--fit contain|cover|stretch] [--json]
apdt decode-bin <src.bin> <dest.png> [--json]
apdt lint <package.zip|core-dir> [--json]
apdt check-card <card-root> [--json]
apdt quartus-report <dir> [--summary] [--max-unconstrained N] [--max-warnings N] [--max-ram-blocks N] [--no-clocks] [--json]
apdt quartus-compare <baseline-dir> <candidate-dir> [--max-ram-diffs N] [--include-unchanged-rams] [--json]
apdt report-code <image.png|jpg> [--native WxH] | --text 'TAUD1:...' | --code 'XXXXXX-...' [--json]
apdt settings <interact_persist.json> [--json]
apdt screenshots <card-root> [--json]
apdt role <card-root> [real|test] [--json]
apdt diag <card-root> [dest-dir] [--limit N] [--json]
apdt validate-submit <owner/repo> [--title NAME] [--asset-filter REGEX] [--content-path PATH] [--json]
```

Full flag details, JSON schemas, and environment variables (`APDT_CONFIG_DIR`, `APDT_GITHUB_OAUTH_CLIENT_ID`, `APDT_MCP_TOKEN`) are documented in [`docs/CLI_AND_MCP.md`](docs/CLI_AND_MCP.md#1-apdt-cli-reference).

## GitHub Sign-In

Release builds include a public GitHub OAuth Client ID for **Device Flow** sign-in (no client secret needed). You can also authenticate via an existing `gh` CLI session, a Personal Access Token, or your own OAuth Client ID (`--client-id` / `APDT_GITHUB_OAUTH_CLIENT_ID`). Credentials are stored with `0600` permissions in your user config directory (`com.alfatreze.analogue-pocket-dev-tools`).

## License

MIT — see [`LICENSE`](LICENSE).
