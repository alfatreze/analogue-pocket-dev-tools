//! Quartus VM job events (brief M2): a deterministic, append-only event list derived
//! from one read-only snapshot of the job record on the VM, plus watcher-side kinds
//! (`queue_long`, `stalled`, `vm_unreachable`, ...) produced by [`JobWatcher`].
//!
//! * [`fetch_snapshot`] runs exactly one read-only SSH call (the `status` script plus a few
//!   extra `---APDT_*---` sections) and parses it into a [`JobSnapshot`].
//! * [`derive_events`] is a pure function of a snapshot. Deriving from a later snapshot of
//!   the same job always yields the earlier list as a prefix (events are ordered by record
//!   order, then `fit.log` line number, then the terminal event; nothing depends on file
//!   mtimes, the local clock or iteration order of hash maps).
//! * [`watch_jobs`] is the CLI-side loop (injectable clock, no real sleeps in tests).
//!
//! Hard rules: reading only (nothing here writes on the VM), no secrets in events, a transport
//! failure is never reported as a job outcome.

use crate::{
    ErrorCode, TauError,
    quartus_fit::{
        DEFAULT_JOBS_DIR, FitJobSummary, FitStatusResult, SshConn, SshTransport,
        canonical_phase_for_name, conn_from_cfg_and_overrides, expand_remote_tilde,
        extract_section, job_status_roundtrip, parse_env_kv, parse_utc_secs, read_vm_config,
        validate_job_id, validate_remote_path,
    },
    quartus_wait::{
        self, EXIT_JOB_CANCELED, EXIT_JOB_FAILED, EXIT_JOB_LOST, EXIT_NOT_FOUND, EXIT_OK,
        EXIT_OTHER, EXIT_TIMEOUT, EXIT_UNREACHABLE, SystemClock, WaitClock, exit_code_for_state,
        fmt_duration, is_terminal_state, is_transient_transport_error, one_line,
    },
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Duration,
};

/// Event schema version (`v`).
pub const EVENT_SCHEMA_VERSION: u64 = 1;
/// Longest `error_seen` message.
pub const MAX_ERROR_MESSAGE_CHARS: usize = 300;
/// Default `--queue-alert-mins`.
pub const DEFAULT_QUEUE_ALERT_MINS: u64 = 60;
/// Default `--stall-mins`.
pub const DEFAULT_STALL_MINS: u64 = 20;
/// Default / minimum `watch --poll-secs`.
pub const DEFAULT_WATCH_POLL_SECS: u64 = 60;
pub const MIN_WATCH_POLL_SECS: u64 = 10;
/// Longest `events --wait-secs` (keeps MCP calls bounded).
pub const MAX_EVENTS_WAIT_SECS: u64 = 55;
/// Interval between SSH calls inside one `events` long-poll.
pub const EVENTS_LONG_POLL_STEP_SECS: u64 = 10;
/// Quartus CPU (percent) at or above which a running job counts as making progress.
const CPU_PROGRESS_PERCENT: f64 = 1.0;

/// All event kinds a reader may see.
pub const ALL_KINDS: &[&str] = &[
    "queued",
    "waiting_on",
    "started",
    "phase_started",
    "phase_finished",
    "settings_confirmed",
    "settings_mismatch",
    "error_seen",
    "item_started",
    "item_finished",
    "succeeded",
    "failed",
    "canceled",
    "lost",
    "results",
    "pulled",
    "queue_long",
    "stalled",
    "vm_unreachable",
    "vm_reachable",
    "external_quartus",
];

pub fn is_terminal_kind(kind: &str) -> bool {
    matches!(kind, "succeeded" | "failed" | "canceled" | "lost")
}

// ------------------------------------------------------------------ events

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub id: String,
    pub seq: u64,
    /// Position in the derived vm list when `seq` was renumbered by the watcher.
    pub vm_seq: Option<u64>,
    pub ts: String,
    pub job_id: String,
    pub label: Option<String>,
    pub project: Option<String>,
    pub agent: Option<String>,
    pub kind: String,
    pub severity: String,
    pub terminal: bool,
    /// `"vm"` or `"watcher"`.
    pub source: String,
    pub msg: String,
    pub data: Value,
}

impl Event {
    pub fn to_json(&self) -> Value {
        let mut o = serde_json::Map::new();
        o.insert("v".into(), json!(EVENT_SCHEMA_VERSION));
        o.insert("id".into(), json!(self.id));
        o.insert("seq".into(), json!(self.seq));
        if let Some(v) = self.vm_seq {
            o.insert("vm_seq".into(), json!(v));
        }
        o.insert("ts".into(), json!(self.ts));
        o.insert("job_id".into(), json!(self.job_id));
        if let Some(l) = &self.label {
            o.insert("label".into(), json!(l));
        }
        if let Some(p) = &self.project {
            o.insert("project".into(), json!(p));
        }
        if let Some(a) = &self.agent {
            o.insert("agent".into(), json!(a));
        }
        o.insert("kind".into(), json!(self.kind));
        o.insert("severity".into(), json!(self.severity));
        o.insert("terminal".into(), json!(self.terminal));
        o.insert("source".into(), json!(self.source));
        o.insert("msg".into(), json!(self.msg));
        o.insert("data".into(), self.data.clone());
        Value::Object(o)
    }

    /// Tolerant reader (unknown fields are ignored).
    pub fn from_json(v: &Value) -> Option<Event> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        Some(Event {
            id: s("id")?,
            seq: v.get("seq").and_then(Value::as_u64)?,
            vm_seq: v.get("vm_seq").and_then(Value::as_u64),
            ts: s("ts").unwrap_or_default(),
            job_id: s("job_id")?,
            label: s("label"),
            project: s("project"),
            agent: s("agent"),
            kind: s("kind")?,
            severity: s("severity").unwrap_or_else(|| "info".into()),
            terminal: v.get("terminal").and_then(Value::as_bool).unwrap_or(false),
            source: s("source").unwrap_or_else(|| "vm".into()),
            msg: s("msg").unwrap_or_default(),
            data: v.get("data").cloned().unwrap_or(Value::Null),
        })
    }

    /// One human line for text mode.
    pub fn line(&self) -> String {
        format!(
            "{}: {} [{}] {}",
            self.job_id, self.kind, self.severity, self.msg
        )
    }
}

// ------------------------------------------------------------------ time

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `1796296248` -> `2026-12-03T11:30:48Z`.
pub fn format_utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60
    )
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

// ------------------------------------------------------------------ snapshot

#[derive(Debug, Clone, PartialEq)]
pub struct ExternalProc {
    pub name: String,
    pub pid: u64,
    pub elapsed: String,
    pub project: String,
}

impl ExternalProc {
    fn to_json(&self) -> Value {
        json!({"name": self.name, "pid": self.pid, "elapsed": self.elapsed, "project": self.project})
    }
}

/// Parsed `waiting_on` file (written by `run.sh` while a job is queued).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WaitingOn {
    pub holder_job: String,
    pub holder_label: String,
    pub holder_agent: String,
    pub holder_project: String,
    pub holder_started: String,
    pub external: Vec<ExternalProc>,
    pub updated: String,
    /// Why the job is still waiting (no free slot, not enough memory, or fits ahead of it).
    pub reason: String,
    /// Fits running now and the most the VM allows at once.
    pub running: Option<u32>,
    pub max_concurrent: Option<u32>,
}

impl WaitingOn {
    pub fn to_json(&self) -> Value {
        let nz = |s: &str| if s.is_empty() { Value::Null } else { json!(s) };
        json!({
            "holder_job_id": nz(&self.holder_job),
            "holder_label": nz(&self.holder_label),
            "holder_agent": nz(&self.holder_agent),
            "holder_project": nz(&self.holder_project),
            "external_procs": self.external.iter().map(ExternalProc::to_json).collect::<Vec<_>>(),
            "reason": nz(&self.reason),
            "running": self.running,
            "max_concurrent": self.max_concurrent,
            "updated": nz(&self.updated),
        })
    }
}

fn parse_ext_line(raw: &str) -> Option<ExternalProc> {
    let mut it = raw.split('|');
    let name = it.next()?.trim().to_string();
    let pid = it.next()?.trim().parse().ok()?;
    let elapsed = it.next()?.trim().to_string();
    let project = it.next().unwrap_or("").trim().to_string();
    (!name.is_empty()).then_some(ExternalProc {
        name,
        pid,
        elapsed,
        project,
    })
}

