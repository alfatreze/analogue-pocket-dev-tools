//! Host-side tests for Quartus VM alerts brief M3: local registry, history, ETA and
//! batch item markers. No VM, no network; everything runs in temp directories.

use apdt_core::quartus_fit::{FitJobSummary, FitStatusResult, StartFitInput, StartFitResult};
use apdt_core::quartus_registry::{self as reg, HistoryQuery};
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static N: AtomicU64 = AtomicU64::new(0);

struct Tmp(PathBuf);
impl Tmp {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "apdt-m3-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn start_res(id: &str) -> StartFitResult {
    StartFitResult {
        job_id: id.into(),
        state: "queued".into(),
        host: "user@vm".into(),
        remote_dir: "/tmp/x".into(),
        project_name: Some("proj".into()),
        agent: Some("claude-code".into()),
        ..StartFitResult::default()
    }
}

fn job(id: &str, label: &str, state: &str, start: &str, end: &str) -> FitJobSummary {
    FitJobSummary {
        job_id: id.into(),
        state: state.into(),
        label: Some(label.into()),
        project_name: Some("proj".into()),
        started_at: Some(start.into()),
        finished_at: Some(end.into()),
        exit_code: Some(if state == "succeeded" { 0 } else { 3 }),
        ..FitJobSummary::default()
    }
}

fn status_of(job: FitJobSummary) -> FitStatusResult {
    FitStatusResult {
        host: "user@vm".into(),
        job: Some(job),
        ..FitStatusResult::default()
    }
}

