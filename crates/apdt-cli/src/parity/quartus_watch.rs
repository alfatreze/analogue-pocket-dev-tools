//! `apdt quartus-fit events` / `watch`, and the watch-backed loop behind `wait` / `run`.
//!
//! All VM access goes through the MCP tool `pocket_quartus_fit_events` (one read-only SSH call
//! per poll) and `pocket_quartus_fit_pull`, so TCC guards, validation and host callbacks are
//! shared with the MCP server. `watch` / `wait` stay CLI-only loops (like `wait` always was).

use super::{
    WaitParams, attach_ssh_overrides, build_pull_payload, cli_mcp_callbacks, emit, flag,
    format_pull_summary, invoke_with_cli_callbacks, parse_opt_usize, positionals, set_exit,
    usage_err, value,
};
use apdt_core::{
    TauError, mcp,
    quartus_events::{
        self, DEFAULT_QUEUE_ALERT_MINS, DEFAULT_STALL_MINS, DEFAULT_WATCH_POLL_SECS, Event,
        EventsPoll, MAX_EVENTS_WAIT_SECS, MIN_WATCH_POLL_SECS, Until, WatchConfig, WatchEnd,
        WatchResult,
    },
    quartus_wait::{
        self, DEFAULT_MAX_UNREACHABLE_SECS, DEFAULT_TIMEOUT_SECS, RetryFailure, SystemClock,
        WaitEvent, WaitOptions, WaitOutcome,
    },
};
use serde_json::{Value, json};
use std::io::Write as _;

pub(super) const EVENTS_USAGE: &str = "usage: apdt quartus-fit events [--host <user@vm>] [--port <n>] [--identity <key>] <job-id> [--after <seq>] [--wait-secs N] [--json]";

pub(super) const WATCH_USAGE: &str = "usage: apdt quartus-fit watch [--host <user@vm>] [--port <n>] [--identity <key>] <job-id>... [--until <kinds>] [--stream] [--any] [--poll-secs N] [--timeout-secs N] [--max-unreachable-secs N] [--queue-alert-mins N] [--stall-mins N] [--pull <out-dir> [--output-subdir <dir>] [--include-rbf] [--include-sof] [--manifest [--force]] [--extra-file <glob>]... [--baseline <dir|job-id>] [--full]] [--json]   (exit codes: see `apdt quartus-fit --help`)";

fn events_payload(
    args: &[String],
    job_id: &str,
    after: u64,
    wait_secs: u64,
) -> Result<Value, String> {
    let mut obj = serde_json::Map::new();
    attach_ssh_overrides(&mut obj, args)?;
    obj.insert("job_id".into(), json!(job_id));
    obj.insert("after".into(), json!(after));
    obj.insert("wait_secs".into(), json!(wait_secs));
    Ok(Value::Object(obj))
}

fn opt_u64(args: &[String], key: &str) -> Result<Option<u64>, String> {
    Ok(parse_opt_usize(args, key)?.map(|n| n as u64))
}

pub(super) fn run_events(rest: &[String], json_out: bool) -> Result<(), String> {
    let pos = positionals(rest);
    let job_id = pos
        .first()
        .copied()
        .ok_or_else(|| usage_err(EVENTS_USAGE))?;
    let after = opt_u64(rest, "--after").map_err(usage_err)?.unwrap_or(0);
    let wait = opt_u64(rest, "--wait-secs")
        .map_err(usage_err)?
        .unwrap_or(0);
    if wait > MAX_EVENTS_WAIT_SECS {
        return Err(usage_err(format!(
            "--wait-secs must be 0-{MAX_EVENTS_WAIT_SECS} (got {wait})"
        )));
    }
    let payload = events_payload(rest, job_id, after, wait).map_err(usage_err)?;
    let res = invoke_with_cli_callbacks("pocket_quartus_fit_events", &payload)?;
    emit(json_out, &res, || {
        let mut lines: Vec<String> = res["events"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Event::from_json)
            .map(|e| format!("#{} {} {} [{}] {}", e.seq, e.ts, e.kind, e.severity, e.msg))
            .collect();
        if lines.is_empty() {
            lines.push(format!(
                "{job_id}: no new events (state {}, next_after {})",
                res["job"]["state"].as_str().unwrap_or("unknown"),
                res["next_after"]
            ));
        }
        lines.join("\n")
    })
}

