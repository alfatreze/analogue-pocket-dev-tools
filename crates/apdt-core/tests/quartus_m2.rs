//! Host-side tests for the Quartus VM alerts brief, milestone M2 (events, `watch`).
//!
//! Nothing here touches a real VM. A fixture-driven transport serves the `status` script's
//! `---APDT_*---` sections from timelines of job-dir snapshots under
//! `tests/fixtures/quartus_jobs/<case>/tNN/`, advancing one snapshot per successful call. The
//! watch loop runs on an injectable clock, so no test sleeps.

use apdt_core::{
    ErrorCode, TauError,
    quartus_events::{
        self, Event, EventsPoll, JobWatcher, SnapshotSource, Until, WatchClock, WatchConfig,
        WatchEnd, WatcherCfg, derive_events,
    },
    quartus_fit::{CmdOut, SshConn, SshTransport},
    quartus_wait::{
        EXIT_JOB_CANCELED, EXIT_JOB_FAILED, EXIT_JOB_LOST, EXIT_NOT_FOUND, EXIT_OK, EXIT_OTHER,
        EXIT_TIMEOUT, EXIT_UNREACHABLE, WaitClock,
    },
};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

const JOB: &str = "fit-1796296248-x";
const KEY_MARKER: &str = "FAKE-PRIVATE-KEY-MARKER-9f3a";

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/quartus_jobs")
}

fn snapshot_count(case: &str) -> usize {
    fs::read_dir(fixture_root().join(case))
        .unwrap_or_else(|e| panic!("fixture case {case}: {e}"))
        .filter(|e| e.as_ref().is_ok_and(|e| e.path().is_dir()))
        .count()
}

// ------------------------------------------------------------------ transport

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
        || t.starts_with("APDT_ITEM ")
        || t.starts_with("APDT_ITEMS ")
}

/// Renders the stdout the real status script + extras would print for one snapshot dir.
fn render_snapshot(dir: &Path) -> String {
    let vm = read(dir, "vm.env").unwrap_or_default();
    let vmv = |k: &str| {
        vm.lines()
            .find_map(|l| l.strip_prefix(&format!("{k}=")))
            .map(str::to_string)
    };
    let mut o = String::new();
    o.push_str("---APDT_LOCK_START---\nLOCK_BUSY=0\n---APDT_LOCK_END---\n");
    o.push_str("---APDT_PROCS_START---\n---APDT_PROCS_END---\n");
    o.push_str("---APDT_META_START---\n");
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
    let tail: Vec<&str> = log.lines().collect();
    let from = tail.len().saturating_sub(20);
    o.push_str("---APDT_LOG_START---\n");
    for l in &tail[from..] {
        o.push_str(l);
        o.push('\n');
    }
    o.push_str("---APDT_LOG_END---\n---APDT_ITEMS_START---\n---APDT_ITEMS_END---\n");
    // extras
    o.push_str("---APDT_NOW_START---\n");
    o.push_str(&format!("{}\n", vmv("NOW").unwrap_or_default()));
    o.push_str("---APDT_NOW_END---\n---APDT_EVENTS_START---\n");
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
    o.push_str("---APDT_CPU_END---\n---APDT_EXT_START---\n");
    o.push_str(&read(dir, "ext").unwrap_or_default());
    o.push_str("---APDT_EXT_END---\n---APDT_SETTINGS_START---\n");
    o.push_str(&read(dir, "settings.txt").unwrap_or_default());
    o.push_str("---APDT_SETTINGS_END---\n");
    o
}

/// Serves snapshots in order; `fail_calls` (0-based call numbers) answer like an SSH blip and
/// do not consume a snapshot.
struct FixtureTransport {
    case: PathBuf,
    count: usize,
    calls: Cell<usize>,
    ok_calls: Cell<usize>,
    start_at: usize,
    fail_from: Option<usize>,
    fail_calls: BTreeSet<usize>,
    scripts: RefCell<Vec<String>>,
}

impl FixtureTransport {
    fn new(case: &str) -> Self {
        Self {
            case: fixture_root().join(case),
            count: snapshot_count(case),
            calls: Cell::new(0),
            ok_calls: Cell::new(0),
            start_at: 0,
            fail_from: None,
            fail_calls: BTreeSet::new(),
            scripts: RefCell::new(Vec::new()),
        }
    }
    fn failing(mut self, calls: &[usize]) -> Self {
        self.fail_calls = calls.iter().copied().collect();
        self
    }
    fn outage_from(mut self, call: usize) -> Self {
        self.fail_from = Some(call);
        self
    }
    fn starting_at(mut self, snap: usize) -> Self {
        self.start_at = snap;
        self
    }
}

impl SshTransport for FixtureTransport {
    fn run_ssh(&self, _c: &SshConn, script: &str) -> Result<CmdOut, TauError> {
        let n = self.calls.get();
        self.calls.set(n + 1);
        self.scripts.borrow_mut().push(script.to_string());
        if self.fail_calls.contains(&n) || self.fail_from.is_some_and(|f| n >= f) {
            return Ok(CmdOut {
                status: 255,
                stdout: String::new(),
                stderr: "ssh: Timeout, server 127.0.0.1 not responding".into(),
            });
        }
        let k = self.ok_calls.get();
        self.ok_calls.set(k + 1);
        let idx = (self.start_at + k).min(self.count - 1);
        let dir = self.case.join(format!("t{idx:02}"));
        Ok(CmdOut {
            status: 0,
            stdout: render_snapshot(&dir),
            stderr: String::new(),
        })
    }
    fn rsync_upload(&self, _: &SshConn, _: &Path, _: &str, _: &[String]) -> Result<(), TauError> {
        Ok(())
    }
    fn pull_outputs(
        &self,
        _: &SshConn,
        _: &str,
        _: &Path,
        _: bool,
        _: &[String],
    ) -> Result<Vec<String>, TauError> {
        Ok(vec![])
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "apdt-m2-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct FakeClock {
    now: Cell<Duration>,
    base: i64,
}

impl FakeClock {
    fn new() -> Self {
        Self {
            now: Cell::new(Duration::ZERO),
            base: 1_796_292_000,
        }
    }
}

impl WaitClock for FakeClock {
    fn elapsed(&self) -> Duration {
        self.now.get()
    }
    fn sleep(&self, d: Duration) {
        self.now.set(self.now.get() + d);
    }
}

impl WatchClock for FakeClock {
    fn now_unix(&self) -> i64 {
        self.base + self.now.get().as_secs() as i64
    }
}

fn source<'a>(t: &'a FixtureTransport, cfg: &Scratch) -> SnapshotSource<'a, FixtureTransport> {
    SnapshotSource::new(t, cfg.path(), Some("user@vm"), None, None).unwrap()
}

/// Every snapshot of a case, derived.
fn derive_all(case: &str) -> Vec<Vec<Event>> {
    let cfg = Scratch::new("cfg");
    (0..snapshot_count(case))
        .map(|i| {
            let t = FixtureTransport::new(case).starting_at(i);
            let s = source(&t, &cfg).snapshot(JOB, 20).unwrap();
            derive_events(&s)
        })
        .collect()
}

