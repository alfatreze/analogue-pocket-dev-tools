//! Local registry of Quartus VM fit jobs (`quartus-fit-jobs.jsonl`).
//!
//! One JSON line is appended when `start` returns and one when any command
//! first sees a job in a terminal state (deduplicated by job id + state). The
//! registry feeds `apdt quartus-fit history` and the labelled-`est` ETA
//! derived from earlier runs of the same label family. It never stores key
//! contents, key paths or other secrets: only the host as given by the caller.

use crate::{
    ErrorCode, TauError,
    quartus_fit::{FitJobSummary, FitStatusResult, StartFitInput, StartFitResult},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const REGISTRY_FILE: &str = "quartus-fit-jobs.jsonl";
/// Terminal job states recorded by the registry.
pub const TERMINAL_STATES: &[&str] = &["succeeded", "failed", "canceled", "lost"];
/// Number of recent succeeded jobs used for the duration estimate.
pub const ETA_SAMPLE: usize = 3;
pub const DEFAULT_HISTORY_LIMIT: usize = 20;
pub const MAX_HISTORY_LIMIT: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RegistryEntry {
    pub job_id: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Host exactly as the caller supplied it (never a key path).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optimization_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub set_global: Vec<String>,
    /// `[SCOPE:]NAME=VALUE` module parameter overrides.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub set_param: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// Analysis & Synthesis only; such jobs get their own duration estimate.
    #[serde(default, skip_serializing_if = "is_false")]
    pub map_only: bool,
    /// File names only (no directories) of `--qsf-append` fragments.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub qsf_append: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apdt_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// When this line was written (UTC, RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<String>,
}

/// Duration estimate for a job; always labelled `est`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FitEta {
    pub finish_at: String,
    pub remaining_secs: u64,
    pub basis: String,
    pub label: String,
}

fn is_false(b: &bool) -> bool {
    !*b
}

pub fn registry_path(cfg_dir: &Path) -> PathBuf {
    cfg_dir.join(REGISTRY_FILE)
}

pub fn is_terminal(state: &str) -> bool {
    TERMINAL_STATES.contains(&state)
}

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `2026-12-03T11:29:20Z` -> Unix seconds (UTC).
pub fn parse_utc_secs(ts: &str) -> Option<i64> {
    let ts = ts.trim().strip_suffix('Z')?;
    let (date, time) = ts.split_once('T')?;
    let mut d = date.split('-');
    let y: i64 = d.next()?.parse().ok()?;
    let m: i64 = d.next()?.parse().ok()?;
    let day: i64 = d.next()?.parse().ok()?;
    let mut t = time.split(':');
    let hh: i64 = t.next()?.parse().ok()?;
    let mm: i64 = t.next()?.parse().ok()?;
    let ss: i64 = t.next()?.parse().ok()?;
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3_600 + mm * 60 + ss)
}

/// Unix seconds -> `2026-12-03T11:29:20Z`.
pub fn format_utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60
    )
}

/// Text before the last `_s<digits>` or `_<digits>` suffix of a label.
pub fn label_family(label: &str) -> &str {
    if let Some((head, tail)) = label.rsplit_once('_') {
        let digits = tail.strip_prefix('s').unwrap_or(tail);
        if !head.is_empty() && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            return head;
        }
    }
    label
}

fn base_name(p: &str) -> String {
    Path::new(p)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.to_string())
}

fn commit_fields() -> (Option<String>, Option<String>) {
    (
        Some(env!("CARGO_PKG_VERSION").to_string()),
        Some(crate::quartus_fit::APDT_COMMIT.to_string()),
    )
}