#[test]
fn start_then_terminal_are_deduped_and_merged() {
    let t = Tmp::new();
    let input = StartFitInput {
        label: Some("probe_s7".into()),
        seed: Some(7),
        optimization_mode: Some("Balanced".into()),
        identity_file: Some("/home/me/.ssh/FAKE_KEY_MARKER".into()),
        qsf_append_files: vec!["/a/b/macros.qsf".into()],
        ..StartFitInput::default()
    };
    assert!(reg::record_start(&t.0, &input, &start_res("fit-1-a")));
    assert!(
        !reg::record_start(&t.0, &input, &start_res("fit-1-a")),
        "dedupe"
    );
    let done = job(
        "fit-1-a",
        "probe_s7",
        "succeeded",
        "2026-12-03T10:00:00Z",
        "2026-12-03T11:07:00Z",
    );
    assert_eq!(reg::record_status(&t.0, &status_of(done.clone())), 1);
    assert_eq!(
        reg::record_status(&t.0, &status_of(done)),
        0,
        "dedupe by id+state"
    );

    let raw = fs::read_to_string(reg::registry_path(&t.0)).unwrap();
    assert_eq!(raw.lines().count(), 2);
    assert!(
        !raw.contains("FAKE_KEY_MARKER"),
        "identity must never be stored"
    );
    assert!(!raw.contains("/a/b"), "only qsf file names are stored");

    let h = reg::history(
        &t.0,
        &HistoryQuery {
            label_prefix: None,
            project: None,
            limit: None,
        },
    )
    .unwrap();
    let jobs = h["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0]["state"], "succeeded");
    assert_eq!(jobs[0]["seed"], 7, "start-line settings survive the merge");
    assert_eq!(jobs[0]["duration_secs"], 4020);
    assert_eq!(jobs[0]["qsf_append"][0], "macros.qsf");
    assert!(jobs[0]["commit"].is_string());
}

#[test]
fn history_filters_limit_and_order() {
    let t = Tmp::new();
    for (i, l) in ["a_s1", "b_s1", "a_s2"].iter().enumerate() {
        let id = format!("fit-{i}-x");
        let input = StartFitInput {
            label: Some((*l).into()),
            ..StartFitInput::default()
        };
        reg::record_start(&t.0, &input, &start_res(&id));
    }
    let q = |p: Option<&str>, n: Option<usize>| {
        reg::history(
            &t.0,
            &HistoryQuery {
                label_prefix: p.map(Into::into),
                project: None,
                limit: n,
            },
        )
        .unwrap()
    };
    let h = q(Some("a"), None);
    assert_eq!(h["count"], 2);
    assert_eq!(h["jobs"][0]["job_id"], "fit-2-x", "newest first");
    assert_eq!(q(None, Some(1))["count"], 1);
    assert!(
        reg::history(
            &t.0,
            &HistoryQuery {
                label_prefix: None,
                project: None,
                limit: Some(0)
            }
        )
        .is_err()
    );
    let none = reg::history(
        &PathBuf::from("/nonexistent-apdt-dir"),
        &HistoryQuery {
            label_prefix: None,
            project: None,
            limit: None,
        },
    )
    .unwrap();
    assert_eq!(none["count"], 0);
}

#[test]
fn malformed_lines_are_skipped() {
    let t = Tmp::new();
    fs::write(
        reg::registry_path(&t.0),
        "not json\n{\"job_id\":\"fit-9\",\"state\":\"failed\"}\n\n",
    )
    .unwrap();
    assert_eq!(reg::read_lines(&t.0).len(), 1);
}

fn seed_history(t: &Tmp) {
    // durations 60m, 70m, 80m, 200m (oldest -> newest order of recording)
    for (i, (l, mins)) in [("f_s1", 200u64), ("f_s2", 60), ("f_s3", 70), ("f_s4", 80)]
        .iter()
        .enumerate()
    {
        let id = format!("fit-{i}-h");
        let start = reg::format_utc(1_800_000_000 + (i as i64) * 20_000);
        let end = reg::format_utc(1_800_000_000 + (i as i64) * 20_000 + (*mins as i64) * 60);
        reg::record_status(&t.0, &status_of(job(&id, l, "succeeded", &start, &end)));
    }
    // failed jobs and other projects never count
    reg::record_status(
        &t.0,
        &status_of(job(
            "fit-x-h",
            "f_s5",
            "failed",
            "2026-12-03T10:00:00Z",
            "2026-12-03T10:03:00Z",
        )),
    );
}

#[test]
fn eta_is_median_of_last_three_succeeded_of_same_family() {
    let t = Tmp::new();
    seed_history(&t);
    let jobs = reg::merged_jobs(&t.0);
    let (med, n) = reg::estimate_duration(&jobs, Some("f_s9"), Some("proj")).unwrap();
    assert_eq!(
        (med, n),
        (70 * 60, 3),
        "last 3 succeeded = 80,70,60 -> median 70 (200 ignored)"
    );
    assert!(reg::estimate_duration(&jobs, Some("zzz_s1"), Some("proj")).is_none());
    assert!(reg::estimate_duration(&jobs, Some("f_s9"), Some("other")).is_none());
    assert!(reg::estimate_duration(&jobs, None, Some("proj")).is_none());
}

#[test]
fn eta_running_and_queued_are_labelled_est() {
    let t = Tmp::new();
    seed_history(&t);
    let now = 1_900_000_000;
    let mut running = job(
        "fit-r",
        "f_s9",
        "running",
        &reg::format_utc(now - 30 * 60),
        "",
    );
    running.finished_at = None;
    let eta = reg::eta_for(&t.0, &running, None, now).unwrap();
    assert_eq!(eta.label, "est");
    assert_eq!(eta.remaining_secs, 40 * 60);
    assert_eq!(reg::parse_utc_secs(&eta.finish_at), Some(now + 40 * 60));

    // overrun floors at 0
    let mut late = running.clone();
    late.started_at = Some(reg::format_utc(now - 500 * 60));
    assert_eq!(
        reg::eta_for(&t.0, &late, None, now).unwrap().remaining_secs,
        0
    );

    let queued = FitJobSummary {
        job_id: "fit-q".into(),
        state: "queued".into(),
        label: Some("f_s10".into()),
        project_name: Some("proj".into()),
        ..FitJobSummary::default()
    };
    assert!(
        reg::eta_for(&t.0, &queued, None, now).is_none(),
        "unknown holder -> omitted"
    );
    let eta = reg::eta_for(&t.0, &queued, Some(&running), now).unwrap();
    assert_eq!(eta.remaining_secs, 40 * 60 + 70 * 60);
    assert!(eta.basis.starts_with("holder remaining"));

    let done = job(
        "fit-d",
        "f_s9",
        "succeeded",
        "2026-12-03T10:00:00Z",
        "2026-12-03T11:00:00Z",
    );
    assert!(reg::eta_for(&t.0, &done, None, now).is_none());
}

#[test]
fn status_json_gains_additive_eta() {
    let t = Tmp::new();
    seed_history(&t);
    let now = reg::now_secs();
    let mut running = job("fit-r2", "f_s9", "running", &reg::format_utc(now - 600), "");
    running.finished_at = None;
    let res = status_of(running);
    let mut v = serde_json::to_value(&res).unwrap();
    reg::annotate_status_json(&t.0, &res, &mut v);
    assert_eq!(v["eta"]["label"], "est");
    assert_eq!(v["job"]["job_id"], "fit-r2", "existing keys unchanged");
}

#[test]
fn holder_job_id_extraction() {
    assert_eq!(
        reg::holder_job_id("fit-1796-x label=a agent=b").as_deref(),
        Some("fit-1796-x")
    );
    assert_eq!(
        reg::holder_job_id("job=fit-9-z,foo").as_deref(),
        Some("fit-9-z")
    );
    assert!(reg::holder_job_id("nothing here").is_none());
}

#[test]
fn item_markers_progress() {
    let lines: Vec<String> = [
        "noise APDT_ITEM name=ignored state=started",
        "APDT_ITEMS total=13",
        "APDT_ITEM name=a state=started",
        "APDT_ITEM name=b state=started",
        "APDT_ITEM name=a state=finished exit=0",
        "APDT_ITEM name=b state=finished exit=2",
        "APDT_ITEM name=c state=started",
        "APDT_ITEM name=d state=bogus",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let p = reg::parse_items(&lines).unwrap();
    assert_eq!((p.total, p.started, p.done, p.failed), (Some(13), 3, 2, 1));
    assert_eq!(p.running, vec!["c".to_string()]);
    assert_eq!(reg::items_label(&p), "items: 2/13");
    assert!(reg::parse_items(&["plain log".to_string()]).is_none());
}

#[test]
fn registry_never_serializes_secret_like_fields() {
    let e = reg::entry_from_start(
        &StartFitInput {
            identity_file: Some("FAKE_KEY_MARKER".into()),
            ..StartFitInput::default()
        },
        &start_res("fit-s"),
    );
    let s = serde_json::to_string(&e).unwrap();
    assert!(!s.contains("FAKE_KEY_MARKER"));
    let v: Value = serde_json::from_str(&s).unwrap();
    assert!(v.get("identity_file").is_none());
}

// ------------------------------------------------------------ notification rules

mod notice {
    use apdt_core::quartus_fit::{ActiveFitSummary, FitJobSummary, FitStatusResult};
    use apdt_core::quartus_notice::{NoticeState, first_error, short_duration};
    use std::collections::BTreeSet;

    fn j(id: &str, state: &str) -> FitJobSummary {
        FitJobSummary {
            job_id: id.into(),
            state: state.into(),
            label: Some("probe_s1".into()),
            project_name: Some("proj".into()),
            git_branch: Some("main".into()),
            started_at: Some("2026-12-03T10:00:00Z".into()),
            finished_at: Some("2026-12-03T11:07:00Z".into()),
            exit_code: Some(0),
            ..FitJobSummary::default()
        }
    }
    fn res(jobs: Vec<FitJobSummary>) -> FitStatusResult {
        FitStatusResult {
            recent_jobs: jobs,
            ..FitStatusResult::default()
        }
    }
    fn none() -> BTreeSet<String> {
        BTreeSet::new()
    }

    #[test]
    fn terminal_after_running_notifies_once_with_duration() {
        let mut s = NoticeState::default();
        assert!(
            s.evaluate(&res(vec![j("a", "running")]), &none(), None, 0)
                .is_empty()
        );
        let n = s.evaluate(&res(vec![j("a", "succeeded")]), &none(), None, 0);
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].title, "Fit probe_s1 succeeded in 1h07m");
        assert!(n[0].body.contains("proj") && n[0].body.contains("exit 0"));
        assert!(
            s.evaluate(&res(vec![j("a", "succeeded")]), &none(), None, 0)
                .is_empty()
        );
    }

    #[test]
    fn old_terminal_jobs_are_silent_unless_registry_pending() {
        let mut s = NoticeState::default();
        assert!(
            s.evaluate(&res(vec![j("old", "failed")]), &none(), None, 0)
                .is_empty()
        );
        let mut s = NoticeState::default();
        let pending: BTreeSet<String> = ["old".to_string()].into();
        assert_eq!(
            s.evaluate(&res(vec![j("old", "failed")]), &pending, None, 0)
                .len(),
            1
        );
    }

    #[test]
    fn scope_filters_other_jobs() {
        let mut s = NoticeState::default();
        let mine: BTreeSet<String> = ["a".to_string()].into();
        s.evaluate(
            &res(vec![j("a", "running"), j("b", "running")]),
            &none(),
            Some(&mine),
            0,
        );
        let n = s.evaluate(
            &res(vec![j("a", "failed"), j("b", "failed")]),
            &none(),
            Some(&mine),
            0,
        );
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].job_id.as_deref(), Some("a"));
    }

    #[test]
    fn error_seen_once_and_phases_never_notify() {
        let mut s = NoticeState::default();
        let mut r = res(vec![j("a", "running")]);
        r.active_fits = vec![ActiveFitSummary {
            job_id: Some("a".into()),
            log_tail: vec![
                "Info: Starting Analysis & Synthesis".into(),
                "Error (12007): Top-level design entity \"probe\" is undefined".into(),
            ],
            ..ActiveFitSummary::default()
        }];
        let n = s.evaluate(&r, &none(), None, 0);
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].kind, "error_seen");
        assert!(n[0].title.contains("12007"));
        assert!(s.evaluate(&r, &none(), None, 60).is_empty(), "once per job");
    }

    #[test]
    fn queue_long_fires_once_after_threshold() {
        let mut s = NoticeState::default();
        let mut q = j("q", "queued");
        q.queued_at = Some("2026-12-03T10:00:00Z".into());
        let t0 = apdt_core::quartus_registry::parse_utc_secs("2026-12-03T10:00:00Z").unwrap();
        assert!(
            s.evaluate(&res(vec![q.clone()]), &none(), None, t0 + 59 * 60)
                .is_empty()
        );
        assert_eq!(
            s.evaluate(&res(vec![q.clone()]), &none(), None, t0 + 61 * 60)
                .len(),
            1
        );
        assert!(
            s.evaluate(&res(vec![q]), &none(), None, t0 + 70 * 60)
                .is_empty()
        );
    }

    #[test]
    fn unreachable_notifies_after_ten_minutes_then_resets() {
        let mut s = NoticeState::default();
        assert!(s.on_failure("E42: Timeout", 1000).is_none());
        assert!(s.on_failure("E42: Timeout", 1000 + 599).is_none());
        let n = s.on_failure("E42: Timeout\nmore", 1000 + 600).unwrap();
        assert_eq!(n.kind, "vm_unreachable");
        assert!(s.on_failure("E42: Timeout", 1000 + 900).is_none(), "once");
        s.evaluate(&res(vec![]), &none(), None, 2000);
        assert!(
            s.on_failure("x", 3000).is_none(),
            "outage timer restarted after success"
        );
    }

    #[test]
    fn error_parsing_and_truncation() {
        let long = format!("Error (1): {}", "x".repeat(500));
        let (id, msg) = first_error(&[long]).unwrap();
        assert_eq!(id.as_deref(), Some("1"));
        assert!(msg.chars().count() <= 300);
        assert!(first_error(&["Error: boom".into()]).unwrap().0.is_none());
        assert!(first_error(&["Info: Error (1) mention".into()]).is_none());
        assert_eq!(short_duration(4020), "1h07m");
        assert_eq!(short_duration(90), "1m");
    }
}

