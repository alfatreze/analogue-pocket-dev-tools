//! CLI-level tests for `apdt quartus-fit events` / `watch` (brief M2). A fake `ssh` on PATH
//! answers the status script from fixture snapshots (shared with the core tests), so no VM is
//! ever contacted. Also checks the MCP tool `pocket_quartus_fit_events` against the CLI.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

const JOB: &str = "fit-1796296248-x";
const KEY_MARKER: &str = "FAKE-PRIVATE-KEY-MARKER-77c1";

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../apdt-core/tests/fixtures/quartus_jobs")
}

fn read(dir: &Path, name: &str) -> Option<String> {
    fs::read_to_string(dir.join(name)).ok()
}

fn milestone(line: &str) -> bool {
    let t = line.trim_start();
    line.contains("Running Quartus Prime")
        || line.contains("was successful")
        || line.contains("was unsuccessful")
        || line.contains("Elapsed time:")
        || line.contains("Peak virtual memory:")
        || t.starts_with("Error (")
        || t.starts_with("Error:")
}

/// Same rendering the core tests use: the sections the real status script prints.
fn render_snapshot(dir: &Path) -> String {
    let vm = read(dir, "vm.env").unwrap_or_default();
    let vmv = |k: &str| {
        vm.lines()
            .find_map(|l| l.strip_prefix(&format!("{k}=")))
            .map(str::to_string)
    };
    let mut o = String::new();
    o.push_str("---APDT_LOCK_START---\nLOCK_BUSY=0\n---APDT_LOCK_END---\n---APDT_PROCS_START---\n---APDT_PROCS_END---\n---APDT_META_START---\n");
    o.push_str(&read(dir, "meta.env").unwrap_or_default());
    o.push_str("---APDT_META_END---\n---APDT_STATUS_START---\n");
    if let Some(ec) = read(dir, "exit_code") {
        o.push_str(&format!("EXIT_CODE={}\n", ec.trim()));
    }
    o.push_str(&format!(
        "CANCELED={}\nALIVE={}\n---APDT_STATUS_END---\n",
        u8::from(dir.join("canceled").exists()),
        vmv("ALIVE").unwrap_or_else(|| "1".into())
    ));
    let log = read(dir, "fit.log").unwrap_or_default();
    let lines: Vec<&str> = log.lines().collect();
    o.push_str("---APDT_LOG_START---\n");
    for l in &lines[lines.len().saturating_sub(20)..] {
        o.push_str(&format!("{l}\n"));
    }
    o.push_str(
        "---APDT_LOG_END---\n---APDT_ITEMS_START---\n---APDT_ITEMS_END---\n---APDT_NOW_START---\n",
    );
    o.push_str(&format!(
        "{}\n---APDT_NOW_END---\n---APDT_EVENTS_START---\n",
        vmv("NOW").unwrap_or_default()
    ));
    o.push_str(&read(dir, "events.ndjson").unwrap_or_default());
    o.push_str("---APDT_EVENTS_END---\n---APDT_WAITING_START---\n");
    o.push_str(&read(dir, "waiting_on").unwrap_or_default());
    o.push_str("---APDT_WAITING_END---\n---APDT_LOGIDX_START---\n");
    if dir.join("fit.log").exists() {
        o.push_str(&format!("LOG_SIZE={}\n", log.len()));
        if let Some(a) = vmv("LOG_AGE") {
            o.push_str(&format!("LOG_AGE={a}\n"));
        }
        for (i, l) in log.lines().enumerate() {
            if milestone(l) {
                o.push_str(&format!("L {}:{l}\n", i + 1));
            }
        }
    }
    o.push_str("---APDT_LOGIDX_END---\n---APDT_CPU_START---\n");
    if let Some(c) = vmv("QUARTUS_CPU") {
        o.push_str(&format!("QUARTUS_CPU={c}\n"));
    }
    o.push_str(
        "---APDT_CPU_END---\n---APDT_EXT_START---\n---APDT_EXT_END---\n---APDT_SETTINGS_START---\n",
    );
    o.push_str(&read(dir, "settings.txt").unwrap_or_default());
    o.push_str("---APDT_SETTINGS_END---\n");
    o
}

struct Fake {
    root: PathBuf,
}