pub fn entry_from_start(input: &StartFitInput, res: &StartFitResult) -> RegistryEntry {
    let (v, c) = commit_fields();
    RegistryEntry {
        job_id: res.job_id.clone(),
        state: if res.state.is_empty() {
            "queued".into()
        } else {
            res.state.clone()
        },
        label: input.label.clone().filter(|s| !s.is_empty()),
        agent: res.agent.clone(),
        project: res.project_name.clone(),
        branch: res.git_branch.clone(),
        host: Some(res.host.clone()).filter(|s| !s.is_empty()),
        remote_dir: Some(res.remote_dir.clone()).filter(|s| !s.is_empty()),
        seed: input.seed,
        optimization_mode: input.optimization_mode.clone(),
        set_global: input.global_assignments.clone(),
        set_param: input.set_params.clone(),
        top: input.top_entity.clone(),
        revision: input.revision.clone(),
        map_only: input.map_only,
        qsf_append: input
            .qsf_append_files
            .iter()
            .map(|p| base_name(p))
            .collect(),
        queued_at: Some(format_utc(now_secs())),
        apdt_version: v,
        commit: c,
        recorded_at: Some(format_utc(now_secs())),
        ..RegistryEntry::default()
    }
}

pub fn entry_from_summary(host: &str, job: &FitJobSummary) -> RegistryEntry {
    let (v, c) = commit_fields();
    let duration_secs = match (
        job.started_at.as_deref().and_then(parse_utc_secs),
        job.finished_at.as_deref().and_then(parse_utc_secs),
    ) {
        (Some(s), Some(f)) if f >= s => Some((f - s) as u64),
        _ => None,
    };
    RegistryEntry {
        job_id: job.job_id.clone(),
        state: job.state.clone(),
        label: job.label.clone(),
        agent: job.agent.clone(),
        project: job.project_name.clone(),
        branch: job.git_branch.clone(),
        host: Some(host.to_string()).filter(|s| !s.is_empty()),
        remote_dir: job.remote_dir.clone(),
        queued_at: job.queued_at.clone(),
        started_at: job.started_at.clone(),
        finished_at: job.finished_at.clone(),
        duration_secs,
        exit_code: job.exit_code,
        apdt_version: v,
        commit: c,
        recorded_at: Some(format_utc(now_secs())),
        ..RegistryEntry::default()
    }
}

/// Reads all valid lines, skipping malformed ones.
pub fn read_lines(cfg_dir: &Path) -> Vec<RegistryEntry> {
    let Ok(text) = fs::read_to_string(registry_path(cfg_dir)) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|l| serde_json::from_str::<RegistryEntry>(l.trim()).ok())
        .collect()
}

/// Appends `entry` unless the same job id + state is already recorded.
/// Returns whether a line was written. Never fails the caller's command.
pub fn append_entry(cfg_dir: &Path, entry: &RegistryEntry) -> bool {
    if entry.job_id.is_empty() {
        return false;
    }
    if read_lines(cfg_dir)
        .iter()
        .any(|e| e.job_id == entry.job_id && e.state == entry.state)
    {
        return false;
    }
    let Ok(line) = serde_json::to_string(entry) else {
        return false;
    };
    if fs::create_dir_all(cfg_dir).is_err() {
        return false;
    }
    let Ok(mut f) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(registry_path(cfg_dir))
    else {
        return false;
    };
    f.write_all(format!("{line}\n").as_bytes()).is_ok()
}

pub fn record_start(cfg_dir: &Path, input: &StartFitInput, res: &StartFitResult) -> bool {
    append_entry(cfg_dir, &entry_from_start(input, res))
}

/// Records an adopted external run (see `quartus_fit::adopt_fit`).
pub fn record_adopt(cfg_dir: &Path, res: &crate::quartus_fit::AdoptFitResult) -> bool {
    let (v, c) = commit_fields();
    append_entry(
        cfg_dir,
        &RegistryEntry {
            job_id: res.job_id.clone(),
            state: res.state.clone(),
            label: Some(res.label.clone()),
            agent: res.agent.clone(),
            project: res.project_name.clone(),
            branch: res.git_branch.clone(),
            host: Some(res.host.clone()).filter(|s| !s.is_empty()),
            remote_dir: Some(res.remote_dir.clone()).filter(|s| !s.is_empty()),
            queued_at: res.started_at.clone(),
            started_at: res.started_at.clone(),
            apdt_version: v,
            commit: c,
            recorded_at: Some(format_utc(now_secs())),
            ..RegistryEntry::default()
        },
    )
}

