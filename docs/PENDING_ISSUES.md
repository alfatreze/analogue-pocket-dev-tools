# Pending Issues

Bugs and inconsistencies logged for later review. Feature ideas and polish live in [`BACKLOG.md`](BACKLOG.md). Remove an entry when it is fixed and released.

## Open

### 1. `apdt mcp --help` does not print help

- **Reported:** 2026-12-03, from a user review of v0.5.1.
- **Symptom:** `apdt mcp --help` starts the stdio MCP server and waits for input instead of printing help. The reporter's command hung past 120 s until stopped.
- **Checked:** with stdin closed, `apdt mcp --help` printed nothing (a debug build of the current `main`). It does not print help.
- **Likely area:** `apdt mcp` is routed in `dispatch()` in `crates/apdt-cli/src/main.rs` before flags are inspected. It should answer `-h`/`--help` and exit 0.
- **Done when:** `apdt mcp --help` prints usage and exits without starting the server, and a test covers it. `help()` and `docs/CLI_AND_MCP.md` mention the flag.

### 2. README gives two different MCP tool counts

- **Reported:** 2026-12-03, from a user review of v0.5.1.
- **Checked:** `README.md` line 5 and line 75 say **41** tools; line 36 says **42**. `docs/CLI_AND_MCP.md` says 42 everywhere. 42 is correct (v0.5.0 added `pocket_quartus_fit_cancel`).
- **Fix:** change the two `41`s in `README.md` to `42`. The release checklist says the count appears twice in the README, but it actually appears three times, so update `AGENTS.md` to match.
- **Note:** the README is not bundled in the app, so this only affects the repository page.

### 3. Watcher reported an external `quartus_map<defunct>` process and a false 20-minute stall

- **Reported:** 2026-12-03, from a user review of a Quartus fit watched with `apdt quartus-fit watch`.
- **Symptom:** during synthesis the watcher reported an external `quartus_map<defunct>` process and a `stalled` alert after 20 minutes. Synthesis finished in under 17 minutes, so the stall looks false (an alert that fires before 20 minutes of idle time have passed).
- **Not diagnosed.** Neither alert has been reproduced or traced yet. Open questions:
  - Is a defunct (zombie) process being listed as an external Quartus process? The `PROCS` section of the VM probe feeds `external_quartus_procs` and `vm_busy` in `crates/apdt-core/src/quartus_fit.rs` (around lines 4090 and 4456), and nothing there skips `<defunct>` entries.
  - Why did `stalled` fire? The rule is in `crates/apdt-core/src/quartus_events.rs` (around line 1612): no `fit.log` growth and no Quartus CPU at or above `CPU_PROGRESS_PERCENT` for `--stall-mins` (default 20). Check whether the idle clock starts from `log_age_secs` when the watcher begins, and whether synthesis (quiet in `fit.log`) counts as idle.
- **Next step:** reproduce with the reporter's `fit.log` and a recorded process list, then add a test fixture. The existing fixtures live under `crates/apdt-core/tests/fixtures/`.