fn kinds(evs: &[Event]) -> Vec<String> {
    evs.iter().map(|e| e.kind.clone()).collect()
}

const CASES: &[&str] = &[
    "success_full",
    "settings_mismatch",
    "fail_map_error",
    "long_error",
    "canceled_running",
    "wrapper_exit_trap",
    "lost_sigkill",
    "stale_running_no_log",
    "old_version_job",
    "queued_external_blocker",
    "stalled_log",
    "growing_log",
    "external_during_run",
    "batch_items",
];

struct Run {
    result: quartus_events::WatchResult,
    emitted: Vec<Event>,
}

fn watch(
    t: &FixtureTransport,
    ids: &[&str],
    until: &str,
    any: bool,
    timeout_secs: u64,
    max_unreachable_secs: u64,
) -> Run {
    let cfgdir = Scratch::new("cfg");
    let src = source(t, &cfgdir);
    let clock = FakeClock::new();
    let mut cfg = WatchConfig::new(
        60,
        timeout_secs,
        max_unreachable_secs,
        Until::parse(until).unwrap(),
        any,
    );
    cfg.watcher = WatcherCfg {
        queue_alert_secs: 3_600,
        stall_secs: 1_200,
    };
    let ids: Vec<String> = ids.iter().map(|s| (*s).to_string()).collect();
    let mut emitted = Vec::new();
    let result = quartus_events::watch_jobs(
        &clock,
        &cfg,
        &ids,
        &mut |id| {
            // Round-trip through JSON like the CLI does (MCP result -> EventsPoll).
            let snap = src.snapshot(id, 20)?;
            let p = EventsPoll::from_snapshot(&snap, 0);
            EventsPoll::from_json(&p.to_json())
        },
        &mut |e| emitted.push(e.clone()),
        None,
    );
    Run { result, emitted }
}

// ------------------------------------------------------------------ derivation

#[test]
fn success_full_derives_the_documented_sequence() {
    let all = derive_all("success_full");
    let last = all.last().unwrap();
    assert_eq!(
        kinds(last),
        [
            "queued",
            "waiting_on",
            "started",
            "phase_started",
            "phase_finished",
            "settings_confirmed",
            "phase_started",
            "phase_finished",
            "phase_started",
            "phase_finished",
            "phase_started",
            "phase_finished",
            "succeeded"
        ]
    );
    for (i, e) in last.iter().enumerate() {
        assert_eq!(e.seq, i as u64 + 1);
        assert_eq!(e.terminal, i == last.len() - 1);
        assert_eq!(e.source, "vm");
        assert!(e.id.starts_with(&format!("{JOB}:{}", e.kind)), "{}", e.id);
    }
    let map_done = &last[4];
    assert_eq!(map_done.data["phase"], "map");
    assert_eq!(map_done.data["elapsed_secs"], 1108);
    assert_eq!(map_done.data["peak_memory"], "1250 megabytes");
    assert_eq!(map_done.msg, "map finished in 18m28s");
    let started = &last[2];
    assert_eq!(started.data["queue_wait_secs"], 1200);
    let done = last.last().unwrap();
    assert_eq!(done.data["exit_code"], 0);
    assert_eq!(done.data["duration_secs"], 5_100);
    assert_eq!(done.msg, "succeeded in 1h25m");
    let ids: BTreeSet<&str> = last.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids.len(), last.len(), "duplicate ids");
}

#[test]
fn batch_items_markers_derive_item_events_with_stable_ids() {
    let all = derive_all("batch_items");
    let last = all.last().unwrap();
    assert_eq!(
        kinds(last),
        [
            "queued",
            "started",
            "item_started",
            "item_finished",
            "item_started",
            "item_finished",
            "succeeded"
        ]
    );
    assert_eq!(last[2].id, format!("{JOB}:item_started:alpha"));
    assert_eq!(last[2].data["item"], "alpha");
    assert_eq!(last[3].data["exit_code"], 0);
    assert_eq!(last[5].data["item"], "beta");
    assert_eq!(last[5].data["exit_code"], 3);
    assert_eq!(last[5].severity, "warn");
    assert!(last[5].msg.contains("failed (exit 3)"));
}

#[test]
fn error_seen_is_derived_before_the_terminal_state() {
    let all = derive_all("fail_map_error");
    // t01: error is visible while the job is still `running`.
    let mid = &all[1];
    let err = mid
        .iter()
        .find(|e| e.kind == "error_seen")
        .expect("error_seen");
    assert_eq!(err.severity, "error");
    assert_eq!(err.data["error_id"], "12007");
    assert_eq!(err.data["phase"], "map");
    assert!(
        err.msg
            .contains("Top-level design entity \"probe\" is undefined")
    );
    assert!(!mid.iter().any(|e| e.terminal));
    let end = all.last().unwrap();
    assert_eq!(end.last().unwrap().kind, "failed");
    assert_eq!(end.last().unwrap().data["exit_code"], 3);
    assert_eq!(end.last().unwrap().data["phase_at_end"], "map");
    assert!(
        end.last().unwrap().data["first_error"]
            .as_str()
            .unwrap()
            .contains("probe")
    );
    // once per job
    assert_eq!(end.iter().filter(|e| e.kind == "error_seen").count(), 1);
}

#[test]
fn error_messages_are_truncated_to_300_chars() {
    let all = derive_all("long_error");
    let err = all[0].iter().find(|e| e.kind == "error_seen").unwrap();
    let m = err.data["message"].as_str().unwrap();
    assert!(m.chars().count() <= 300, "{}", m.chars().count());
    assert!(m.ends_with('…'));
}

#[test]
fn settings_confirmed_and_mismatch_come_from_the_map_report() {
    let ok = derive_all("success_full");
    let c = ok
        .last()
        .unwrap()
        .iter()
        .find(|e| e.kind == "settings_confirmed")
        .unwrap();
    assert_eq!(c.data["requested"]["SEED"], "7");
    assert_eq!(c.data["found"]["SEED"], "7");
    let bad = derive_all("settings_mismatch");
    let m = bad
        .last()
        .unwrap()
        .iter()
        .find(|e| e.kind == "settings_mismatch")
        .unwrap();
    assert_eq!(m.severity, "warn");
    assert_eq!(m.data["requested"]["SEED"], "7");
    assert_eq!(m.data["found"]["SEED"], "1");
    assert!(m.msg.contains("requested 7, report has 1"), "{}", m.msg);
    // Nothing is claimed before the map report exists.
    assert!(!bad[0].iter().any(|e| e.kind.starts_with("settings_")));
}

