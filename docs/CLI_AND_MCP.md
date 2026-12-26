# `apdt` CLI & MCP Server Reference

Complete developer reference for the **`apdt`** command-line interface and the built-in **Model Context Protocol (MCP)** server shipped in both the `apdt` binary and the **Analogue Pocket Dev Tools** desktop application (`v0.6.4`).

> [!TIP]
> Most `apdt` CLI subcommands accept `--json` for machine-readable output, the desktop app automatically keeps a user-writable `apdt` CLI synced into `PATH` from its bundled sidecar, and the MCP server exposes the exact same underlying `apdt-core` engine over **Streamable HTTP** (`127.0.0.1:41737/mcp`) and **stdio** (`apdt mcp`).

## Table of Contents

- [1. `apdt` CLI Reference](#1-apdt-cli-reference)
  - [Global Behavior, Parity & Environment Variables](#global-behavior-parity--environment-variables)
  - [Discovery, Generic Tool Calls & Server/Auth Commands](#discovery-generic-tool-calls--serverauth-commands)
  - [Core Building, Packaging & Image Commands](#core-building-packaging--image-commands)
  - [SD Card, Diagnostics, Submission & Skill KB Commands](#sd-card-diagnostics-submission--skill-kb-commands)
- [2. MCP Architecture, Transports & Security](#2-mcp-architecture-transports--security)
  - [Protocol Versions & Capabilities](#protocol-versions--capabilities)
  - [HTTP Endpoints & Limits](#http-endpoints--limits)
  - [Origin Security, Sessions & LAN Bearer Auth](#origin-security-sessions--lan-bearer-auth)
  - [Client Configuration Matrix](#client-configuration-matrix)
- [3. MCP Tools Reference (49 Tools)](#3-mcp-tools-reference-49-tools)
  - [Shared Object Schemas](#shared-object-schemas)
  - [Core Building & Quartus Analysis](#core-building--quartus-analysis)
  - [Package Authoring & Linting](#package-authoring--linting)
  - [Artwork Conversion (`.bin` <-> PNG/JPEG)](#artwork-conversion-bin---pngjpeg)
  - [SD Card Discovery & Safe Installation](#sd-card-discovery--safe-installation)
  - [Diagnostics, Builds & Tau-Specific Tools](#diagnostics-builds--tau-specific-tools)
  - [openFPGA Library Submission](#openfpga-library-submission)
  - [Skill & Knowledge Base (`analogue-pocket-dev`)](#skill--knowledge-base-analogue-pocket-dev)
- [4. Resources, URI Templates, Prompts & Completions](#4-resources-uri-templates-prompts--completions)
  - [Static Resources (5)](#static-resources-5)
  - [Resource URI Templates (2)](#resource-uri-templates-2)
  - [Prompts (5) & `completion/complete`](#prompts-5--completioncomplete)
- [5. Error Codes & Workflow Recipes](#5-error-codes--workflow-recipes)
  - [JSON-RPC 2.0 & HTTP Status Codes](#json-rpc-20--http-status-codes)
  - [End-to-End MCP Request Examples](#end-to-end-mcp-request-examples)

---

## 1. `apdt` CLI Reference

### Global Behavior, Parity & Environment Variables

- **Binary:** `apdt` (Unix) / `apdt.exe` (Windows), packaged separately in release archives or built with `cargo build --release --package apdt-cli`.
- **1:1 MCP Parity Invariant:** Every one of the **49 MCP tools** has a dedicated first-class CLI command **and** can also be invoked generically via `apdt call <tool> [<json>|--args-file <path>|-]`. Parity between `mcp::list_tools()` and the CLI is enforced automatically in CI by `cli_and_mcp_stay_in_strict_1_to_1_parity`. Run `apdt tools` (`--json`) to inspect the full live mapping.
- **Exit codes:** `0` on success; `1` on validation, I/O, network, or refusal error (diagnostic written as `error: <message>` to `stderr`).
- **`--json` flag:** Supported on all subcommands except `mcp`. Emits pretty-printed JSON to `stdout` instead of human-readable text. (`apdt call` always emits pretty JSON.)
- **`--help` / `-h` / `help`:** Prints CLI command summary (or subcommand usage when passed after any command/subcommand, e.g. `apdt quartus-fit --help`) and exits `0`.
- **`--version` / `-V` / `version [--json]`:** Prints the `apdt` CLI version alongside build git SHA and UTC build timestamp (`git_sha`, its alias `commit`, and `build_time`) and exits `0`. The MCP `serverInfo.version` is `<crate version>+<commit>` (semver build metadata) so a client can tell which build answered; running `apdt mcp` servers keep their old binary until the client restarts them.

| Variable | Used By | Purpose |
| --- | --- | --- |
| `APDT_CONFIG_DIR` | `apdt auth`, `apdt mcp`, `apdt skill`, `apdt submit` | Overrides the config directory storing `github_auth.json`, `github_oauth_config.json`, and skills cache. Defaults to the platform config directory (`com.alfatreze.analogue-pocket-dev-tools`). |
| `APDT_SKILL_DIR` | `apdt skill`, `apdt mcp` | Overrides the active `analogue-pocket-dev` skill root directory. |
| `APDT_GITHUB_OAUTH_CLIENT_ID` | `apdt auth` | GitHub OAuth App Client ID for Device Flow login when `--client-id` is not passed and no saved client ID exists. |
| `APDT_MCP_TOKEN` | `apdt mcp --http` | Bearer token used to protect the HTTP server when `--token` is not passed. |

---

### Discovery, Generic Tool Calls & Server/Auth Commands

#### `apdt tools` & `apdt call`

Inspect the live 1:1 MCP↔CLI tool matrix or invoke any MCP tool directly by name with JSON arguments (file, inline JSON, or `-` for stdin).

```bash
apdt tools [--json]
apdt call <mcp-tool-name> [<json> | --args <json> | --args-file <path> | -]
```

#### `apdt mcp`

Starts the MCP JSON-RPC 2.0 server over **stdio** (default) or **Streamable HTTP** (`--http`).

```bash
apdt mcp [--http] [--port <u16>] [--host <addr>] [--lan] [--token <secret>] [-h|--help]
```

| Flag | Default | Description |
| --- | --- | --- |
| `--http` | off (stdio) | Serve MCP Streamable HTTP + `/skill/*` + `/health` endpoints instead of stdin/stdout JSON-RPC. |
| `--port <u16>` | `41737` | TCP listen port (`0` selects an ephemeral OS-assigned port). |
| `--host <addr>` | `127.0.0.1` | Bind address for HTTP mode. |
| `--lan` | off | Binds `0.0.0.0` (overrides `--host`). Automatically generates a CSPRNG Bearer token unless `--token` or `APDT_MCP_TOKEN` is set, and prints the active `Bearer <token>` line to `stderr`. |
| `--token <secret>` | none | Enforces `Authorization: Bearer <secret>` on HTTP endpoints even on loopback binds. |
| `-h`, `--help` | | Prints this usage and exits `0` without starting a server. |

> [!NOTE]
> `apdt mcp` wires live host callbacks for `pocket_skill_sync`, `pocket_skill_submit_pr`, and `pocket_openfpga_submit` using credentials stored via `apdt auth login` or an active `gh` CLI login (`gh auth token`).

#### `apdt auth`

Manage the linked GitHub account used by `pocket_openfpga_submit`, `pocket_skill_sync`, and `pocket_skill_submit_pr`. Credentials are stored with `0600` permissions on Unix.

```bash
apdt auth status [--client-id <id>] [--json]
apdt auth login  [--client-id <id>] [--save-client-id] [--json]
apdt auth logout [--json]
```

| Subcommand & Flags | Description |
| --- | --- |
| `status` | Reports sign-in state (`connected`, `method`: `device_oauth` \| `gh_cli` \| `pat` \| `none`, `login`, `oauth_configured`, `oauth_source`, masked `oauth_client_id_hint`, and `config_dir`). |
| `login` | Runs GitHub OAuth Device Flow (RFC 8628), prints the verification URL + user code to `stderr`, opens the browser, polls for authorization, and writes `github_auth.json`. `--json` output intentionally redacts the raw OAuth token. |
| `--client-id <id>` | Explicit GitHub OAuth Client ID (`Ov23...` or 20-char hex). |
| `--save-client-id` | Persists `--client-id` to `github_oauth_config.json` in `APDT_CONFIG_DIR`. |
| `logout` | Removes stored OAuth credentials (`github_auth.json`). |

---

### Core Building, Packaging & Image Commands

#### `apdt build`

Dry-run a core build (`pocket_plan_build`), compile/assemble an installable core `.zip` + `.build.json` (`pocket_build_core`), or scan existing build series (`pocket_builds_list`).

```bash
apdt build plan [<spec.json|json|->] [--rbf <raw.rbf> --template <zip|dir|card> [--core-id <id>] --shortname <S> --version <V> [--date YYYY-MM-DD] [--description <D>] [--icon <png>]] [--known-hash <sha256>...] [--json]
apdt build run  [<spec.json|json|->] <out-dir> [--rbf <raw.rbf> --template <zip|dir|card> [--core-id <id>] --shortname <S> --version <V> [--date YYYY-MM-DD] ...] [--json]
apdt build list <builds-dir> [--suggest-next <from>] [--field core_id|shortname|version|file] [--json]
```

#### `apdt package`

Inspect (`pocket_package_open`) or patch-and-save (`pocket_package_edit_save`) an existing core `.zip`, unpacked folder, or installed SD-card core.

```bash
apdt package open <zip|dir|card-root> [--core-id <id>] [--previews] [--json]
apdt package edit <zip|dir|card-root> <dest.zip> --edits <patch.json|inline-json|-> [--core-id <id>] [--json]
```

#### `apdt scaffold`

Create a lint-ready openFPGA package directory or `.zip` containing all 7 required JSON manifests (`audio.json`, `core.json`, `data.json`, `input.json`, `interact.json`, `variants.json`, `video.json`), `Platforms/<id>.json`, plus optional bit-reversed bitstream and monochrome artwork.

```bash
apdt scaffold <dest-dir-or-zip> --author <author> --shortname <name> --platform <id> \
  [--version <ver>] [--description <text>] [--rbf <raw.rbf>] [--icon <img.png>] [--banner <img.png>] [--json]
```

| Flag | Default | Description |
| --- | --- | --- |
| `--author` | *required* | Core author namespace (forms `<author>.<shortname>`). |
| `--shortname` | *required* | Core shortname displayed in openFPGA menus. |
| `--platform` | *required* | Target platform ID (`Platforms/<id>.json`). |
| `--version` | `0.1.0` | Release version string (`metadata.version`). |
| `--description` | `""` | Core description (`metadata.description`). |
| `--rbf` | none | Raw Quartus `.rbf` bitstream; validated and bit-reversed into `bitstream.rbf_r`. |
| `--icon` | none | Host PNG/JPEG encoded to `Cores/<id>/icon.bin` (`36×36`, `contain`). |
| `--banner` | none | Host PNG/JPEG encoded to `Platforms/_images/<id>.bin` (`521×165`, `contain`). |

#### `apdt reverse-rbf` & `apdt verify-bitstream`

Bit-reverse a raw Quartus `.rbf` bitstream byte-by-byte into an Analogue Pocket `.rbf_r` file (rejecting empty/blank files, `.sof`/`.pof`, already-reversed `.rbf_r`, or optional `--known-hash` converted SHAs), and verify target/installed bitstreams against raw `.rbf`, `.rbf_r`, or `.build.json` hashes.

```bash
apdt reverse-rbf <src.rbf> <dest.rbf_r> [--known-hash <sha256>...] [--json]
apdt verify-bitstream <source.rbf|.rbf_r|.build.json> [<target.rbf_r> | --card <root> --core-id <id> [--bitstream <name>]] [--json]
```

#### `apdt convert-image` & `apdt decode-bin`

Convert host PNG/JPEG images to Analogue Pocket 16bpp monochrome `.bin` (`[brightness_u8, 0x00]`, stored rotated 90° CCW) or export existing `.bin` assets back to PNG.

```bash
apdt convert-image <src> <dest.bin> [--slot icon|platform] [--fit contain|cover|stretch] [--json]
apdt edit-image <src> <dest.png> --op <edit> [--op <edit>]... [--json]
apdt decode-bin <src.bin> <dest.png> [--json]
```

**Editing before converting.** `edit-image` (MCP `pocket_edit_image`, with an `ops` array) applies the same pixel-exact edits as the app's image editor to a PNG, JPEG or Pocket `.bin` and writes a PNG that `convert-image` can take. Edits run in the order given and never smooth the image (nearest-neighbour only): `flip-h`, `flip-v`, `rotate-cw`, `rotate-ccw`, `invert`, `grayscale`, `threshold[:N]` (default 128), `brightness:N` and `contrast:N` (-100..100), `crop:x,y,w,h`, `resize:WxH|icon|platform` (stretch), `fit:WxH|icon|platform` (keeps the shape, transparent padding), `pixel:x,y,#rrggbb|clear`, `rect:x,y,w,h,#rrggbb|clear`, `fill:x,y,#rrggbb|clear[,tolerance]`. Example: `apdt edit-image art.png icon.png --op crop:0,0,64,64 --op fit:icon --op threshold:128`. The result is `{dest, width, height, ops_applied}`; a bad edit names the failing step and changes nothing on disk.

| Option | Values | Dimensions / Notes |
| --- | --- | --- |
| `--slot` | `icon` (default), `platform` | `icon` = `36×36` (`2,592` bytes, `Cores/<id>/icon.bin`); `platform` = `521×165` (`171,930` bytes, `Platforms/_images/<id>.bin`). |
| `--fit` | `contain` (default), `cover`, `stretch` | Aspect handling on non-matching input aspect ratios (`contain` pads background color cleanly; `cover` center-crops). |

#### `apdt lint`

Run official Analogue Pocket pre-flight checks on a `.zip` package or unpacked package directory (JSON schema completeness, 16-variable `interact.json` UI limit, zip safety bounds, FAT32 path safety, and bitstream sanity).

```bash
apdt lint <package.zip|core-dir> [--json]
```

#### `apdt quartus-report` & `apdt quartus-compare`

Analyze Quartus Prime `.map.rpt` / `.fit.rpt` / `.sta.rpt` reports against Analogue Pocket Cyclone V (`5CEBA4F23C8`) resource & timing budgets (including worst-corner/clock slack labels, Registers, MLAB bits, and actionable `.map.rpt` RAM/MLAB inference diagnostics grouped by message ID with uninferred/conversion messages first and benign `Inferred ... megafunction` Info lines + `"synthesized away"` noise suppressed by default), or compare two report directories side by side (normalizing transient auto-generated Quartus RAM hashes, sequential suffixes, renamed module prefixes, Clash numeric suffixes, and renumbered RAM instance chains/dimensions via `"renamed"` entries when diffing `Fitter RAM Summary` M10K/MLAB deltas). Use `--json --summary` for compact scriptable output (`ram_blocks` omitted by default unless `--max-ram-blocks` is passed), add `--ram-warnings` to include grouped actionable RAM & MLAB warnings even in `--summary` mode, `--all-ram-warnings` to include suppressed benign Info and `"synthesized away"` messages too, or `--entries` on `quartus-compare` to print per-RAM deltas and renames in plain text without parsing JSON.

```bash
apdt quartus-report [<dir>] [--map-rpt <file>] [--fit-rpt <file>] [--sta-rpt <file>] [--summary] [--ram-warnings] [--all-ram-warnings] [--max-unconstrained N] [--max-warnings N] [--max-ram-blocks N] [--no-clocks] [--json]
apdt quartus-compare <baseline-dir> <candidate-dir> [--entries] [--max-ram-diffs N] [--include-unchanged-rams] [--json]
```

#### `apdt quartus-fit`

Disconnect-proof remote Quartus fit orchestrator for any SSH-accessible Linux VM (including UTM Linux guests running Quartus). Uses `rsync` for source sync into per-job isolated `remote_dir` directories (`<remote_base_dir>/<job_id>` unless `--remote-dir` is set, expanding `~` / `~/` against remote `$HOME`), detects both active `flock` holds and external manual `quartus_*` processes (`--if-busy queue|refuse`, printing a queued-behind notice when `--if-busy queue` waits behind another job), reports live VM resource telemetry (`resources` CPU/load, RAM, disk, and folder usage) and per-process owner attribution (`active_processes` distinguishing `apdt` vs `external` jobs) in `quartus-fit status`, detaches each job on the VM via `setsid` + `nohup` (`trap '' HUP`) so `--if-busy queue` keeps waiting/running even if SSH drops or the local shell closes, automatically `cd`s into relative `--project` subdirectories (e.g. `src/fpga/ap_core.qpf`), optionally injects `VIRTUAL_PIN ON` (`--virtual-pins`, excluding `clk` by default unless overridden with `--virtual-pins-except <port|none>`), sets `--top`, `--seed`, `--optimization-mode`, repeatable `--set-global KEY=VALUE`, local QSF fragment appends (`--qsf-append <file>`), explicit `--verilog` / `--sdc` (enforcing `--local-src` upload/file guards), supports single-command MIF ROM swaps (`--update-mif <local.mif>` / `--mif-target <glob>`), sanitizes Clash IEEE-1364 escaped identifiers on VM copies (`--sanitize-identifiers`), and pulls outputs in order `output_files/` → project root → newest `*.fit/map/sta.rpt` discovered recursively under `remote_dir` up to depth 6 (failing cleanly if 0 files match) alongside `--extra-file` / `--glob` patterns and `.map/.fit/.sta/.asm.rpt`. **Baseline comparisons:** pull a previous fit's reports into `<baseline-dir>` (`apdt quartus-fit pull <job-id|--remote-dir dir> <baseline-dir>`), then compare with `apdt quartus-compare <baseline-dir> <candidate-dir>` or pass `--baseline <baseline-dir>` to `wait --pull` / `pull`. `--baseline` also accepts a job id: when the value is not an existing directory, that job is pulled to `<local-out-dir>.baseline-<id>` (reused if already pulled) and used as the baseline. The pull result reports `baseline_dir`, `baseline_age_secs` and, when the newest baseline report is more than 7 days old (or none is found), a `baseline_warning` that the text output prints as a `Warning:` line. Run `apdt quartus-fit --help` or `apdt quartus-fit <subcommand> --help` for full syntax.

```bash
apdt quartus-fit config [--host <user@vm>] [--port <n>] [--identity <key>] [--remote-base <dir>] [--quartus-bin <dir>] [--max-concurrent <n|auto>] [--mem-per-fit <MB>] [--mem-reserve <MB>] [--cores-per-fit <n>] [--test] [--json]
apdt quartus-fit start  [--local-src <dir>] [--remote-dir <dir>] (--project <qpf> [--revision <r>] | --top <entity> | --update-mif <local.mif> | --cmd <command>) [--mif-target <glob>] [--virtual-pins] [--virtual-pins-except <port>]... [--seed N] [--optimization-mode <mode>] [--set-global KEY=VALUE]... [--qsf-append <file>]... [--verilog <file>]... [--sdc <file>]... [--sanitize-identifiers] [--set-param [SCOPE:]NAME=VALUE]... [--set-param-via qsf|source] [--map-only] [--if-busy queue|refuse] [--label <tag>] [--agent <name>] [--project-name <name>] [--branch <name>] [--skip-sync] [--json]
apdt quartus-fit status [<job-id>] [--tail N] [--brief] [--cancel] [--limit N] [--state <s>] [--label-prefix <p>] [--project <name>] [--mine] [--json]
apdt quartus-fit history [--label-prefix <p>] [--project <name>] [--limit N] [--json]
apdt quartus-fit cancel <job-id> [--json]
apdt quartus-fit start-now <job-id> [--json]
apdt quartus-fit pause <job-id> [--json]
apdt quartus-fit resume <job-id> [--json]
apdt quartus-fit reorder <job-id>... [--json]
apdt quartus-fit adopt  <remote-dir> [--label <tag>] [--pid <n>] [--log <remote-file>] [--agent <name>] [--project-name <name>] [--branch <name>] [--json]
apdt quartus-fit events <job-id> [--after <seq>] [--wait-secs N] [--json]
apdt quartus-fit watch  <job-id>... [--until <kinds>] [--stream] [--any] [--poll-secs N] [--timeout-secs N] [--max-unreachable-secs N] [--queue-alert-mins N] [--stall-mins N] [--pull <out-dir> [--output-subdir <dir>] [--include-rbf] [--include-sof] [--manifest [--force]] [--extra-file <glob>]... [--baseline <dir|job-id>] [--full]] [--json]
apdt quartus-fit wait   <job-id> [--poll-secs N] [--timeout-secs N] [--max-unreachable-secs N] [--pull <out-dir>] [--output-subdir <dir>] [--include-rbf] [--include-sof] [--manifest [--force]] [--extra-file <glob>]... [--baseline <dir|job-id>] [--full] [--json]
apdt jtag probe [--idcode <hex8>] [--json]
apdt jtag flash <file.sof> [--cable <name>] [--idcode <hex8>] [--no-idcode-check] [--json]
apdt quartus-fit pull   (<job-id> | --remote-dir <dir>) <local-out-dir> [--output-subdir <dir>] [--include-rbf] [--include-sof] [--manifest [--force]] [--extra-file <glob>]... [--baseline <dir|job-id>] [--full] [--json]
apdt quartus-fit run    [all `start` options] [--poll-secs N] [--timeout-secs N] [--max-unreachable-secs N] [--pull <out-dir>] [--output-subdir <dir>] [--include-rbf] [--include-sof] [--manifest [--force]] [--extra-file <glob>]... [--baseline <dir|job-id>] [--full] [--json]
```

**Module parameter overrides (`--set-param [SCOPE:]NAME=VALUE`, repeatable; MCP `set_params`, `set_param_via`).** Overrides a (nested) module parameter without touching your tree. `--set-param-via qsf` (default) writes `set_parameter -name NAME VALUE [-to SCOPE]` lines into the revision's QSF (`SCOPE` is an instance path such as `top:u_gpu|raster:u1`; no scope means the top-level entity) and the sources stay untouched. When the compile ends, the log gets `apdt: set-param … confirmed in the map report` or `Warning (apdt): set-param … not confirmed: …` (the map report's parameter tables must list the value; a `localparam` or an inlined constant cannot be overridden this way, and vectors are listed in binary, so they show as unconfirmed). The warning never changes the job's exit status. `--set-param-via source` instead rewrites the default value of the one matching `parameter` declaration in the VM copy of the `.v`/`.sv` sources (`SCOPE` is the module name; limited to the `--verilog` files when given); it needs `python3` on the VM, fails the job before the compile unless exactly one declaration matches, and writes nothing when any override fails. Values may only contain letters, digits and `_ . + -` (plus `'` for the source method, e.g. `8'd5`). The overrides are validated before the sync, stored in the job record and the local registry (`set_param`), and shown in `history`.

**Brief status.** `status <job-id> --brief` prints one line (state, current phase with its elapsed time, total elapsed, exit code, ETA) and does not fetch the log tail; without a job id it prints the capacity line and one such line per queued or running fit. It is a CLI formatting option over the same `pocket_quartus_fit_status` call (MCP clients pass `tail_lines: 0` and read `active_fits` and `eta`).

**Running queued jobs in parallel.** A queued fit normally waits for a free slot. `apdt quartus-fit start-now <job-id>` (MCP `pocket_quartus_fit_start_now`, and the **Start** button next to a queued job in the app) starts that one job immediately, ignoring the queue order and the CPU/memory limits, so it runs alongside the running fits. It fails when the job is not queued.

**Pausing and resuming.** `apdt quartus-fit pause <job-id>` (MCP `pocket_quartus_fit_pause`, and the **Pause** button in the app) holds a **queued** job out of the line (the jobs behind it can start, and `resume` puts it back in its old place) or freezes a **running** job's whole process group with `SIGSTOP`; `apdt quartus-fit resume <job-id>` (the same tool with `resume: true`) continues it exactly where it stopped. A paused running job keeps its memory, so pausing frees CPU, not RAM. The job stays `queued` or `running`, and its status carries `paused: true` and `paused_secs` (the total time spent paused, so the time it really ran can be told). A paused job is never reported as `stalled`, `cancel` still works on it, and `start-now` on a held queued job starts it. Pause fails for a job that is not queued or running, is already paused, or was adopted from outside apdt; a VM reboot ends a paused job like any other.

**Reordering the queue.** `apdt quartus-fit reorder <job-id>...` (MCP `pocket_quartus_fit_reorder`, and drag and drop in the app's **Queue** tab) puts the listed **queued** jobs at the front of the line in the given order: the first one starts first when a slot frees. Queued jobs you do not list follow in arrival order; jobs that are not queued are skipped, and nothing is started, paused or canceled. The order is a `rank` file per queued job (`queue_rank` in the job list, 1 = next); a job submitted later without a rank waits behind the ranked ones. A paused (held) job keeps its rank and returns to it on resume. Hold and the queue order are honoured by the job's own `run.sh`, which is written when the job is submitted: jobs queued by apdt before v0.6.2 ignore both (the app marks them **Older job** and says so after you hold or reorder them), so resubmit those.

**Map-only runs, estimates and adoption.** `start`/`run --map-only` runs only Analysis & Synthesis (`quartus_map <project> [-c <rev>]`) for `--project`/`--top`; it cannot be combined with `--cmd` or `--update-mif`. Pass `--pull <dir>` to `run` to fetch the `.map.rpt` and print its summary. Map-only runs get their own duration estimate, separate from full compiles. `start` and `run` print the queue position, the estimated start (when queued) and the estimated finish in local time, from the median of the last three finished fits with the same label family and project (`est`; nothing is shown without such a fit). `apdt quartus-fit adopt <remote-dir> --label <tag> [--pid <n>] [--log <remote-file>] [--project-name <name>]` registers a run that was started outside apdt: the job gets a record on the VM and in the local registry, a detached watcher records the end, and `status`, `wait`, `events`, `pull` and `cancel` then work on its job id. `cancel` terminates the followed process (the oldest Quartus process of the run). Without `--log` the job has no phase or progress detail.

**Concurrent fits.** Several fits can run on the VM at once, up to a cap that is sized from the VM's resources: `min((RAM - reserve) / mem_per_fit, cores / cores_per_fit)`, clamped to 1-16 (defaults: 6144 MB per fit, 2 cores per fit, reserve `max(1 GB, 10% RAM)`; unknown memory means 1, i.e. serial). `--max-concurrent <n>` overrides the automatic cap (`auto` clears it); `--mem-per-fit`, `--mem-reserve` and `--cores-per-fit` tune the estimate. Guards: admission is FIFO; a fit starts only when it is first in the queue and a slot is free and the VM has enough available memory for it on top of what running fits are still expected to use; a lone fit is never blocked; Quartus processes of other users count against the cap and the memory check; slots of dead wrappers are ignored and pruned. `status` reports a `capacity` object (`max_concurrent`, `running`, `running_own`, `running_external`, `queued`, `mem_available_mb`, `can_start`, `reason`); `lock_busy` / `vm_busy` now mean "no free slot", and `--if-busy refuse` refuses only in that case.

**Events and `watch` (MCP `pocket_quartus_fit_events`; `watch` is a CLI-only loop over it, like `wait`).** `events <job-id>` prints the job's *derived* events and `--json` returns `{job, events[], next_after, terminal, signals, status}` (`signals` = the watcher inputs of that snapshot: VM clock, `fit.log` size/age, quartus CPU, `waiting_on`, external quartus processes; `status` = the `pocket_quartus_fit_status` payload for the job). Each call is one read-only SSH round trip (nothing is written on the VM). `--after N` (MCP `after`) returns only events with `seq > N`; `--wait-secs N` (MCP `wait_secs`, 0-55, default 0; larger is rejected, exit 2) long-polls in 10 s steps and returns as soon as a new event exists, the job is terminal, or `N` seconds passed, so every MCP call stays well under a client timeout.

Events are a pure function of one snapshot of the job record (`meta.env`, `exit_code`, `canceled`, liveness, `events.ndjson`, `waiting_on`, `fit.log` milestones, the map report's settings table) and are **append-only**: deriving from a later snapshot returns the earlier list as a prefix (ordering = record order, then `fit.log` line number, then the terminal event; no mtimes, no local clock). Jobs started by older apdt versions (no `events.ndjson`, no `waiting_on`) derive `queued`/`started`/terminal events from `meta.env`. New jobs additionally write `events.ndjson` (one JSON line each for `queued`, every change of blocker as `waiting_on`, `started`, `finished`) and, while queued, `waiting_on` (refreshed every 60 s; holder job/label/agent/project and process *names*, pids, elapsed and project folder of blocking `quartus_*` processes, never command lines; removed when the job starts), both written only by the job's own `run.sh` inside its own job directory.

```json
{"v":1,"id":"fit-1796296248-x:phase_finished:map","seq":5,"ts":"2026-12-03T10:38:28Z","job_id":"fit-1796296248-x","label":"x","project":"proj","agent":"claude-code","kind":"phase_finished","severity":"info","terminal":false,"source":"vm","msg":"map finished in 18m28s","data":{"phase":"map","elapsed_secs":1108,"peak_memory":"1250 megabytes","ts_estimated":true}}
```

`ts` is RFC 3339 UTC, `severity` is `info|warn|error`, `terminal` is true only for `succeeded|failed|canceled|lost`, unknown fields must be ignored, `v` changes only for breaking changes. `id` is stable for `source:"vm"` events (`<job>:<kind>[:<qualifier>]`); timestamps of log-derived events (`phase_*`, `error_seen`) are estimates from the job start plus the elapsed times printed in the log (`ts_estimated`), because `fit.log` carries no timestamps. `eta` is not emitted yet (M3).

| kind | source | data |
|---|---|---|
| `queued` | vm | `queued_at`, `queued_behind` |
| `waiting_on` | vm | `holder_job_id`, `holder_label`, `holder_agent`, `holder_project`, `external_procs[]` (`name`, `pid`, `elapsed`, `project`), `reason`, `running`, `max_concurrent`; one event per change of blocker |
| `started` | vm | `started_at`, `queue_wait_secs` |
| `phase_started` / `phase_finished` | vm | `phase` (`map`/`fit`/`asm`/`sta`), `elapsed_secs`, `peak_memory` (finished is emitted once the log's `Elapsed time:` line is seen, or when the next phase or the terminal state shows) |
| `settings_confirmed` / `settings_mismatch` | vm | `requested{}`, `found{}`, `missing[]`; once, right after `map`, comparing the requested seed / optimization mode / set-global keys with the map report's settings table (keys are matched by normalised name, e.g. `Optimization Technique` = `OPTIMIZATION_TECHNIQUE`; keys the table does not list are reported in `missing[]`, nothing is claimed if none is found) |
| `error_seen` | vm | first `Error (n):` / `Error:` line of `fit.log`, once per job: `error_id`, `message` (truncated to 300 chars), `phase` |
| `succeeded` / `failed` / `canceled` / `lost` | vm | `exit_code`, `duration_secs`, `phase_at_end`, `first_error`, `fail_reason` |
| `queue_long` | watcher | queued longer than `--queue-alert-mins` (default 60), once: `queued_secs`, last `waiting_on` |
| `stalled` | watcher | running with no `fit.log` growth and quartus CPU under 1 % for `--stall-mins` (default 20); once per stall episode: `last_log_line_age_secs`, `cpu_percent` |
| `vm_unreachable` / `vm_reachable` | watcher | `since`, `error` (one line) / `since`, `down_secs` |
| `external_quartus` | watcher | a non-apdt quartus process (cwd outside the job's directory) appeared while the job runs: `procs[]` |
| `pulled` / `results` | watcher | after `--pull`: `local_dir`, `files`, `manifest` / `summary` (flat: `alms`/`registers`/`m10k`/`dsp` used+total, `setup`/`hold` slack with `corner` and `clock`, `fmax[]` per clock at its slowest corner, `timing_met`, and `delta_vs_baseline` with `--baseline`), plus the raw `resources`, `timing` (+ `compare`) |

`watch <job-id>...` runs `events` in a loop (one SSH call per job per poll; `--poll-secs` default 60, minimum 10; backs off like `wait` on SSH failures, `--max-unreachable-secs`/`--timeout-secs` as for `wait`). `--until` takes a comma list: `terminal` (default), `error` (= `error_seen`, `failed`, `lost`), `problem` (= `error` + `queue_long`, `stalled`, `vm_unreachable`, `settings_mismatch`), `started`, `phase:<map|fit|asm|sta>` (that phase finishing), `any`, or any event kind. Blocking mode exits on the first matching event and prints it (one JSON object with `--json`, which also gains `exit_code` / `exit_reason`, else one line) with exit `0` for a met non-terminal condition and the terminal code of the table below for a terminal one; if every job ends without a match it exits with the worst terminal code. `--stream` prints **every** event as one compact JSON line (flushed per line; `seq` is renumbered per job in emission order and `vm_seq` keeps the derived position when they differ) and ends when all jobs are terminal (or the first, with `--any`); exit code = worst terminal outcome (lost > failed > canceled > succeeded). With several job ids the watch ends when all are terminal unless `--any`. `--pull <out-dir>` pulls (same rules and flags as `wait --pull`; `<out-dir>/<job-id>` when several jobs) when a job turns `succeeded` or `failed`, then emits `pulled` and `results`; a pull failure of a succeeded job exits 1, of a failed job never masks exit 10. `wait <job>` is `watch --until terminal` for one job and keeps its output shape (`{status, pull, exit_code, exit_reason}`) and exit codes.

```bash
# wake me when the job ends, results pulled; one background command, no polling loop (exit code = outcome)
apdt quartus-fit watch <job> --pull build/fit/<name> --json
# one notification line per event
apdt quartus-fit watch <job> --stream --until terminal
# only problems, or the end
apdt quartus-fit watch <job> --until problem,terminal
```

**Waiting and exit codes (`wait`, `run`, `watch`; CLI-only loops over `pocket_quartus_fit_status` / `pocket_quartus_fit_pull`, like `wait` always was).** `start`/`run` also retry the initial rsync upload (4 attempts, 5 s then 10 s then 20 s back-off; transient transport errors only, never a path or permission error), which is safe because the upload is idempotent and happens before any job exists on the VM. Transient SSH/rsync/scp transport failures (ssh exit 255, timeouts, "not responding", connection refused/reset) are retried with back-off (poll interval, doubling, capped at 300 s) until the VM has been unreachable for `--max-unreachable-secs` (default 1800); a transport failure is never reported as a job outcome. `--timeout-secs` defaults to 86400 (`0` = no limit). Text mode prints a line only when state or phase changes (`queued -> running`, `map done 18m28s`, VM unreachable / reachable again).

| Exit | Meaning |
|---|---|
| 0 | job succeeded |
| 10 | job failed (nonzero Quartus/command exit) |
| 11 | job canceled |
| 12 | job lost (no exit code, wrapper gone) |
| 20 | timeout: `--timeout-secs` elapsed, job still queued/running |
| 30 | VM unreachable longer than `--max-unreachable-secs` |
| 40 | job not found |
| 2 | usage / invalid arguments |
| 1 | any other error |

**Local registry, history and ETA (`quartus-fit history`, MCP `pocket_quartus_fit_history`).** `start` appends one line to `quartus-fit-jobs.jsonl` in the apdt config dir (the same directory as `quartus_vm.json`: `APDT_CONFIG_DIR`, else `~/Library/Application Support/<app id>` on macOS) and any command that first sees a job terminal (`status`, `wait`, `run`, the app poller) appends one more (deduplicated by job id + state). Lines carry the job id, label, agent, project, branch, host as given, remote dir, requested settings (seed, optimization mode, set-global list, top, revision, `--qsf-append` file names), queued/started/finished UTC, duration, exit code and apdt version + commit; never key paths or contents. `history` merges lines per job (newest first). `status <job-id>` adds `eta` (`finish_at`, `remaining_secs`, `basis`, `"label":"est"`) from the median duration of the last 3 succeeded jobs with the same project and label family (label text before the last `_s<digits>` / `_<digits>`); a queued job adds the lock holder's remaining estimate when the holder is a known running job; the list form adds `eta_by_job`. ETA is omitted when nothing similar is known and is always an estimate. **Batch item markers (opt-in):** a `--cmd` job may print `APDT_ITEMS total=<n>`, `APDT_ITEM name=<n> state=started` and `APDT_ITEM name=<n> state=finished exit=<code>` lines into `fit.log`; `status` then reports `items` (`total`, `started`, `done`, `failed`, `running[]`). Nothing else in a script's output is parsed. `events` turns the markers into `item_started` / `item_finished` events (ids `<job>:item_started:<name>`, data `item`, `exit_code`; a nonzero exit is severity `warn`), and the list form of `status` adds `items_label` / `items_done` / `items_total` and, for queued jobs, `waiting_on` (process names only) to each `active_fits` entry, which the app's Quartus view shows.

**Release note (0.5.0 candidate).** `wait`/`run` exit codes changed from a flat `1` to the table above (zero/nonzero is preserved). Running `apdt mcp` servers keep the old binary in memory: restart them (restart the MCP client) after the app or `scripts/install-local.sh` replaces the CLI.

Other subcommands keep exit 0/1. With `--json`, `wait`/`run` print one result object containing `exit_code` and `exit_reason` (plus `status`, `pull`, and `start` for `run`); error objects carry `exit_code` and the apdt error `code` (e.g. `"E42"`). **Pull completeness:** the default pull also fetches `*.summary`, `*.flow.rpt`, `*.smsg`, `*.done`, and copies the job record (`fit.log`, `meta.env`, `run.sh`, `exit_code`, `waiting_on`/`events.ndjson` when present) plus `manifest.json` (job id, label, agent, project, branch, host, remote dir, requested settings, UTC timestamps, duration, final state, exit code, apdt version + commit, sha256 of every file) into `<out>/_apdt_job/`. A failed job with only a log pulls successfully (`reports: 0`). **Job records:** unless `jobs_dir` is configured, records live in `/var/tmp/apdt-quartus-jobs` on the VM, which survives a reboot (the lock, slot and queue files stay in `/tmp`, which a reboot clears on purpose); jobs started by earlier versions are in `/tmp/apdt-quartus-jobs` and stay visible only if `jobs_dir` is set to that path. If a record is lost anyway, `apdt quartus-fit adopt <remote-dir> --label <name>` rebuilds one from a finished or running remote directory (state from its flow report), and `pull --remote-dir` fetches its outputs without a record. **MIF swaps:** `--update-mif` runs in `--remote-dir`, which must be the directory holding the `.qpf` and `db/` (for a project built from `--project fpga/ap_core.qpf` that is `<repo>/fpga`); when no MIF matches there but `db/*.mif` files exist deeper, the error lists them and says to point `--remote-dir` at that directory. **JTAG:** `apdt jtag probe` and `apdt jtag flash <file.sof>` (MCP `pocket_jtag_probe`, `pocket_jtag_flash`) use the Quartus VM from `quartus-fit config`, so a USB Blaster passed through to that VM needs no per-project SSH wrapper. `probe` lists the cables and devices and exits non-zero when the Pocket's IDCODE (`02B050DD`, or `--idcode`) is not on the chain; `flash` probes first, uploads the `.sof` and programs it (`--no-idcode-check` skips the IDCODE guard, `--cable` picks a cable). Pull a `.sof` with `--include-sof` (shortcut for `--extra-file '*.sof'`) on `pull`, `wait --pull`, `run` and `watch --pull`. **Bitstream manifest:** `pull`, `wait --pull`, `run` and `watch --pull` accept `--manifest` (with `--include-rbf`; MCP `manifest`, plus `--force` / `force_manifest`), which writes `<rbf filename>.json` beside the pulled RBF (for example `ap_core.rbf.json`) with exactly the keys `name` (job label), `seed`, `macros`, `rbf_sha256` (of the `.rbf`, not the `.rbf_r`), `append` (first `--qsf-append` path as given), `commit` and `rtl_dirty`, in that order, 1-space indent. `macros` is the sorted, de-duplicated list of bare `VERILOG_MACRO` names in the effective QSF on the VM (including `--qsf-append` and `--set-global`), minus macros whose value is `0`. `commit` (8-character hash) and `rtl_dirty` (uncommitted or untracked changes under `src/fpga`) are recorded in the job record when the job starts, from the git checkout of `--local-src` (or the working directory), never from the machine that pulls. The path is returned as `rbf_manifest` in the pull result. It is an error without `--include-rbf`, without a job id, when the output has no `.rbf`, or for a job started before v0.5.7 (no recorded commit or macros); an existing manifest with a different `rbf_sha256` is kept unless `--force` is given. **List filters:** `status` (no job id) accepts `--limit N` (default 20, max 200), `--state`, `--label-prefix`, `--project`, `--mine` (MCP: `limit`, `state`, `label_prefix`, `project`, `mine` on `pocket_quartus_fit_status`). Jobs canceled while running list as `canceled`; a wrapper that exits without a final state ends `failed` with `FAIL_REASON=wrapper_exit` (a SIGKILLed wrapper stays `lost`).

---

### SD Card, Diagnostics, Submission & Skill KB Commands

#### `apdt card` & `apdt check-card`

Discover mounted Pocket SD cards (`list`), check installed cores (`check` / `check-card`), plan safe installations (`install-plan`), execute SHA-256-verified card writes (`install`), safely eject removable volumes (`eject`), or manage `.omega-role` safeguards (`role`).

```bash
apdt card list [--json]
apdt card check <card-root> [--core-id <id>] [--only-issues] [--json]
apdt check-card <card-root> [--core-id <id>] [--only-issues] [--json]
apdt card install-plan <package.zip> <card-root> [--preserve-assets] [--skip-assets] [--json]
apdt card install <package.zip> <card-root> --token <confirmation_token> --confirm [--backup-dir <dir>] [--preserve-assets] [--skip-assets] [--json]
apdt card eject <card-root> --confirm [--json]
apdt card role <card-root> [real|test] [--json]
```

After an install, macOS `._*` AppleDouble sidecars that appeared beside the files and folders the install wrote are removed (other `._` files are left alone); the count is reported as `appledouble_removed`.

Each subcommand supports detailed per-subcommand usage and examples via `apdt card <subcommand> --help` (e.g. `apdt card install --help`).

#### `apdt report-code`

Decode any `pocket-testkit` or Tau Alpha report code from a PNG/JPEG screenshot or photo (Tier L lossless grid, Tier R robust grid including resized copies via `--native WxH`, Tier Q QR with 1×–4× upscaling, plus Analogue Pocket screenshot trailer metadata), or decode pasted `TAUD1:...` text or a 36-char Tau Alpha short code.

```bash
apdt report-code <image.png|jpg> [--native WxH] [--rows|--table] [--grep <text>] [--json]
apdt report-code --text 'TAUD1:...' [--rows|--table] [--grep <text>] [--json]
apdt report-code --code 'XXXXXX-...' [--json]
```

A plain run prints one summary line, with the number of info rows when the report has any. `--rows` (alias `--table`) prints the tests, info rows and track-info rows as a table. `--grep <text>` keeps only rows whose text contains the string, case-insensitively (it implies `--rows` in text mode), and prints `N of M rows match`. With `--json`, `--grep` trims `taud_report.tests`, `taud_report.entries.info_rows` and `taud_report.entries.track_info` to the matches (the other entries stay); MCP `grep` on `pocket_decode_report_code` does the same and adds `rows_matched` / `rows_total`.

#### `apdt settings` *(Tau-specific)*

Parse `interact_persist.json` into saved setting variables (`id`, `kind`, `value`) plus an optional Tau Alpha check summary block when present (or pass `--mode check_summary` to match `pocket_read_persisted_settings`).

```bash
apdt settings <interact_persist.json> [--mode settings|check_summary] [--json]
```

#### `apdt screenshots`

List PNG screenshots found under `<card-root>/Memories/Screenshots` (or card screenshot directories).

```bash
apdt screenshots <card-root> [--json]
```

#### `apdt role` *(Tau-specific)*

Read or toggle a card's `.omega-role` safety marker (`Real` vs `Test`). Missing/malformed markers always default safely to `Real`.

```bash
apdt role <card-root> [real|test] [--json]
```

#### `apdt diag`

Collect card metadata, firmware/index telemetry, and recent screenshots; prints Markdown summary or writes an offline diagnostic `.zip` bundle if `[dest-dir]` is supplied.

```bash
apdt diag <card-root> [dest-dir] [--limit <usize>] [--json]
```

#### `apdt validate-submit` & `apdt submit`

Validate a GitHub repository (`owner/repo` or full GitHub URL) and render the exact `[New Core]` issue title, markdown body, and prefilled GitHub browser URL for `openfpga-library/analogue-pocket` (`validate-submit`), or post the issue directly with `--confirm` (`submit`).

```bash
apdt validate-submit <owner/repo|url> [--title <name>] [--asset-filter <regex>] [--content-path <path>] [--json]
apdt submit          <owner/repo|url> [--title <name>] [--asset-filter <regex>] [--content-path <path>] --confirm [--json]
```

#### `apdt skill`

Full CLI interface for the bundled & GitHub-synced `analogue-pocket-dev` skill, evidence-graded Knowledge Base, and leak-guarded `/learn` workflow:

```bash
apdt skill list         [--kind all|skill|reference|kb] [--prefix <p>] [--status <s>] [--limit N] [--json]
apdt skill status       [--check-upstream] [--json]
apdt skill sync         [--force] [--check-only] [--json]
apdt skill search       <query> [--status <s>] [--limit N] [--json]
apdt skill read         <target> [--json]
apdt skill learn        (--file <draft.json|json|-> | --kind <new_entry|evidence_update> --evidence <text> [--title <t>] [--target-kb-id <KB-NNN>] [--title-contains <s>] [--status <s>] [--confidence <c>] [--tags a,b] [--applies-to <s>] [--claim <s>] [--how-to-validate <s>] [--sources a,b] [--local-only] [--project-note <s>] [--private-patterns a,b]) [--json]
apdt skill queue        [--filter all|public|local_only|submitted] [--preview] [--json]
apdt skill validate     (<id> | --file <draft.json|json|->) [--private-patterns a,b] [--json]
apdt skill queue-remove <id> --confirm [--json]
apdt skill submit-pr    <id> --confirm [--json]
```

`apdt skill sync` updates the app's own copy of the skill. The skill folders of Claude Code, Codex and Antigravity are updated by the desktop app at its next check (at launch, then every 6 hours while it runs, or **Check for Updates** in **Skill & KB**). Files that exist only in those folders are kept: `local-entries/`, `local/` and `INDEX.local.md` under `references/knowledge-base/`, and `references/docs-snapshot/` and `references/repo-src/`. The folder that was replaced is kept as one previous copy per client in `skills-previous/` in the app's data folder.

---

## 2. MCP Architecture, Transports & Security

### Protocol Versions & Capabilities

The desktop app (auto-started on launch by default) and `apdt mcp` share the same stateless-friendly JSON-RPC 2.0 core in `crates/apdt-core/src/mcp.rs`.

- **Negotiated protocol versions:** Defaults to **`2025-06-18`**, with full backward negotiation for **`2025-03-26`** and **`2024-11-05`**.
- **Declared capabilities:** `tools` (`listChanged: false`), `resources` (`subscribe: false`, `listChanged: false`), `prompts` (`listChanged: false`), and `completions` (`{}`), plus concise `instructions` on `initialize`.
- **`structuredContent` behavior:** All `tools/call` responses on `2025-03-26` and `2025-06-18` include **both** compact JSON inside `content[0].text` and an object-typed `structuredContent`. When a client negotiates `2024-11-05`, `structuredContent` is omitted per the 2024 spec.
- **Batching:** JSON-RPC batch arrays (`[...]`) are supported on both stdio and HTTP (`POST /mcp`). Empty batches (`[]`) are rejected with `Invalid Request`.
- **Notifications & responses:** Notifications (requests without `id`) emit nothing on stdio and `202 Accepted` on HTTP. Incoming JSON-RPC response frames (`result`/`error` without `method`) are ignored cleanly.

---

### HTTP Endpoints & Limits

Default HTTP bind URL is **`http://127.0.0.1:41737/mcp`**.

| Method & Path | Purpose | Status Codes |
| --- | --- | --- |
| `GET /health` | Lightweight JSON health & capability summary (`version`, `protocolVersion`, `tools`, `resources`, `resourceTemplates`, `prompts`, `originPolicy`, `authRequired`). Always public (no Bearer token required) so local health checks work immediately. | `200`, `403` (bad Host) |
| `POST /mcp` (or `POST /`) | Streamable HTTP JSON-RPC 2.0 transport for single requests and batches. Requires `Accept` compatible with `application/json`. Sets `Mcp-Session-Id` on `initialize` and `MCP-Protocol-Version` on responses. | `200`, `202` (notifications), `400`, `401`, `403`, `404`, `406`, `413`, `431` |
| `GET /mcp` (or `GET /`) | Non-SSE probes return endpoint info (`200`); `Accept: text/event-stream` returns `405 Method Not Allowed` (`Allow: POST, DELETE, OPTIONS`) because no server-initiated SSE stream is opened. | `200`, `401`, `403`, `405` |
| `DELETE /mcp` | Terminates the session identified by `Mcp-Session-Id`. Subsequent reuse of that session ID returns `404`. | `204`, `400`, `401`, `403`, `404` |
| `OPTIONS /mcp` | CORS preflight handler. Reflects allowed localhost `Origin` (never `*`). | `204`, `403` |
| `GET /skill/SKILL.md` | Raw `SKILL.md` markdown of the active (bundled or GitHub-synced) `analogue-pocket-dev` skill. | `200`, `401`, `403` |
| `GET /skill/index` | JSON skill overview (`kb_count`, `status_counts`, `docs` metadata, and sync commit SHA). | `200`, `401`, `403` |
| `GET /skill/files/<path-or-kb>` | Fetch any percent-decoded skill markdown file (e.g. `references/json-files.md`) or KB ID (`KB-079`). Protected against `..` traversal and symlink escapes. | `200`, `401`, `403`, `404` |

#### Transport Guards & Bounds

| Guard | Value | Error Behavior |
| --- | --- | --- |
| Max request body | `16 MiB` | `413 Payload Too Large` |
| Max HTTP header lines / bytes | `64` lines / `32 KiB` total / `8 KiB` per line | `431 Request Header Fields Too Large` |
| Concurrent HTTP connections | `64` active connections | `503 Service Unavailable` |
| Tracked HTTP sessions / TTL | `1024` active sessions / `24h` idle TTL | Unknown or expired `Mcp-Session-Id` returns `404` |
| Header smuggling checks | Rejects duplicate `Content-Length`, `Transfer-Encoding`, `Host`, `Origin`, `Authorization`, `Mcp-Session-Id`, `MCP-Protocol-Version`, and dual `TE`+`CL` | `400 Bad Request` |

---

### Origin Security, Sessions & LAN Bearer Auth

> [!IMPORTANT]
> To prevent browser CSRF / DNS-rebinding attacks against local file and GitHub tools, **any non-localhost `Origin` or `Host` header is rejected with `403 Forbidden`**, and `Access-Control-Allow-Origin: *` is never emitted.

- **Allowed `Origin` values:** Missing `Origin` (CLI / SDK clients), `http://localhost[:port]`, `https://localhost[:port]`, `http://127.0.0.1[:port]`, `https://127.0.0.1[:port]`, `http://[::1][:port]`, `https://[::1][:port]`, `tauri://localhost`, `https://tauri.localhost`, `http://tauri.localhost`. Rejected values include `null`, userinfo URLs (`http://user@localhost`), and external origins.
- **Session management:** Each `initialize` mints a unique `apdt-<32-hex>` `Mcp-Session-Id`. Sending an unknown, malformed, expired, or `DELETE`-terminated session ID returns HTTP `404 Not Found`.
- **LAN Bearer Token Authentication:** Whenever the HTTP server binds to a non-loopback interface (such as `0.0.0.0` via **Expose on local network** in the desktop app or `apdt mcp --http --lan`), authentication is **automatically required**:
  - A fresh CSPRNG hex token is generated from `/dev/urandom` unless explicitly provided via `--token` / `APDT_MCP_TOKEN`.
  - Requests without matching `Authorization: Bearer <token>` fail with `401 Unauthorized` and `WWW-Authenticate: Bearer` (`/health` and `OPTIONS` remain accessible).
  - The discovery beacon written by the desktop app (`mcp-server.json`) publishes `authRequired: true` **without** leaking the raw token; copy the Bearer token from the **MCP & Skill** tab or `stderr` in CLI mode.

---

### Client Configuration Matrix

One-click configuration in the **MCP & Skill** tab writes the native JSON format expected by each client (`apdt.exe` on Windows, `apdt` on Unix), and automatically attaches `"headers": { "Authorization": "Bearer <token>" }` when LAN auth is active.

| Client ID | Config File Path | HTTP Key Shape | Stdio Support |
| --- | --- | --- | --- |
| `antigravity` | `~/.gemini/antigravity/mcp_config.json` (`mcpServers`) | `{ "serverUrl": "..." }` | Yes |
| `gemini-cli` | `~/.gemini/settings.json` (`mcpServers`) | `{ "httpUrl": "..." }` | Yes |
| `claude-code` | `~/.claude.json` (`mcpServers`) | `{ "type": "http", "url": "..." }` | Yes |
| `claude-desktop` | `~/Library/Application Support/Claude/claude_desktop_config.json` (`%APPDATA%\Claude\...` on Windows) | *Disabled* (HTTP refused) | Yes (`Connect (stdio)` only) |
| `cursor` | `~/.cursor/mcp.json` (`mcpServers`) | `{ "url": "..." }` | Yes |
| `windsurf` | `~/.codeium/windsurf/mcp_config.json` (`mcpServers`) | `{ "serverUrl": "..." }` | Yes |
| `vscode` | `.../Code/User/mcp.json` (`servers`) | `{ "type": "http", "url": "..." }` | Yes |

<details>
<summary>Example JSON Snippets (HTTP, LAN Bearer, and Stdio)</summary>

**Localhost Streamable HTTP:**

```json
{
  "mcpServers": {
    "analogue-pocket-dev-tools": {
      "url": "http://127.0.0.1:41737/mcp"
    }
  }
}
```

**LAN Mode with Bearer Auth (or VS Code `"type": "http"` / `"servers"`):**

```json
{
  "mcpServers": {
    "analogue-pocket-dev-tools": {
      "url": "http://192.168.1.42:41737/mcp",
      "headers": {
        "Authorization": "Bearer <your-token>"
      }
    }
  }
}
```

**Stdio Fallback (e.g. Claude Desktop or offline environments):**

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

</details>

---

## 3. MCP Tools Reference (49 Tools)

Every tool exposes flat, strictly typed JSON Schema (`object`/`string`/`integer`/`boolean`/`array`/`enum`, with **no** `oneOf`, `const`, or union type arrays) and standard MCP `annotations`:

- **RO** = `readOnlyHint: true, destructiveHint: false, idempotentHint: true`
- **W** = `readOnlyHint: false, destructiveHint: false` (`W/Idem` when `idempotentHint: true`)
- **D** = `readOnlyHint: false, destructiveHint: true` (`D/Net` when `openWorldHint: true` — requires explicit `confirm: true`)

### Shared Object Schemas

#### `TemplateSource` (`source` / `spec.template`)

Required: `kind` (`"zip" | "folder" | "card"`).

| Field | Type | When Required | Description |
| --- | --- | --- | --- |
| `kind` | `"zip" \| "folder" \| "card"` | Always | Package source kind. |
| `path` | `string` | When `kind` is `"zip"` or `"folder"` | Host path to `.zip` archive or unpacked package directory. |
| `card` | `string` | When `kind` is `"card"` | Mounted SD card root directory. |
| `id` | `string` | When `kind` is `"card"` | Installed core ID (`Author.Shortname`). |

#### `BuildSpec` (`spec` in `pocket_plan_build` / `pocket_build_core`)

Required: `rbf`, `template`, `shortname`, `version`, `date_release` (`YYYY-MM-DD`).

| Field | Type | Description |
| --- | --- | --- |
| `rbf` | `string` | Path to raw Quartus `.rbf` bitstream (rejects `.sof`, `.pof`, `.rbf_r`). |
| `template` | `TemplateSource` | Template openFPGA package to copy structure/assets from. |
| `shortname`, `version`, `date_release` | `string` | Core manifest overrides (`date_release` formatted `YYYY-MM-DD`). |
| `description`, `icon_png` | `string` (opt) | Optional description override and PNG/JPEG icon path. |
| `extra` | `{ src, dest }[]` (opt) | Extra files to bundle (`dest` supports `{id}`, e.g. `Cores/{id}/...`). |
| `edits` | `object` (opt) | Optional overrides: `icon_fit` (`contain\|cover\|stretch`), `author`, `url`, `firmware_required`, `dock_supported`, `link_port`, `sleep_supported`, `platform_ids`, `platform` (`{ id, name, category, manufacturer, year }`), `banner` (`{ path, fit }`). |

#### `PackagePatch` (`edits` in `pocket_package_edit_save`)

All fields optional; omitted fields stay untouched:

- **Metadata strings:** `author`, `shortname`, `description`, `url`, `version`, `date_release` (`YYYY-MM-DD`), `target_product`, `version_required`, `info_txt`
- **Platform:** `platform_ids` (`string[]`), `platform_id`, `platform_name`, `platform_category`, `platform_manufacturer`, `platform_year` (`integer`), `clear_platform_year` (`boolean` clears `platform.year` to `null`)
- **Framework toggles:** `sleep_supported`, `dock_supported`, `dock_analog_output`, `link_port` (`boolean`), `cartridge_adapter` (`integer`), `cores` (`{ name, id, filename }[]`)
- **Artwork & bitstream:** `new_icon_path`, `new_icon_fit` (`contain\|cover\|stretch`), `new_banner_path`, `new_banner_fit`, `new_rbf_path` (raw `.rbf` path; empty string clears), `extra_files` (`{ src, dest }[]`)
- **Manifests & Updaters:** `data_json`, `interact_json`, `video_json`, `audio_json`, `input_json`, `variants_json`, `instance_packager_json` (JSON strings; empty clears `instance-packager.json`), `updaters` (`{ license_filename, previous: [{ author, shortname, platform_id }], plugins: string[], declare_ai: string[] }`)

---

### Core Building & Quartus Analysis

| Tool | Hints | Required Params | Optional Params & Behavior |
| --- | --- | --- | --- |
| `pocket_reverse_bitstream` | **W/Idem** | `src_rbf`, `dest_rbf_r` | `known_converted_sha256s` (`string[]`). Validates raw `.rbf` (refuses blank, `.sof`, `.pof`, `.rbf_r`, or hashes in `known_converted_sha256s`) and writes bit-reversed `.rbf_r`. |
| `pocket_plan_build` | **RO** | `spec` (`BuildSpec`) | `known_converted_sha256s`. Dry-runs core assembly, returning file manifest, SHA-256s, and lint findings without writing output files. |
| `pocket_build_core` | **W** | `spec` (`BuildSpec`), `out_dir` | Writes `<core_id>_<version>.zip` and `.build.json` into `out_dir`. Refuses if `core_lint` reports any errors or bitstream matches known converted hashes in `out_dir`. |
| `pocket_quartus_report` | **RO** | *(at least one of)* | `dir` (searches `dir` & `dir/output_files`, picking latest-mtime per suffix), `map_rpt`, `fit_rpt`, `sta_rpt`, plus `summary` (`boolean`, default `false`), `ram_warnings` (`boolean`, default `false` — include grouped RAM/MLAB diagnostics even in `summary` mode), `all_ram_warnings` (`boolean`, default `false` — include suppressed benign `Inferred ... megafunction` Info & `"synthesized away"` noise), `max_unconstrained` (`integer`, default `20` / `0` in summary), `max_warnings` (`integer`, default `25` / `0` in summary), `max_ram_blocks` (`integer`, default `40` / `15` in summary), `include_clocks` (`boolean`, default `true` / `false` in summary). Reports ALMs, registers, M10K, MLAB bits, DSP, PLLs, per-instance Fitter RAM Summary, 4-corner setup/hold/recovery/removal/Fmax slack, capped unconstrained paths (with `unconstrained_paths_total`), and ignored SDC filters (`32 MiB` file cap, Latin-1 safe). |
| `pocket_quartus_compare` | **RO** | `baseline` **or** `baseline_dir`, `candidate` **or** `candidate_dir` | `max_ram_diffs` (`integer`, default `50`), `include_unchanged_rams` (`boolean`, default `false`). Diffs ALMs, registers, M10K, MLAB bits, DSP, PLLs, 4-corner worst slacks (marking regressions), critical/SDC warnings, and per-instance Fitter RAM Summary blocks (including `renamed_count` / `"renamed"` pairs for renumbered RAM chains) sorted by `\|delta_m10k\|`, plus human-readable `highlights`. |
| `pocket_quartus_fit_config` | **W/Idem** | *(none)* | `host`, `port`, `identity_file`, `remote_base_dir`, `quartus_bin_dir`, `max_concurrent` (1-16, 0 = auto), `mem_per_fit_mb`, `mem_reserve_mb`, `cores_per_fit` (0 clears), `lock_file`, `jobs_dir`, `sync_excludes`, `clear`, `test`. Reads, saves, clears, or SSH-probes (`flock`, `rsync`, `quartus_sh`) the shared SSH Linux VM configuration (`quartus_vm.json`). |
| `pocket_quartus_fit_start` | **W** | *(one of `project`, `top_entity`, `update_mif`, `command`)* | `host`, `port`, `identity_file`, `local_src`, `remote_dir` (supports `~` / `~/` expansion), `project`, `revision`, `command`, `label`, `agent` (auto-detected from MCP `clientInfo` or shell env when omitted), `project_name`, `git_branch` (auto-detected from `.git/HEAD` when omitted), `skip_sync`, `extra_excludes`, `if_busy` (`"queue"` \| `"refuse"`), `virtual_pins`, `virtual_pins_except` (`string[]`, defaults to `["clk"]`, pass `["none"]` for all-virtual), `top_entity`, `seed`, `optimization_mode`, `global_assignments` (`KEY=VALUE[]`), `qsf_append_files` (local QSF fragments uploaded & placed before overrides), `verilog_files`, `sdc_files`, `sanitize_identifiers`, `update_mif`, `update_mif_target`, `map_only`. Syncs sources over `rsync` (guarding `--verilog`/`--sdc` uploads), reports `vm_busy`, `queued_behind`, `queue_position` and `est_start_at` when queuing behind active work, adds an `eta` (est, from similar past fits), and launches a detached `flock`-queued job on the VM. |
| `pocket_quartus_fit_events` | **RO** | `job_id` | `host`, `port`, `identity_file`, `after` (default 0: only events with `seq` greater than this), `wait_secs` (0-55, default 0: long-poll until a new event, a terminal job or the timeout). One read-only SSH round trip per poll. Returns `{job, events[], next_after, terminal, signals, status}`; event schema and kinds under **Events and `watch`**. CLI: `quartus-fit events` (`watch` and `wait` are CLI-only loops over this tool and `pocket_quartus_fit_pull`). |
| `pocket_quartus_fit_history` | **RO** | *(none)* | `label_prefix`, `project`, `limit` (default 20, max 500). Reads the local registry `quartus-fit-jobs.jsonl` (see below); never contacts the VM. Returns `{registry, total_recorded, count, jobs[]}`, newest first. |
| `pocket_quartus_fit_cancel` | **D** | `job_id` | `host`, `port`, `identity_file`. Cancels exactly the named job (SIGTERM to that job's own `child.pid` and wrapper process group, plus the `canceled` marker); never lists, never touches another job, the lock or foreign processes. Same result payload as `pocket_quartus_fit_status`. `status` with `cancel: true` keeps working. CLI: `quartus-fit cancel <job-id>`. |
| `pocket_jtag_probe` | **RO** | *(none)* | `host`, `port`, `identity_file`, `idcode` (8 hex digits, default `02B050DD`, the Pocket's Cyclone V). Runs `jtagconfig` on the Quartus VM over the stored SSH config and returns the cables, their chain devices, `device_found` / `device_cable` for the expected IDCODE and a `message`. Never programs anything. |
| `pocket_jtag_flash` | **W/Idem** | `sof` | `host`, `port`, `identity_file`, `cable`, `idcode`, `skip_idcode_check`. Probes first and refuses when the expected IDCODE is not on the chain (unless `skip_idcode_check`), uploads the local `.sof` to the VM and runs `quartus_pgm -m jtag -o "p;<file>"` on the chosen cable (default: the one holding the expected device). Volatile: the FPGA loses the design at power-off. Returns `success`, `exit_code` and the programmer output tail. |
| `pocket_quartus_fit_start_now` | **W** | `job_id` | `host`, `port`, `identity_file`. Starts exactly the named **queued** job now, past the queue order and the capacity limits, so it runs in parallel with the fits already running (the VM may slow down or run out of memory; that is the caller's choice). Writes a `force_start` marker in that job's own directory, which its admission loop honours within about two seconds; errors when the job is not queued. Same result payload as `pocket_quartus_fit_status`. CLI: `quartus-fit start-now <job-id>`. |
| `pocket_quartus_fit_pause` | **W/Idem** | `job_id` | `host`, `port`, `identity_file`, `resume` (`true` resumes a paused job; default pauses). Pauses or resumes exactly the named job: a **queued** job is held out of the line (a `hold` marker next to its `run.sh` queue ticket), a **running** job's process group gets `SIGSTOP` (`SIGCONT` on resume) and keeps its memory. The job's `paused` and `paused_secs` fields report the state and the total paused time. Fails when the job is not queued or running, is adopted, is already paused, or (with `resume`) is not paused. Same payload as `pocket_quartus_fit_status` (job state after the change). |
| `pocket_quartus_fit_reorder` | **W/Idem** | `job_ids` (`string[]`, queued job IDs in the order they should run) | `host`, `port`, `identity_file`. Writes a `rank` file in each listed queued job's directory (unlisted queued jobs lose any old rank and follow in arrival order); `run.sh`'s admission loop admits queued jobs by rank, then arrival. Jobs that are not queued are skipped; fails when none is queued. Same payload as `pocket_quartus_fit_status` in list mode, with `queue_rank` on queued jobs. |
| `pocket_quartus_fit_adopt` | **W** | `remote_dir` | `host`, `port`, `identity_file`, `label`, `pid`, `log_file`, `agent`, `project_name`, `git_branch`. Registers a Quartus run that was started outside apdt as a job record so `status`, `events`, `pull` and `cancel` work on it by `job_id`. A detached watcher on the VM follows the run's Quartus processes (those whose working directory is `remote_dir`, or `pid`) and records the final state from the flow report, or from the Analysis & Synthesis summary of a map-only run. A run that already finished is recorded from its reports. |
| `pocket_quartus_fit_status` | **RO** | *(none)* | `host`, `port`, `identity_file`, `job_id`, `tail_lines`, `cancel`, and list filters `limit` (default 20, max 200), `state`, `label_prefix`, `project`, `mine`. Checks single-job state (`queued`/`running`/`succeeded`/`failed`/`canceled`/`lost`) + `log_tail`, cancels a job, or lists recent jobs, `lock_holder`, `active_processes` (with OS owner & `apdt`/`external` attribution), `active_fits` (grouped compile phase stepper, active stage, elapsed duration per phase, `.flow.rpt` Peak Memory / Avg CPUs, Fitter sub-steps, and `fit.log` milestones), and `resources` (CPU cores/load, RAM/swap, disk usage, top folder `du` sizes). |
| `pocket_quartus_fit_pull` | **W/Idem** | `local_out_dir` (+ `job_id` or `remote_dir`) | `host`, `port`, `identity_file`, `remote_output_subdir`, `include_rbf`, `extra_files` (`string[]` extra globs/files alongside the default `.map/.fit/.sta/.asm.rpt`, `*.summary`, `*.flow.rpt`, `*.smsg`, `*.done`), `baseline_dir`, `summary`, `manifest`, `force_manifest`. Searches `output_files/` → project root → newest `*.fit/map/sta.rpt` discovered recursively under `remote_dir` (depth 6), failing explicitly if 0 files match (a failed job whose record was pulled succeeds with `reports: 0`), writes `_apdt_job/` (job record + `manifest.json`), and automatically runs `quartus_report::analyze` (plus `compare` if `baseline_dir` is set). |
| `pocket_verify_bitstream` | **RO** | `source_path` | `target_rbf_r` **or** (`card_root` + `core_id` + optional `bitstream_filename`). `source_path` accepts `.rbf`, `.rbf_r`, or `.build.json`. Compares SHA-256 (`match`, `missing`, `unreversed_raw_on_target`, `mismatch`). Rejects path traversal in `core_id` / `bitstream_filename`. |

---

### Package Authoring & Linting

| Tool | Hints | Required Params | Optional Params & Behavior |
| --- | --- | --- | --- |
| `pocket_package_scaffold` | **W** | `spec`, `dest` | Creates a lint-ready openFPGA package folder or `.zip`. `spec` requires `author`, `shortname`, `platform_id`; optional `version`, `date_release`, `description`, `url`, `platform_name`, `platform_category`, `platform_manufacturer`, `platform_year`, `rbf_path`, `icon_path`, `banner_path`, `dock_supported`, `link_port`, `sleep_supported`. |
| `pocket_package_open` | **RO** | `source` (`TemplateSource`) | `include_previews` (`boolean`, default `false` omits base64 PNGs). Returns parsed metadata, framework flags, platform info, data slots, all 7 official JSONs + `variants.json`, `updaters.json`, `instance-packager.json`, and ecosystem signals. |
| `pocket_package_edit_save` | **W/Idem** | `source`, `edits` (`PackagePatch`), `dest_zip` | Applies partial edits onto an existing zip/folder/card core and writes a lint-validated `.zip` (enforces zip payload safety bounds). |
| `pocket_lint_package` | **RO** | `path` | Runs official openFPGA pre-flight checks on a `.zip`, unpacked package folder, or installed SD-card `Cores/<id>` directory (automatically checking sibling `../../Platforms/<id>.json` before emitting `L07`, JSON validity, 16-variable `interact.json` cap, bitstreams, FAT32 filenames). |

---

### Artwork Conversion (`.bin` <-> PNG/JPEG)

| Tool | Hints | Required Params | Optional Params & Behavior |
| --- | --- | --- | --- |
| `pocket_convert_image` | **W/Idem** | `src`, `dest` | `slot` (`icon` \| `platform`), `fit` (`contain` \| `cover` \| `stretch`). Encodes PNG/JPEG into Analogue Pocket 16bpp monochrome `.bin`. |
| `pocket_edit_image` | **W/Idem** | `src`, `dest`, `ops` | `ops` is an ordered list of edit strings (`flip-h`, `flip-v`, `rotate-cw`, `rotate-ccw`, `invert`, `grayscale`, `threshold[:N]`, `brightness:N`, `contrast:N`, `crop:x,y,w,h`, `resize:WxH\|icon\|platform`, `fit:WxH\|icon\|platform`, `pixel:x,y,#rrggbb\|clear`, `rect:x,y,w,h,#rrggbb\|clear`, `fill:x,y,#rrggbb\|clear[,tol]`). Reads a PNG, JPEG or Pocket `.bin`, edits it pixel-exactly and writes a PNG to `dest`; returns `{dest, width, height, ops_applied}`. CLI: `edit-image <src> <dest.png> --op <edit>...`. |
| `pocket_decode_bin` | **W/Idem** | `src_bin`, `dest_png` | Inspects an existing Pocket `.bin` asset and exports a readable upright PNG preview. |

---

### SD Card Discovery & Safe Installation

| Tool | Hints | Required Params | Optional Params & Behavior |
| --- | --- | --- | --- |
| `pocket_list_mounted_cards` | **RO** | *(none)* | Discovers mounted removable volumes / SD cards containing `Cores/`, `Assets/`, or `Platforms/`, returning `{ count, cards, blocked_volumes }`. *(On macOS, TCC-protected volumes fail fast with `blocked_volumes` guidance instead of hanging.)* |
| `pocket_check_card` | **RO** | `card_root` | `core_id` (filter to one installed core; returns `NotFound` if missing), `only_issues` (`boolean`, returns only cores with lint errors/warnings or menu symptoms). Returns `checked_count`, `issue_count`, `core_count`, and `card_role` (`Real` \| `Test`). |
| `pocket_card_install_plan` | **RO** | `zip_path`, `card_root` | `preserve_assets` (`boolean`, keep existing `Assets/...` files on card while still installing new ones), `skip_assets` (`boolean`, skip all `Assets/...` entries in the zip). Dry-runs installing a package `.zip` onto `card_root` and returns file counts, `skipped_asset_files`, and a bound `confirmation_token` (also returned as `id` for compatibility) required by `pocket_card_install`. |
| `pocket_card_install` | **D** | `zip_path`, `card_root`, `confirmation_token`, `confirm` | `backup_dir` (must be outside `card_root`, defaults to temp `apdt-card-backups`), `preserve_assets`, `skip_assets` (must match `install_plan`). Acquires exclusive card-write lock, verifies `confirmation_token == plan.confirmation_token` (or `plan.id`), backs up existing `Cores/<id>`, writes files with SHA-256 read-back verification, returns `skipped_assets`, and clears `/System/*_cache.bin`. |
| `pocket_card_eject` | **D** | `card_root`, `confirm` | Safely unmounts/ejects a mounted removable SD card volume (`diskutil eject` / `umount` / Windows Shell eject) after acquiring the card-write lock. Refuses non-removable/system directories and requires `confirm: true`. |

---

### Diagnostics, Builds & Tau-Specific Tools

| Tool | Hints | Required Params | Optional Params & Behavior |
| --- | --- | --- | --- |
| `pocket_card_role` | **W/Idem** | `card_root` | `[Tau-specific]` `set_role` (`"real"` \| `"test"`). Reads or sets `.omega-role` safeguard on `card_root`. |
| `pocket_decode_screenshot_report` | **RO** | `png_path` | `[Tau-specific]` Decodes a Tau Alpha `TAUD1` QR (1×–4× upscaled, PNG or JPEG) or `TPG2`/`TPG1` pixel-grid report into structured `TaudReport` data. |
| `pocket_decode_report_code` | **RO** | *(one of)* | `image_path` (with optional `native_width` + `native_height`), `text` (`TAUD1:...`), or `short_code` (36-char Tau Alpha code). Decodes general `pocket-testkit` (Tier L/R/Q, PNG/JPEG, any screen size) + Pocket PNG trailer metadata alongside Tau Alpha reports. Optional `grep` keeps only matching tests, `info_rows` and `track_info` rows (case-insensitive) and returns `rows_matched` / `rows_total`. |
| `pocket_read_persisted_settings` | **RO** | `path` | `[Tau-specific]` `mode` (`"settings"` \| `"check_summary"`, default `"settings"`). Decodes `interact_persist.json`. |
| `pocket_collect_diagnostics` | **W** | `card_root` | `dest_zip_dir` (writes diagnostic `.zip` when given), `limit` (`0..50` screenshots). |
| `pocket_builds_list` | **RO** | `builds_dir` | `suggest_next_from` (seed version/name), `field` (`core_id` \| `shortname` \| `version` \| `file`). Scans build directories and computes next incremented build identifier. |

---

### openFPGA Library Submission

| Tool | Hints | Required Params | Optional Params & Behavior |
| --- | --- | --- | --- |
| `pocket_openfpga_validate_submission` | **RO** | `repository` | `title`, `asset_filter`, `content_path`. Validates repository slug/URL and builds `[New Core]: <title>` issue body matching `openfpga-library/analogue-pocket` templates without submitting. |
| `pocket_openfpga_submit` | **D/Net** | `repository`, `confirm` | `title`, `asset_filter`, `content_path`. Opens the `[New Core]` issue via linked GitHub OAuth or `gh` CLI (requires `confirm: true`). |

---

### Skill & Knowledge Base (`analogue-pocket-dev`)

| Tool | Hints | Required Params | Optional Params & Behavior |
| --- | --- | --- | --- |
| `pocket_skill_list` | **RO** | *(none)* | `kind` (`all\|skill\|reference\|kb`), `prefix`, `status` (`all\|hardware-validated\|source-verified\|docs-verified\|community-reported\|disputed\|refuted`), `limit` (`1..500`). Lists skill & KB docs. |
| `pocket_skill_status` | **RO/Net** | *(none)* | `check_upstream` (`boolean`, default `false`). Returns active skill root, commit SHA, KB counts, queued learnings count, and optional GitHub drift status. |
| `pocket_skill_sync` | **W/Idem/Net** | *(none)* | `force` (`boolean`), `check_only` (`boolean`). Pulls updates from `alfatreze/analogue-pocket-dev-skill` and merges upstream `INDEX.md` rows safely. Local-only files (`local-entries/`, `local/`, `INDEX.local.md`, `docs-snapshot/`, `repo-src/`) are kept. Served by the desktop app, it also updates the installed AI client skill folders. |
| `pocket_skill_search` | **RO** | `query` | `status`, `limit` (`1..50`). Punctuation-tolerant search (`interact.json`, `KB-079`) ranked with evidence trust-tier weighting (`hardware-validated` > `source-verified` > `docs-verified` > `community-reported`). Returns `{ count, hits }`. |
| `pocket_skill_read` | **RO** | `target` (or alias `path`) | Reads `SKILL.md`, `INDEX.md`, a KB ID (`KB-079`), or relative path inside the skill root (symlink & traversal confined). |
| `pocket_skill_learn` | **W** | `kind` (`new_entry` \| `evidence_update`), `evidence` | `target_kb_id`, `title_contains` (**required** when `kind=evidence_update`), `title`, `status`, `confidence` (`low\|medium\|high`), `tags`, `applies_to`, `claim`, `how_to_validate`, `sources`, `local_only` (`boolean`), `project_note`, `private_patterns`. Queues validated draft and enforces public leak-guard (blocks local user paths, tokens/`sk-...`, `.apdt-private-patterns.txt`, `private_patterns`). |
| `pocket_skill_queue_list` | **RO** | *(none)* | `filter` (`all\|public\|local_only\|submitted`), `include_preview` (`boolean`). Lists queued drafts with live validation diagnostics. |
| `pocket_skill_validate` | **RO** | *(none)* | `id` (validate queued draft) **or** inline `pocket_skill_learn` fields. Checks schema, `title_contains` guard, claim immutability, duplicates, and leak-guard rules without modifying disk. |
| `pocket_skill_queue_remove` | **D/Idem** | `id`, `confirm` | Removes a queued draft or local-only note (requires `confirm: true`). |
| `pocket_skill_submit_pr` | **D/Net** | `id`, `confirm` | Re-validates draft, refuses `local_only` or leak-guard errors, and opens a GitHub PR against `alfatreze/analogue-pocket-dev-skill` with a collision-safe branch name and merged `INDEX.md` table row (requires `confirm: true`). |

---

## 4. Resources, URI Templates, Prompts & Completions

### Static Resources (5)

| URI | MIME Type | Description |
| --- | --- | --- |
| `apdt://specs/pocket-limits` | `application/json` | Exact `.bin` dimensions (`36×36` / `2,592` B and `521×165` / `171,930` B), `[brightness_u8, 0x00]` 90° CCW byte layout, `.rbf_r` bit-reversal rule, required JSON list, 16-variable `interact.json` cap, and zip safety limits. |
| `apdt://specs/library-platforms` | `application/json` | Bundled `openfpga-library` platform descriptors (IDs, names, categories, manufacturers, years). |
| `apdt://specs/openfpga-submission` | `application/json` | `openfpga-library/analogue-pocket` `[New Core]` issue template metadata and section headings. |
| `apdt://skill/analogue-pocket-dev/SKILL.md` | `text/markdown` | Main `analogue-pocket-dev` reference manual and rules. |
| `apdt://skill/analogue-pocket-dev/INDEX.md` | `text/markdown` | Evidence-graded Knowledge Base index (`KB-001` .. latest). |

### Resource URI Templates (2)

| URI Template | MIME Type | Description |
| --- | --- | --- |
| `apdt://skill/analogue-pocket-dev/{+path}` | `text/markdown` | RFC 6570 reserved expansion reading any relative file inside the skill (e.g. `references/json-files.md` or `references/knowledge-base/entries/KB-079-...md`). |
| `apdt://skill/analogue-pocket-dev/kb/{id}` | `text/markdown` | Direct lookup of a knowledge base entry by ID (e.g. `KB-079`). |

### Prompts (5) & `completion/complete`

| Prompt Name | Arguments (`*` required) | Purpose |
| --- | --- | --- |
| `build-and-lint-core` | `rbf_path*`, `template_path*`, `shortname*`, `version`, `date_release` | Guides an agent through reading `pocket-limits`, running `pocket_plan_build`, fixing lint issues, and building the `.zip` + `.build.json`. |
| `prepare-openfpga-submission` | `package_path*`, `repository*` | Lints `.zip`, inspects metadata & `Platforms/<id>.json`, validates issue payload, and gates `pocket_openfpga_submit` behind confirmation. |
| `learn-pocket-finding` | `topic*`, `hardware_result` | Guided `/learn` workflow: search existing KBs, verify leak hygiene, capture `new_entry` or `evidence_update` with `title_contains`, validate, and queue for PR. |
| `triage-quartus-timing` | `quartus_dir*`, `target_fmax_mhz` | Runs `pocket_quartus_report`, checks 4-corner setup/hold/recovery/removal slack & SDC warnings, and cross-references KB timing findings. |
| `diagnose-pocket-card` | `card_root*`, `core_id` | Discovers mounted cards, inspects core lint + symptoms + `.omega-role`, verifies installed `.rbf_r` SHA-256, and collects diagnostics. |

**Argument Auto-Completion (`completion/complete`):**
- `ref/resource` suggests matching relative skill file paths (`{+path}`) or `KB-NNN` IDs (`kb/{id}`).
- `ref/prompt` suggests `KB-NNN` topics for `learn-pocket-finding`, sample versions for `build-and-lint-core`, standard clock targets (`50`, `74.25`, `96`, `100`, `133`) for `triage-quartus-timing`, and discovered mounted card roots for `diagnose-pocket-card`.

---

## 5. Error Codes & Workflow Recipes

### JSON-RPC 2.0 & HTTP Status Codes

| Code | Scope | Meaning |
| --- | --- | --- |
| `-32700` | JSON-RPC | Parse error (invalid JSON payload). |
| `-32600` | JSON-RPC | Invalid Request (missing `jsonrpc: "2.0"`, missing/empty `method`, or empty batch `[]`). |
| `-32601` | JSON-RPC | Method not found. |
| `-32602` | JSON-RPC | Invalid params or unknown tool name on `tools/call`. |
| `-32002` | JSON-RPC | Resource not found / invalid resource URI on `resources/read`. |
| `isError: true` | Tool result | Tool-level domain or safety refusal (e.g. `.rbf_r` double-reversal refused, missing `confirm: true`, `confirmation_token` mismatch, Quartus report not found, leak-guard triggered, or macOS TCC folder permission timeout for `~/Downloads` / `~/Desktop` / `~/Documents` / `/Volumes/*`). |

### End-to-End MCP Request Examples

<details>
<summary>Initialize -> Quartus Timing Check -> Confirmed Card Install -> Cleanup (HTTP JSON-RPC)</summary>

```bash
# 1. Initialize an MCP session and capture Mcp-Session-Id
curl -i -s -X POST http://127.0.0.1:41737/mcp \
  -H 'Content-Type: application/json' \
  -H 'Accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"dev-script","version":"1.0"}}}'

# 2. Parse Quartus .map/.fit/.sta reports
curl -s -X POST http://127.0.0.1:41737/mcp \
  -H 'Content-Type: application/json' \
  -H 'Accept: application/json' \
  -H 'Mcp-Session-Id: <SID>' \
  -H 'MCP-Protocol-Version: 2025-06-18' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"pocket_quartus_report","arguments":{"dir":"/path/to/quartus/output_files"}}}'

# 3. Dry-run card install to obtain plan.confirmation_token (or plan.id), then confirm install
curl -s -X POST http://127.0.0.1:41737/mcp \
  -H 'Content-Type: application/json' \
  -H 'Accept: application/json' \
  -H 'Mcp-Session-Id: <SID>' \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"pocket_card_install_plan","arguments":{"zip_path":"/path/to/core.zip","card_root":"/Volumes/POCKET"}}}'

curl -s -X POST http://127.0.0.1:41737/mcp \
  -H 'Content-Type: application/json' \
  -H 'Accept: application/json' \
  -H 'Mcp-Session-Id: <SID>' \
  -d '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"pocket_card_install","arguments":{"zip_path":"/path/to/core.zip","card_root":"/Volumes/POCKET","confirmation_token":"<PLAN_ID>","confirm":true}}}'

# 4. End session cleanly
curl -i -s -X DELETE http://127.0.0.1:41737/mcp -H 'Mcp-Session-Id: <SID>'
```

</details>