/// Records every terminal job visible in a status result. Returns the number
/// of lines written.
pub fn record_status(cfg_dir: &Path, res: &FitStatusResult) -> usize {
    let mut n = 0;
    for job in res.job.iter().chain(res.recent_jobs.iter()) {
        if is_terminal(&job.state) && append_entry(cfg_dir, &entry_from_summary(&res.host, job)) {
            n += 1;
        }
    }
    n
}

/// Collapses lines into one entry per job (latest state wins, earlier fields
/// such as requested settings are kept), newest first.
pub fn merged_jobs(cfg_dir: &Path) -> Vec<RegistryEntry> {
    let mut order: Vec<String> = Vec::new();
    let mut map: BTreeMap<String, RegistryEntry> = BTreeMap::new();
    for e in read_lines(cfg_dir) {
        match map.get_mut(&e.job_id) {
            None => {
                order.push(e.job_id.clone());
                map.insert(e.job_id.clone(), e);
            }
            Some(cur) => merge_into(cur, e),
        }
    }
    let mut out: Vec<RegistryEntry> = order.into_iter().filter_map(|id| map.remove(&id)).collect();
    out.reverse();
    out
}

fn merge_into(cur: &mut RegistryEntry, new: RegistryEntry) {
    macro_rules! take {
        ($f:ident) => {
            if new.$f.is_some() {
                cur.$f = new.$f.clone();
            }
        };
    }
    take!(label);
    take!(agent);
    take!(project);
    take!(branch);
    take!(host);
    take!(remote_dir);
    take!(seed);
    take!(optimization_mode);
    take!(top);
    take!(revision);
    if new.map_only {
        cur.map_only = true;
    }
    take!(queued_at);
    take!(started_at);
    take!(finished_at);
    take!(duration_secs);
    take!(exit_code);
    take!(apdt_version);
    take!(commit);
    take!(recorded_at);
    if !new.set_global.is_empty() {
        cur.set_global = new.set_global;
    }
    if !new.set_param.is_empty() {
        cur.set_param = new.set_param;
    }
    if !new.qsf_append.is_empty() {
        cur.qsf_append = new.qsf_append;
    }
    // A terminal state is never downgraded by a late non-terminal line.
    if !(is_terminal(&cur.state) && !is_terminal(&new.state)) {
        cur.state = new.state;
    }
}

pub struct HistoryQuery {
    pub label_prefix: Option<String>,
    pub project: Option<String>,
    pub limit: Option<usize>,
}

pub fn history(cfg_dir: &Path, q: &HistoryQuery) -> Result<Value, TauError> {
    let limit = q.limit.unwrap_or(DEFAULT_HISTORY_LIMIT);
    if limit == 0 || limit > MAX_HISTORY_LIMIT {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("limit must be between 1 and {MAX_HISTORY_LIMIT}."),
        ));
    }
    let all = merged_jobs(cfg_dir);
    let total = all.len();
    let jobs: Vec<RegistryEntry> = all
        .into_iter()
        .filter(|e| {
            q.label_prefix
                .as_deref()
                .is_none_or(|p| e.label.as_deref().is_some_and(|l| l.starts_with(p)))
                && q.project
                    .as_deref()
                    .is_none_or(|p| e.project.as_deref() == Some(p))
        })
        .take(limit)
        .collect();
    Ok(json!({
        "registry": registry_path(cfg_dir).to_string_lossy(),
        "total_recorded": total,
        "count": jobs.len(),
        "jobs": jobs,
    }))
}

/// Median duration (secs) of the last [`ETA_SAMPLE`] succeeded jobs of the same
/// label family and project, plus how many samples were used.
pub fn estimate_duration(
    jobs_newest_first: &[RegistryEntry],
    label: Option<&str>,
    project: Option<&str>,
) -> Option<(u64, usize)> {
    estimate_duration_for(jobs_newest_first, label, project, false)
}