#[test]
fn terminal_kinds_for_each_end_state() {
    let end = |case: &str| derive_all(case).pop().unwrap().pop().unwrap();
    assert_eq!(end("success_full").kind, "succeeded");
    assert_eq!(end("fail_map_error").kind, "failed");
    assert_eq!(end("canceled_running").kind, "canceled");
    assert_eq!(end("canceled_running").severity, "warn");
    let wrapper = end("wrapper_exit_trap");
    assert_eq!(wrapper.kind, "failed");
    assert_eq!(wrapper.data["exit_code"], 125);
    assert_eq!(wrapper.data["fail_reason"], "wrapper_exit");
    assert_eq!(end("lost_sigkill").kind, "lost");
    assert_eq!(end("lost_sigkill").data["exit_code"], Value::Null);
    assert_eq!(end("stale_running_no_log").kind, "lost");
}

#[test]
fn old_jobs_without_events_ndjson_derive_from_meta_env() {
    let all = derive_all("old_version_job");
    assert_eq!(kinds(&all[0]), ["queued"]);
    assert_eq!(kinds(&all[1]), ["queued", "started", "phase_started"]);
    let last = all.last().unwrap();
    assert_eq!(last.first().unwrap().kind, "queued");
    assert_eq!(last.last().unwrap().kind, "succeeded");
    assert_eq!(
        last.iter().find(|e| e.kind == "started").unwrap().data["queue_wait_secs"],
        1200
    );
}

#[test]
fn derived_events_are_append_only_for_every_prefix_of_every_case() {
    for case in CASES {
        let all = derive_all(case);
        let fin = all.last().unwrap();
        for (i, prefix) in all.iter().enumerate() {
            assert!(
                prefix.len() <= fin.len() && prefix[..] == fin[..prefix.len()],
                "{case}: events(t{i:02}) is not a prefix of events(final)\n{:#?}\nvs\n{:#?}",
                kinds(prefix),
                kinds(fin)
            );
            // and every snapshot's list is a prefix of every later one
            for later in &all[i..] {
                assert!(prefix[..] == later[..prefix.len()], "{case}: t{i:02}");
            }
        }
    }
}

#[test]
fn deriving_the_same_snapshot_twice_is_identical() {
    for case in CASES {
        let a = derive_all(case);
        let b = derive_all(case);
        assert_eq!(a, b, "{case}");
    }
}

#[test]
fn events_after_filters_by_seq_and_reports_next_after() {
    let cfg = Scratch::new("cfg");
    let t = FixtureTransport::new("success_full").starting_at(4);
    let s = source(&t, &cfg).snapshot(JOB, 20).unwrap();
    let all = EventsPoll::from_snapshot(&s, 0);
    assert_eq!(all.events.len() as u64, all.next_after);
    let later = EventsPoll::from_snapshot(&s, 5);
    assert_eq!(later.events.first().unwrap().seq, 6);
    assert_eq!(later.next_after, all.next_after);
    assert!(later.terminal);
    let none = EventsPoll::from_snapshot(&s, all.next_after);
    assert!(none.events.is_empty());
}

#[test]
fn events_poll_long_poll_returns_new_events_or_times_out_on_the_fake_clock() {
    let cfg = Scratch::new("cfg");
    // Static running job: nothing new -> waits wait_secs in 10 s steps then returns.
    let t = FixtureTransport::new("stale_running_no_log");
    // (state lost is terminal; use the growing_log case's first snapshot repeated instead)
    drop(t);
    let t = FixtureTransport::new("growing_log").starting_at(0);
    let src = source(&t, &cfg);
    let clock = FakeClock::new();
    let first = quartus_events::poll_events(&src, &clock, JOB, 0, 0).unwrap();
    let after = first.next_after;
    let t2 = FixtureTransport::new("old_version_job").starting_at(2);
    let src2 = source(&t2, &cfg);
    let done = quartus_events::poll_events(&src2, &clock, JOB, 0, 30).unwrap();
    assert!(done.terminal, "terminal returns immediately");
    assert_eq!(clock.elapsed(), Duration::ZERO);
    // growing_log t00 repeated: no event with seq > after -> waits the full 20 s, 3 calls.
    let t3 = FixtureTransport::new("stale_running_no_log");
    let _ = (t3, after);
    let static_t = FixtureTransport::new("growing_log");
    let src3 = source(&static_t, &cfg);
    let got = quartus_events::poll_events(&src3, &clock, JOB, 99, 20).unwrap();
    assert!(got.events.is_empty() && !got.terminal);
    assert_eq!(clock.elapsed(), Duration::from_secs(20));
    assert_eq!(static_t.calls.get(), 3, "10 s steps: 0, 10, 20");
    assert!(quartus_events::check_wait_secs(56).is_err());
}

// ------------------------------------------------------------------ read-only

#[test]
fn snapshot_script_is_read_only() {
    let t = FixtureTransport::new("success_full");
    let cfg = Scratch::new("cfg");
    source(&t, &cfg).snapshot(JOB, 20).unwrap();
    let scripts = t.scripts.borrow();
    assert_eq!(scripts.len(), 1, "one SSH call per poll");
    // `kill -0` is a liveness probe (sends no signal); real kills are forbidden.
    let s = &scripts[0].replace("kill -0", "probe");
    for needle in ["rm ", "kill ", "touch ", "mv ", "mkdir", "tee ", "chmod"] {
        assert!(!s.contains(needle), "script contains `{needle}`");
    }
    let stripped = s
        .replace("2>/dev/null", "")
        .replace(">/dev/null", "")
        .replace("2>&1", "");
    assert!(!stripped.contains('>'), "script redirects output to a file");
    assert!(s.contains("---APDT_EVENTS_START---") && s.contains("---APDT_LOGIDX_START---"));
}

// ------------------------------------------------------------------ watch loop

#[test]
fn watch_until_terminal_exit_codes_match_the_table() {
    let table = [
        ("success_full", EXIT_OK),
        ("fail_map_error", EXIT_JOB_FAILED),
        ("wrapper_exit_trap", EXIT_JOB_FAILED),
        ("canceled_running", EXIT_JOB_CANCELED),
        ("lost_sigkill", EXIT_JOB_LOST),
        ("stale_running_no_log", EXIT_JOB_LOST),
    ];
    for (case, want) in table {
        let t = FixtureTransport::new(case);
        let r = watch(&t, &[JOB], "terminal", false, 86_400, 1_800);
        assert_eq!(r.result.exit_code, want, "{case}");
        assert!(matches!(r.result.end, WatchEnd::Matched(_)), "{case}");
    }
}

#[test]
fn watch_until_error_exits_on_error_seen_before_the_terminal_state() {
    let t = FixtureTransport::new("fail_map_error");
    let r = watch(&t, &[JOB], "error", false, 86_400, 1_800);
    let WatchEnd::Matched(e) = &r.result.end else {
        panic!("{:?}", r.result.end)
    };
    assert_eq!(e.kind, "error_seen");
    assert_eq!(e.data["error_id"], "12007");
    assert_eq!(r.result.exit_code, EXIT_OK, "non-terminal condition met");
    assert!(
        !r.emitted.iter().any(|e| e.terminal),
        "no terminal event emitted yet"
    );
    assert_eq!(t.ok_calls.get(), 2, "stopped at the second poll");
}