fn start_input(label: &str, map_only: bool) -> StartFitInput {
    StartFitInput {
        label: Some(label.into()),
        map_only,
        ..StartFitInput::default()
    }
}

fn annotated(t: &Tmp, input: &StartFitInput, res: &StartFitResult) -> Value {
    let mut out = serde_json::to_value(res).unwrap();
    reg::annotate_start_json(&t.0, input, res, &mut out);
    out
}

#[test]
fn start_with_a_free_slot_reports_an_eta_from_similar_fits() {
    let t = Tmp::new();
    seed_history(&t);
    let now = reg::now_secs();
    let out = annotated(&t, &start_input("f_s9", false), &start_res("fit-new"));
    let eta = &out["eta"];
    assert_eq!(eta["label"], "est");
    assert_eq!(eta["remaining_secs"], 70 * 60);
    let finish = reg::parse_utc_secs(eta["finish_at"].as_str().unwrap()).unwrap();
    assert!((finish - (now + 70 * 60)).abs() <= 5);
    assert!(eta["basis"].as_str().unwrap().starts_with("starts now"));
    assert!(out.get("est_start_at").is_none());
}

#[test]
fn start_without_history_has_no_eta() {
    let t = Tmp::new();
    let out = annotated(&t, &start_input("never_seen", false), &start_res("fit-new"));
    assert!(out.get("eta").is_none());
}