/// [`estimate_duration`] over jobs of one kind: full compiles (`map_only` false) or
/// Analysis & Synthesis only runs (`map_only` true), which are much shorter.
pub fn estimate_duration_for(
    jobs_newest_first: &[RegistryEntry],
    label: Option<&str>,
    project: Option<&str>,
    map_only: bool,
) -> Option<(u64, usize)> {
    let fam = label_family(label?);
    let mut samples: Vec<u64> = jobs_newest_first
        .iter()
        .filter(|e| e.state == "succeeded" && e.map_only == map_only)
        .filter(|e| e.label.as_deref().map(label_family) == Some(fam))
        .filter(|e| e.project.as_deref() == project)
        .filter_map(|e| e.duration_secs)
        .filter(|d| *d > 0)
        .take(ETA_SAMPLE)
        .collect();
    if samples.is_empty() {
        return None;
    }
    samples.sort_unstable();
    let n = samples.len();
    let median = if n % 2 == 1 {
        samples[n / 2]
    } else {
        (samples[n / 2 - 1] + samples[n / 2]) / 2
    };
    Some((median, n))
}

/// Duration estimate for a listed job, using the registry's record of whether it is a map-only run.
fn estimate_for_job(jobs: &[RegistryEntry], job: &FitJobSummary) -> Option<(u64, usize)> {
    let map_only = jobs.iter().any(|e| e.job_id == job.job_id && e.map_only);
    estimate_duration_for(
        jobs,
        job.label.as_deref(),
        job.project_name.as_deref(),
        map_only,
    )
}

fn basis(n: usize) -> String {
    format!("median of {n} similar job{}", if n == 1 { "" } else { "s" })
}

/// Remaining seconds of a running job given its estimate (floored at 0).
fn running_remaining(started_at: Option<&str>, est: u64, now: i64) -> u64 {
    let started = started_at.and_then(parse_utc_secs).unwrap_or(now);
    (started + est as i64 - now).max(0) as u64
}

fn eta_at(remaining: u64, now: i64, basis: String) -> FitEta {
    FitEta {
        finish_at: format_utc(now + remaining as i64),
        remaining_secs: remaining,
        basis,
        label: "est".into(),
    }
}

/// ETA for one job from the registry; `None` when nothing similar is known.
/// Queued jobs add the holder's remaining estimate (when the holder is a known
/// running job) to their own estimate.
pub fn eta_for(
    cfg_dir: &Path,
    job: &FitJobSummary,
    holder_job: Option<&FitJobSummary>,
    now: i64,
) -> Option<FitEta> {
    eta_for_with(cfg_dir, job, holder_job, false, now)
}

/// [`eta_for`] that also knows whether the VM has a free slot. A queued job with a free slot starts
/// on the next admission pass, so its estimate is its own duration; without one it waits for the
/// soonest-finishing running fit (`holder_job`).
pub fn eta_for_with(
    cfg_dir: &Path,
    job: &FitJobSummary,
    holder_job: Option<&FitJobSummary>,
    free_slot: bool,
    now: i64,
) -> Option<FitEta> {
    if is_terminal(&job.state) {
        return None;
    }
    let jobs = merged_jobs(cfg_dir);
    let (own, n) = estimate_for_job(&jobs, job)?;
    match job.state.as_str() {
        "running" => Some(eta_at(
            running_remaining(job.started_at.as_deref(), own, now),
            now,
            basis(n),
        )),
        "queued" if free_slot => Some(eta_at(own, now, format!("starts now + {}", basis(n)))),
        "queued" => {
            let holder_rem = holder_job.and_then(|h| {
                let (h_est, _) = estimate_for_job(&jobs, h)?;
                Some(running_remaining(h.started_at.as_deref(), h_est, now))
            })?;
            Some(eta_at(
                holder_rem + own,
                now,
                format!("holder remaining + {}", basis(n)),
            ))
        }
        _ => None,
    }
}