#[test]
fn watch_until_phase_and_started_groups() {
    let t = FixtureTransport::new("success_full");
    let r = watch(&t, &[JOB], "phase:map", false, 86_400, 1_800);
    let WatchEnd::Matched(e) = &r.result.end else {
        panic!()
    };
    assert_eq!(
        (e.kind.as_str(), e.data["phase"].as_str()),
        ("phase_finished", Some("map"))
    );
    let t = FixtureTransport::new("success_full");
    let r = watch(&t, &[JOB], "started", false, 86_400, 1_800);
    let WatchEnd::Matched(e) = &r.result.end else {
        panic!()
    };
    assert_eq!(e.kind, "started");
    assert!(Until::parse("phase:nope").is_err());
    assert!(Until::parse("bogus").is_err());
    assert!(Until::parse("").is_err());
}

#[test]
fn watch_stream_is_valid_json_lines_with_stable_unique_ids_and_increasing_seq() {
    let t = FixtureTransport::new("success_full");
    let r = watch(&t, &[JOB], "terminal", false, 86_400, 1_800);
    assert_eq!(r.result.exit_code, EXIT_OK);
    let lines: Vec<String> = r.emitted.iter().map(|e| e.to_json().to_string()).collect();
    let mut ids = BTreeSet::new();
    let mut prev = 0u64;
    for l in &lines {
        assert!(!l.contains('\n'));
        let v: Value = serde_json::from_str(l).expect("valid one-line JSON");
        assert_eq!(v["v"], 1);
        let seq = v["seq"].as_u64().unwrap();
        assert!(seq > prev, "seq must increase: {prev} -> {seq}");
        prev = seq;
        assert!(
            ids.insert(v["id"].as_str().unwrap().to_string()),
            "duplicate id {l}"
        );
        assert!(matches!(
            v["severity"].as_str(),
            Some("info" | "warn" | "error")
        ));
    }
    let last: Value = serde_json::from_str(lines.last().unwrap()).unwrap();
    assert_eq!(last["terminal"], true);
    assert_eq!(last["kind"], "succeeded");
    assert_eq!(
        lines
            .iter()
            .filter(|l| serde_json::from_str::<Value>(l).unwrap()["terminal"] == true)
            .count(),
        1
    );

    // A reconnecting watcher that joins mid-job reports the same ids for the same events.
    let t2 = FixtureTransport::new("success_full").starting_at(2);
    let r2 = watch(&t2, &[JOB], "terminal", false, 86_400, 1_800);
    let first: BTreeMap<&str, &str> = r
        .emitted
        .iter()
        .filter(|e| e.source == "vm")
        .map(|e| (e.id.as_str(), e.kind.as_str()))
        .collect();
    for e in r2.emitted.iter().filter(|e| e.source == "vm") {
        assert_eq!(first.get(e.id.as_str()), Some(&e.kind.as_str()), "{}", e.id);
    }
    assert_eq!(r2.emitted.last().unwrap().id, r.emitted.last().unwrap().id);
}

#[test]
fn ssh_blip_keeps_waiting_and_never_reports_a_job_outcome() {
    // calls 1 and 2 (the 2nd and 3rd status calls) time out.
    let t = FixtureTransport::new("success_full").failing(&[1, 2]);
    let r = watch(&t, &[JOB], "terminal", false, 86_400, 1_800);
    assert_eq!(r.result.exit_code, EXIT_OK);
    let down: Vec<&Event> = r
        .emitted
        .iter()
        .filter(|e| e.kind == "vm_unreachable")
        .collect();
    let up: Vec<&Event> = r
        .emitted
        .iter()
        .filter(|e| e.kind == "vm_reachable")
        .collect();
    assert_eq!((down.len(), up.len()), (1, 1));
    assert_eq!(down[0].source, "watcher");
    assert!(
        down[0].data["error"]
            .as_str()
            .unwrap()
            .contains("not responding")
    );
    assert!(!down[0].msg.contains("exit 255 "), "one-line message only");
    // vm_reachable comes after vm_unreachable
    let pos = |k: &str| r.emitted.iter().position(|e| e.kind == k).unwrap();
    assert!(pos("vm_reachable") > pos("vm_unreachable"));
    // watcher events take part in the same strictly increasing per-job sequence
    let seqs: Vec<u64> = r.emitted.iter().map(|e| e.seq).collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "{seqs:?}");
}

#[test]
fn outage_beyond_the_limit_exits_30_not_a_job_code() {
    let t = FixtureTransport::new("success_full").outage_from(1);
    let r = watch(&t, &[JOB], "terminal", false, 86_400, 600);
    assert_eq!(r.result.exit_code, EXIT_UNREACHABLE);
    assert!(matches!(r.result.end, WatchEnd::Unreachable { .. }));
    assert!(![EXIT_JOB_FAILED, EXIT_JOB_CANCELED, EXIT_JOB_LOST].contains(&r.result.exit_code));
}

#[test]
fn until_problem_matches_vm_unreachable() {
    let t = FixtureTransport::new("success_full").outage_from(1);
    let r = watch(&t, &[JOB], "problem", false, 86_400, 1_800);
    let WatchEnd::Matched(e) = &r.result.end else {
        panic!("{:?}", r.result.end)
    };
    assert_eq!(e.kind, "vm_unreachable");
    assert_eq!(r.result.exit_code, EXIT_OK);
}

#[test]
fn timeout_and_not_found_exit_codes() {
    let t = FixtureTransport::new("growing_log");
    let r = watch(&t, &[JOB], "terminal", false, 300, 1_800);
    assert_eq!(r.result.exit_code, EXIT_TIMEOUT);
    // a job that does not exist (no meta.env): build an empty case dir
    let dir = Scratch::new("nf");
    fs::create_dir_all(dir.path().join("t00")).unwrap();
    let t = FixtureTransport {
        case: dir.path().to_path_buf(),
        count: 1,
        ..FixtureTransport::new("growing_log")
    };
    let r = watch(&t, &[JOB], "terminal", false, 86_400, 1_800);
    assert_eq!(r.result.exit_code, EXIT_NOT_FOUND);
    assert!(matches!(r.result.end, WatchEnd::NotFound { .. }));
    let _ = EXIT_OTHER;
}