#[test]
fn queued_start_estimates_when_it_starts_and_finishes() {
    let t = Tmp::new();
    seed_history(&t);
    let now = reg::now_secs();
    // The running holder started 10 minutes ago; its family's median is 70 minutes.
    reg::append_entry(
        &t.0,
        &reg::RegistryEntry {
            job_id: "fit-holder".into(),
            state: "running".into(),
            label: Some("f_s7".into()),
            project: Some("proj".into()),
            started_at: Some(reg::format_utc(now - 600)),
            ..reg::RegistryEntry::default()
        },
    );
    let mut res = start_res("fit-new");
    res.vm_busy = true;
    res.queue_position = Some(1);
    res.holder_job_id = Some("fit-holder".into());
    let out = annotated(&t, &start_input("f_s9", false), &res);
    let start = reg::parse_utc_secs(out["est_start_at"].as_str().unwrap()).unwrap();
    assert!(
        (start - (now + 60 * 60)).abs() <= 5,
        "holder has 60 min left"
    );
    assert_eq!(out["eta"]["remaining_secs"], 130 * 60);

    // Two fits ahead in line push the start back by their share of the slots.
    res.queue_position = Some(3);
    let out = annotated(&t, &start_input("f_s9", false), &res);
    let start = reg::parse_utc_secs(out["est_start_at"].as_str().unwrap()).unwrap();
    assert!((start - (now + 60 * 60 + 2 * 70 * 60)).abs() <= 5);
}