/// The running fit that should finish first, by registry estimate: the one a queued job waits for
/// when every slot is taken. Falls back to the first running fit when none has an estimate.
fn soonest_running(
    cfg_dir: &Path,
    res: &FitStatusResult,
    exclude: Option<&str>,
    now: i64,
) -> Option<FitJobSummary> {
    let jobs = merged_jobs(cfg_dir);
    let running: Vec<FitJobSummary> = res
        .recent_jobs
        .iter()
        .filter(|j| j.state == "running" && Some(j.job_id.as_str()) != exclude)
        .cloned()
        .chain(res.active_fits.iter().filter_map(|a| {
            let id = a.job_id.clone()?;
            (a.state == "running"
                && Some(id.as_str()) != exclude
                && !res.recent_jobs.iter().any(|j| j.job_id == id))
            .then(|| FitJobSummary {
                job_id: id,
                state: a.state.clone(),
                label: a.label.clone(),
                project_name: a.project_name.clone(),
                started_at: a.started_at.clone(),
                ..FitJobSummary::default()
            })
        }))
        .collect();
    let remaining = |j: &FitJobSummary| {
        estimate_for_job(&jobs, j)
            .map(|(est, _)| running_remaining(j.started_at.as_deref(), est, now))
    };
    running
        .iter()
        .filter_map(|j| remaining(j).map(|r| (r, j)))
        .min_by_key(|(r, _)| *r)
        .map(|(_, j)| j.clone())
        .or_else(|| running.into_iter().next())
}

/// Extracts the first `fit-...` job id token from a lock-holder line.
pub fn holder_job_id(holder: &str) -> Option<String> {
    holder
        .split(|c: char| c.is_whitespace() || c == '=' || c == ',' || c == ';')
        .find(|t| t.starts_with("fit-") && t.len() > 4)
        .map(str::to_string)
}

/// Adds `eta` (and `queue_eta` semantics) to a serialized status result.
/// Additive JSON only: existing keys are never changed.
pub fn annotate_status_json(cfg_dir: &Path, res: &FitStatusResult, out: &mut Value) {
    let now = now_secs();
    let Some(obj) = out.as_object_mut() else {
        return;
    };
    let free_slot = res.capacity.as_ref().is_some_and(|c| c.can_start);
    if let Some(job) = &res.job {
        let holder = soonest_running(cfg_dir, res, Some(&job.job_id), now);
        if let Some(eta) = eta_for_with(cfg_dir, job, holder.as_ref(), free_slot, now) {
            obj.insert(
                "eta".into(),
                serde_json::to_value(eta).unwrap_or(Value::Null),
            );
        }
    } else {
        // List mode: ETA per running/queued job, keyed by job id.
        let mut etas = serde_json::Map::new();
        let holder = soonest_running(cfg_dir, res, None, now);
        for j in res.recent_jobs.iter().filter(|j| !is_terminal(&j.state)) {
            if let Some(eta) = eta_for_with(cfg_dir, j, holder.as_ref(), free_slot, now) {
                etas.insert(
                    j.job_id.clone(),
                    serde_json::to_value(eta).unwrap_or(Value::Null),
                );
            }
        }
        if !etas.is_empty() {
            obj.insert("eta_by_job".into(), Value::Object(etas));
        }
    }
}

/// Adds `eta` and, when the job queued, `est_start_at` to a serialized start result. Additive only.
///
/// Without a free slot the job starts when the oldest running fit finishes (from its registry
/// estimate), plus a share of the other fits queued ahead of it.
pub fn annotate_start_json(
    cfg_dir: &Path,
    input: &StartFitInput,
    res: &StartFitResult,
    out: &mut Value,
) {
    let now = now_secs();
    let Some(obj) = out.as_object_mut() else {
        return;
    };
    let jobs = merged_jobs(cfg_dir);
    let Some((own, n)) = estimate_duration_for(
        &jobs,
        input.label.as_deref(),
        res.project_name.as_deref(),
        input.map_only,
    ) else {
        return;
    };
    if !res.vm_busy {
        let eta = eta_at(own, now, format!("starts now + {}", basis(n)));
        obj.insert(
            "eta".into(),
            serde_json::to_value(eta).unwrap_or(Value::Null),
        );
        return;
    }
    let holder_rem = res.holder_job_id.as_deref().and_then(|id| {
        let h = jobs.iter().find(|e| e.job_id == id)?;
        let (est, _) =
            estimate_duration_for(&jobs, h.label.as_deref(), h.project.as_deref(), h.map_only)?;
        Some(running_remaining(h.started_at.as_deref(), est, now))
    });
    let Some(holder_rem) = holder_rem else {
        return;
    };
    let slots = res
        .capacity
        .as_ref()
        .map_or(1, |c| u64::from(c.max_concurrent.max(1)));
    let ahead = u64::from(res.queue_position.unwrap_or(1).saturating_sub(1));
    let wait = holder_rem + ahead * own / slots;
    obj.insert("est_start_at".into(), json!(format_utc(now + wait as i64)));
    let eta = eta_at(
        wait + own,
        now,
        format!(
            "oldest running fit remaining + {ahead} ahead in line + {}",
            basis(n)
        ),
    );
    obj.insert(
        "eta".into(),
        serde_json::to_value(eta).unwrap_or(Value::Null),
    );
}