#[test]
fn several_jobs_exit_on_worst_terminal_or_the_first_with_any() {
    // Two jobs sharing one transport per job id is not possible, so route by id.
    for (any, want) in [(false, EXIT_JOB_FAILED), (true, EXIT_JOB_FAILED)] {
        let ok = FixtureTransport::new("success_full");
        let bad = FixtureTransport::new("fail_map_error");
        let cfg = Scratch::new("cfg");
        let (s_ok, s_bad) = (source(&ok, &cfg), source(&bad, &cfg));
        let clock = FakeClock::new();
        let wc = WatchConfig::new(60, 86_400, 1_800, Until::terminal(), any);
        let ids = vec!["fit-1-ok".to_string(), "fit-2-bad".to_string()];
        let ok_calls = Cell::new(0usize);
        let r = quartus_events::watch_jobs(
            &clock,
            &wc,
            &ids,
            &mut |id| {
                let s = if id == "fit-1-ok" { &s_ok } else { &s_bad };
                ok_calls.set(ok_calls.get() + 1);
                EventsPoll::from_json(&EventsPoll::from_snapshot(&s.snapshot(id, 20)?, 0).to_json())
            },
            &mut |_| {},
            None,
        );
        // fail_map_error ends after 3 polls, success_full after 5: with --any the failed job
        // (terminal first) ends the watch; without it the worst code of both wins.
        assert_eq!(r.exit_code, want, "any={any}");
        if any {
            assert!(r.jobs.iter().any(|j| j.state == "failed"));
        } else {
            assert!(
                r.jobs
                    .iter()
                    .all(|j| j.state == "succeeded" || j.state == "failed")
            );
        }
    }
}

fn watch_with_hook(case: &str, ok: bool) -> (quartus_events::WatchResult, Vec<String>) {
    let t = FixtureTransport::new(case);
    let cfgdir = Scratch::new("cfg");
    let src = source(&t, &cfgdir);
    let clock = FakeClock::new();
    let wc = WatchConfig::new(60, 86_400, 1_800, Until::terminal(), false);
    let ids = vec![JOB.to_string()];
    let called = RefCell::new(Vec::new());
    let mut hook = |job: &str, state: &str, _status: &Value| -> (Vec<Event>, bool) {
        called.borrow_mut().push(format!("{job}:{state}"));
        let e = quartus_events::watcher_event(
            &Value::Null,
            job,
            "pulled",
            "info",
            "pulled 3 file(s)".into(),
            serde_json::json!({"local_dir": "/tmp/x", "files": [], "manifest": null}),
        );
        (vec![e], ok)
    };
    let r = quartus_events::watch_jobs(
        &clock,
        &wc,
        &ids,
        &mut |id| {
            EventsPoll::from_json(&EventsPoll::from_snapshot(&src.snapshot(id, 20)?, 0).to_json())
        },
        &mut |_| {},
        Some(&mut hook),
    );
    (r, called.into_inner())
}

#[test]
fn pull_hook_runs_for_succeeded_and_failed_only_and_its_events_follow_the_terminal_one() {
    let (r, called) = watch_with_hook("success_full", true);
    assert_eq!(called, [format!("{JOB}:succeeded")]);
    assert_eq!(r.exit_code, EXIT_OK);
    let n = r.events.len();
    assert_eq!(r.events[n - 2].kind, "succeeded");
    assert_eq!(r.events[n - 1].kind, "pulled");
    assert!(r.events[n - 1].seq > r.events[n - 2].seq);
    let (r, called) = watch_with_hook("fail_map_error", true);
    assert_eq!(called.len(), 1);
    assert_eq!(r.exit_code, EXIT_JOB_FAILED);
    let (_, called) = watch_with_hook("canceled_running", true);
    assert!(called.is_empty(), "canceled jobs are not pulled");
    let (_, called) = watch_with_hook("lost_sigkill", true);
    assert!(called.is_empty());
    // A failed pull of a succeeded job is "any other error" (1); of a failed job it never
    // masks the job outcome.
    assert_eq!(
        watch_with_hook("success_full", false).0.exit_code,
        EXIT_OTHER
    );
    assert_eq!(
        watch_with_hook("fail_map_error", false).0.exit_code,
        EXIT_JOB_FAILED
    );
}

// ------------------------------------------------------------------ watcher kinds

fn poll_all(case: &str) -> Vec<EventsPoll> {
    let cfg = Scratch::new("cfg");
    (0..snapshot_count(case))
        .map(|i| {
            let t = FixtureTransport::new(case).starting_at(i);
            let s = source(&t, &cfg).snapshot(JOB, 20).unwrap();
            EventsPoll::from_snapshot(&s, 0)
        })
        .collect()
}

fn run_watcher(case: &str, cfg: &WatcherCfg) -> Vec<Event> {
    let mut w = JobWatcher::new();
    let mut out = Vec::new();
    for (i, p) in poll_all(case).iter().enumerate() {
        out.extend(w.on_poll(cfg, p, 1_796_292_000 + i as i64 * 600));
    }
    out
}

#[test]
fn queue_long_fires_once_after_the_threshold_with_the_last_waiting_on() {
    let cfg = WatcherCfg {
        queue_alert_secs: 3_600,
        stall_secs: 1_200,
    };
    let evs = run_watcher("queued_external_blocker", &cfg);
    let long: Vec<&Event> = evs.iter().filter(|e| e.kind == "queue_long").collect();
    assert_eq!(long.len(), 1, "{evs:#?}");
    assert_eq!(long[0].severity, "warn");
    assert_eq!(long[0].source, "watcher");
    assert!(long[0].data["queued_secs"].as_u64().unwrap() >= 3_600);
    let wo = &long[0].data["waiting_on"];
    assert_eq!(wo["external_procs"][0]["name"], "quartus_fit");
    assert_eq!(wo["external_procs"][0]["pid"], 4321);
    // not before the threshold: 40 minutes
    let strict = WatcherCfg {
        queue_alert_secs: 99 * 3_600,
        stall_secs: 1_200,
    };
    assert!(run_watcher("queued_external_blocker", &strict).is_empty());
}

#[test]
fn queued_external_blocker_derives_waiting_on_with_process_names_only() {
    let all = derive_all("queued_external_blocker");
    let last = all.last().unwrap();
    assert_eq!(kinds(last), ["queued", "waiting_on"]);
    let w = &last[1];
    assert_eq!(w.data["external_procs"][0]["name"], "quartus_fit");
    assert_eq!(w.data["external_procs"][0]["project"], "otherproj");
    assert!(w.msg.contains("1 external quartus process"));
}

#[test]
fn stalled_fires_once_and_never_while_the_log_grows() {
    let cfg = WatcherCfg {
        queue_alert_secs: 3_600,
        stall_secs: 1_200,
    };
    let stalled = run_watcher("stalled_log", &cfg);
    let hits: Vec<&Event> = stalled.iter().filter(|e| e.kind == "stalled").collect();
    assert_eq!(hits.len(), 1, "{stalled:#?}");
    assert!(hits[0].data["last_log_line_age_secs"].as_u64().unwrap() >= 1_200);
    assert_eq!(hits[0].data["cpu_percent"], 0.0);

    let growing = run_watcher("growing_log", &cfg);
    assert!(
        !growing.iter().any(|e| e.kind == "stalled"),
        "log grows every poll: {growing:#?}"
    );
}

#[test]
fn external_quartus_is_reported_once_per_process_while_running() {
    let cfg = WatcherCfg::default();
    let evs = run_watcher("external_during_run", &cfg);
    let ext: Vec<&Event> = evs
        .iter()
        .filter(|e| e.kind == "external_quartus")
        .collect();
    assert_eq!(ext.len(), 1, "{evs:#?}");
    assert_eq!(ext[0].data["procs"][0]["name"], "quartus_map");
    assert_eq!(ext[0].data["procs"][0]["project"], "foreign");
}

