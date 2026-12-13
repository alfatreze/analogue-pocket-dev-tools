# Analogue Pocket Dev Tools

Cross-platform desktop app, `apdt` CLI, and built-in MCP server for authoring, testing, debugging, building, and publishing **Analogue Pocket** openFPGA cores.

> **Developer Reference:** See [`docs/CLI_AND_MCP.md`](docs/CLI_AND_MCP.md) for complete documentation of every `apdt` CLI subcommand, flag, environment variable, MCP transport/security rule, resource, prompt, and all **49 MCP tools** in strict 1:1 CLI parity.

## Download & Install

Pre-built installers and standalone CLI binaries are available on [GitHub Releases](https://github.com/alfatreze/analogue-pocket-dev-tools/releases):

- **Desktop App:** `.dmg` (macOS Apple Silicon & Intel), `.msi` / `-setup.exe` (Windows x64), `.AppImage` / `.deb` (Linux x64)
- **CLI & MCP (`apdt`):** `apdt-macos-arm64.tar.gz`, `apdt-macos-x64.tar.gz`, `apdt-windows-x64.zip`, `apdt-linux-x64.tar.gz` — extract `apdt` (or `apdt.exe`) onto your `PATH`
- **Build from source:** `cargo build --release --package apdt-cli` (outputs `target/release/apdt`)
- **Install your own build everywhere:** `scripts/install-local.sh` builds release `apdt`, installs it into every location the app keeps in sync (`~/.cargo/bin`, `~/.local/bin`, `/usr/local/bin` if present) plus any other `apdt` on `PATH`, prints `which -a apdt` with each copy's `--version`, and exits non-zero (3) if any copy on `PATH` differs from the new build. Restart running `apdt mcp` servers afterwards.

### macOS First Launch

The macOS build uses an ad-hoc signature and has no Apple notarization (the Windows and Linux installers are unsigned):

- After dragging **Analogue Pocket Dev Tools.app** to **Applications** and opening it once, go to **System Settings → Privacy & Security** and click **Open Anyway**.
- If macOS reports that the app *"is damaged and can't be opened"*, clear the download quarantine flag once and open normally:

```bash
xattr -cr "/Applications/Analogue Pocket Dev Tools.app"
```

## What's Included

- **Package Editor:** Open any core `.zip`, unpacked folder, or SD card core. Edit metadata, hardware capabilities (`Dock`, `Analog Out`, `Link Port`, `Sleep`, cartridge adapter), artwork, ecosystem metadata (`updaters.json`, `instance-packager.json`), raw `.rbf` -> `.rbf_r` replacement bitstreams, and config JSON files alongside a live **openFPGA Library** card preview, then save `.zip`, export to Builds, or submit to `openfpga-library/analogue-pocket` from the **Export** tab.
- **Image Editor:** Place a PNG, JPEG or existing Pocket `.bin` on the exact Pocket canvas (`Cores/<id>/icon.bin` at `36x36` or `Platforms/_images/<platform>.bin` at `521x165`): drag to position, scroll or use the controls to scale, rotate and flip, switch between smooth and sharp-pixel resampling, invert, brightness, contrast, pure black and white, pencil and eraser touch-ups, undo and redo, and a Pocket view that shows exactly what is written. Save the result as a `.bin` or PNG, batch convert many images, or open an existing `.bin` to edit it or export it to PNG. The same edits are scriptable with `apdt edit-image`.
- **Builds:** Manage build series, track versions, carry forward assets, and install builds directly to a Pocket SD card with backups and SHA-256 verification.
- **Check:** Validate packages and installed cores on an SD card before booting on hardware, and diagnose common "not in menu" issues.
- **Diagnostics:** Scan `/System/Logs` and `/Memories/Screenshots`, decode `TAUD1` QR / `TPG` / `pocket-testkit` pixel-grid reports, inspect `interact_persist.json`, export offline diagnostic `.zip` bundles, and mark cards as Real or Test (`.omega-role`).
- **Quartus VM:** Dedicated monitor and configuration view for shared SSH Linux/UTM Quartus build VMs — live CPU load, memory pressure, and disk space meters with alerts, per-folder disk footprint breakdown, active Quartus process attribution (`apdt` jobs vs external users), separate **Queue** (running jobs and waiting ones you can drag into a new start order, hold, start now or cancel, and pause or resume a running fit) and **History** (finished jobs with ran/queued/paused/total times, phases and why a job failed) tabs, detached `flock`-queued job cancellation, per-batch item progress and `waiting on` blockers, history-based ETA (labelled `est`), job notifications (finished, error seen, queued too long, VM unreachable), and 10s auto-refresh.
- **Menu-bar popover:** A glass popover from the tray icon shows simplified Quartus VM usage and fit progress, the MCP server status with an on/off toggle, and an update notice. The tray icon and the Dock icon carry a colored count of busy VM cores (green, blue, yellow, red by load). Optional background polling keeps both current while the popover is closed.
- **Quartus fits widget (macOS):** a small, medium and large desktop widget shows the fits in progress: a segmented progress bar per fit, phases, ETA (`est`), batch items and an error marker, rotating through several fits. Turn it on in **Settings → macOS widget**; it is off by default. See [`src-tauri/widget/README.md`](src-tauri/widget/README.md).
- **MCP Server:** Built-in Streamable HTTP MCP server (`http://127.0.0.1:41737/mcp`) exposing **49 tools** with one-click client configuration for Claude Code, Cursor, Codex, and Windsurf, LAN Bearer token auth, macOS Files & Folders permission shortcut, live request log, and optional background tray mode.
- **Skill & KB:** Bundled, GitHub-auto-updating `analogue-pocket-dev` openFPGA skill and evidence-graded Knowledge Base (`http://127.0.0.1:41737/skill/SKILL.md`), with full-text search and trust-level filtering shown straight on **Browse**, a **Learn & Pull Requests** tab for `/learn` submissions, and a separate **Sync** tab for updates, the direct HTTP URL, and local skill folders.
- **Built-in Auto-Updates:** Automatically checks GitHub Releases for new desktop versions, includes an in-app **Release History & Changelog** viewer, verifies `SHA256SUMS.txt` and bundle signatures, and updates & relaunches in-place.

## Quartus Analysis & Remote Fit Workflow

`apdt` ships first-class Quartus Prime report diagnostics and disconnect-proof remote SSH/UTM fit orchestration:

- **`apdt quartus-report` / `pocket_quartus_report`:** Parses Cyclone V (`5CEBA4F23C8`) ALMs, registers, M10K blocks, MLAB bits, DSPs, PLLs, `Fitter RAM Summary` instances, 4-corner timing slacks (setup, hold, recovery, removal, Fmax), unconstrained paths, and SDC/RAM warnings grouped by message ID (suppressing benign `"Inferred ... megafunction"` and `"synthesized away"` noise by default).
- **`apdt quartus-compare` / `pocket_quartus_compare`:** Diffs two report directories side by side (resources, registers, MLAB bits, 4-corner slacks, RAM inference messages, and per-RAM deltas with hash/prefix/Clash-renumbering normalization and `--entries` plain-text breakdown).
- **`apdt quartus-fit` / `pocket_quartus_fit_*`:** Syncs sources via `rsync`, runs several fits concurrently up to a cap sized from the VM's CPU and memory (`apdt quartus-fit config --max-concurrent <n|auto>`), queues FIFO when full or low on memory and counts external Quartus processes against the limit (`--if-busy queue|refuse`), injects `--top`, `--virtual-pins`, `--seed`, `--optimization-mode`, `--set-global KEY=VALUE`, explicit `--verilog`/`--sdc`, and Clash `--sanitize-identifiers` on the VM copy, detaches cleanly (`setsid` + `nohup` + `trap '' HUP`), `--set-param [SCOPE:]NAME=VALUE` module parameter overrides (via the QSF or by rewriting the one matching declaration, with a map-report check), `--map-only` runs for quick synthesis checks, `status --brief` one-line phase and ETA polling, prints queue position and estimated start/finish, `adopt` registers a run started outside apdt, and pulls/compares finished reports in one command.
- **Waiting, events and results:** `apdt quartus-fit wait|run|watch` survive SSH blips (retry with back-off, `--max-unreachable-secs`) and exit with documented codes (`0` ok, `10` failed, `11` canceled, `12` lost, `20` timeout, `30` VM unreachable, `40` not found). `events` / `watch` give a derived, append-only event stream (queued, started, phases, batch items, errors, terminal state, pulled, results with ALM/registers/M10K/DSP/slack/Fmax and baseline deltas). `pull` always writes a `_apdt_job/` record with a SHA-256 manifest, even for failed jobs. `history` reads the local job registry, and `cancel` stops exactly one named job.

## Connect AI Agents (MCP & Skill)

### Option 1: Live Desktop App (Zero Config)

While **Analogue Pocket Dev Tools** is open (or running in the menu bar), it exposes the MCP server and skill docs automatically:

- **MCP HTTP Endpoint:** `http://127.0.0.1:41737/mcp` (localhost-only Origin checks; automatic Bearer token auth when exposed on LAN)
- **Skill Markdown (`SKILL.md`):** `http://127.0.0.1:41737/skill/SKILL.md`

One-click setup buttons for local MCP clients live in **MCP Server**, and one-click skill folder sync lives in **Skill & KB**.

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

The MCP server implements MCP `2025-06-18` (with `2025-03-26` and `2024-11-05` fallback) and exposes **49 tools**, **5 resources**, **2 resource templates**, and **5 prompts**. See the full tool schemas, HTTP endpoints, security model, and client snippets in [`docs/CLI_AND_MCP.md`](docs/CLI_AND_MCP.md#2-mcp-architecture-transports--security).

## CLI Quick Reference

Every MCP tool has a dedicated CLI command and can also be invoked generically via `apdt call <tool> [<json>|--args-file <path>|-]`.

```bash
apdt --version | -V | version [--json]
apdt tools [--json]
apdt call <tool> [<json>|--args-file <path>|-]
apdt mcp [--http] [--port N] [--lan] [--token SECRET]
apdt auth <status|login|logout> [--client-id ID] [--save-client-id] [--json]
apdt build <plan|run|list> ... [--json]
apdt scaffold <dest-dir|zip> --author A --shortname S --platform P [--rbf file] [--json]
apdt package <open|edit> ... [--json]
apdt reverse-rbf <src.rbf> <dest.rbf_r> [--known-hash sha256] [--json]
apdt verify-bitstream <source> [<target.rbf_r> | --card root --core-id id] [--json]
apdt convert-image <src> <dest.bin> [--slot icon|platform] [--fit contain|cover|stretch] [--json]
apdt edit-image <src> <dest.png> --op <edit>... [--json]
apdt decode-bin <src.bin> <dest.png> [--json]
apdt lint <package.zip|core-dir> [--json]
apdt quartus-report [<dir>] [--summary] [--ram-warnings] [--all-ram-warnings] [--max-unconstrained N] [--max-warnings N] [--max-ram-blocks N] [--no-clocks] [--json]
apdt quartus-compare <baseline-dir> <candidate-dir> [--entries] [--max-ram-diffs N] [--include-unchanged-rams] [--json]
apdt jtag <probe|flash> ... [--json]
apdt quartus-fit <config|start|status|history|cancel|start-now|pause|resume|reorder|adopt|events|watch|wait|pull|run> ... [--json]
apdt card <list|check|install-plan|install|eject|role> ... [--json]
apdt check-card <card-root> [--core-id id] [--only-issues] [--json]
apdt report-code <image.png|jpg> [--native WxH] [--rows|--table] [--grep <text>] | --text 'TAUD1:...' | --code 'XXXXXX-...' [--json]
apdt settings <interact_persist.json> [--mode settings|check_summary] [--json]
apdt screenshots <card-root> [--json]
apdt role <card-root> [real|test] [--json]
apdt diag <card-root> [dest-dir] [--limit N] [--json]
apdt validate-submit <owner/repo> [--title NAME] [--asset-filter REGEX] [--content-path PATH] [--json]
apdt submit <owner/repo> [--title NAME] [--asset-filter REGEX] [--content-path PATH] --confirm [--json]
apdt skill <list|status|sync|search|read|learn|queue|validate|queue-remove|submit-pr> ... [--json]
```

Full flag details, JSON schemas, and environment variables (`APDT_CONFIG_DIR`, `APDT_GITHUB_OAUTH_CLIENT_ID`, `APDT_MCP_TOKEN`, `APDT_SKILL_DIR`) are documented in [`docs/CLI_AND_MCP.md`](docs/CLI_AND_MCP.md#1-apdt-cli-reference).

## GitHub Sign-In

Release builds include a public GitHub OAuth Client ID for **Device Flow** sign-in (no client secret needed). You can also authenticate via an existing `gh` CLI session, a Personal Access Token, or your own OAuth Client ID (`--client-id` / `APDT_GITHUB_OAUTH_CLIENT_ID`). Credentials are stored with `0600` permissions in your user config directory (`com.alfatreze.analogue-pocket-dev-tools`).

## License

MIT — see [`LICENSE`](LICENSE).
