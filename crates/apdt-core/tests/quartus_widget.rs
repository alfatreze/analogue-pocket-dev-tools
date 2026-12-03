use apdt_core::quartus_fit::{ActiveFitSummary, FitJobSummary, FitPhaseInfo, FitStatusResult};
use apdt_core::quartus_widget::{
    MAX_JOBS, SNAPSHOT_VERSION, WidgetSnapshot, build_snapshot, remove_snapshot, snapshot_path,
    unreachable_snapshot, write_snapshot,
};
use std::path::PathBuf;

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("apdt-widget-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn phase(id: &str, label: &str, state: &str, secs: Option<u64>) -> FitPhaseInfo {
    FitPhaseInfo {
        id: id.into(),
        label: label.into(),
        state: state.into(),
        elapsed_secs: secs,
        ..FitPhaseInfo::default()
    }
}

fn running(job: &str, label: &str, done: usize, total: usize) -> ActiveFitSummary {
    let names = ["Synthesis", "Fitter", "Timing", "Assembler"];
    let phases = (0..total)
        .map(|i| {
            let state = if i < done {
                "done"
            } else if i == done {
                "running"
            } else {
                "pending"
            };
            phase(&format!("p{i}"), names[i % 4], state, Some(60))
        })
        .collect();
    ActiveFitSummary {
        source: "apdt".into(),
        job_id: Some(job.into()),
        label: Some(label.into()),
        state: "running".into(),
        current_phase_label: Some(names[done % 4].into()),
        total_elapsed_secs: Some(600),
        phases,
        ..ActiveFitSummary::default()
    }
}

#[test]
fn running_fits_come_first_queued_after_and_counts_match() {
    let dir = scratch("order");
    let res = FitStatusResult {
        active_fits: vec![
            running("fit-1-a", "alpha", 1, 4),
            running("fit-2-b", "beta", 2, 4),
        ],
        recent_jobs: vec![FitJobSummary {
            job_id: "fit-3-c".into(),
            state: "queued".into(),
            label: Some("gamma".into()),
            ..FitJobSummary::default()
        }],
        lock_holder: Some("fit-1-a".into()),
        ..FitStatusResult::default()
    };
    let snap = build_snapshot(&dir, &res, 1_000);
    assert_eq!((snap.running, snap.queued), (2, 1));
    assert_eq!(snap.version, SNAPSHOT_VERSION);
    assert!(snap.reachable && snap.error.is_none());
    let names: Vec<_> = snap.jobs.iter().map(|j| j.name.as_str()).collect();
    assert_eq!(names, ["alpha", "beta", "gamma"]);
    assert_eq!(snap.jobs[2].state, "queued");
    assert_eq!(snap.jobs[2].waiting_on.as_deref(), Some("fit-1-a"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn progress_falls_back_to_items_then_phases() {
    let dir = scratch("progress");
    let mut with_items = running("fit-1-a", "alpha", 0, 4);
    with_items.items_done = Some(3);
    with_items.items_total = Some(8);
    let res = FitStatusResult {
        active_fits: vec![with_items, running("fit-2-b", "beta", 2, 4)],
        ..FitStatusResult::default()
    };
    let snap = build_snapshot(&dir, &res, 1_000);
    let by = |n: &str| {
        snap.jobs
            .iter()
            .find(|j| j.name == n)
            .unwrap()
            .progress
            .unwrap()
    };
    assert!((by("alpha") - 0.375).abs() < 1e-9, "items 3/8");
    assert!((by("beta") - 0.5).abs() < 1e-9, "2 of 4 phases done");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn error_seen_comes_from_the_log_tail() {
    let dir = scratch("error");
    let mut a = running("fit-1-a", "alpha", 1, 4);
    a.log_tail = vec!["Info: ok".into(), "Error (12345): something broke".into()];
    let b = running("fit-2-b", "beta", 1, 4);
    let res = FitStatusResult {
        active_fits: vec![a, b],
        ..FitStatusResult::default()
    };
    let snap = build_snapshot(&dir, &res, 1_000);
    let flag = |n: &str| snap.jobs.iter().find(|j| j.name == n).unwrap().error_seen;
    assert!(flag("alpha"));
    assert!(!flag("beta"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn jobs_are_capped_and_external_fits_get_a_name() {
    let dir = scratch("cap");
    let mut external = ActiveFitSummary {
        state: "running".into(),
        ..ActiveFitSummary::default()
    };
    external.source = "external".into();
    let mut fits: Vec<_> = (0..MAX_JOBS + 3)
        .map(|i| running(&format!("fit-{i}-x"), &format!("job{i}"), 0, 4))
        .collect();
    fits.push(external);
    let res = FitStatusResult {
        active_fits: fits,
        ..FitStatusResult::default()
    };
    let snap = build_snapshot(&dir, &res, 1_000);
    assert_eq!(snap.jobs.len(), MAX_JOBS);
    assert_eq!(snap.running as usize, MAX_JOBS + 4, "counts are not capped");
    let ext = build_snapshot(
        &dir,
        &FitStatusResult {
            active_fits: vec![ActiveFitSummary {
                state: "running".into(),
                ..ActiveFitSummary::default()
            }],
            ..FitStatusResult::default()
        },
        1_000,
    );
    assert_eq!(ext.jobs[0].name, "external fit");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn write_is_atomic_round_trips_and_can_be_removed() {
    let dir = scratch("io");
    let snap = unreachable_snapshot(
        "ssh: connect to host vm port 22: Connection refused\nmore",
        42,
    );
    assert!(!snap.reachable);
    assert_eq!(
        snap.error.as_deref(),
        Some("ssh: connect to host vm port 22: Connection refused")
    );
    write_snapshot(&dir, &snap).unwrap();
    let back: WidgetSnapshot =
        serde_json::from_slice(&std::fs::read(snapshot_path(&dir)).unwrap()).unwrap();
    assert_eq!(back, snap);
    assert!(!dir.join("widget-snapshot.json.tmp").exists());
    remove_snapshot(&dir);
    assert!(!snapshot_path(&dir).exists());
    let _ = std::fs::remove_dir_all(dir);
}