/// One `events` round trip through the MCP layer.
fn poll_via_mcp(args: &[String], job_id: &str) -> Result<EventsPoll, TauError> {
    let payload = events_payload(args, job_id, 0, 0).map_err(|e| TauError {
        code: apdt_core::ErrorCode::InvalidPathReference,
        message: e,
    })?;
    let callbacks = cli_mcp_callbacks();
    let v = mcp::invoke_tool_json("pocket_quartus_fit_events", &payload, Some(&callbacks))?;
    EventsPoll::from_json(&v)
}

fn print_compact(e: &Event) {
    println!("{}", e.to_json());
    let _ = std::io::stdout().flush();
}

/// `wait` / `run`: `watch --until terminal` for one job, mapped to the historical outcome type
/// so the combined `{status, pull}` output and M1 exit codes stay exactly as they were.
pub(super) fn wait_via_watch(
    args: &[String],
    job_id: &str,
    params: &WaitParams,
    json_out: bool,
) -> Result<WaitOutcome, String> {
    let cfg = WatchConfig::new(
        params.poll_secs,
        params.timeout_secs,
        params.max_unreachable_secs,
        Until::terminal(),
        false,
    );
    let clock = SystemClock::new();
    let ids = vec![job_id.to_string()];
    let res = quartus_events::watch_jobs(
        &clock,
        &cfg,
        &ids,
        &mut |id| poll_via_mcp(args, id),
        &mut |e: &Event| {
            if !json_out && !e.terminal {
                eprintln!("{}: {}", e.job_id, e.msg);
            }
        },
        None,
    );
    let last_state = || {
        res.jobs
            .first()
            .map_or_else(|| "unknown".to_string(), |j| j.state.clone())
    };
    Ok(match res.end {
        WatchEnd::Matched(_) | WatchEnd::AllTerminal => {
            let j = res.jobs.first().cloned();
            match j {
                Some(j) => WaitOutcome::Terminal {
                    state: j.state,
                    status: j.last_status,
                },
                None => WaitOutcome::Error(TauError {
                    code: apdt_core::ErrorCode::Io,
                    message: "watch ended without a job".into(),
                }),
            }
        }
        WatchEnd::Timeout => WaitOutcome::Timeout {
            last_state: last_state(),
        },
        WatchEnd::Unreachable {
            down_secs,
            last_error,
            ..
        } => WaitOutcome::Unreachable {
            down_secs,
            last_error,
            last_state: last_state(),
        },
        WatchEnd::NotFound { error, .. } => WaitOutcome::NotFound(error),
        WatchEnd::Error(e) => WaitOutcome::Error(e),
    })
}

