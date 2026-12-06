# Brief: Quartus VM job alerts and fit-lifecycle fixes for apdt

You are working on the Analogue Pocket Dev Tools repository (`apdt`: a Rust CLI in `crates/apdt-cli`, a core library and MCP server in `crates/apdt-core`, and a Tauri + Svelte desktop app in `src-tauri` and `ui`). You start with no other context; everything you need is here. Read `AGENTS.md` first and follow it (especially the CLI/MCP 1:1 parity rule and the git attribution rule).

**Verify before you build.** This brief was written against apdt 0.4.0 (commit 099c915, 2026-12-03). The repository may have moved on. Before writing code, check each "current behaviour" statement below against the code you have (file and function names are given), and drop or adjust any item that is already done or different. Report what you found.

---

## 1. Background

`apdt quartus-fit` runs Quartus compiles on one shared Linux VM over SSH. Several projects (and several AI agent sessions) share that VM. A job is uploaded with rsync, then a generated `run.sh` is detached on the VM (`setsid nohup`, `trap '' HUP`), queues on one global `flock` (`/tmp/apdt-quartus-fit.lock`), additionally waits while any `quartus_*` process runs (so non-apdt jobs block it), and records its state in `/var/tmp/apdt-quartus-jobs/<job-id>/` (`meta.env`, `run.sh`, `fit.log`, `exit_code`, `child.pid`, `canceled`). `status`, `wait`, `pull`, `cancel` read or act on that record over SSH. Jobs take 35 min to 3 h; failures in setup show within 1-4 min; a fit's phases on a typical 67-min job were map 18.5 min, fit 41 min, asm 1.5 min, sta 5.5 min.

The callers are mostly AI coding agents. An agent can be woken when a background command exits, or when a background command prints a line (each stdout line becomes a notification). It should not poll in its own loop. A human owner also uses the desktop app.

### Evidence summary (from a review of 3 weeks of real use; numbers are observed unless marked)

