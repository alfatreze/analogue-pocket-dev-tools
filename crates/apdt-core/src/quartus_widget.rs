//! Snapshot of the Quartus fits in progress, written for the macOS widget.
//!
//! The widget extension is sandboxed and cannot talk to the VM, so the desktop app writes this
//! small JSON file after each poll and the widget only reads it. Everything here is pure (no
//! I/O except [`write_snapshot`]) so it can be tested without a VM.

use crate::quartus_fit::{ActiveFitSummary, FitJobSummary, FitStatusResult};
use crate::quartus_notice;
use crate::quartus_registry::{self, FitEta};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// File name inside the app config directory.
pub const SNAPSHOT_FILE: &str = "widget-snapshot.json";
/// Bump when the JSON shape changes incompatibly; the widget ignores unknown versions.
pub const SNAPSHOT_VERSION: u32 = 1;
/// Most jobs written to the file (the largest widget shows four).
pub const MAX_JOBS: usize = 8;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct WidgetPhase {
    pub label: String,
    /// `pending`, `running`, `done` or `failed`.
    pub state: String,
    pub elapsed_secs: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct WidgetJob {
    pub id: String,
    /// Job label, else project name, else the job id.
    pub name: String,
    /// `running` or `queued`.
    pub state: String,
    pub phase: Option<String>,
    /// 0.0 to 1.0, only when it can be estimated.
    pub progress: Option<f64>,
    /// Estimated seconds left (always an estimate).
    pub eta_secs: Option<u64>,
    pub elapsed_secs: Option<u64>,
    pub items_done: Option<u32>,
    pub items_total: Option<u32>,
    pub error_seen: bool,
    pub waiting_on: Option<String>,
    pub phases: Vec<WidgetPhase>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct WidgetSnapshot {
    pub version: u32,
    /// Unix seconds when the snapshot was taken.
    pub updated_at: i64,
    /// False when the last poll could not reach the VM.
    pub reachable: bool,
    pub error: Option<String>,
    pub running: u32,
    pub queued: u32,
    pub jobs: Vec<WidgetJob>,
}

pub fn snapshot_path(cfg_dir: &Path) -> PathBuf {
    cfg_dir.join(SNAPSHOT_FILE)
}

/// Snapshot for a failed poll: no jobs, with the first line of the error.
pub fn unreachable_snapshot(error: &str, now: i64) -> WidgetSnapshot {
    WidgetSnapshot {
        version: SNAPSHOT_VERSION,
        updated_at: now,
        reachable: false,
        error: Some(error.lines().next().unwrap_or("").trim().to_string())
            .filter(|s| !s.is_empty()),
        ..WidgetSnapshot::default()
    }
}

fn progress_of(
    phases: &[WidgetPhase],
    elapsed: Option<u64>,
    eta_secs: Option<u64>,
    items: (Option<u32>, Option<u32>),
) -> Option<f64> {
    if let (Some(e), Some(r)) = (elapsed, eta_secs)
        && e + r > 0
    {
        return Some((e as f64 / (e + r) as f64).clamp(0.0, 0.99));
    }
    if let (Some(done), Some(total)) = items
        && total > 0
    {
        return Some((f64::from(done) / f64::from(total)).clamp(0.0, 1.0));
    }
    if phases.is_empty() {
        return None;
    }
    let done = phases.iter().filter(|p| p.state == "done").count();
    Some((done as f64 / phases.len() as f64).clamp(0.0, 0.99))
}

fn running_job(a: &ActiveFitSummary, eta: Option<&FitEta>) -> WidgetJob {
    let phases: Vec<WidgetPhase> = a
        .phases
        .iter()
        .map(|p| WidgetPhase {
            label: p.label.clone(),
            state: p.state.clone(),
            elapsed_secs: p.elapsed_secs,
        })
        .collect();
    let eta_secs = eta.map(|e| e.remaining_secs);
    let id = a.job_id.clone().unwrap_or_default();
    let name = a
        .label
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| a.project_name.clone().filter(|s| !s.is_empty()))
        .or_else(|| (!id.is_empty()).then(|| id.clone()))
        .unwrap_or_else(|| "external fit".to_string());
    WidgetJob {
        progress: progress_of(
            &phases,
            a.total_elapsed_secs,
            eta_secs,
            (a.items_done, a.items_total),
        ),
        id,
        name,
        state: "running".into(),
        phase: a.current_phase_label.clone(),
        eta_secs,
        elapsed_secs: a.total_elapsed_secs,
        items_done: a.items_done,
        items_total: a.items_total,
        error_seen: quartus_notice::first_error(&a.log_tail).is_some(),
        waiting_on: None,
        phases,
    }
}

/// Builds the snapshot from one status poll. Running fits come first, soonest finish first
/// (fits with no estimate last), then queued jobs in the order the VM reported them.
pub fn build_snapshot(cfg_dir: &Path, res: &FitStatusResult, now: i64) -> WidgetSnapshot {
    let mut running: Vec<WidgetJob> = res
        .active_fits
        .iter()
        .filter(|a| a.state == "running")
        .map(|a| {
            let as_job = FitJobSummary {
                job_id: a.job_id.clone().unwrap_or_default(),
                state: a.state.clone(),
                label: a.label.clone(),
                project_name: a.project_name.clone(),
                started_at: a.started_at.clone(),
                ..FitJobSummary::default()
            };
            let eta = quartus_registry::eta_for(cfg_dir, &as_job, None, now);
            running_job(a, eta.as_ref())
        })
        .collect();
    running.sort_by_key(|j| j.eta_secs.unwrap_or(u64::MAX));

    let queued: Vec<WidgetJob> = res
        .recent_jobs
        .iter()
        .filter(|j| j.state == "queued")
        .map(|j| {
            let eta = quartus_registry::eta_for(cfg_dir, j, None, now);
            WidgetJob {
                id: j.job_id.clone(),
                name: j
                    .label
                    .clone()
                    .filter(|s| !s.is_empty())
                    .or_else(|| j.project_name.clone().filter(|s| !s.is_empty()))
                    .unwrap_or_else(|| j.job_id.clone()),
                state: "queued".into(),
                eta_secs: eta.map(|e| e.remaining_secs),
                waiting_on: res
                    .capacity
                    .as_ref()
                    .and_then(|c| c.reason.clone())
                    .or_else(|| res.lock_holder.clone())
                    .filter(|s| !s.is_empty()),
                ..WidgetJob::default()
            }
        })
        .collect();

    let (n_running, n_queued) = (running.len() as u32, queued.len() as u32);
    let mut jobs = running;
    jobs.extend(queued);
    jobs.truncate(MAX_JOBS);
    WidgetSnapshot {
        version: SNAPSHOT_VERSION,
        updated_at: now,
        reachable: true,
        error: None,
        running: n_running,
        queued: n_queued,
        jobs,
    }
}

/// Writes the snapshot atomically (temp file then rename) so the widget never reads half a file.
pub fn write_snapshot(cfg_dir: &Path, snap: &WidgetSnapshot) -> io::Result<()> {
    fs::create_dir_all(cfg_dir)?;
    let path = snapshot_path(cfg_dir);
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_vec(snap).map_err(io::Error::other)?;
    fs::write(&tmp, body)?;
    fs::rename(&tmp, &path)
}

/// Removes the snapshot (used when the widget feature is switched off).
pub fn remove_snapshot(cfg_dir: &Path) {
    let _ = fs::remove_file(snapshot_path(cfg_dir));
}