impl Fake {
    /// Call N is answered with snapshot min(N, last) of `case` (starting at `from`).
    fn new(case: &str, from: usize) -> Self {
        Self::build(case, from, false)
    }

    /// Every call is answered with the same snapshot `at`.
    fn fixed(case: &str, at: usize) -> Self {
        Self::build(case, at, true)
    }

    fn build(case: &str, from: usize, only_one: bool) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "apdt-watch-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("cfg")).unwrap();
        let mut dirs: Vec<PathBuf> = fs::read_dir(fixture_root().join(case))
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        let end = if only_one { from + 1 } else { dirs.len() };
        let outputs: Vec<String> = dirs[from..end].iter().map(|d| render_snapshot(d)).collect();
        for (i, o) in outputs.iter().enumerate() {
            fs::write(root.join(format!("snap_{i}.out")), o).unwrap();
        }
        let last = outputs.len() - 1;
        let ssh = format!(
            "#!/bin/sh\ncat >/dev/null\nD=\"$FAKE_DIR\"\nn=$(cat \"$D/count\" 2>/dev/null || echo 0)\necho $((n+1)) > \"$D/count\"\n[ \"$n\" -gt {last} ] && n={last}\ncat \"$D/snap_$n.out\"\n"
        );
        let p = root.join("bin/ssh");
        fs::write(&p, ssh).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        Self { root }
    }

    fn cmd(&self) -> Command {
        let path = format!(
            "{}:{}",
            self.root.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut c = Command::new(env!("CARGO_BIN_EXE_apdt"));
        c.env("PATH", path)
            .env("FAKE_DIR", &self.root)
            .env("APDT_CONFIG_DIR", self.root.join("cfg"));
        c
    }

    fn qf(&self, sub: &str, extra: &[&str]) -> Output {
        let key = self.root.join("id_fake");
        fs::write(&key, format!("-----BEGIN FAKE KEY-----\n{KEY_MARKER}\n")).unwrap();
        self.cmd()
            .args(["quartus-fit", sub])
            .args(extra)
            .args(["--host", "user@vm", "--identity"])
            .arg(&key)
            .output()
            .expect("run apdt")
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn code(o: &Output) -> i32 {
    o.status.code().expect("exit code")
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn assert_no_secrets(o: &Output) {
    let all = format!("{}{}", text(&o.stdout), text(&o.stderr));
    assert!(!all.contains(KEY_MARKER), "key contents leaked: {all}");
    assert!(!all.contains("BEGIN FAKE KEY"));
}

#[test]
fn events_json_lists_derived_events_and_next_after() {
    let f = Fake::fixed("fail_map_error", 1);
    let o = f.qf("events", &[JOB, "--json"]);
    assert_eq!(code(&o), 0, "{}", text(&o.stderr));
    assert_no_secrets(&o);
    let v: Value = serde_json::from_str(&text(&o.stdout)).unwrap();
    let kinds: Vec<&str> = v["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["queued", "started", "phase_started", "error_seen"]);
    assert_eq!(v["terminal"], false);
    assert_eq!(v["next_after"], 4);
    assert_eq!(v["job"]["job_id"], JOB);
    // --after filters
    let o = f.qf("events", &[JOB, "--after", "3", "--json"]);
    let v: Value = serde_json::from_str(&text(&o.stdout)).unwrap();
    assert_eq!(v["events"].as_array().unwrap().len(), 1);
    assert_eq!(v["events"][0]["seq"], 4);
    // text mode
    let o = f.qf("events", &[JOB]);
    assert!(
        text(&o.stdout).contains("error_seen"),
        "{}",
        text(&o.stdout)
    );
}

#[test]
fn events_usage_errors_exit_2() {
    let f = Fake::new("success_full", 0);
    assert_eq!(code(&f.qf("events", &[])), 2);
    assert_eq!(code(&f.qf("events", &[JOB, "--wait-secs", "99"])), 2);
    assert_eq!(code(&f.qf("events", &[JOB, "--after", "x"])), 2);
    assert_eq!(code(&f.qf("watch", &[])), 2);
    assert_eq!(code(&f.qf("watch", &[JOB, "--until", "bogus"])), 2);
    assert_eq!(code(&f.qf("watch", &[JOB, "--pull-dir-less", "--full"])), 2);
}

#[test]
fn events_long_poll_is_bounded_by_wait_secs() {
    let f = Fake::fixed("growing_log", 0); // a running job: nothing new after the first read
    let first = f.qf("events", &[JOB, "--json"]);
    let v: Value = serde_json::from_str(&text(&first.stdout)).unwrap();
    let after = v["next_after"].as_u64().unwrap().to_string();
    let t = Instant::now();
    let o = f.qf(
        "events",
        &[JOB, "--after", &after, "--wait-secs", "3", "--json"],
    );
    let took = t.elapsed().as_secs_f64();
    assert_eq!(code(&o), 0, "{}", text(&o.stderr));
    assert!((2.5..8.0).contains(&took), "took {took}s");
    let v: Value = serde_json::from_str(&text(&o.stdout)).unwrap();
    assert!(v["events"].as_array().unwrap().is_empty());
}

#[test]
fn mcp_events_tool_matches_the_cli_json_and_is_bounded() {
    let f = Fake::fixed("fail_map_error", 1);
    let cli = f.qf("events", &[JOB, "--json"]);
    let cli_json: Value = serde_json::from_str(&text(&cli.stdout)).unwrap();

    let mut child = f
        .cmd()
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        for req in [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","clientInfo":{"name":"t","version":"0"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"pocket_quartus_fit_events","arguments":{"host":"user@vm","job_id":JOB}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"pocket_quartus_fit_events","arguments":{"host":"user@vm","job_id":JOB,"after":4,"wait_secs":3}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"pocket_quartus_fit_events","arguments":{"host":"user@vm","job_id":JOB,"wait_secs":56}}}),
        ] {
            writeln!(stdin, "{req}").unwrap();
        }
    }
    drop(child.stdin.take());
    let started = Instant::now();
    let out = child.wait_with_output().unwrap();
    assert!(
        started.elapsed().as_secs_f64() < 3.0 + 5.0 + 2.0,
        "bounded by wait_secs + 5"
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    let frames: Vec<Value> = text(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let payload = |id: u64| -> Value {
        let fr = frames.iter().find(|f| f["id"] == id).unwrap();
        serde_json::from_str(
            fr["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("null"),
        )
        .unwrap_or(Value::Null)
    };
    assert_eq!(
        payload(2),
        cli_json,
        "MCP result must equal `events --json`"
    );
    assert!(payload(3)["events"].as_array().unwrap().is_empty());
    let bad = frames.iter().find(|f| f["id"] == 4).unwrap();
    assert_eq!(bad["result"]["isError"], true, "wait_secs 56 is rejected");
    assert!(!text(&out.stdout).contains(KEY_MARKER));
}

#[test]
fn watch_exit_codes_and_blocking_output() {
    for (case, from, want, kind) in [
        ("success_full", 4, 0, "succeeded"),
        ("fail_map_error", 2, 10, "failed"),
        ("canceled_running", 1, 11, "canceled"),
        ("lost_sigkill", 1, 12, "lost"),
    ] {
        let f = Fake::new(case, from);
        let o = f.qf("watch", &[JOB, "--json"]);
        assert_eq!(code(&o), want, "{case}: {}", text(&o.stderr));
        assert_no_secrets(&o);
        let v: Value = serde_json::from_str(&text(&o.stdout)).expect("one JSON object");
        assert_eq!(v["kind"], kind, "{case}");
        assert_eq!(v["exit_code"], want);
        assert_eq!(v["terminal"], true);
    }
}

#[test]
fn watch_until_error_prints_error_seen_and_exits_0_before_the_terminal_state() {
    let f = Fake::new("fail_map_error", 1);
    let o = f.qf("watch", &[JOB, "--until", "error", "--json"]);
    assert_eq!(code(&o), 0, "{}", text(&o.stderr));
    let v: Value = serde_json::from_str(&text(&o.stdout)).unwrap();
    assert_eq!(v["kind"], "error_seen");
    assert_eq!(v["data"]["error_id"], "12007");
    assert_eq!(v["terminal"], false);
    let o = f.qf("watch", &[JOB, "--until", "error"]);
    assert!(
        text(&o.stdout).contains("error_seen"),
        "{}",
        text(&o.stdout)
    );
}

#[test]
fn watch_stream_prints_only_compact_json_lines_and_the_last_is_terminal() {
    let f = Fake::new("success_full", 4);
    let o = f.qf("watch", &[JOB, "--stream"]);
    assert_eq!(code(&o), 0, "{}", text(&o.stderr));
    assert_no_secrets(&o);
    let out = text(&o.stdout);
    let mut ids = std::collections::BTreeSet::new();
    let mut prev = 0;
    let mut n = 0;
    let mut last = Value::Null;
    for line in out.lines() {
        let v: Value = serde_json::from_str(line).unwrap_or_else(|e| panic!("{line}: {e}"));
        assert!(v.is_object() && !line.contains("\n"));
        let seq = v["seq"].as_u64().unwrap();
        assert!(seq > prev);
        prev = seq;
        assert!(
            ids.insert(v["id"].as_str().unwrap().to_string()),
            "dup {line}"
        );
        n += 1;
        last = v;
    }
    assert!(n >= 5, "{out}");
    assert_eq!(last["kind"], "succeeded");
    assert_eq!(last["terminal"], true);

    // failed job: stream still ends with the terminal line and exits 10
    let f = Fake::new("fail_map_error", 2);
    let o = f.qf("watch", &[JOB, "--stream"]);
    assert_eq!(code(&o), 10);
    let last: Value = serde_json::from_str(text(&o.stdout).lines().last().unwrap()).unwrap();
    assert_eq!(last["kind"], "failed");
}

#[test]
fn watch_not_found_is_exit_40_and_timeout_is_20() {
    let f = Fake::new("success_full", 0);
    fs::write(
        f.root.join("snap_0.out"),
        "---APDT_META_START---\n---APDT_META_END---\n",
    )
    .unwrap();
    fs::write(
        f.root.join("snap_1.out"),
        "---APDT_META_START---\n---APDT_META_END---\n",
    )
    .unwrap();
    let o = f.qf("watch", &["fit-1-nope"]);
    assert_eq!(code(&o), 40, "{}", text(&o.stderr));
    let f = Fake::new("growing_log", 0);
    let o = f.qf("watch", &[JOB, "--timeout-secs", "1"]);
    assert_eq!(code(&o), 20, "{}", text(&o.stderr));
}

#[test]
fn wait_is_watch_until_terminal_and_keeps_its_output_shape() {
    let f = Fake::new("fail_map_error", 2);
    let o = f.qf("wait", &[JOB, "--json"]);
    assert_eq!(code(&o), 10);
    let v: Value = serde_json::from_str(&text(&o.stdout)).unwrap();
    assert_eq!(v["exit_reason"], "failed");
    assert_eq!(v["exit_code"], 10);
    assert_eq!(v["status"]["job"]["state"], "failed");
    assert!(v["pull"].is_null());
}

#[test]
fn help_documents_events_watch_and_the_agent_recipes() {
    let o = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .args(["quartus-fit", "--help"])
        .output()
        .unwrap();
    let h = text(&o.stdout);
    for needle in [
        "events   <job-id>",
        "watch    <job-id>...",
        "--until problem,terminal",
        "--stream --until terminal",
        "watch <job> --pull build/fit/<name> --json",
        "Exit codes of `wait` / `run` / `watch`",
    ] {
        assert!(h.contains(needle), "help is missing `{needle}`");
    }
    let o = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .args(["quartus-fit", "watch", "--help"])
        .output()
        .unwrap();
    assert!(text(&o.stdout).contains("--queue-alert-mins"));
}

#[test]
fn watch_extra_file_value_is_not_taken_for_a_job_id() {
    // The job never ends within the timeout, so no pull is attempted: only argument parsing is
    // exercised. With `*.sof` taken for a second job id this fails with E41 instead of timing out.
    let f = Fake::new("growing_log", 0);
    let out_dir = f.root.join("pulled").to_string_lossy().into_owned();
    let o = f.qf(
        "watch",
        &[
            JOB,
            "--pull",
            &out_dir,
            "--extra-file",
            "*.sof",
            "--glob",
            "*.rbf",
            "--timeout-secs",
            "1",
        ],
    );
    assert_eq!(code(&o), 20, "{}", text(&o.stderr));
}