/// One short line for a queued job's `waiting_on` file (process names only), for status views.
pub fn waiting_summary(lines: &[String]) -> Option<String> {
    let w = parse_waiting_on(lines)?;
    let mut parts = Vec::new();
    if !w.holder_job.is_empty() {
        let who = if w.holder_label.is_empty() {
            w.holder_job.as_str()
        } else {
            w.holder_label.as_str()
        };
        let mut s = format!("behind {who}");
        if !w.holder_agent.is_empty() {
            s.push_str(&format!(" ({})", w.holder_agent));
        }
        parts.push(s);
    }
    if !w.external.is_empty() {
        let names: Vec<String> = w
            .external
            .iter()
            .map(|p| format!("{} {}", p.name, p.pid))
            .collect();
        parts.push(format!("external: {}", names.join(", ")));
    }
    if !w.reason.is_empty() {
        parts.push(w.reason.clone());
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn parse_waiting_on(lines: &[String]) -> Option<WaitingOn> {
    if lines.iter().all(|l| l.trim().is_empty()) {
        return None;
    }
    let mut w = WaitingOn::default();
    for l in lines {
        let Some((k, v)) = l.split_once('=') else {
            continue;
        };
        let v = v.trim();
        match k.trim() {
            "HOLDER_JOB" => w.holder_job = v.into(),
            "HOLDER_LABEL" => w.holder_label = v.into(),
            "HOLDER_AGENT" => w.holder_agent = v.into(),
            "HOLDER_PROJECT" => w.holder_project = v.into(),
            "HOLDER_STARTED" => w.holder_started = v.into(),
            "UPDATED" => w.updated = v.into(),
            "REASON" => w.reason = v.into(),
            "RUNNING" => w.running = v.parse().ok(),
            "MAX" => w.max_concurrent = v.parse().ok(),
            "EXT" => {
                if let Some(p) = parse_ext_line(v) {
                    w.external.push(p);
                }
            }
            _ => {}
        }
    }
    Some(w)
}

/// Everything one read-only SSH call returns about a job.
#[derive(Debug, Clone)]
pub struct JobSnapshot {
    pub status: FitStatusResult,
    pub meta: BTreeMap<String, String>,
    /// VM clock (`date -u +%s`) when the snapshot was taken.
    pub vm_now: Option<i64>,
    /// Parsed lines of `events.ndjson` (record order).
    pub record: Vec<Value>,
    pub waiting: Option<WaitingOn>,
    /// `(line number, text)` of the milestone lines of `fit.log`, in file order.
    pub log_lines: Vec<(u64, String)>,
    pub log_size: Option<u64>,
    pub log_age_secs: Option<u64>,
    pub quartus_cpu: Option<f64>,
    pub external: Vec<ExternalProc>,
    /// Rows `[name, setting]` of the map report's settings table.
    pub settings: Vec<(String, String)>,
}

impl JobSnapshot {
    pub fn state(&self) -> &str {
        self.status
            .job
            .as_ref()
            .map_or("unknown", |j| j.state.as_str())
    }
    fn meta_get(&self, k: &str) -> Option<&str> {
        self.meta
            .get(k)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }
}

const LOG_MILESTONE_REGEX: &str = "^APDT_ITEMS? |Running Quartus Prime|was successful|was unsuccessful|Elapsed time:|Peak virtual memory:|^[[:space:]]*Error \\([0-9]+\\):|^Error:";

/// Extra read-only sections appended to the single-job `status` script.
fn snapshot_extras_script(job_dir: &str) -> String {
    use crate::quartus_fit::shell_quote;
    const T: &str = r#"echo '---APDT_NOW_START---'
date -u +%s
echo '---APDT_NOW_END---'
echo '---APDT_EVENTS_START---'
if [ -f __EV__ ]; then head -n 400 __EV__; fi
echo '---APDT_EVENTS_END---'
echo '---APDT_WAITING_START---'
if [ -f __WO__ ]; then head -n 40 __WO__; fi
echo '---APDT_WAITING_END---'
echo '---APDT_LOGIDX_START---'
if [ -f __LOG__ ]; then
  echo "LOG_SIZE=$(wc -c < __LOG__ | tr -d ' ')"
  MT=$(stat -c %Y __LOG__ 2>/dev/null || stat -f %m __LOG__ 2>/dev/null)
  if [ -n "$MT" ]; then echo "LOG_AGE=$(( $(date -u +%s) - MT ))"; fi
  grep -n -E '__MIL__' __LOG__ 2>/dev/null | head -n 600 | sed 's/^/L /'
fi
echo '---APDT_LOGIDX_END---'
echo '---APDT_CPU_START---'
ps -eo pcpu=,args= 2>/dev/null | grep -E '__QRE__' | grep -v '[<]defunct[^a-z]*$' | awk '{s+=$1} END{printf "QUARTUS_CPU=%.1f\n", s+0}'
echo '---APDT_CPU_END---'
M=__META__
RD=''; PS=''
if [ -f "$M" ]; then
  RD=$(awk -F= '/^REMOTE_DIR=/{print $2; exit}' "$M" 2>/dev/null)
  PS=$(awk -F= '/^PROJECT_SUBDIR=/{print $2; exit}' "$M" 2>/dev/null)
fi
BD="$RD"
if [ -n "$PS" ] && [ -n "$RD" ]; then BD="${RD%/}/$PS"; fi
echo '---APDT_EXT_START---'
for P in $(ps -eo pid=,args= 2>/dev/null | grep -E '__QRE__' | grep -v '[<]defunct[^a-z]*$' | awk '{print $1}' | head -n 12); do
  CW=$(readlink "/proc/$P/cwd" 2>/dev/null || true)
  if [ -n "$BD" ] && [ -n "$CW" ]; then
    case "$CW" in "$BD"|"$BD"/*) continue ;; esac
  fi
  NM=$(ps -o comm= -p "$P" 2>/dev/null | tr -d ' ')
  ET=$(ps -o etime= -p "$P" 2>/dev/null | tr -d ' ')
  printf '%s|%s|%s|%s\n' "$NM" "$P" "$ET" "${CW##*/}"
done
echo '---APDT_EXT_END---'
echo '---APDT_SETTINGS_START---'
MR=''
if [ -n "$BD" ] && [ -d "$BD" ]; then MR=$(ls -1t "$BD"/output_files/*.map.rpt "$BD"/*.map.rpt 2>/dev/null | head -n 1); fi
if [ -n "$MR" ] && [ -f "$MR" ]; then
  awk '/^; Analysis & Synthesis Settings/{f=1} f&&/^;/{print} f&&/^\+[-+]+\+$/{c++; if(c==3) exit} NR==30000{exit}' "$MR" 2>/dev/null | head -n 150
fi
echo '---APDT_SETTINGS_END---'
"#;
    T.replace("__EV__", &shell_quote(&format!("{job_dir}/events.ndjson")))
        .replace("__WO__", &shell_quote(&format!("{job_dir}/waiting_on")))
        .replace("__LOG__", &shell_quote(&format!("{job_dir}/fit.log")))
        .replace("__META__", &shell_quote(&format!("{job_dir}/meta.env")))
        .replace("__MIL__", LOG_MILESTONE_REGEX)
        .replace("__QRE__", crate::quartus_fit::QUARTUS_PROC_REGEX)
}

fn parse_settings_rows(lines: &[String]) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    for l in lines {
        let t = l.trim();
        if !t.starts_with(';') {
            continue;
        }
        let cols: Vec<&str> = t.trim_matches(';').split(';').map(str::trim).collect();
        if cols.len() < 2 || cols[0].is_empty() {
            continue;
        }
        if cols[0].eq_ignore_ascii_case("option") || cols[0].starts_with("Analysis & Synthesis") {
            continue;
        }
        rows.push((cols[0].to_string(), cols[1].to_string()));
    }
    rows
}

/// Parses the stdout of the status script + [`snapshot_extras_script`]. Missing extra
/// sections (an older VM-side layout, or a plain `status` payload) parse as empty.
pub fn parse_snapshot(stdout: &str, status: FitStatusResult) -> JobSnapshot {
    let meta_lines = extract_section(stdout, "META");
    let meta_refs: Vec<&str> = meta_lines.iter().map(String::as_str).collect();
    let meta = parse_env_kv(&meta_refs);

    let vm_now = extract_section(stdout, "NOW")
        .iter()
        .find_map(|l| l.trim().parse::<i64>().ok());
    let record = extract_section(stdout, "EVENTS")
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
        .filter(Value::is_object)
        .collect();
    let waiting = parse_waiting_on(&extract_section(stdout, "WAITING"));

    let mut log_lines = Vec::new();
    let mut log_size = None;
    let mut log_age_secs = None;
    for l in extract_section(stdout, "LOGIDX") {
        if let Some(v) = l.strip_prefix("LOG_SIZE=") {
            log_size = v.trim().parse().ok();
        } else if let Some(v) = l.strip_prefix("LOG_AGE=") {
            log_age_secs = v.trim().parse::<i64>().ok().map(|n| n.max(0) as u64);
        } else if let Some(rest) = l.strip_prefix("L ")
            && let Some((n, text)) = rest.split_once(':')
            && let Ok(n) = n.trim().parse::<u64>()
        {
            log_lines.push((n, text.to_string()));
        }
    }
    let quartus_cpu = extract_section(stdout, "CPU").iter().find_map(|l| {
        l.strip_prefix("QUARTUS_CPU=")
            .and_then(|v| v.trim().parse().ok())
    });
    let external = extract_section(stdout, "EXT")
        .iter()
        .filter_map(|l| parse_ext_line(l))
        .collect();
    let settings = parse_settings_rows(&extract_section(stdout, "SETTINGS"));
    JobSnapshot {
        status,
        meta,
        vm_now,
        record,
        waiting,
        log_lines,
        log_size,
        log_age_secs,
        quartus_cpu,
        external,
        settings,
    }
}

/// Resolved connection + remote paths, reusable across polls (one SSH call per poll).
pub struct SnapshotSource<'a, T: SshTransport> {
    transport: &'a T,
    conn: SshConn,
    lock_file: String,
    jobs_dir: String,
}

impl<'a, T: SshTransport> SnapshotSource<'a, T> {
    pub fn new(
        transport: &'a T,
        cfg_dir: &Path,
        host: Option<&str>,
        port: Option<u16>,
        identity_file: Option<&str>,
    ) -> Result<Self, TauError> {
        let cfg = read_vm_config(cfg_dir)?;
        let conn = conn_from_cfg_and_overrides(&cfg, host, port, identity_file)?;
        let mut home_cache = None;
        let raw_lock = validate_remote_path(
            cfg.lock_file
                .as_deref()
                .unwrap_or(crate::quartus_fit::DEFAULT_LOCK_FILE),
            "lock_file",
        )?;
        let lock_file = expand_remote_tilde(transport, &conn, &raw_lock, &mut home_cache)?;
        let raw_jobs = validate_remote_path(
            cfg.jobs_dir.as_deref().unwrap_or(DEFAULT_JOBS_DIR),
            "jobs_dir",
        )?;
        let jobs_dir = expand_remote_tilde(transport, &conn, &raw_jobs, &mut home_cache)?;
        Ok(Self {
            transport,
            conn,
            lock_file,
            jobs_dir,
        })
    }

    /// One read-only SSH round trip.
    pub fn snapshot(&self, job_id: &str, tail_lines: usize) -> Result<JobSnapshot, TauError> {
        let job_id = validate_job_id(job_id)?;
        let job_dir = format!("{}/{job_id}", self.jobs_dir.trim_end_matches('/'));
        let extras = snapshot_extras_script(&job_dir);
        let (status, stdout) = job_status_roundtrip(
            self.transport,
            &self.conn,
            &self.lock_file,
            &self.jobs_dir,
            &job_id,
            tail_lines,
            false,
            &extras,
        )?;
        Ok(parse_snapshot(&stdout, status))
    }
}

// ------------------------------------------------------------------ derive

struct Ctx {
    job_id: String,
    label: Option<String>,
    project: Option<String>,
    agent: Option<String>,
}

impl Ctx {
    fn from_job(job: &FitJobSummary) -> Self {
        Self {
            job_id: job.job_id.clone(),
            label: job.label.clone(),
            project: job.project_name.clone(),
            agent: job.agent.clone(),
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn vm(
        &self,
        kind: &str,
        qualifier: Option<&str>,
        ts: String,
        severity: &str,
        msg: String,
        data: Value,
    ) -> Event {
        let id = match qualifier {
            Some(q) => format!("{}:{kind}:{q}", self.job_id),
            None => format!("{}:{kind}", self.job_id),
        };
        Event {
            id,
            seq: 0,
            vm_seq: None,
            ts,
            job_id: self.job_id.clone(),
            label: self.label.clone(),
            project: self.project.clone(),
            agent: self.agent.clone(),
            kind: kind.to_string(),
            severity: severity.to_string(),
            terminal: is_terminal_kind(kind),
            source: "vm".into(),
            msg,
            data,
        }
    }
}

fn nz(s: Option<&str>) -> Value {
    match s {
        Some(s) if !s.is_empty() => json!(s),
        _ => Value::Null,
    }
}

fn describe_waiting(
    holder_job: &str,
    holder_label: &str,
    holder_agent: &str,
    ext: usize,
) -> String {
    let mut parts = Vec::new();
    if !holder_job.is_empty() {
        let who = if holder_label.is_empty() {
            holder_job.to_string()
        } else {
            format!("{holder_job} ({holder_label})")
        };
        if holder_agent.is_empty() {
            parts.push(format!("job {who}"));
        } else {
            parts.push(format!("job {who} by {holder_agent}"));
        }
    }
    if ext > 0 {
        parts.push(format!("{ext} external quartus process(es)"));
    }
    if parts.is_empty() {
        "waiting for the VM".to_string()
    } else {
        format!("waiting on {}", parts.join(" + "))
    }
}

fn parse_hms(raw: &str) -> Option<u64> {
    let mut it = raw.trim().trim_end_matches('.').split(':');
    let h: u64 = it.next()?.trim().parse().ok()?;
    let m: u64 = it.next()?.trim().parse().ok()?;
    let s: u64 = it.next()?.trim().parse().ok()?;
    Some(h * 3600 + m * 60 + s)
}

fn parse_error_line(text: &str) -> Option<(Option<String>, String)> {
    let t = text.trim();
    if let Some(rest) = t.strip_prefix("Error (") {
        let (id, msg) = rest.split_once("):")?;
        if id.chars().all(|c| c.is_ascii_digit()) && !id.is_empty() {
            return Some((Some(id.to_string()), msg.trim().to_string()));
        }
    }
    t.strip_prefix("Error:")
        .map(|m| (None, m.trim().to_string()))
}

fn normalize_setting_name(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_uppercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').to_string()
}

fn normalize_setting_value(s: &str) -> String {
    s.trim().trim_matches('"').trim().to_ascii_lowercase()
}

/// Requested settings from `REQ_JSON`: `(NORMALIZED_KEY, value)`.
fn requested_settings(req: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(seed) = req.get("seed").and_then(Value::as_u64) {
        out.push(("SEED".to_string(), seed.to_string()));
    }
    if let Some(mode) = req.get("optimization_mode").and_then(Value::as_str)
        && !mode.is_empty()
    {
        out.push(("OPTIMIZATION_MODE".to_string(), mode.to_string()));
    }
    if let Some(list) = req.get("set_global").and_then(Value::as_array) {
        for item in list.iter().filter_map(Value::as_str) {
            if let Some((k, v)) = item.split_once('=') {
                out.push((normalize_setting_name(k), v.to_string()));
            }
        }
    }
    out
}

fn settings_event(ctx: &Ctx, snap: &JobSnapshot, ts: String) -> Option<Event> {
    let req: Value = snap
        .meta_get("REQ_JSON")
        .and_then(|j| serde_json::from_str(j).ok())
        .unwrap_or(Value::Null);
    let requested = requested_settings(&req);
    if requested.is_empty() || snap.settings.is_empty() {
        return None;
    }
    let mut req_obj = serde_json::Map::new();
    let mut found_obj = serde_json::Map::new();
    let mut missing = Vec::new();
    let mut mismatches = Vec::new();
    for (key, want) in &requested {
        req_obj.insert(key.clone(), json!(want));
        let got = snap
            .settings
            .iter()
            .find(|(n, _)| normalize_setting_name(n) == *key)
            .map(|(_, v)| v.clone());
        match got {
            None => missing.push(key.clone()),
            Some(v) => {
                if normalize_setting_value(&v) != normalize_setting_value(want) {
                    mismatches.push(format!("{key}: requested {want}, report has {v}"));
                }
                found_obj.insert(key.clone(), json!(v));
            }
        }
    }
    if found_obj.is_empty() {
        return None;
    }
    let data = json!({"requested": req_obj, "found": found_obj, "missing": missing});
    Some(if mismatches.is_empty() {
        ctx.vm(
            "settings_confirmed",
            None,
            ts,
            "info",
            format!(
                "requested settings confirmed in the map report ({} checked)",
                found_obj.len()
            ),
            data,
        )
    } else {
        ctx.vm(
            "settings_mismatch",
            None,
            ts,
            "warn",
            format!("settings mismatch: {}", mismatches.join("; ")),
            data,
        )
    })
}

struct PhaseCursor {
    id: String,
    start: i64,
}

struct Pending {
    id: String,
    peak: Option<String>,
}

/// Deterministic event list for one job snapshot (see module docs).
#[allow(unused_assignments)]
pub fn derive_events(snap: &JobSnapshot) -> Vec<Event> {
    let Some(job) = snap.status.job.as_ref() else {
        return Vec::new();
    };
    let ctx = Ctx::from_job(job);
    let state = job.state.as_str();
    let terminal = is_terminal_state(state);
    let queued_at = snap.meta_get("QUEUED_AT");
    let started_at = snap.meta_get("STARTED_AT");
    let finished_at = snap.meta_get("FINISHED_AT");
    let queued_secs = queued_at.and_then(parse_utc_secs);
    let started_secs = started_at.and_then(parse_utc_secs);
    let mut out: Vec<Event> = Vec::new();

    // --- record events (queued / waiting_on / started), then fallbacks from meta.env
    let rec_kind = |r: &Value| r.get("kind").and_then(Value::as_str).map(str::to_string);
    let has_queued_rec = snap
        .record
        .iter()
        .any(|r| rec_kind(r).as_deref() == Some("queued"));
    if !has_queued_rec && let Some(q) = queued_at {
        out.push(ctx.vm(
            "queued",
            None,
            q.to_string(),
            "info",
            "queued".into(),
            json!({"queued_at": q, "queued_behind": Value::Null}),
        ));
    }
    let mut have_queued = false;
    let mut have_started = false;
    let mut waiting_n = 0usize;
    for rec in &snap.record {
        let ts = rec
            .get("ts")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        match rec_kind(rec).as_deref() {
            Some("queued") if !have_queued => {
                have_queued = true;
                let behind = rec.get("queued_behind").and_then(Value::as_str);
                let msg = match behind.filter(|s| !s.is_empty()) {
                    Some(b) => format!("queued behind {b}"),
                    None => "queued".to_string(),
                };
                out.push(ctx.vm(
                    "queued",
                    None,
                    ts.clone(),
                    "info",
                    msg,
                    json!({"queued_at": ts, "queued_behind": nz(behind)}),
                ));
            }
            Some("waiting_on") => {
                waiting_n += 1;
                let g = |k: &str| rec.get(k).and_then(Value::as_str).unwrap_or("");
                let ext: Vec<Value> = rec
                    .get("external_procs")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                out.push(ctx.vm(
                    "waiting_on",
                    Some(&waiting_n.to_string()),
                    ts,
                    "info",
                    describe_waiting(
                        g("holder_job_id"),
                        g("holder_label"),
                        g("holder_agent"),
                        ext.len(),
                    ),
                    json!({
                        "holder_job_id": nz(Some(g("holder_job_id"))),
                        "holder_label": nz(Some(g("holder_label"))),
                        "holder_agent": nz(Some(g("holder_agent"))),
                        "holder_project": nz(Some(g("holder_project"))),
                        "reason": nz(Some(g("reason"))),
                        "running": rec.get("running").and_then(Value::as_u64),
                        "max_concurrent": rec.get("max_concurrent").and_then(Value::as_u64),
                        "external_procs": ext,
                    }),
                ));
            }
            Some("started") if !have_started => {
                have_started = true;
                let wait = rec.get("queue_wait_secs").and_then(Value::as_u64);
                out.push(started_event(&ctx, &ts, wait));
            }
            _ => {}
        }
    }
    if !have_started && let Some(s) = started_at {
        let wait = match (queued_secs, started_secs) {
            (Some(q), Some(st)) if st >= q => Some((st - q) as u64),
            _ => None,
        };
        out.push(started_event(&ctx, s, wait));
    }

    // --- log-derived events, ordered by fit.log line number
    let base = started_secs.or(queued_secs).unwrap_or(0);
    let mut cum: u64 = 0;
    let mut cur: Option<PhaseCursor> = None;
    let mut pending: Option<Pending> = None;
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut first_error: Option<(Option<String>, String, Option<String>)> = None;
    let mut settings_done = false;

    let qual = |counts: &mut BTreeMap<String, usize>, kind: &str, id: &str| -> String {
        let n = counts.entry(format!("{kind}:{id}")).or_insert(0);
        *n += 1;
        if *n == 1 {
            id.to_string()
        } else {
            format!("{id}:{n}")
        }
    };

    macro_rules! finish_phase {
        ($p:expr, $elapsed:expr) => {{
            let p: Pending = $p;
            let elapsed: Option<u64> = $elapsed;
            if let Some(e) = elapsed {
                cum += e;
            }
            let ts = format_utc(base + cum as i64);
            let q = qual(&mut counts, "phase_finished", &p.id);
            let msg = match elapsed {
                Some(e) => format!("{} finished in {}", p.id, fmt_duration(e)),
                None => format!("{} finished", p.id),
            };
            out.push(ctx.vm(
                "phase_finished",
                Some(&q),
                ts.clone(),
                "info",
                msg,
                json!({
                    "phase": p.id,
                    "elapsed_secs": elapsed,
                    "peak_memory": p.peak,
                    "ts_estimated": true,
                }),
            ));
            if p.id == "map" && !settings_done {
                settings_done = true;
                if let Some(ev) = settings_event(&ctx, snap, ts) {
                    out.push(ev);
                }
            }
        }};
    }

    for (_, text) in &snap.log_lines {
        let t = text.trim();
        // Opt-in batch markers printed by a `--cmd` job (`APDT_ITEM name=<n> state=...`).
        if let Some(marker) = crate::quartus_registry::parse_item_marker(t) {
            let ts = format_utc(base + cum as i64);
            match marker {
                crate::quartus_registry::ItemMarker::Total(_) => {}
                crate::quartus_registry::ItemMarker::Started(name) => {
                    let q = qual(&mut counts, "item_started", &name);
                    out.push(ctx.vm(
                        "item_started",
                        Some(&q),
                        ts,
                        "info",
                        format!("item {name} started"),
                        json!({"item": name, "exit_code": Value::Null, "ts_estimated": true}),
                    ));
                }
                crate::quartus_registry::ItemMarker::Finished { name, exit } => {
                    let q = qual(&mut counts, "item_finished", &name);
                    let bad = exit.is_some_and(|c| c != 0);
                    let msg = match exit {
                        Some(c) if c != 0 => format!("item {name} failed (exit {c})"),
                        _ => format!("item {name} finished"),
                    };
                    out.push(ctx.vm(
                        "item_finished",
                        Some(&q),
                        ts,
                        if bad { "warn" } else { "info" },
                        msg,
                        json!({"item": name, "exit_code": exit, "ts_estimated": true}),
                    ));
                }
            }
            continue;
        }
        if let Some(idx) = t.find("Running Quartus Prime ") {
            let part = t[idx + "Running Quartus Prime ".len()..].trim();
            if let Some((id, _)) = canonical_phase_for_name(part) {
                if let Some(p) = pending.take() {
                    finish_phase!(p, None);
                }
                let start = base + cum as i64;
                let q = qual(&mut counts, "phase_started", id);
                out.push(ctx.vm(
                    "phase_started",
                    Some(&q),
                    format_utc(start),
                    "info",
                    format!("{id} started"),
                    json!({"phase": id, "ts_estimated": true}),
                ));
                cur = Some(PhaseCursor {
                    id: id.to_string(),
                    start,
                });
            }
        } else if let Some(idx) = t.find("was successful") {
            if let Some((id, _)) = canonical_phase_for_name(&t[..idx]) {
                if let Some(p) = pending.take() {
                    finish_phase!(p, None);
                }
                pending = Some(Pending {
                    id: id.to_string(),
                    peak: None,
                });
            }
        } else if t.contains("was unsuccessful") {
            if let Some(p) = pending.take() {
                finish_phase!(p, None);
            }
        } else if let Some(idx) = t.find("Peak virtual memory:") {
            if let Some(p) = pending.as_mut() {
                let v = t[idx + "Peak virtual memory:".len()..].trim();
                if !v.is_empty() {
                    p.peak = Some(v.to_string());
                }
            }
        } else if let Some(idx) = t.find("Elapsed time:") {
            if let Some(p) = pending.take() {
                let e = parse_hms(&t[idx + "Elapsed time:".len()..]);
                finish_phase!(p, e);
            }
        } else if first_error.is_none()
            && let Some((eid, msg)) = parse_error_line(t)
        {
            let msg = truncate_chars(&msg, MAX_ERROR_MESSAGE_CHARS);
            let phase = cur.as_ref().map(|c| c.id.clone());
            let ts = format_utc(cur.as_ref().map_or(base + cum as i64, |c| c.start));
            let shown = match &eid {
                Some(id) => format!("Error ({id}): {msg}"),
                None => format!("Error: {msg}"),
            };
            out.push(ctx.vm(
                "error_seen",
                None,
                ts,
                "error",
                truncate_chars(&shown, MAX_ERROR_MESSAGE_CHARS + 20),
                json!({"error_id": eid, "message": msg, "phase": phase}),
            ));
            first_error = Some((eid, msg, phase));
        }
    }
    if terminal && let Some(p) = pending.take() {
        finish_phase!(p, None);
    }

    // --- terminal event
    if terminal {
        let exit_code = job.exit_code;
        let finished_ts = snap
            .record
            .iter()
            .rev()
            .find(|r| r.get("kind").and_then(Value::as_str) == Some("finished"))
            .and_then(|r| r.get("ts").and_then(Value::as_str))
            .or(finished_at)
            .map(str::to_string)
            .or_else(|| out.iter().map(|e| e.ts.clone()).max())
            .unwrap_or_default();
        let duration = match (started_secs, parse_utc_secs(&finished_ts)) {
            (Some(a), Some(b)) if b >= a => Some((b - a) as u64),
            _ => None,
        };
        let phase_at_end = cur.as_ref().map(|c| c.id.clone());
        let first_msg = first_error.as_ref().map(|(_, m, _)| m.clone());
        let mut msg = match (state, duration) {
            ("succeeded", Some(d)) => format!("succeeded in {}", fmt_duration(d)),
            ("succeeded", None) => "succeeded".to_string(),
            (s, Some(d)) => format!("{s} after {}", fmt_duration(d)),
            (s, None) => s.to_string(),
        };
        if let Some(c) = exit_code
            && state != "succeeded"
        {
            msg.push_str(&format!(" (exit {c})"));
        }
        if state != "succeeded"
            && let Some(p) = &phase_at_end
        {
            msg.push_str(&format!(" during {p}"));
        }
        if state == "failed"
            && let Some(m) = &first_msg
        {
            msg.push_str(&format!(": {}", truncate_chars(m, 120)));
        }
        let severity = match state {
            "succeeded" => "info",
            "canceled" => "warn",
            _ => "error",
        };
        out.push(ctx.vm(
            state,
            None,
            finished_ts,
            severity,
            msg,
            json!({
                "exit_code": exit_code,
                "duration_secs": duration,
                "phase_at_end": phase_at_end,
                "first_error": first_msg,
                "fail_reason": nz(snap.meta_get("FAIL_REASON")),
            }),
        ));
    }

    for (i, e) in out.iter_mut().enumerate() {
        e.seq = i as u64 + 1;
    }
    out
}

fn started_event(ctx: &Ctx, ts: &str, queue_wait: Option<u64>) -> Event {
    let msg = match queue_wait {
        Some(w) if w >= 60 => format!("started after {} in queue", fmt_duration(w)),
        _ => "started".to_string(),
    };
    ctx.vm(
        "started",
        None,
        ts.to_string(),
        "info",
        msg,
        json!({"started_at": ts, "queue_wait_secs": queue_wait}),
    )
}

// ------------------------------------------------------------------ poll result

/// Watcher inputs taken from one snapshot (additive part of the `events` tool result).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Signals {
    pub vm_now: Option<i64>,
    pub log_size: Option<u64>,
    pub log_age_secs: Option<u64>,
    pub quartus_cpu: Option<f64>,
    pub waiting_on: Option<Value>,
    pub external_procs: Vec<Value>,
    pub lock_holder: Option<String>,
}

impl Signals {
    pub fn to_json(&self) -> Value {
        json!({
            "vm_now": self.vm_now,
            "log_size": self.log_size,
            "log_age_secs": self.log_age_secs,
            "quartus_cpu_percent": self.quartus_cpu,
            "waiting_on": self.waiting_on,
            "external_procs": self.external_procs,
            "lock_holder": self.lock_holder,
        })
    }
    pub fn from_json(v: &Value) -> Self {
        Self {
            vm_now: v.get("vm_now").and_then(Value::as_i64),
            log_size: v.get("log_size").and_then(Value::as_u64),
            log_age_secs: v.get("log_age_secs").and_then(Value::as_u64),
            quartus_cpu: v.get("quartus_cpu_percent").and_then(Value::as_f64),
            waiting_on: v.get("waiting_on").filter(|w| !w.is_null()).cloned(),
            external_procs: v
                .get("external_procs")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            lock_holder: v
                .get("lock_holder")
                .and_then(Value::as_str)
                .map(str::to_string),
        }
    }
}

/// Result of one `events` call (also the MCP tool result).
#[derive(Debug, Clone)]
pub struct EventsPoll {
    pub job: Value,
    pub state: String,
    /// Events with `seq > after`.
    pub events: Vec<Event>,
    /// Highest `seq` in the *whole* derived list (pass it back as `after`).
    pub next_after: u64,
    pub terminal: bool,
    pub signals: Signals,
    /// Same payload shape as `pocket_quartus_fit_status` for this job.
    pub status: Value,
}

impl EventsPoll {
    pub fn from_snapshot(snap: &JobSnapshot, after: u64) -> Self {
        let all = derive_events(snap);
        let next_after = all.last().map_or(0, |e| e.seq);
        let events: Vec<Event> = all.into_iter().filter(|e| e.seq > after).collect();
        let job = snap
            .status
            .job
            .as_ref()
            .and_then(|j| serde_json::to_value(j).ok())
            .unwrap_or(Value::Null);
        let signals = Signals {
            vm_now: snap.vm_now,
            log_size: snap.log_size,
            log_age_secs: snap.log_age_secs,
            quartus_cpu: snap.quartus_cpu,
            waiting_on: snap.waiting.as_ref().map(WaitingOn::to_json),
            external_procs: snap.external.iter().map(ExternalProc::to_json).collect(),
            lock_holder: snap.status.lock_holder.clone(),
        };
        let status = serde_json::to_value(&snap.status).unwrap_or(Value::Null);
        Self {
            job,
            state: snap.state().to_string(),
            events,
            next_after,
            terminal: is_terminal_state(snap.state()),
            signals,
            status,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "job": self.job,
            "events": self.events.iter().map(Event::to_json).collect::<Vec<_>>(),
            "next_after": self.next_after,
            "terminal": self.terminal,
            "signals": self.signals.to_json(),
            "status": self.status,
        })
    }

    pub fn from_json(v: &Value) -> Result<Self, TauError> {
        let job = v.get("job").cloned().unwrap_or(Value::Null);
        let state = job
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let events = v
            .get("events")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Event::from_json).collect())
            .unwrap_or_default();
        Ok(Self {
            job,
            state,
            events,
            next_after: v.get("next_after").and_then(Value::as_u64).unwrap_or(0),
            terminal: v.get("terminal").and_then(Value::as_bool).unwrap_or(false),
            signals: v.get("signals").map(Signals::from_json).unwrap_or_default(),
            status: v.get("status").cloned().unwrap_or(Value::Null),
        })
    }
}

/// `pocket_quartus_fit_events`: one snapshot, or a bounded long-poll (`wait_secs`, 0-55) that
/// returns as soon as an event with `seq > after` exists, the job is terminal, or time is up.
pub fn poll_events<T: SshTransport, C: WaitClock>(
    source: &SnapshotSource<'_, T>,
    clock: &C,
    job_id: &str,
    after: u64,
    wait_secs: u64,
) -> Result<EventsPoll, TauError> {
    let wait = Duration::from_secs(wait_secs.min(MAX_EVENTS_WAIT_SECS));
    let started = clock.elapsed();
    loop {
        let snap = source.snapshot(job_id, 20)?;
        let poll = EventsPoll::from_snapshot(&snap, after);
        let spent = clock.elapsed().saturating_sub(started);
        if !poll.events.is_empty() || poll.terminal || spent >= wait {
            return Ok(poll);
        }
        let step = Duration::from_secs(EVENTS_LONG_POLL_STEP_SECS).min(wait - spent);
        clock.sleep(step);
    }
}

/// Validates `--after` / `--wait-secs` style input for `events`.
pub fn check_wait_secs(wait_secs: u64) -> Result<u64, TauError> {
    if wait_secs > MAX_EVENTS_WAIT_SECS {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("wait_secs must be 0-{MAX_EVENTS_WAIT_SECS} (got {wait_secs})."),
        ));
    }
    Ok(wait_secs)
}

/// Convenience used by the MCP tool.
#[allow(clippy::too_many_arguments)]
pub fn events_tool<T: SshTransport>(
    transport: &T,
    cfg_dir: &Path,
    host: Option<&str>,
    port: Option<u16>,
    identity_file: Option<&str>,
    job_id: &str,
    after: u64,
    wait_secs: u64,
) -> Result<Value, TauError> {
    let wait_secs = check_wait_secs(wait_secs)?;
    let source = SnapshotSource::new(transport, cfg_dir, host, port, identity_file)?;
    let clock = SystemClock::new();
    let poll = poll_events(&source, &clock, job_id, after, wait_secs)?;
    Ok(poll.to_json())
}

// ------------------------------------------------------------------ until

/// `--until` condition.
#[derive(Debug, Clone, PartialEq)]
pub struct Until {
    kinds: BTreeSet<String>,
    phases: BTreeSet<String>,
    any: bool,
}

impl Until {
    pub fn terminal() -> Self {
        Self::parse("terminal").expect("static")
    }

    pub fn parse(spec: &str) -> Result<Self, String> {
        let mut u = Until {
            kinds: BTreeSet::new(),
            phases: BTreeSet::new(),
            any: false,
        };
        let add = |kinds: &[&str], u: &mut Until| {
            for k in kinds {
                u.kinds.insert((*k).to_string());
            }
        };
        for raw in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            match raw {
                "any" => u.any = true,
                "terminal" => add(&["succeeded", "failed", "canceled", "lost"], &mut u),
                "error" => add(&["error_seen", "failed", "lost"], &mut u),
                "problem" => add(
                    &[
                        "error_seen",
                        "failed",
                        "lost",
                        "queue_long",
                        "stalled",
                        "vm_unreachable",
                        "settings_mismatch",
                    ],
                    &mut u,
                ),
                "started" => add(&["started"], &mut u),
                other => {
                    if let Some(p) = other.strip_prefix("phase:") {
                        if !matches!(p, "map" | "fit" | "asm" | "sta") {
                            return Err(format!(
                                "unknown phase '{p}' in --until (expected map, fit, asm or sta)"
                            ));
                        }
                        u.phases.insert(p.to_string());
                    } else if ALL_KINDS.contains(&other) {
                        u.kinds.insert(other.to_string());
                    } else {
                        return Err(format!(
                            "unknown --until value '{other}' (expected terminal, error, problem, started, phase:<name>, any or an event kind)"
                        ));
                    }
                }
            }
        }
        if !u.any && u.kinds.is_empty() && u.phases.is_empty() {
            return Err("--until needs at least one kind or group".into());
        }
        Ok(u)
    }

    pub fn matches(&self, e: &Event) -> bool {
        if self.any || self.kinds.contains(&e.kind) {
            return true;
        }
        e.kind == "phase_finished"
            && e.data
                .get("phase")
                .and_then(Value::as_str)
                .is_some_and(|p| self.phases.contains(p))
    }
}

// ------------------------------------------------------------------ watcher

/// Thresholds for the watcher-only kinds.
#[derive(Debug, Clone, Copy)]
pub struct WatcherCfg {
    pub queue_alert_secs: u64,
    pub stall_secs: u64,
}

impl Default for WatcherCfg {
    fn default() -> Self {
        Self {
            queue_alert_secs: DEFAULT_QUEUE_ALERT_MINS * 60,
            stall_secs: DEFAULT_STALL_MINS * 60,
        }
    }
}

/// Clock with wall time (for `since` stamps).
pub trait WatchClock: WaitClock {
    fn now_unix(&self) -> i64;
}

impl WatchClock for SystemClock {
    fn now_unix(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64)
    }
}

/// Per-job state for watcher-side kinds.
#[derive(Debug)]
pub struct JobWatcher {
    count: u64,
    down_since: Option<i64>,
    announced_down: bool,
    queue_long_fired: bool,
    last_log_size: Option<u64>,
    last_progress: Option<i64>,
    stall_fired: bool,
    ext_reported: BTreeSet<u64>,
}

impl Default for JobWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl JobWatcher {
    pub fn new() -> Self {
        Self {
            count: 0,
            down_since: None,
            announced_down: false,
            queue_long_fired: false,
            last_log_size: None,
            last_progress: None,
            stall_fired: false,
            ext_reported: BTreeSet::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn event(
        &mut self,
        poll: &EventsPoll,
        job_id: &str,
        kind: &str,
        severity: &str,
        msg: String,
        data: Value,
        now: i64,
    ) -> Event {
        self.count += 1;
        let g = |k: &str| poll.job.get(k).and_then(Value::as_str).map(str::to_string);
        Event {
            id: format!("{job_id}:{kind}:w{}", self.count),
            seq: 0,
            vm_seq: None,
            ts: format_utc(now),
            job_id: job_id.to_string(),
            label: g("label"),
            project: g("project_name"),
            agent: g("agent"),
            kind: kind.to_string(),
            severity: severity.to_string(),
            terminal: false,
            source: "watcher".into(),
            msg,
            data,
        }
    }

    /// Records a failed poll (transient transport error).
    pub fn on_transport_error(
        &mut self,
        job_id: &str,
        error: &str,
        now_unix: i64,
        ctx_job: &Value,
    ) -> Vec<Event> {
        if self.announced_down {
            return Vec::new();
        }
        self.announced_down = true;
        self.down_since = Some(now_unix);
        let poll = shell_poll(ctx_job);
        let since = format_utc(now_unix);
        vec![self.event(
            &poll,
            job_id,
            "vm_unreachable",
            "warn",
            format!("VM unreachable ({error}); retrying"),
            json!({"since": since, "error": error}),
            now_unix,
        )]
    }

    /// Feeds one successful poll; returns watcher-side events.
    pub fn on_poll(&mut self, cfg: &WatcherCfg, poll: &EventsPoll, now_unix: i64) -> Vec<Event> {
        let job_id = poll
            .job
            .get("job_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let mut out = Vec::new();
        if self.announced_down {
            let since = self.down_since.unwrap_or(now_unix);
            out.push(self.event(
                poll,
                &job_id,
                "vm_reachable",
                "info",
                format!(
                    "VM reachable again after {}",
                    fmt_duration((now_unix - since).max(0) as u64)
                ),
                json!({"since": format_utc(since), "down_secs": (now_unix - since).max(0)}),
                now_unix,
            ));
            self.announced_down = false;
            self.down_since = None;
        }
        let vm_now = poll.signals.vm_now.unwrap_or(now_unix);
        match poll.state.as_str() {
            "queued" => {
                let queued_at = poll
                    .job
                    .get("queued_at")
                    .and_then(Value::as_str)
                    .and_then(parse_utc_secs);
                if let Some(q) = queued_at {
                    let queued_secs = (vm_now - q).max(0) as u64;
                    if !self.queue_long_fired && queued_secs >= cfg.queue_alert_secs {
                        self.queue_long_fired = true;
                        out.push(self.event(
                            poll,
                            &job_id,
                            "queue_long",
                            "warn",
                            format!(
                                "queued for {} ({})",
                                fmt_duration(queued_secs),
                                describe_signal_waiting(&poll.signals)
                            ),
                            json!({
                                "queued_secs": queued_secs,
                                "waiting_on": poll.signals.waiting_on,
                            }),
                            now_unix,
                        ));
                    }
                }
            }
            "running" => {
                self.observe_running(cfg, poll, &job_id, vm_now, now_unix, &mut out);
            }
            _ => {}
        }
        out
    }

    fn observe_running(
        &mut self,
        cfg: &WatcherCfg,
        poll: &EventsPoll,
        job_id: &str,
        vm_now: i64,
        now_unix: i64,
        out: &mut Vec<Event>,
    ) {
        // external quartus processes that appeared while this job runs
        let new_ext: Vec<Value> = poll
            .signals
            .external_procs
            .iter()
            .filter(|p| {
                p.get("pid")
                    .and_then(Value::as_u64)
                    .is_some_and(|pid| self.ext_reported.insert(pid))
            })
            .cloned()
            .collect();
        if !new_ext.is_empty() {
            let names: Vec<&str> = new_ext
                .iter()
                .filter_map(|p| p.get("name").and_then(Value::as_str))
                .collect();
            let msg = format!(
                "external quartus process while running: {}",
                names.join(", ")
            );
            out.push(self.event(
                poll,
                job_id,
                "external_quartus",
                "warn",
                msg,
                json!({"procs": new_ext}),
                now_unix,
            ));
        }
        // progress = log growth or quartus CPU
        let size = poll.signals.log_size;
        let grew = match (self.last_log_size, size) {
            (Some(a), Some(b)) => b != a,
            _ => false,
        };
        let busy = poll
            .signals
            .quartus_cpu
            .is_some_and(|c| c >= CPU_PROGRESS_PERCENT);
        if self.last_progress.is_none() {
            let idle = if busy {
                0
            } else {
                poll.signals.log_age_secs.unwrap_or(0) as i64
            };
            self.last_progress = Some(vm_now - idle);
        }
        // A job the owner paused is frozen on purpose, so it is never reported as stalled.
        let paused = poll.job.get("paused").and_then(Value::as_bool) == Some(true);
        if grew || busy || paused {
            self.last_progress = Some(vm_now);
            self.stall_fired = false;
        }
        self.last_log_size = size.or(self.last_log_size);
        let since = self.last_progress.unwrap_or(vm_now);
        let idle_secs = (vm_now - since).max(0) as u64;
        if !self.stall_fired && cfg.stall_secs > 0 && idle_secs >= cfg.stall_secs {
            self.stall_fired = true;
            out.push(self.event(
                poll,
                job_id,
                "stalled",
                "warn",
                format!(
                    "no fit.log growth and no quartus CPU for {}",
                    fmt_duration(idle_secs)
                ),
                json!({
                    "last_log_line_age_secs": idle_secs,
                    "cpu_percent": poll.signals.quartus_cpu,
                    // What the rule saw, so a suspicious stall can be traced from the event alone.
                    "log_size": poll.signals.log_size,
                    "stall_after_secs": cfg.stall_secs,
                    "cpu_threshold_percent": CPU_PROGRESS_PERCENT,
                }),
                now_unix,
            ));
        }
    }
}

/// Flattens a Quartus report summary (and optional baseline comparison) into the `results` event's
/// `summary` object plus a one-line message: ALM, registers, M10K, DSP, worst setup slack with its
/// corner and clock, worst hold, Fmax per clock (the slowest corner's value), and deltas vs a baseline.
pub fn shape_results(report: &Value, compare: Option<&Value>) -> (Value, String) {
    let u = |p: &str| report.pointer(p).and_then(Value::as_u64);
    let f = |p: &str| report.pointer(p).and_then(Value::as_f64);
    let st = |p: &str| {
        report
            .pointer(p)
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let used_total = |k: &str| {
        json!({
            "used": u(&format!("/resources/{k}_used")),
            "total": u(&format!("/resources/{k}_total")),
            "percent": f(&format!("/resources/{k}_percent")),
        })
    };
    // Per clock: the lowest Fmax across corners (the one that limits the design).
    let mut fmax: Vec<Value> = Vec::new();
    for c in report
        .pointer("/timing/corners")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let corner = c.get("corner").cloned().unwrap_or(Value::Null);
        for m in c
            .get("fmax_clocks")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let clock = m.get("clock").and_then(Value::as_str).unwrap_or_default();
            let v = m.get("fmax_mhz").and_then(Value::as_f64);
            let Some(v) = v else { continue };
            let entry = json!({
                "clock": clock,
                "fmax_mhz": v,
                "restricted_fmax_mhz": m.get("restricted_fmax_mhz").cloned().unwrap_or(Value::Null),
                "corner": corner,
            });
            match fmax.iter_mut().find(|e| e["clock"] == clock) {
                Some(e) => {
                    if v < e["fmax_mhz"].as_f64().unwrap_or(f64::MAX) {
                        *e = entry;
                    }
                }
                None => fmax.push(entry),
            }
        }
    }
    let mut summary = json!({
        "device": st("/resources/device"),
        "alms": used_total("alms"),
        "registers": { "used": u("/resources/registers_used") },
        "m10k": used_total("m10k"),
        "dsp": used_total("dsp"),
        "timing_met": report.pointer("/timing/timing_met").cloned().unwrap_or(Value::Null),
        "setup": {
            "slack_ns": f("/timing/worst_setup_slack_ns"),
            "corner": st("/timing/worst_setup_corner"),
            "clock": st("/timing/worst_setup_clock"),
        },
        "hold": {
            "slack_ns": f("/timing/worst_hold_slack_ns"),
            "corner": st("/timing/worst_hold_corner"),
            "clock": st("/timing/worst_hold_clock"),
        },
        "fmax": fmax,
    });
    if let Some(c) = compare {
        let d = |p: &str| c.pointer(p).and_then(Value::as_i64);
        let n = |p: &str| c.pointer(p).and_then(Value::as_f64);
        summary["delta_vs_baseline"] = json!({
            "alms": d("/resources/alms/delta"),
            "registers": d("/resources/registers/delta"),
            "m10k": d("/resources/m10k/delta"),
            "dsp": d("/resources/dsp/delta"),
            "setup_ns": n("/timing/worst_setup/delta_ns"),
            "hold_ns": n("/timing/worst_hold/delta_ns"),
        });
    }
    let mut msg = String::from("results");
    let sgn = |v: i64| format!("{v:+}");
    let delta = |k: &str| {
        summary
            .pointer(&format!("/delta_vs_baseline/{k}"))
            .and_then(Value::as_i64)
            .map(|v| format!(" ({})", sgn(v)))
            .unwrap_or_default()
    };
    if let Some(v) = summary.pointer("/alms/used").and_then(Value::as_u64) {
        msg.push_str(&format!(" · ALM {v}{}", delta("alms")));
    }
    if let Some(v) = summary.pointer("/registers/used").and_then(Value::as_u64) {
        msg.push_str(&format!(" · regs {v}{}", delta("registers")));
    }
    if let Some(v) = summary.pointer("/m10k/used").and_then(Value::as_u64) {
        msg.push_str(&format!(" · M10K {v}{}", delta("m10k")));
    }
    if let Some(v) = summary.pointer("/dsp/used").and_then(Value::as_u64) {
        msg.push_str(&format!(" · DSP {v}{}", delta("dsp")));
    }
    if let Some(v) = summary.pointer("/setup/slack_ns").and_then(Value::as_f64) {
        let corner = summary
            .pointer("/setup/corner")
            .and_then(Value::as_str)
            .map(|c| format!(" @ {c}"))
            .unwrap_or_default();
        msg.push_str(&format!(" · setup {v:.3}ns{corner}"));
    }
    if let Some(v) = summary.pointer("/hold/slack_ns").and_then(Value::as_f64) {
        msg.push_str(&format!(" · hold {v:.3}ns"));
    }
    if let Some(e) = summary["fmax"].as_array().and_then(|a| a.first())
        && let (Some(c), Some(v)) = (e["clock"].as_str(), e["fmax_mhz"].as_f64())
    {
        msg.push_str(&format!(" · Fmax {v:.1}MHz ({c})"));
    }
    (summary, msg)
}

/// Builds a watcher-sourced event (`pulled`, `results`, ...) for a job. The id is
/// `<job>:<kind>` (these kinds occur once per job); no stable-id guarantee for watcher events.
pub fn watcher_event(
    job: &Value,
    job_id: &str,
    kind: &str,
    severity: &str,
    msg: String,
    data: Value,
) -> Event {
    let g = |k: &str| job.get(k).and_then(Value::as_str).map(str::to_string);
    let now = SystemClock::new().now_unix();
    Event {
        id: format!("{job_id}:{kind}"),
        seq: 0,
        vm_seq: None,
        ts: format_utc(now),
        job_id: job_id.to_string(),
        label: g("label"),
        project: g("project_name"),
        agent: g("agent"),
        kind: kind.to_string(),
        severity: severity.to_string(),
        terminal: false,
        source: "watcher".into(),
        msg,
        data,
    }
}

fn describe_signal_waiting(s: &Signals) -> String {
    match &s.waiting_on {
        Some(w) => {
            let g = |k: &str| w.get(k).and_then(Value::as_str).unwrap_or("");
            let ext = w
                .get("external_procs")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            describe_waiting(
                g("holder_job_id"),
                g("holder_label"),
                g("holder_agent"),
                ext,
            )
        }
        None => "no blocker recorded".to_string(),
    }
}

fn shell_poll(job: &Value) -> EventsPoll {
    EventsPoll {
        job: job.clone(),
        state: String::new(),
        events: Vec::new(),
        next_after: 0,
        terminal: false,
        signals: Signals::default(),
        status: Value::Null,
    }
}

// ------------------------------------------------------------------ watch loop

#[derive(Debug, Clone)]
pub struct WatchConfig {
    pub poll: Duration,
    /// `None` = no limit.
    pub timeout: Option<Duration>,
    pub max_unreachable: Duration,
    pub watcher: WatcherCfg,
    pub until: Until,
    /// Exit when the first job matches / is terminal instead of waiting for all.
    pub any: bool,
}

impl WatchConfig {
    pub fn new(
        poll_secs: u64,
        timeout_secs: u64,
        max_unreachable_secs: u64,
        until: Until,
        any: bool,
    ) -> Self {
        Self {
            poll: Duration::from_secs(poll_secs.max(1)),
            timeout: (timeout_secs > 0).then(|| Duration::from_secs(timeout_secs)),
            max_unreachable: Duration::from_secs(max_unreachable_secs),
            watcher: WatcherCfg::default(),
            until,
            any,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum WatchEnd {
    /// The `--until` condition matched this event.
    Matched(Box<Event>),
    /// Every watched job is terminal and nothing matched.
    AllTerminal,
    Timeout,
    Unreachable {
        job_id: String,
        down_secs: u64,
        last_error: String,
    },
    NotFound {
        job_id: String,
        error: TauError,
    },
    Error(TauError),
}

#[derive(Debug, Clone)]
pub struct JobFinal {
    pub job_id: String,
    pub state: String,
    pub last_status: Value,
    pub last_job: Value,
}

#[derive(Debug, Clone)]
pub struct WatchResult {
    pub end: WatchEnd,
    pub exit_code: i32,
    pub jobs: Vec<JobFinal>,
    /// Every event emitted, in order (including watcher kinds and pull hook events).
    pub events: Vec<Event>,
}

/// Called once per job that turns `succeeded`/`failed`: pulls and returns events
/// (`pulled`, `results`) plus whether the pull succeeded.
pub type TerminalHook<'a> = dyn FnMut(&str, &str, &Value) -> (Vec<Event>, bool) + 'a;

fn code_rank(code: i32) -> u8 {
    match code {
        EXIT_JOB_LOST => 4,
        EXIT_JOB_FAILED => 3,
        EXIT_JOB_CANCELED => 2,
        EXIT_OK => 1,
        _ => 0,
    }
}

/// "Worst" terminal outcome (lost > failed > canceled > succeeded).
pub fn worst_exit_code(codes: impl IntoIterator<Item = i32>) -> i32 {
    codes
        .into_iter()
        .max_by_key(|c| code_rank(*c))
        .unwrap_or(EXIT_OK)
}

struct JobRun {
    id: String,
    watcher: JobWatcher,
    last_vm_seq: u64,
    emitted: u64,
    state: Option<String>,
    terminal: bool,
    last_ok: Duration,
    failures: u32,
    last_status: Value,
    last_job: Value,
}

/// Watches `job_ids` until the `until` condition matches, every job is terminal, the timeout
/// elapses, the VM stays unreachable too long, or a non-transient error occurs.
///
/// `poll(job_id)` performs one `events` round trip with `after = 0`; the loop de-duplicates by
/// the derived `seq`, so reconnecting never produces duplicate ids. `emit` sees every event in
/// order (the CLI prints all of them in `--stream` mode and only the match otherwise).
pub fn watch_jobs<C: WatchClock>(
    clock: &C,
    cfg: &WatchConfig,
    job_ids: &[String],
    poll: &mut dyn FnMut(&str) -> Result<EventsPoll, TauError>,
    emit: &mut dyn FnMut(&Event),
    mut hook: Option<&mut TerminalHook<'_>>,
) -> WatchResult {
    let mut runs: Vec<JobRun> = job_ids
        .iter()
        .map(|id| JobRun {
            id: id.clone(),
            watcher: JobWatcher::new(),
            last_vm_seq: 0,
            emitted: 0,
            state: None,
            terminal: false,
            last_ok: clock.elapsed(),
            failures: 0,
            last_status: Value::Null,
            last_job: json!({"job_id": id}),
        })
        .collect();
    let mut all_events: Vec<Event> = Vec::new();
    let mut hook_failed = false;

    macro_rules! finish {
        ($end:expr, $code:expr) => {{
            let jobs = runs
                .iter()
                .map(|r| JobFinal {
                    job_id: r.id.clone(),
                    state: r.state.clone().unwrap_or_else(|| "unknown".into()),
                    last_status: r.last_status.clone(),
                    last_job: r.last_job.clone(),
                })
                .collect();
            let mut code: i32 = $code;
            if code == EXIT_OK && hook_failed {
                code = EXIT_OTHER;
            }
            return WatchResult {
                end: $end,
                exit_code: code,
                jobs,
                events: all_events,
            };
        }};
    }

    loop {
        let mut any_failing = false;
        for i in 0..runs.len() {
            if runs[i].terminal {
                continue;
            }
            let id = runs[i].id.clone();
            match poll(&id) {
                Ok(p) => {
                    let now = clock.elapsed();
                    let wall = clock.now_unix();
                    let r = &mut runs[i];
                    r.failures = 0;
                    r.last_ok = now;
                    r.state = Some(p.state.clone());
                    r.last_status = p.status.clone();
                    r.last_job = p.job.clone();
                    let mut batch: Vec<Event> = Vec::new();
                    batch.extend(r.watcher.on_poll(&cfg.watcher, &p, wall));
                    // vm events first (record order), watcher events after them
                    let (mut ordered, watcher_events): (Vec<Event>, Vec<Event>) =
                        (Vec::new(), batch);
                    let prev = r.last_vm_seq;
                    for e in p.events.iter().filter(|e| e.seq > prev) {
                        r.last_vm_seq = r.last_vm_seq.max(e.seq);
                        ordered.push(e.clone());
                    }
                    // vm_reachable must precede everything else from this poll
                    let (reach, rest): (Vec<Event>, Vec<Event>) = watcher_events
                        .into_iter()
                        .partition(|e| e.kind == "vm_reachable");
                    let mut seq_events: Vec<Event> = Vec::new();
                    seq_events.extend(reach);
                    seq_events.extend(ordered);
                    seq_events.extend(rest);
                    for mut e in seq_events {
                        let r = &mut runs[i];
                        r.emitted += 1;
                        if e.source == "vm" && e.seq != r.emitted {
                            e.vm_seq = Some(e.seq);
                        }
                        e.seq = r.emitted;
                        if e.terminal {
                            r.terminal = true;
                        }
                        emit(&e);
                        all_events.push(e.clone());
                        let terminal_state = e.terminal.then(|| e.kind.clone());
                        if let (Some(state), Some(h)) = (terminal_state.as_deref(), hook.as_mut())
                            && matches!(state, "succeeded" | "failed")
                        {
                            let (evs, ok) =
                                h(&runs[i].id.clone(), state, &runs[i].last_status.clone());
                            if !ok && state == "succeeded" {
                                hook_failed = true;
                            }
                            for mut he in evs {
                                let r = &mut runs[i];
                                r.emitted += 1;
                                he.seq = r.emitted;
                                emit(&he);
                                all_events.push(he);
                            }
                        }
                        if cfg.until.matches(&e) {
                            let all_terminal = runs.iter().all(|r| r.terminal);
                            if !e.terminal || cfg.any || all_terminal {
                                let code = if e.terminal {
                                    if cfg.any {
                                        exit_code_for_state(&e.kind)
                                    } else {
                                        worst_exit_code(
                                            runs.iter()
                                                .filter_map(|r| r.state.as_deref())
                                                .map(exit_code_for_state),
                                        )
                                    }
                                } else {
                                    EXIT_OK
                                };
                                finish!(WatchEnd::Matched(Box::new(e)), code);
                            }
                        }
                    }
                }
                Err(err) => {
                    let msg = one_line(&err.message, 200);
                    if err.code == ErrorCode::NotFound
                        && err.message.to_ascii_lowercase().contains("not found")
                    {
                        finish!(
                            WatchEnd::NotFound {
                                job_id: id,
                                error: err
                            },
                            EXIT_NOT_FOUND
                        );
                    }
                    if !is_transient_transport_error(&err) {
                        finish!(WatchEnd::Error(err), EXIT_OTHER);
                    }
                    any_failing = true;
                    let now = clock.elapsed();
                    let wall = clock.now_unix();
                    let r = &mut runs[i];
                    r.failures = r.failures.saturating_add(1);
                    let down_for = now.saturating_sub(r.last_ok);
                    let down_events =
                        r.watcher
                            .on_transport_error(&id, &msg, wall, &r.last_job.clone());
                    for mut e in down_events {
                        let r = &mut runs[i];
                        r.emitted += 1;
                        e.seq = r.emitted;
                        emit(&e);
                        let hit = cfg.until.matches(&e);
                        all_events.push(e.clone());
                        if hit {
                            finish!(WatchEnd::Matched(Box::new(e)), EXIT_OK);
                        }
                    }
                    if down_for >= cfg.max_unreachable {
                        finish!(
                            WatchEnd::Unreachable {
                                job_id: id,
                                down_secs: down_for.as_secs(),
                                last_error: msg,
                            },
                            EXIT_UNREACHABLE
                        );
                    }
                }
            }
        }
        if runs.iter().all(|r| r.terminal) {
            let code = worst_exit_code(
                runs.iter()
                    .filter_map(|r| r.state.as_deref())
                    .map(exit_code_for_state),
            );
            finish!(WatchEnd::AllTerminal, code);
        }
        let now = clock.elapsed();
        if cfg.timeout.is_some_and(|t| now >= t) {
            finish!(WatchEnd::Timeout, EXIT_TIMEOUT);
        }
        let failures = runs.iter().map(|r| r.failures).max().unwrap_or(0);
        let mut d = if any_failing {
            quartus_wait::backoff(cfg.poll, failures)
        } else {
            cfg.poll
        };
        if let Some(t) = cfg.timeout {
            d = d.min(t.saturating_sub(clock.elapsed()));
        }
        if !d.is_zero() {
            clock.sleep(d);
        }
    }
}