// ------------------------------------------------------------------ secrets

#[test]
fn no_output_contains_key_contents_or_tokens() {
    let dir = Scratch::new("key");
    let key = dir.path().join("id_fake");
    fs::write(&key, format!("-----BEGIN FAKE KEY-----\n{KEY_MARKER}\n")).unwrap();
    let cfg = Scratch::new("cfg");
    let mut all = String::new();
    for case in CASES {
        let t = FixtureTransport::new(case);
        let src = SnapshotSource::new(
            &t,
            cfg.path(),
            Some("user@vm"),
            None,
            Some(&key.to_string_lossy()),
        )
        .unwrap();
        for i in 0..snapshot_count(case) {
            let t2 = FixtureTransport::new(case).starting_at(i);
            let s2 = SnapshotSource::new(
                &t2,
                cfg.path(),
                Some("user@vm"),
                None,
                Some(&key.to_string_lossy()),
            )
            .unwrap()
            .snapshot(JOB, 20)
            .unwrap();
            let p = EventsPoll::from_snapshot(&s2, 0);
            all.push_str(&p.to_json().to_string());
            for e in &p.events {
                all.push_str(&e.line());
            }
        }
        let _ = src;
        let r = watch(
            &FixtureTransport::new(case),
            &[JOB],
            "any",
            false,
            3_600,
            600,
        );
        for e in &r.emitted {
            all.push_str(&e.to_json().to_string());
        }
    }
    assert!(!all.is_empty());
    assert!(!all.contains(KEY_MARKER));
    assert!(!all.contains("BEGIN FAKE KEY"));
    for needle in ["ghp_", "BEGIN OPENSSH", "BEGIN RSA", "Authorization"] {
        assert!(!all.contains(needle), "{needle}");
    }
}

#[test]
fn unknown_error_codes_are_not_swallowed_as_transport() {
    // A non-transient error stops the watch at once with exit 1 (not retried forever).
    struct Bad;
    impl SshTransport for Bad {
        fn run_ssh(&self, _: &SshConn, _: &str) -> Result<CmdOut, TauError> {
            Err(TauError {
                code: ErrorCode::InvalidPathReference,
                message: "invalid input".into(),
            })
        }
        fn rsync_upload(
            &self,
            _: &SshConn,
            _: &Path,
            _: &str,
            _: &[String],
        ) -> Result<(), TauError> {
            Ok(())
        }
        fn pull_outputs(
            &self,
            _: &SshConn,
            _: &str,
            _: &Path,
            _: bool,
            _: &[String],
        ) -> Result<Vec<String>, TauError> {
            Ok(vec![])
        }
    }
    let cfg = Scratch::new("cfg");
    let t = Bad;
    let src = SnapshotSource::new(&t, cfg.path(), Some("user@vm"), None, None).unwrap();
    let clock = FakeClock::new();
    let wc = WatchConfig::new(60, 86_400, 1_800, Until::terminal(), false);
    let ids = vec![JOB.to_string()];
    let r = quartus_events::watch_jobs(
        &clock,
        &wc,
        &ids,
        &mut |id| {
            EventsPoll::from_json(&EventsPoll::from_snapshot(&src.snapshot(id, 20)?, 0).to_json())
        },
        &mut |_| {},
        None,
    );
    assert_eq!(r.exit_code, EXIT_OTHER);
    assert_eq!(clock.elapsed(), Duration::ZERO);
}

// ------------------------------------------------- real shell: run.sh + snapshot

#[cfg(unix)]
mod run_sh {
    use super::*;
    use apdt_core::quartus_fit::{QuartusVmConfig, render_run_script, write_vm_config};
    use std::{
        io::Write,
        os::unix::fs::PermissionsExt,
        process::{Command, Stdio},
        sync::Mutex,
    };

    /// run.sh waits while any `quartus_*` process exists: these tests must not overlap.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn stub(dir: &Path, name: &str, body: &str) {
        let p = dir.join(name);
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    struct LocalShell;

    impl SshTransport for LocalShell {
        fn run_ssh(&self, _c: &SshConn, script: &str) -> Result<CmdOut, TauError> {
            let mut child = Command::new("sh")
                .arg("-s")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(script.as_bytes())
                .unwrap();
            let o = child.wait_with_output().unwrap();
            Ok(CmdOut {
                status: o.status.code().unwrap_or(1),
                stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
            })
        }
        fn rsync_upload(
            &self,
            _: &SshConn,
            _: &Path,
            _: &str,
            _: &[String],
        ) -> Result<(), TauError> {
            Ok(())
        }
        fn pull_outputs(
            &self,
            _: &SshConn,
            _: &str,
            _: &Path,
            _: bool,
            _: &[String],
        ) -> Result<Vec<String>, TauError> {
            Ok(vec![])
        }
    }

    struct Env {
        root: Scratch,
        cfg: Scratch,
    }

    impl Env {
        fn new() -> Self {
            let root = Scratch::new("runsh");
            let bin = root.path().join("bin");
            fs::create_dir_all(&bin).unwrap();
            stub(&bin, "flock", "exit 0");
            stub(
                &bin,
                "quartus_sh",
                "echo 'Info: stub flow'; exit \"${STUB_EXIT:-0}\"",
            );
            let cfg = Scratch::new("cfg");
            write_vm_config(
                cfg.path(),
                &QuartusVmConfig {
                    host: Some("user@vm".into()),
                    jobs_dir: Some(root.path().join("jobs").to_string_lossy().into_owned()),
                    lock_file: Some(root.path().join("lock").to_string_lossy().into_owned()),
                    ..Default::default()
                },
            )
            .unwrap();
            Self { root, cfg }
        }
        fn job_dir(&self) -> PathBuf {
            self.root.path().join("jobs").join(JOB)
        }
        fn script(&self, subdir: Option<&str>, compile: &str) -> String {
            let r = self.root.path();
            render_run_script(
                JOB,
                &self.job_dir().to_string_lossy(),
                &r.join("work").to_string_lossy(),
                subdir,
                &r.join("lock").to_string_lossy(),
                &r.join("lock.holder").to_string_lossy(),
                "x",
                None,
                "",
                "",
                compile,
            )
        }
        fn command(&self, script: &str) -> Command {
            let sh = self.root.path().join("run.sh");
            fs::write(&sh, script).unwrap();
            let mut c = Command::new("sh");
            // One core means one slot, so an external Quartus process fills it on any host.
            c.arg(&sh)
                .env(
                    "PATH",
                    format!("{}:/usr/bin:/bin", self.root.path().join("bin").display()),
                )
                .env("APDT_CAP_NPROC", "1");
            c
        }
        fn read(&self, f: &str) -> String {
            fs::read_to_string(self.job_dir().join(f)).unwrap_or_default()
        }
        fn derive(&self) -> Vec<Event> {
            let src =
                SnapshotSource::new(&LocalShell, self.cfg.path(), Some("user@vm"), None, None)
                    .unwrap();
            derive_events(&src.snapshot(JOB, 20).unwrap())
        }
    }