fn pulled_events(job: &Value, job_id: &str, pull: &Result<Value, String>) -> Vec<Event> {
    let mk = |kind: &str, severity: &str, msg: String, data: Value| {
        quartus_events::watcher_event(job, job_id, kind, severity, msg, data)
    };
    match pull {
        Ok(res) => {
            let files: Vec<&str> = res["pulled_files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let local = res["local_out_dir"].as_str().unwrap_or_default();
            let manifest = res["manifest"].as_str().map(str::to_string).or_else(|| {
                (!local.is_empty()).then(|| format!("{local}/_apdt_job/manifest.json"))
            });
            let mut out = vec![mk(
                "pulled",
                "info",
                format!("pulled {} file(s) to {local}", files.len()),
                json!({"local_dir": local, "files": files, "manifest": manifest}),
            )];
            if let Some(report) = res.get("report").filter(|r| !r.is_null()) {
                let mut data = json!({
                    "resources": report.get("resources").cloned().unwrap_or(Value::Null),
                    "timing": report.get("timing").cloned().unwrap_or(Value::Null),
                });
                if let Some(c) = res.get("compare").filter(|c| !c.is_null()) {
                    data["compare"] = c.clone();
                }
                let (summary, msg) = quartus_events::shape_results(
                    report,
                    res.get("compare").filter(|c| !c.is_null()),
                );
                data["summary"] = summary;
                out.push(mk("results", "info", msg, data));
            }
            out
        }
        Err(e) => vec![mk(
            "pulled",
            "error",
            format!("pull failed: {e}"),
            json!({"local_dir": Value::Null, "files": [], "manifest": Value::Null, "error": e}),
        )],
    }
}

pub(super) fn run_watch(rest: &[String], json_out: bool) -> Result<(), String> {
    let ids: Vec<String> = positionals(rest).iter().map(|s| (*s).to_string()).collect();
    if ids.is_empty() {
        return Err(usage_err(WATCH_USAGE));
    }
    let until = Until::parse(value(rest, "--until").unwrap_or("terminal")).map_err(usage_err)?;
    let stream = flag(rest, "--stream");
    let any = flag(rest, "--any");
    let poll = opt_u64(rest, "--poll-secs")
        .map_err(usage_err)?
        .unwrap_or(DEFAULT_WATCH_POLL_SECS)
        .max(MIN_WATCH_POLL_SECS);
    let timeout = opt_u64(rest, "--timeout-secs")
        .map_err(usage_err)?
        .unwrap_or(DEFAULT_TIMEOUT_SECS);
    let max_unreachable = opt_u64(rest, "--max-unreachable-secs")
        .map_err(usage_err)?
        .unwrap_or(DEFAULT_MAX_UNREACHABLE_SECS);
    let queue_mins = opt_u64(rest, "--queue-alert-mins")
        .map_err(usage_err)?
        .unwrap_or(DEFAULT_QUEUE_ALERT_MINS);
    let stall_mins = opt_u64(rest, "--stall-mins")
        .map_err(usage_err)?
        .unwrap_or(DEFAULT_STALL_MINS);
    let mut cfg = WatchConfig::new(poll, timeout, max_unreachable, until, any);
    cfg.watcher.queue_alert_secs = queue_mins * 60;
    cfg.watcher.stall_secs = stall_mins * 60;

    let pull_dir = value(rest, "--pull").map(str::to_string);
    if pull_dir.is_none() {
        for f in [
            "--output-subdir",
            "--include-rbf",
            "--include-sof",
            "--manifest",
            "--extra-file",
            "--baseline",
            "--full",
        ] {
            if flag(rest, f) {
                return Err(usage_err(format!("{f} needs --pull <out-dir>")));
            }
        }
    }
    // Fail on a bad pull payload before waiting for hours.
    if let Some(dir) = &pull_dir {
        build_pull_payload(rest, Some(&ids[0]), dir).map_err(usage_err)?;
    }
    let multi = ids.len() > 1;
    let opts = WaitOptions::from_secs(poll, timeout, max_unreachable);
    let clock = SystemClock::new();
    let pull_clock = SystemClock::new();

    let mut hook = |job_id: &str, state: &str, status: &Value| -> (Vec<Event>, bool) {
        let Some(dir) = pull_dir.as_deref() else {
            return (Vec::new(), true);
        };
        let target = if multi {
            format!("{}/{job_id}", dir.trim_end_matches('/'))
        } else {
            dir.to_string()
        };
        let job = status.get("job").cloned().unwrap_or(Value::Null);
        let payload = match build_pull_payload(rest, Some(job_id), &target) {
            Ok(p) => p,
            Err(e) => {
                return (pulled_events(&job, job_id, &Err(e)), state != "succeeded");
            }
        };
        let callbacks = cli_mcp_callbacks();
        let res = quartus_wait::retry_transient(
            &pull_clock,
            &opts,
            || mcp::invoke_tool_json("pocket_quartus_fit_pull", &payload, Some(&callbacks)),
            |ev: WaitEvent| {
                if !json_out && !stream {
                    eprintln!("{job_id}: {}", ev.line(job_id));
                }
            },
        );
        let res: Result<Value, String> = match res {
            Ok(v) => Ok(v),
            Err(RetryFailure::Unreachable {
                down_secs,
                last_error,
            }) => Err(format!(
                "VM unreachable for {down_secs}s while pulling: {last_error}"
            )),
            Err(RetryFailure::Error(e)) => Err(e.to_string()),
        };
        let ok = res.is_ok();
        (pulled_events(&job, job_id, &res), ok)
    };

    let result: WatchResult = quartus_events::watch_jobs(
        &clock,
        &cfg,
        &ids,
        &mut |id| poll_via_mcp(rest, id),
        &mut |e: &Event| {
            if stream {
                print_compact(e);
            } else if !json_out {
                eprintln!("{}: {}", e.job_id, e.msg);
            }
        },
        if pull_dir.is_some() {
            Some(&mut hook)
        } else {
            None
        },
    );
    finish_watch(rest, &ids, &result, stream, json_out)
}

fn finish_watch(
    _args: &[String],
    ids: &[String],
    result: &WatchResult,
    stream: bool,
    json_out: bool,
) -> Result<(), String> {
    let code = result.exit_code;
    let states = || {
        result
            .jobs
            .iter()
            .map(|j| format!("{}={}", j.job_id, j.state))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match &result.end {
        WatchEnd::Matched(_) | WatchEnd::AllTerminal => {
            if !stream {
                // Blocking mode: print only the matching event (or the final job states).
                let matched = match &result.end {
                    WatchEnd::Matched(e) => Some(e.as_ref()),
                    _ => None,
                };
                let reason = matched.map_or_else(&states, |e| e.kind.clone());
                if json_out {
                    let mut obj = match matched {
                        Some(e) => e.to_json(),
                        None => json!({
                            "jobs": result.jobs.iter().map(|j| json!({"job_id": j.job_id, "state": j.state})).collect::<Vec<_>>(),
                        }),
                    };
                    obj["exit_code"] = json!(code);
                    obj["exit_reason"] = json!(reason);
                    let pulls: Vec<Value> = result
                        .events
                        .iter()
                        .filter(|e| e.kind == "pulled" || e.kind == "results")
                        .map(Event::to_json)
                        .collect();
                    if !pulls.is_empty() {
                        obj["follow_up"] = json!(pulls);
                    }
                    println!("{}", serde_json::to_string_pretty(&obj).unwrap_or_default());
                } else {
                    match matched {
                        Some(e) => println!("{}", e.line()),
                        None => println!("{}", states()),
                    }
                    for e in result
                        .events
                        .iter()
                        .filter(|e| e.kind == "pulled" || e.kind == "results")
                    {
                        println!("{}", e.line());
                    }
                }
            }
            if code != quartus_wait::EXIT_OK {
                set_exit(code, json_out || stream);
                return Err(format!("watch ended with exit {code} ({})", states()));
            }
            Ok(())
        }
        WatchEnd::Timeout => {
            set_exit(quartus_wait::EXIT_TIMEOUT, false);
            Err(format!(
                "timed out waiting for {} (states: {}); the jobs keep running on the VM",
                ids.join(", "),
                states()
            ))
        }
        WatchEnd::Unreachable {
            job_id,
            down_secs,
            last_error,
        } => {
            set_exit(quartus_wait::EXIT_UNREACHABLE, false);
            Err(format!(
                "VM unreachable for {down_secs}s while watching fit job {job_id} (the job may still be running): {last_error}"
            ))
        }
        WatchEnd::NotFound { error, .. } => {
            set_exit(quartus_wait::EXIT_NOT_FOUND, false);
            Err(error.to_string())
        }
        WatchEnd::Error(e) => Err(e.to_string()),
    }
}

/// Text summary shared with `wait` (kept here so `format_pull_summary` stays in one place).
#[allow(dead_code)]
pub(super) fn pull_summary(res: &Value) -> String {
    format_pull_summary(res)
}