// ---------------------------------------------------------------------------
// Batch item markers (`APDT_ITEMS` / `APDT_ITEM`) printed by `--cmd` jobs.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ItemsProgress {
    pub total: Option<u32>,
    pub started: u32,
    pub done: u32,
    pub failed: u32,
    /// Names started but not yet finished.
    pub running: Vec<String>,
}

/// One parsed marker line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemMarker {
    Total(u32),
    Started(String),
    Finished { name: String, exit: Option<i32> },
}

fn marker_kv<'a>(rest: &'a str, key: &str) -> Option<&'a str> {
    rest.split_whitespace()
        .find_map(|t| t.strip_prefix(key).and_then(|v| v.strip_prefix('=')))
}

/// Parses only `APDT_ITEMS total=<n>` and `APDT_ITEM name=<n> state=...`
/// lines; anything else in the log is ignored.
pub fn parse_item_marker(line: &str) -> Option<ItemMarker> {
    let line = line.trim();
    if let Some(rest) = line.strip_prefix("APDT_ITEMS ") {
        return marker_kv(rest, "total")?
            .parse()
            .ok()
            .map(ItemMarker::Total);
    }
    let rest = line.strip_prefix("APDT_ITEM ")?;
    let name = marker_kv(rest, "name")?;
    if name.is_empty() || name.len() > 120 {
        return None;
    }
    match marker_kv(rest, "state")? {
        "started" => Some(ItemMarker::Started(name.to_string())),
        "finished" => Some(ItemMarker::Finished {
            name: name.to_string(),
            exit: marker_kv(rest, "exit").and_then(|v| v.parse().ok()),
        }),
        _ => None,
    }
}

pub fn parse_items(lines: &[String]) -> Option<ItemsProgress> {
    let mut p = ItemsProgress::default();
    let mut seen = false;
    for m in lines.iter().filter_map(|l| parse_item_marker(l)) {
        seen = true;
        match m {
            ItemMarker::Total(n) => p.total = Some(n),
            ItemMarker::Started(n) => {
                p.started += 1;
                p.running.push(n);
            }
            ItemMarker::Finished { name, exit } => {
                p.running.retain(|r| *r != name);
                p.done += 1;
                if exit.is_some_and(|c| c != 0) {
                    p.failed += 1;
                }
            }
        }
    }
    seen.then_some(p)
}

/// Compact `done/total` text, e.g. `items: 4/13`.
pub fn items_label(p: &ItemsProgress) -> String {
    match p.total {
        Some(t) => format!("items: {}/{t}", p.done),
        None => format!("items: {} done", p.done),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_round_trip() {
        let s = 1_796_296_248;
        assert_eq!(parse_utc_secs(&format_utc(s)), Some(s));
        assert_eq!(format_utc(0), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn family_strips_seed_suffix() {
        assert_eq!(label_family("probe_s7"), "probe");
        assert_eq!(label_family("probe_12"), "probe");
        assert_eq!(label_family("probe_x"), "probe_x");
        assert_eq!(label_family("a_b_s3"), "a_b");
    }
}