    fn ndjson(text: &str) -> Vec<Value> {
        text.lines()
            .map(|l| {
                serde_json::from_str(l).unwrap_or_else(|e| panic!("bad ndjson line {l:?}: {e}"))
            })
            .collect()
    }

    #[test]
    fn rendered_script_starts_the_waiter_before_taking_the_lock_fd() {
        let env = Env::new();
        let s = env.script(None, "true");
        let waiter = s.find("\nstart_waiter\n").expect("start_waiter call");
        let admit = s.find("\nadmit_wait\n").expect("admit_wait call");
        assert!(
            waiter < admit,
            "the updater must start before admit_wait opens the lock fd, or it would inherit it"
        );
        assert!(s.contains("log_queued\n") && s.contains("log_started\n"));
        assert!(s.contains("log_finished \"$1\""));
        assert!(s.contains("stop_waiter\n"));
    }

    #[test]
    fn events_ndjson_records_queued_started_finished_and_matches_derived_events() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let env = Env::new();
        let s = env.script(None, "quartus_sh --flow compile x");
        assert!(env.command(&s).status().unwrap().success());
        let lines = ndjson(&env.read("events.ndjson"));
        let kinds_: Vec<&str> = lines.iter().map(|v| v["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds_, ["queued", "started", "finished"], "{lines:?}");
        for v in &lines {
            let ts = v["ts"].as_str().unwrap();
            assert!(ts.ends_with('Z') && ts.len() == 20, "{ts}");
        }
        assert!(lines[1]["queue_wait_secs"].is_u64());
        assert_eq!(lines[2]["state"], "succeeded");
        assert_eq!(lines[2]["exit_code"], 0);
        assert!(
            !env.job_dir().join("waiting_on").exists(),
            "removed once started"
        );
        // The new job record derives cleanly through the real snapshot script.
        let evs = env.derive();
        assert_eq!(kinds(&evs), ["queued", "started", "succeeded"]);
        assert_eq!(evs[2].data["exit_code"], 0);
    }

    #[test]
    fn failed_job_and_wrapper_exit_trap_write_a_finished_event() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let env = Env::new();
        let s = env.script(None, "quartus_sh --flow compile x");
        env.command(&s).env("STUB_EXIT", "3").status().unwrap();
        let lines = ndjson(&env.read("events.ndjson"));
        let fin = lines.last().unwrap();
        assert_eq!(
            (fin["kind"].as_str(), fin["state"].as_str()),
            (Some("finished"), Some("failed"))
        );
        assert_eq!(fin["exit_code"], 3);
        assert_eq!(
            kinds(&env.derive()).last().map(String::as_str),
            Some("failed")
        );

        let env = Env::new();
        let s = env.script(Some("missing_dir"), "quartus_sh --flow compile x");
        env.command(&s).status().unwrap(); // cd fails -> EXIT trap finishes the record
        let lines = ndjson(&env.read("events.ndjson"));
        let fin = lines.last().unwrap();
        assert_eq!(fin["state"], "failed");
        assert_eq!(fin["exit_code"], 1);
        assert_eq!(
            lines.iter().filter(|v| v["kind"] == "finished").count(),
            1,
            "exactly one finished line"
        );
        let end = env.derive().pop().unwrap();
        assert_eq!(end.kind, "failed");
        assert_eq!(end.data["fail_reason"], "wrapper_exit");
    }

    #[test]
    fn real_shell_snapshot_reads_log_milestones_and_map_report_settings() {
        let env = Env::new();
        let jd = env.job_dir();
        let work = env.root.path().join("work");
        fs::create_dir_all(work.join("output_files")).unwrap();
        fs::create_dir_all(&jd).unwrap();
        fs::write(
            jd.join("meta.env"),
            format!(
                "JOB_ID={JOB}\nSTATE=running\nLABEL=x\nAGENT=a\nPROJECT_NAME=p\nREMOTE_DIR={}\nPROJECT_SUBDIR=\nQUEUED_AT=2026-12-03T10:00:00Z\nSTARTED_AT=2026-12-03T10:01:00Z\nFINISHED_AT=\nWRAPPER_PID={}\nREQ_JSON={{\"seed\":5,\"optimization_mode\":\"\",\"set_global\":[]}}\n",
                work.display(),
                std::process::id()
            ),
        )
        .unwrap();
        fs::write(
            jd.join("fit.log"),
            "Info: Running Quartus Prime Analysis & Synthesis\nInfo: noise\nInfo: Quartus Prime Analysis & Synthesis was successful. 0 errors, 1 warning\nInfo: Peak virtual memory: 10 megabytes\nInfo: Elapsed time: 00:00:42\nError (12007): Top-level design entity \"probe\" is undefined\n",
        )
        .unwrap();
        fs::write(
            work.join("output_files/x.map.rpt"),
            "+---+---+---+\n; Analysis & Synthesis Settings ;\n+---+---+---+\n; Option ; Setting ; Default Value ;\n+---+---+---+\n; Device ; 5CEBA4F23C8 ;  ;\n; Seed ; 5 ; 1 ;\n+---+---+---+\n; Other Table ;\n; Seed ; 99 ; 1 ;\n",
        )
        .unwrap();
        let evs = env.derive();
        assert_eq!(
            kinds(&evs),
            [
                "queued",
                "started",
                "phase_started",
                "phase_finished",
                "settings_confirmed",
                "error_seen"
            ],
            "{evs:#?}"
        );
        let ev = evs.iter().find(|e| e.kind == "settings_confirmed").unwrap();
        assert_eq!(ev.data["found"]["SEED"], "5", "table scoping: {ev:?}");
        assert_eq!(evs[3].data["elapsed_secs"], 42);
        assert_eq!(evs[5].data["error_id"], "12007");
    }

