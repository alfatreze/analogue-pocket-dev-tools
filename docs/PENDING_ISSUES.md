# Pending Issues

Bugs and inconsistencies logged for later review. Feature ideas and polish live in [`BACKLOG.md`](BACKLOG.md). Remove an entry when it is fixed and released.

## Fixed in the working tree (remove once released)

- **`apdt mcp --help` did not print help.** It now prints usage and exits 0 without starting the server. Covered by `apdt_mcp_help_prints_usage_and_exits_without_starting_a_server`; `help()` and `docs/CLI_AND_MCP.md` mention the flag.
- **README gave two different MCP tool counts (41 vs 42).** Both `41`s are now `42`, `AGENTS.md` says the count appears three times, and `documented_tool_counts_match_the_live_tool_list` fails if the README, `docs/CLI_AND_MCP.md` or `apdt --help` go stale.
- **Watcher reported an external `quartus_map<defunct>` process.** Defunct (zombie) entries are now skipped in every `ps` pipeline (shell side, `DEFUNCT_FILTER`) and again when the output is parsed (Rust side), so they no longer count as external processes, make the VM look busy, or hold the `run.sh` wait loop. Covered by the `FakePs` tests in `crates/apdt-core/tests/quartus_m1.rs`.

## Open

### Watcher reported a false 20-minute stall during synthesis

- **Reported:** 2026-12-03, from a user review of a Quartus fit watched with `apdt quartus-fit watch`.
- **Symptom:** during synthesis the watcher raised a `stalled` alert after 20 minutes. Synthesis finished in under 17 minutes, so the alert looks false (it fired before 20 minutes of idle time had passed).
- **Not diagnosed.** Not reproduced or traced yet. Hypotheses:
  - The idle clock is seeded from the old `log_age_secs` when the watcher starts, instead of from the start of the watch.
  - Synthesis is quiet in `fit.log`, so it counts as idle.
  - `pcpu` from `ps` is a lifetime average, so a busy process can read below `CPU_PROGRESS_PERCENT`.
- **Rule:** `crates/apdt-core/src/quartus_events.rs` (around line 1612): no `fit.log` growth and no Quartus CPU at or above `CPU_PROGRESS_PERCENT` for `--stall-mins` (default 20).
- **Added for diagnosis:** the `stalled` event data now includes `log_size`, `stall_after_secs` and `cpu_threshold_percent`.
- **Needed:** the reporter's `fit.log` and a recorded process list, then add a fixture under `crates/apdt-core/tests/fixtures/`.
