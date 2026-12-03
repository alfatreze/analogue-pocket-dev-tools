//! Pure decision logic for the desktop app's opt-in Quartus job notifications.
//!
//! The app's background poller feeds each list-mode status snapshot into
//! [`NoticeState::evaluate`], which returns the notifications to show. Keeping
//! it free of I/O makes the rules testable without a VM or a notification
//! plugin. Phases never notify; only terminal states, the first error, a long
//! queue wait and a long VM outage do.

use crate::{
    quartus_fit::{FitJobSummary, FitStatusResult},
    quartus_registry::{format_utc, is_terminal, parse_utc_secs},
};
use std::collections::{BTreeMap, BTreeSet};

/// Queued longer than this raises one `queue_long` notice.
pub const QUEUE_LONG_SECS: i64 = 60 * 60;
/// VM unreachable longer than this raises one `vm_unreachable` notice.
pub const UNREACHABLE_NOTIFY_SECS: i64 = 10 * 60;
const MAX_ERROR_CHARS: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// `terminal` | `error_seen` | `queue_long` | `vm_unreachable`.
    pub kind: &'static str,
    pub job_id: Option<String>,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Default)]
pub struct NoticeState {
    seen: BTreeMap<String, String>,
    errors_notified: BTreeSet<String>,
    queue_notified: BTreeSet<String>,
    unreachable_since: Option<i64>,
    unreachable_notified: bool,
}

/// `1h07m` / `18m` / `42s`.
pub fn short_duration(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    if h > 0 {
        format!("{h}h{m:02}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{s}s")
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let t: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{t}…")
    }
}

/// First `Error (<id>): ...` / `Error: ...` line, as `(id, message)`.
pub fn first_error(lines: &[String]) -> Option<(Option<String>, String)> {
    for l in lines {
        let t = l.trim_start();
        if let Some(rest) = t.strip_prefix("Error (")
            && let Some((id, msg)) = rest.split_once("):")
            && id.bytes().all(|b| b.is_ascii_digit())
            && !id.is_empty()
        {
            return Some((Some(id.to_string()), truncate(msg.trim(), MAX_ERROR_CHARS)));
        }
        if let Some(msg) = t.strip_prefix("Error:") {
            return Some((None, truncate(msg.trim(), MAX_ERROR_CHARS)));
        }
    }
    None
}

fn job_duration(j: &FitJobSummary) -> Option<u64> {
    let s = parse_utc_secs(j.started_at.as_deref()?)?;
    let f = parse_utc_secs(j.finished_at.as_deref()?)?;
    (f >= s).then(|| (f - s) as u64)
}

fn label_of(j: &FitJobSummary) -> String {
    j.label.clone().unwrap_or_else(|| j.job_id.clone())
}

fn terminal_notice(j: &FitJobSummary, first_err: Option<&(Option<String>, String)>) -> Notice {
    let title = match (j.state.as_str(), job_duration(j)) {
        (st, Some(d)) => format!("Fit {} {st} in {}", label_of(j), short_duration(d)),
        (st, None) => format!("Fit {} {st}", label_of(j)),
    };
    let mut parts: Vec<String> = Vec::new();
    if let Some(p) = &j.project_name {
        parts.push(p.clone());
    }
    if let Some(b) = &j.git_branch {
        parts.push(b.clone());
    }
    if let Some(c) = j.exit_code {
        parts.push(format!("exit {c}"));
    }
    let mut body = parts.join(" · ");
    if j.state == "failed"
        && let Some((id, msg)) = first_err
    {
        let tag = id
            .as_deref()
            .map(|i| format!("Error {i}: "))
            .unwrap_or_default();
        body = format!("{body}\n{tag}{msg}").trim().to_string();
    }
    Notice {
        kind: "terminal",
        job_id: Some(j.job_id.clone()),
        title,
        body,
    }
}

impl NoticeState {
    /// `pending_ids`: jobs the registry recorded as started but not yet terminal
    /// (so a job that ended while the app was closed still notifies once).
    /// `scope_ids`: `Some(ids)` restricts to jobs started from this Mac.
    pub fn evaluate(
        &mut self,
        res: &FitStatusResult,
        pending_ids: &BTreeSet<String>,
        scope_ids: Option<&BTreeSet<String>>,
        now: i64,
    ) -> Vec<Notice> {
        // Any success clears an outage.
        self.unreachable_since = None;
        self.unreachable_notified = false;

        let mut out = Vec::new();
        for j in &res.recent_jobs {
            if scope_ids.is_some_and(|s| !s.contains(&j.job_id)) {
                continue;
            }
            let prev = self.seen.get(&j.job_id).cloned();
            let was_active = prev.as_deref().is_some_and(|p| !is_terminal(p));
            if is_terminal(&j.state) {
                let seen_terminal = prev.as_deref().is_some_and(is_terminal);
                if !seen_terminal && (was_active || pending_ids.contains(&j.job_id)) {
                    let err = res
                        .active_fits
                        .iter()
                        .find(|a| a.job_id.as_deref() == Some(&j.job_id))
                        .and_then(|a| first_error(&a.log_tail));
                    out.push(terminal_notice(j, err.as_ref()));
                }
            } else if j.state == "queued" {
                let waited = j
                    .queued_at
                    .as_deref()
                    .and_then(parse_utc_secs)
                    .map(|q| now - q);
                if waited.is_some_and(|w| w >= QUEUE_LONG_SECS)
                    && self.queue_notified.insert(j.job_id.clone())
                {
                    out.push(Notice {
                        kind: "queue_long",
                        job_id: Some(j.job_id.clone()),
                        title: format!("Fit {} still queued", label_of(j)),
                        body: format!(
                            "Waiting {} on the VM{}",
                            short_duration(waited.unwrap_or(0).max(0) as u64),
                            res.lock_holder
                                .as_deref()
                                .map(|h| format!(" · holder: {}", truncate(h, 80)))
                                .unwrap_or_default()
                        ),
                    });
                }
            } else if j.state == "running"
                && let Some(a) = res
                    .active_fits
                    .iter()
                    .find(|a| a.job_id.as_deref() == Some(&j.job_id))
                && let Some((id, msg)) = first_error(&a.log_tail)
                && self.errors_notified.insert(j.job_id.clone())
            {
                out.push(Notice {
                    kind: "error_seen",
                    job_id: Some(j.job_id.clone()),
                    title: format!(
                        "Fit {}: error{}",
                        label_of(j),
                        id.as_deref().map(|i| format!(" {i}")).unwrap_or_default()
                    ),
                    body: msg,
                });
            }
            self.seen.insert(j.job_id.clone(), j.state.clone());
        }
        out
    }

    /// Call when a poll failed. Returns one notice once the outage exceeds 10 min.
    pub fn on_failure(&mut self, err_line: &str, now: i64) -> Option<Notice> {
        let since = *self.unreachable_since.get_or_insert(now);
        if now - since >= UNREACHABLE_NOTIFY_SECS && !self.unreachable_notified {
            self.unreachable_notified = true;
            let first_line = err_line.lines().next().unwrap_or("").trim();
            return Some(Notice {
                kind: "vm_unreachable",
                job_id: None,
                title: "Quartus VM unreachable".into(),
                body: format!(
                    "Since {} · {}",
                    format_utc(since),
                    truncate(first_line, 120)
                ),
            });
        }
        None
    }
}