#[test]
fn queued_start_without_a_known_holder_gives_no_estimate() {
    let t = Tmp::new();
    seed_history(&t);
    let mut res = start_res("fit-new");
    res.vm_busy = true;
    res.queue_position = Some(1);
    res.holder_job_id = Some("fit-unknown".into());
    let out = annotated(&t, &start_input("f_s9", false), &res);
    assert!(out.get("eta").is_none() && out.get("est_start_at").is_none());
}

#[test]
fn map_only_runs_have_their_own_estimate() {
    let t = Tmp::new();
    seed_history(&t);
    // One finished map-only run of 15 minutes in the same family.
    reg::append_entry(
        &t.0,
        &reg::RegistryEntry {
            job_id: "fit-map".into(),
            state: "succeeded".into(),
            label: Some("f_s20".into()),
            project: Some("proj".into()),
            map_only: true,
            duration_secs: Some(15 * 60),
            ..reg::RegistryEntry::default()
        },
    );
    let jobs = reg::merged_jobs(&t.0);
    assert_eq!(
        reg::estimate_duration_for(&jobs, Some("f_s9"), Some("proj"), true),
        Some((15 * 60, 1))
    );
    assert_eq!(
        reg::estimate_duration(&jobs, Some("f_s9"), Some("proj")),
        Some((70 * 60, 3)),
        "full compiles ignore the map-only run"
    );
    let out = annotated(&t, &start_input("f_s9", true), &start_res("fit-new"));
    assert_eq!(out["eta"]["remaining_secs"], 15 * 60);
}