- In the last 24 h of VM records: 22 jobs, 12 succeeded, 6 failed, 1 canceled (but listed as `lost`), 2 stale `running` records with no log, 1 running.
- **SSH blip ended a wait.** During `apdt quartus-fit wait`, one status call failed with `E42: SSH status check failed: Timeout, server 127.0.0.1 not responding`. `wait` exited nonzero; the caller's script took that as "job finished", fetched nothing, and queued the next job, which then sat 50 min behind the still-running one. Cause in code: `wait_for_fit_job` in `crates/apdt-cli/src/parity.rs` propagates any status error with `?`, no retry.
- **Exit codes carry no meaning.** `main()` in `crates/apdt-cli/src/main.rs` maps every error to exit 1. "Job failed", "job lost", "timed out", "VM unreachable", "job not found" and usage errors look the same. Error code E42 (`ErrorCode::Io`) was seen both for an SSH timeout and for a macOS folder-permission block.
- **Default `wait --timeout-secs` is 3600**, shorter than most fits observed (full designs 96-178 min, GPU block probes 57-83 min; only the smallest probe, 39.5 min, was well inside it).
- **Agents built their own watchers** around apdt: in one session, 104 raw `ssh` calls to the VM, 20 `scp`, 40 shell wait loops, versus 18 `status` and 7 `wait` calls. Typical wrapper: loop `wait` up to 12 times, grep its text for `succeeded|failed|canceled`, sleep 300 s on anything else, then `scp` `*.rpt`, `*.summary` and the job `fit.log` (because `--pull` does not fetch `*.summary`, `*.flow.rpt` or the job log), then run `apdt quartus-report --summary`.
- **Early failures found late.** Three seed jobs ran with a literal `~` in `--remote-dir` (fixed in 0.4.0 per help) and each failed in about 3 min with `Error (12007): Top-level design entity "probe" is undefined`; the failure was noticed about 7 h later. Another job failed in 1.4 min with the same error class.
- **Unexplained queue waits.** One job waited 2 h 50 min with the apdt lock free; nothing records what blocked it (an external `quartus_*` process is the likely cause; unknown). Other waits: 6-50 min behind other jobs.
- **State bugs.** A job canceled while running is listed `lost` (the recent-jobs shell loop in `check_status` ignores the `canceled` marker). Two jobs whose wrapper died before writing a log keep `STATE=running` forever. With a relative `--local-src`, `detect_git_project_and_branch` records the branch but an empty project name (it walks up to the empty path, finds `./.git`, and `Path::new("").file_name()` is `None`).
- **History disappears.** Job records live under `/tmp` on the VM; after a reboot the history is gone (est), so there is no data for durations or audits.
- **Text-mode `wait` prints one line per poll** (93 "waiting on ... state=running" lines in one log).
- **Batch jobs are opaque.** A `--cmd` job that ran 13 `quartus_map` runs (2 at a time) is one job with no per-item progress.
- **Packaging.** The owner once found the installed CLI had not been updated after a fix. Today two copies of `apdt` are on PATH (`~/.local/bin` first, `~/.cargo/bin`); the app syncs its bundled CLI to them only when the app launches; a running `apdt mcp` server keeps the old binary until its client restarts.
- VM timestamps are written with `date -u` and are real UTC (the VM's zone happens to equal UTC in winter).

---

## 2. Goals and non-goals

Goals:
1. An agent can start a fit, run one background command, and be woken exactly when something it cares about happens (job ended, first error, long queue, VM unreachable for long), with a machine-readable reason and an exit code that means one thing.
2. Waiting survives SSH blips. A transport failure is never reported as a job outcome.
3. The result of a fit lands locally complete and self-describing, without side-channel `scp`.
4. Shared-VM transparency: who holds the VM, what a queued job is waiting on, how long it will probably take.
5. The owner gets desktop notifications for job ends and problems.
6. CLI and MCP stay in strict 1:1 parity; the installed CLI is provably the new build.

Non-goals (do not build): push from the VM (webhooks, email, chat); a resident Mac daemon for agents; auto-retry, auto-reseed or sweep orchestration; auto-cancel; project-specific timing pass/fail thresholds; streaming the whole fit.log as events; percent-complete bars; multi-VM scheduling; writing a persistent VM host into config by default.

---

## 3. Safety constraints (hard)

- The VM is shared. Never cancel, delete, modify or "clean up" a job, lock, holder file or folder that the current caller did not start, unless the user passes an explicit job id to `cancel`. No new command may kill processes it did not start. Watching is read-only.
- `watch`, `events`, `status`, `history` must be read-only on the VM (no writes except what `start` and the job's own `run.sh` write).
- New VM-side files are written only by the job's own `run.sh` inside its own job dir.
- No secrets in output, events, logs, manifests or notifications: no key contents, no tokens; show the identity file as given by the user only if already shown today, never its contents. Do not print environment variables.
- SSH load: one status SSH call per poll, default poll 60 s for `watch`, minimum 10 s; back off on failure (see M1). The status call takes about 5 s.
- Backward compatible with jobs started by older apdt versions (no new files present) and with older apdt clients reading new jobs.
- Tests never touch a real VM.

---

## 4. Milestones

Implement in order; each milestone is releasable alone. Keep each change minimal and in the style of the surrounding code.

### M1. Reliable waiting and honest results (small; do first)

1. **Transient SSH retry in `wait` and `run`.** Treat as transient: ssh exit 255, connect timeout, "not responding", "Connection refused", "Connection reset", rsync/scp transport failure. Retry with backoff (poll interval, doubling to a cap of 300 s) until `--max-unreachable-secs` (default 1800) has passed since the last successful status. In text mode print one line when the VM becomes unreachable and one when it is back. Non-transient errors (job not found, invalid input, permission) stop at once.
2. **Exit codes** for `wait`, `run`, `watch` (and documented in help and `docs/CLI_AND_MCP.md`):

   | Code | Meaning |
   |---|---|
   | 0 | job succeeded (or the `--until` condition was met, see M2) |
   | 10 | job failed (nonzero Quartus/command exit) |
   | 11 | job canceled |
   | 12 | job lost (no exit code, wrapper gone) |
   | 20 | timeout: `--timeout-secs` elapsed, job still queued/running |
   | 30 | VM unreachable longer than `--max-unreachable-secs` |
   | 40 | job not found |
   | 2 | usage / invalid arguments |
   | 1 | any other error |

   Other subcommands keep exit 0/1 unless you find a reason; say so in the report. With `--json`, the error object gains `"exit_code"` and the apdt error code (`"code": "E42"` etc.).
3. **Default `--timeout-secs`** for `wait`/`run`: 86400 (24 h). `0` means no limit.
4. **Quiet text output:** print a line only when state or phase changes (e.g. `queued -> running`, `map done 18m30s`), not every poll.
5. **Pull completeness.** Default pull adds `*.summary`, `*.flow.rpt`, `*.smsg` and `*.done` (not `*.pin`, `*.sof` or databases). Also copy the job record into `<out>/_apdt_job/`: `fit.log`, `meta.env`, `run.sh`, `exit_code`, `waiting_on` / `events.ndjson` if present (M2). Write `<out>/_apdt_job/manifest.json`: job id, label, agent, project, branch, host (as given), remote_dir, requested settings (seed, optimization mode, set-global list, top, revision, qsf-append file names), queued/started/finished timestamps (UTC), duration, final state, exit code, apdt version + commit, and sha256 of every pulled file. Pull of a `failed` job must still succeed if only the job record exists (no reports): exit 0 with `reports: 0` and the record pulled; for `succeeded` with 0 reports keep the current error.
6. **State fixes.**
   - Recent-jobs list honours the `canceled` marker (shows `canceled`, not `lost`).
   - `run.sh`: an `EXIT` trap that, if no final state was written, writes `exit_code` (the shell's status, or 125 if unknown) and `STATE=failed` with `FAIL_REASON=wrapper_exit`. Keep `lost` for wrappers that vanish without running the trap (kill -9, reboot).
   - `detect_git_project_and_branch`: canonicalize `local_src` (and the cwd fallback) before walking up, so the project name is the repository folder name.
   - `status` list: `--limit N` (default 20, max 200), `--state <s>`, `--label-prefix <p>`, `--project <name>`, `--mine` (jobs whose `AGENT` and project match the caller's detected values).
7. **No silent SSH host-key or batch prompts:** keep `BatchMode=yes`; ensure `ConnectTimeout` and `ServerAlive*` apply to every ssh/rsync/scp call (they do today in `build_rsh_cmd` / `push_ssh_args`; keep it so).

### M2. Events and `watch` (the alert feature)

**Event model.** Events are derived from the job record on the VM plus, for a few kinds, from the watcher's own observations. Derived events must be deterministic and append-only: deriving twice from a later snapshot gives the earlier list as a prefix. That lets a stateless MCP tool and a reconnecting watcher agree.

VM-side additions in `run.sh` (new jobs only; old jobs fall back to `meta.env`):
- `events.ndjson` in the job dir: one line each for `queued`, `started`, `finished` written by `run.sh` with UTC timestamps (append with `>>`, one `printf` per line).
- `waiting_on` in the job dir, rewritten at most every 60 s while queued: the lock holder line and the names/PIDs/elapsed of blocking `quartus_*` processes (process names and project folder only, no full command lines beyond the existing `ps args` already shown by `status`). Removed when the job starts.
- Optional item markers (see M3.3).

Event kinds:

| kind | source | when | data |
|---|---|---|---|
| `queued` | vm | job record created | `queued_at`, `queued_behind` |
| `waiting_on` | vm | blocker changed while queued | `holder_job_id`, `holder_label`, `holder_agent`, `holder_project`, `external_procs[]` (name, pid, elapsed) |
| `started` | vm | lock taken | `started_at`, `queue_wait_secs` |
| `phase_started` / `phase_finished` | vm (from `flow.rpt` / `fit.log` milestones; reuse `parse_fit_log_milestones`, `parse_flow_rpt_elapsed`) | map, fit, asm, sta | `phase`, `elapsed_secs`, `peak_memory` if known |
| `settings_confirmed` / `settings_mismatch` | vm (from map/fit report settings tables after map) | requested seed, optimization mode, set-global keys vs report values | `requested{}`, `found{}`, `missing[]` |
| `error_seen` | vm (first line matching `^\s*Error \(\d+\):` or `^Error:` in `fit.log`) | once per job | `error_id`, `message` (truncate 300 chars), `phase` |
| `item_started` / `item_finished` | vm (M3.3 markers) | per item | `item`, `exit_code` |
| `succeeded` / `failed` / `canceled` / `lost` | vm | terminal | `exit_code`, `duration_secs`, `phase_at_end`, `first_error` |
| `results` | watcher, after pull | if reports were pulled | ALM, registers, M10K, DSP, worst setup slack + corner, worst hold, Fmax per clock if available, deltas vs `--baseline` |
| `pulled` | watcher | after pull | `local_dir`, `files`, `manifest` |
| `queue_long` | watcher | queued longer than `--queue-alert-mins` (default 60) | `queued_secs`, last `waiting_on` |
| `stalled` | watcher | running, no `fit.log` growth and no quartus CPU for `--stall-mins` (default 20) | `last_log_line_age_secs`, `cpu_percent` |
| `vm_unreachable` / `vm_reachable` | watcher | first failed status after success / first success after failure | `since`, `error` (one line, no secrets) |
| `external_quartus` | watcher | a non-apdt quartus process starts while this job runs | `procs[]` |

Event JSON (one object per line in stream mode; array in `events`):

```json
{"v":1,"id":"fit-1796296248-x:phase_finished:map","seq":5,"ts":"2026-12-03T11:29:20Z",
 "job_id":"fit-1796296248-x","label":"x","project":"proj","agent":"claude-code",
 "kind":"phase_finished","severity":"info","terminal":false,"source":"vm",
 "msg":"map finished in 18m28s","data":{"phase":"map","elapsed_secs":1108},
 "eta":{"finish_at":"2026-12-03T12:20:00Z","basis":"median of 3 similar jobs","label":"est"}}
```

Rules: `ts` RFC 3339 UTC; `id` stable for vm-derived events (`<job>:<kind>[:<qualifier>]`); `seq` is the position in the derived list (vm events) or the watcher's running count (watcher events, `source:"watcher"`, no stable id guarantee); `severity` one of `info|warn|error`; `terminal` true only for `succeeded|failed|canceled|lost`; `msg` one human line; `eta` optional and always labelled as an estimate. Unknown fields must be ignored by readers. Bump `v` only for breaking changes.

**New CLI commands** (route through `apdt_core::mcp::invoke_tool_json` like the others):

```
apdt quartus-fit events <job-id> [--after <seq>] [--wait-secs N] [--json]
    Derived vm events for one job (no watcher-only kinds). --after N returns events with seq > N.
    --wait-secs N (0-55, default 0): long-poll; return as soon as a new event exists, or after N s.

apdt quartus-fit watch <job-id>... [--until <kinds>] [--stream] [--any]
    [--poll-secs N] [--timeout-secs N] [--max-unreachable-secs N]
    [--queue-alert-mins N] [--stall-mins N]
    [--pull <out-dir> [--output-subdir d] [--include-rbf] [--extra-file g]... [--baseline d] [--full]]
    [--json]
  --until: comma list of kinds or groups: terminal (default), error (= error_seen,failed,lost),
           problem (= error,queue_long,stalled,vm_unreachable,settings_mismatch), started,
           phase:<name>, any.
  Blocking mode (default): exits on the first matching event; prints that event
           (JSON with --json, else one line) and exits with the M1 code
           (0 for a met non-terminal condition, the terminal code for a terminal event).
  --stream: prints every event as one compact JSON line (flush after each), exits when all
           jobs are terminal (or the first with --any). Exit code = worst terminal outcome.
  --pull: on succeeded/failed, pull (M1 rules), then emit `pulled` and `results` before exiting.
  Several job ids: watch all; without --any, exit when all are terminal.

apdt quartus-fit history [--label-prefix p] [--project p] [--limit N] [--json]
    Reads the local registry (M3.1).
```

`wait` becomes `watch --until terminal` with its current flags and output shape kept (combined `{status, pull}` JSON), so existing callers do not break. `run` = `start` + that.

**MCP tools** (add to `crates/apdt-core/src/mcp.rs`, `CLI_MCP_PARITY`, `help()`/`dispatch()`, `docs/CLI_AND_MCP.md`; the parity test `cli_and_mcp_stay_in_strict_1_to_1_parity` must pass):

| MCP tool | CLI |
|---|---|
| `pocket_quartus_fit_events` `{host?, port?, identity_file?, job_id, after?, wait_secs? (0-55)}` → `{job: FitJobSummary, events: [...], next_after, terminal}` | `apdt quartus-fit events` |
| `pocket_quartus_fit_history` `{label_prefix?, project?, limit?}` | `apdt quartus-fit history` |
| `pocket_quartus_fit_cancel` `{job_id, ...}` (only if you decide a dedicated tool is cleaner than `status` + `cancel:true`; if so keep `status --cancel` working) | `apdt quartus-fit cancel` |

`watch` and `wait` stay CLI-only loops over `events`/`status` (as `wait` is today); document that in `AGENTS.md`/`docs/CLI_AND_MCP.md` under the parity rules, the same way `wait` is handled now. Keep every MCP call bounded (55 s max) so MCP clients do not time out. If the MCP layer already supports progress notifications cleanly, you may also send `notifications/progress` from `events` long-polls; optional.

**Agent usage to document in help and docs** (this is the point of the feature):

```
# wake me when the job ends, with results pulled; one background command, no polling loop
apdt quartus-fit watch <job> --pull build/fit/<name> --json   # run in background; exit code tells the outcome
# or: one notification line per event
apdt quartus-fit watch <job> --stream --until terminal
# or: only bother me about problems or the end
apdt quartus-fit watch <job> --until problem,terminal
```

### M3. History, ETA, batch items, app notifications, packaging

1. **Local registry** `~/.config/apdt/quartus-fit-jobs.jsonl` (use the existing config dir resolver): one line when `start` returns, one when any command first sees a job terminal (dedupe by job id + state). Fields as in the manifest minus file hashes. Never store key paths' contents or secrets. `history` reads it; `status`/`watch` use it for `eta`: median duration of the last 3 terminal-succeeded jobs with the same label prefix (text before the last `_s<digits>` or `_<digits>` suffix) and project, else none. Always labelled `est`.
2. **ETA for queued jobs:** holder's remaining estimate + own estimate; omit when unknown.
3. **Batch item markers** (opt-in): a `--cmd` job may print `APDT_ITEM name=<n> state=started` and `APDT_ITEM name=<n> state=finished exit=<code>` lines into `fit.log`. `events` turns them into `item_*` events; `status` shows `items: done/total` when a line `APDT_ITEMS total=<n>` appears. apdt does not parse anything else from arbitrary scripts.
4. **App notifications** (`src-tauri`, `ui`): add the Tauri notification plugin; a background poller in Rust (not tied to the Quartus view being open) when the user enables "Notify about Quartus jobs" (off by default; scope setting: "jobs started from this Mac" (registry) or "all jobs on the VM"; poll every 60 s; same SSH settings the view uses). Notify on: terminal states (title "Fit <label> succeeded/failed in 1h07m", body with worst setup slack if pulled), `error_seen`, `queue_long`, `vm_unreachable` lasting more than 10 min. Not on phases. Clicking opens the job in the Quartus view. The VM view shows `waiting_on`, ETA (est), and per-item counts. Respect macOS permission prompts; no notification when permission is denied (show a hint in settings).
5. **Packaging and version proof.**
   - `apdt --version --json` includes `commit` and `build_time` (check whether it already does) and the MCP `serverInfo.version` includes the commit.
   - Add a documented local install step (script or Makefile target, whichever the repo already uses) that builds release `apdt` and installs it into every existing target path the app's `target_install_paths()` uses, then prints `which -a apdt` with each copy's `--version`. It must fail if any copy on PATH differs from the new build.
   - In the app, the CLI sync status should flag a PATH copy that differs from the bundled one (today it compares bytes per target; make sure the first copy on PATH is among the targets and that a mismatch is visible).
   - Release notes / changelog entry stating that running `apdt mcp` servers must be restarted to pick up the new binary.

Optional, only if time remains and the owner agrees (ask in your report, do not build unasked): FIFO queue order with ticket files under the jobs dir; refusing to queue when VM disk free is below a threshold; moving the jobs dir out of `/tmp` (affects all projects on the VM).

---

## 5. Compatibility

- Existing subcommands, flags and JSON shapes keep working. New JSON fields are additive. `wait`'s combined `{status, pull}` output stays; it may gain `events` and `exit_reason`.
- Exit codes change from 1 to the M1 codes for `wait`/`run`. Call this out in the changelog; it is intended (callers today can only rely on zero/nonzero, which is preserved).
- Jobs started by 0.4.0 or older (no `events.ndjson`, no `waiting_on`, no trap) must still produce correct derived events from `meta.env`, `exit_code`, `canceled`, `fit.log`, `flow.rpt`.
- A 0.4.0 client reading a job started by the new version must not break (new files are extra; `meta.env` keys unchanged; a new optional `FAIL_REASON` key is fine).
- `--host/--port/--identity` per call keep working; do not require a saved config.

---

## 6. Acceptance criteria

1. With a fake transport that fails the 2nd and 3rd status calls with "Timeout, server not responding", `wait` keeps waiting and exits 0 when the job later succeeds; with failures longer than `--max-unreachable-secs` it exits 30; it never exits 10/11/12 because of a transport error.
2. `wait`/`watch` exit codes match the table for succeeded, failed, canceled, lost, timeout, unreachable, not found.
3. `watch --until error` on a fixture whose `fit.log` gains `Error (12007): Top-level design entity "probe" is undefined` exits on that event with `kind:"error_seen"` before the job's terminal state.
4. `watch --stream` prints only valid one-line JSON objects, ids stable across reconnects, no duplicate ids, `seq` increasing, last line terminal.
5. Derived events are append-only: for every prefix of a recorded job timeline, events(prefix snapshot) is a prefix of events(final snapshot).
6. A job canceled while running is listed `canceled`; a job whose wrapper exits without a final state ends `failed` with `FAIL_REASON=wrapper_exit`; a wrapper killed with SIGKILL is `lost`.
7. A relative `--local-src` inside a git repo records the repo folder name as project.
8. Pull of a succeeded fixture brings `*.summary`, `*.flow.rpt`, `_apdt_job/{fit.log,meta.env,run.sh,manifest.json}`; manifest hashes match the files; pull of a failed job with only a log exits 0 with the record.
9. `queue_long` fires once after the threshold with the last `waiting_on`; `stalled` fires once and not while the log grows.
10. MCP `pocket_quartus_fit_events` returns within `wait_secs + 5` s and matches `apdt quartus-fit events --json` for the same fixture; the parity test passes.
11. No output (CLI text, JSON, events, manifest, notifications, logs) contains the identity file's contents or any token; a test greps outputs from all fixture runs for a planted fake key marker.
12. After the install step, every `apdt` on PATH reports the new commit.

---

## 7. Test plan (no real VM)

Use the existing `SshTransport` trait and mock transports (`crates/apdt-core/tests/oauth_and_mcp.rs` has `MockTransport`, `PartialLogTransport`, `IsolationMock`, `BacklogMock`); add a fixture-driven transport:

- **Fixture job directories** under `crates/apdt-core/tests/fixtures/quartus_jobs/<case>/` as timelines: `t00/`, `t01/`, ... each a snapshot of the job dir (`meta.env`, `fit.log`, `exit_code`, `canceled`, `child.pid`, `events.ndjson`, `waiting_on`) plus a few report files (`*.map.summary`, `*.flow.rpt`, small synthetic `*.fit.summary`, `*.sta.summary`). The fake transport answers the status script by serving the current snapshot in the same `---APDT_*_START/END---` sections `check_status` parses, and advances one snapshot per call (or per simulated clock tick).
- Write fixtures by hand from Quartus message formats; keep them tiny (tens of lines). No real design reports, no game data, no paths with user names.
- Cases: `success_full` (queued → map → fit → asm → sta → succeeded), `fail_map_error` (error at t02, exit 3), `canceled_running`, `wrapper_exit_trap`, `lost_sigkill`, `stale_running_no_log` (0.4.0-style record), `queued_external_blocker` (waiting_on with an external process for 70 simulated min), `stalled_log`, `ssh_blip` (transport errors at two polls), `ssh_outage` (errors beyond the limit), `batch_items` (APDT_ITEM markers), `old_version_job` (no events.ndjson/waiting_on), `settings_mismatch` (requested seed 7, report says 1).
- Use an injectable clock/sleeper so tests run in milliseconds; no real sleeps.
- CLI-level tests in `crates/apdt-cli/tests/` run the binary against an MCP-level fake (follow the pattern of `mcp_stdio.rs`) to check exit codes and stream output.
- `run.sh` changes: test the rendered script text (existing pattern) and run the script under `sh` in a temp dir with a fake `quartus_sh` (a shell stub that writes lines and exits with a chosen code; `flock` available on Linux CI; skip with a clear message on macOS if `flock` is missing) to check `events.ndjson`, `waiting_on`, the EXIT trap and final `meta.env`.
- **Mutation check (required):** for each new behaviour, make one deliberate code mutation and show the matching test fails, then revert. At least: remove the transient-retry branch; map `lost` to exit 0; drop the `canceled` check in the list; stop truncating error messages; make derived events non-deterministic (sort by mtime); remove `*.summary` from pull defaults; skip canonicalize in project detection; emit `stalled` while the log grows. Report each mutant and the test that killed it. A test that survives its mutant must be fixed.
- Run the full existing test suite, clippy and fmt as the repo's CI does.

---

## 8. What to report back

1. What you found when verifying the current state (which items of this brief were already done or different).
2. What you changed, per milestone, with file paths; what you did not do and why.
3. The final CLI help for `quartus-fit watch`, `events`, `history`, and the exit-code table as shipped.
4. The event schema as shipped (one example per kind from the fixtures).
5. Test results: counts, the mutation table (mutant → killing test), clippy/fmt status. Label these as host-test results; say plainly that nothing was run against a real VM.
6. Packaging proof: output of the install step showing `which -a apdt` and each copy's `--version` with the new commit; note that `apdt mcp` servers must be restarted.
7. Open questions for the owner (at least: notifications scope; environment-variable defaults for host/port/identity instead of saved config; jobs dir out of `/tmp`; FIFO queue; disk-space guard).
8. A one-page "how an agent should wait for a fit now" snippet suitable for pasting into a project's instructions.

Work on a feature branch. Do not commit, push or release unless the owner asks; any commit uses the repository owner's configured git identity only, with no AI attribution or co-author trailers.