    #[test]
    fn queued_job_writes_waiting_on_while_an_external_quartus_process_runs() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let env = Env::new();
        let bin = env.root.path().join("bin");
        // A real executable named quartus_fit (argv[0] is what `ps` reports). perl, not
        // `sleep`: coreutils builds that dispatch on argv[0] (uutils) exit at once when run
        // under an unknown name, leaving a defunct process that is rightly ignored.
        let perl = ["/usr/bin/perl", "/bin/perl"]
            .into_iter()
            .find(|p| Path::new(p).exists())
            .expect("perl is needed to stand in for a running quartus_fit");
        std::os::unix::fs::symlink(perl, bin.join("quartus_fit")).unwrap();
        let mut blocker = Command::new(bin.join("quartus_fit"))
            .args(["-e", "sleep 60"])
            .spawn()
            .unwrap();
        let s = env.script(None, "quartus_sh --flow compile x");
        let mut job = env.command(&s).spawn().unwrap();
        let mut saw = false;
        for _ in 0..100 {
            let wo = env.read("waiting_on");
            if wo.contains("EXT=quartus_fit|") {
                saw = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if !saw {
            let ps = Command::new("sh")
                .args([
                    "-c",
                    "ps -eo pid=,etime=,args= 2>&1 | grep -E 'quartus_|sleep' | head -n 20",
                ])
                .env("PATH", "/usr/bin:/bin")
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default();
            let files: Vec<String> = fs::read_dir(env.job_dir())
                .map(|d| {
                    d.flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            panic!(
                "waiting_on never listed the external process\nwaiting_on={:?}\njob dir files={files:?}\nps:\n{ps}",
                env.read("waiting_on")
            );
        }
        // While queued, the derived events show the blocker (names/pids only).
        let evs = env.derive();
        let w = evs
            .iter()
            .find(|e| e.kind == "waiting_on")
            .expect("waiting_on event");
        assert_eq!(w.data["external_procs"][0]["name"], "quartus_fit");
        assert!(w.data["external_procs"][0]["pid"].is_u64());
        assert!(!evs.iter().any(|e| e.kind == "started"));
        // The blocker goes away: the job starts, waiting_on disappears, one waiting_on event stays.
        let _ = blocker.kill();
        let _ = blocker.wait();
        assert!(job.wait().unwrap().success());
        assert!(!env.job_dir().join("waiting_on").exists());
        let evs = env.derive();
        assert_eq!(
            kinds(&evs),
            ["queued", "waiting_on", "started", "succeeded"],
            "{evs:#?}"
        );
        let lines = ndjson(&env.read("events.ndjson"));
        let cmd_blob: String = lines.iter().map(Value::to_string).collect();
        assert!(!cmd_blob.contains("sleep 60"), "no command lines in events");
    }
}

#[test]
fn active_fit_summary_carries_item_progress_and_waiting_on() {
    let stdout = "---APDT_FIT_TELEMETRY_START---\n\
FIT_JOB\tfit-1-x\tx\t2026-12-03T10:00:02Z\t/work/x\t\tclaude-code\tproj\tmain\n\
ITEM\tAPDT_ITEMS total=13\n\
ITEM\tAPDT_ITEM name=a state=started\n\
ITEM\tAPDT_ITEM name=a state=finished exit=0\n\
ITEM\tAPDT_ITEM name=b state=started\n\
WAIT\tHOLDER_JOB=fit-0-h\n\
WAIT\tHOLDER_LABEL=hold\n\
WAIT\tHOLDER_AGENT=codex\n\
WAIT\tEXT=quartus_fit|4242|10:00|other\n\
FIT_END\n\
---APDT_FIT_TELEMETRY_END---\n";
    let fits = apdt_core::quartus_fit::parse_active_fits(stdout);
    let f = fits
        .iter()
        .find(|f| f.job_id.as_deref() == Some("fit-1-x"))
        .expect("job listed");
    assert_eq!(f.items_label.as_deref(), Some("items: 1/13"));
    assert_eq!((f.items_done, f.items_total), (Some(1), Some(13)));
    let w = f.waiting_on.as_deref().unwrap();
    assert!(
        w.contains("behind hold (codex)") && w.contains("quartus_fit 4242"),
        "{w}"
    );
}

mod results_shape {
    use apdt_core::quartus_events::shape_results;
    use serde_json::json;

    fn report() -> serde_json::Value {
        json!({
            "resources": {
                "device": "5CEBA4F23C8",
                "alms_used": 12000, "alms_total": 18480, "alms_percent": 65.0,
                "registers_used": 20000,
                "m10k_used": 210, "m10k_total": 308, "m10k_percent": 68.2,
                "dsp_used": 4, "dsp_total": 66
            },
            "timing": {
                "timing_met": false,
                "worst_setup_slack_ns": -0.123, "worst_setup_corner": "Slow 1100mV 85C Model",
                "worst_setup_clock": "clk_sys",
                "worst_hold_slack_ns": 0.045, "worst_hold_corner": "Fast 1100mV 0C Model",
                "worst_hold_clock": "clk_vid",
                "corners": [
                    {"corner": "Slow 1100mV 85C Model", "fmax_clocks": [
                        {"clock": "clk_sys", "fmax_mhz": 98.5, "restricted_fmax_mhz": 98.5}]},
                    {"corner": "Slow 1100mV 0C Model", "fmax_clocks": [
                        {"clock": "clk_sys", "fmax_mhz": 110.2, "restricted_fmax_mhz": 110.2}]}
                ]
            }
        })
    }

    #[test]
    fn flat_summary_has_every_field_the_brief_lists() {
        let (s, msg) = shape_results(&report(), None);
        assert_eq!(s["alms"]["used"], 12000);
        assert_eq!(s["registers"]["used"], 20000);
        assert_eq!(s["m10k"]["used"], 210);
        assert_eq!(s["dsp"]["used"], 4);
        assert_eq!(s["setup"]["slack_ns"], -0.123);
        assert_eq!(s["setup"]["corner"], "Slow 1100mV 85C Model");
        assert_eq!(s["hold"]["slack_ns"], 0.045);
        assert_eq!(s["timing_met"], false);
        // Slowest corner wins per clock.
        assert_eq!(s["fmax"].as_array().unwrap().len(), 1);
        assert_eq!(s["fmax"][0]["fmax_mhz"], 98.5);
        assert!(s.get("delta_vs_baseline").is_none());
        assert!(
            msg.contains("ALM 12000") && msg.contains("setup -0.123ns @ Slow"),
            "{msg}"
        );
    }

    #[test]
    fn baseline_deltas_are_included_and_in_the_message() {
        let cmp = json!({
            "resources": {"alms": {"delta": 150}, "registers": {"delta": -20},
                "m10k": {"delta": 0}, "dsp": {"delta": 0}},
            "timing": {"worst_setup": {"delta_ns": -0.2}, "worst_hold": {"delta_ns": 0.01}}
        });
        let (s, msg) = shape_results(&report(), Some(&cmp));
        assert_eq!(s["delta_vs_baseline"]["alms"], 150);
        assert_eq!(s["delta_vs_baseline"]["registers"], -20);
        assert_eq!(s["delta_vs_baseline"]["setup_ns"], -0.2);
        assert!(
            msg.contains("ALM 12000 (+150)") && msg.contains("regs 20000 (-20)"),
            "{msg}"
        );
    }

    #[test]
    fn missing_fields_stay_null_not_panics() {
        let (s, msg) = shape_results(&json!({}), None);
        assert!(s["alms"]["used"].is_null());
        assert_eq!(msg, "results");
    }
}

#[test]
fn worst_exit_code_ranks_lost_over_failed_over_canceled_over_ok() {
    use apdt_core::quartus_events::worst_exit_code;
    assert_eq!(worst_exit_code([0, 11, 10, 12]), 12);
    assert_eq!(worst_exit_code([0, 11, 10]), 10);
    assert_eq!(worst_exit_code([0, 11]), 11);
    assert_eq!(worst_exit_code([0, 0]), 0);
    assert_eq!(worst_exit_code([12, 10]), 12);
    assert_eq!(worst_exit_code(std::iter::empty()), 0);
}
