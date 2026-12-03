//! Transport-resilient waiting for detached Quartus fit jobs.
//!
//! The loop is generic over a status poller and an injectable clock so the
//! behaviour (SSH-blip retry, timeouts, exit-code mapping, quiet progress
//! events) is testable without a VM and without real sleeps.
//!
//! Hard rule: a transport failure is **never** reported as a job outcome.

use crate::{ErrorCode, TauError};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

/// Job succeeded (or a watch condition was met).
pub const EXIT_OK: i32 = 0;
/// Any other error.
pub const EXIT_OTHER: i32 = 1;
/// Usage / invalid arguments.
pub const EXIT_USAGE: i32 = 2;
/// Job failed (nonzero Quartus/command exit).
pub const EXIT_JOB_FAILED: i32 = 10;
/// Job canceled.
pub const EXIT_JOB_CANCELED: i32 = 11;
/// Job lost (no exit code, wrapper gone).
pub const EXIT_JOB_LOST: i32 = 12;
/// `--timeout-secs` elapsed while the job was still queued/running.
pub const EXIT_TIMEOUT: i32 = 20;
/// VM unreachable for longer than `--max-unreachable-secs`.
pub const EXIT_UNREACHABLE: i32 = 30;
/// Job not found.
pub const EXIT_NOT_FOUND: i32 = 40;

/// Default `--timeout-secs` for `wait`/`run` (24 h; `0` = no limit).
pub const DEFAULT_TIMEOUT_SECS: u64 = 86_400;
/// Default `--max-unreachable-secs`.
pub const DEFAULT_MAX_UNREACHABLE_SECS: u64 = 1_800;
/// Cap for the exponential back-off while the VM is unreachable.
pub const BACKOFF_CAP_SECS: u64 = 300;

pub fn is_terminal_state(state: &str) -> bool {
    matches!(state, "succeeded" | "failed" | "lost" | "canceled")
}

/// Maps a terminal job state to its documented exit code (`1` for non-terminal).
pub fn exit_code_for_state(state: &str) -> i32 {
    match state {
        "succeeded" => EXIT_OK,
        "failed" => EXIT_JOB_FAILED,
        "canceled" => EXIT_JOB_CANCELED,
        "lost" => EXIT_JOB_LOST,
        _ => EXIT_OTHER,
    }
}

/// True when `err` looks like an SSH/rsync/scp transport problem that is worth
/// retrying (the VM or the network is momentarily unavailable). Job-not-found,
/// invalid input and permission problems are **not** transient.
pub fn is_transient_transport_error(err: &TauError) -> bool {
    if err.code != ErrorCode::Io {
        return false;
    }
    let m = err.message.to_ascii_lowercase();
    const NEEDLES: &[&str] = &[
        "(exit 255)",
        "timeout, server",
        "not responding",
        "connection timed out",
        "operation timed out",
        "connection refused",
        "connection reset",
        "connection closed",
        "broken pipe",
        "no route to host",
        "network is unreachable",
        "kex_exchange_identification",
        "rsync error: error in rsync protocol data stream",
        "rsync error: unexplained error",
        "rsync error: timeout",
        "rsync: connection unexpectedly closed",
        "lost connection",
    ];
    NEEDLES.iter().any(|n| m.contains(n))
}

/// Monotonic clock + sleeper (injectable for tests).
pub trait WaitClock {
    fn elapsed(&self) -> Duration;
    fn sleep(&self, d: Duration);
}

/// Real clock.
pub struct SystemClock {
    start: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl WaitClock for SystemClock {
    fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }
    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

#[derive(Debug, Clone, Copy)]
pub struct WaitOptions {
    pub poll: Duration,
    /// `None` = no limit.
    pub timeout: Option<Duration>,
    pub max_unreachable: Duration,
}

impl WaitOptions {
    pub fn from_secs(poll_secs: u64, timeout_secs: u64, max_unreachable_secs: u64) -> Self {
        Self {
            poll: Duration::from_secs(poll_secs.max(1)),
            timeout: (timeout_secs > 0).then(|| Duration::from_secs(timeout_secs)),
            max_unreachable: Duration::from_secs(max_unreachable_secs),
        }
    }
}

/// Quiet progress notifications (one per change, never one per poll).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitEvent {
    /// First observed state, or a state change.
    State { from: Option<String>, to: String },
    /// A flow phase finished (`map`, `fit`, `asm`, `sta`), with its elapsed time if known.
    PhaseDone {
        phase: String,
        elapsed_secs: Option<u64>,
    },
    /// First failed poll after a successful one.
    Unreachable { error: String },
    /// First successful poll after an outage.
    Reachable { down_secs: u64 },
}

impl WaitEvent {
    /// One human line for text mode.
    pub fn line(&self, job_id: &str) -> String {
        match self {
            WaitEvent::State { from: None, to } => format!("{job_id}: {to}"),
            WaitEvent::State {
                from: Some(from),
                to,
            } => format!("{job_id}: {from} -> {to}"),
            WaitEvent::PhaseDone {
                phase,
                elapsed_secs: Some(s),
            } => format!("{job_id}: {phase} done {}", fmt_duration(*s)),
            WaitEvent::PhaseDone {
                phase,
                elapsed_secs: None,
            } => format!("{job_id}: {phase} done"),
            WaitEvent::Unreachable { error } => {
                format!("{job_id}: VM unreachable ({error}); retrying")
            }
            WaitEvent::Reachable { down_secs } => {
                format!(
                    "{job_id}: VM reachable again after {}",
                    fmt_duration(*down_secs)
                )
            }
        }
    }
}

/// `1108` -> `18m28s`, `4020` -> `1h07m`.
pub fn fmt_duration(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}h{m:02}m")
    } else if m > 0 {
        format!("{m}m{s:02}s")
    } else {
        format!("{s}s")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum WaitOutcome {
    /// The job reached a terminal state; `status` is the last status payload.
    Terminal { state: String, status: Value },
    /// `--timeout-secs` elapsed while the job was still queued/running.
    Timeout { last_state: String },
    /// The VM stayed unreachable for longer than `--max-unreachable-secs`.
    Unreachable {
        down_secs: u64,
        last_error: String,
        last_state: String,
    },
    /// The job does not exist on the VM.
    NotFound(TauError),
    /// Any other (non-transient) error: invalid input, permission, …
    Error(TauError),
}

impl WaitOutcome {
    pub fn exit_code(&self) -> i32 {
        match self {
            WaitOutcome::Terminal { state, .. } => exit_code_for_state(state),
            WaitOutcome::Timeout { .. } => EXIT_TIMEOUT,
            WaitOutcome::Unreachable { .. } => EXIT_UNREACHABLE,
            WaitOutcome::NotFound(_) => EXIT_NOT_FOUND,
            WaitOutcome::Error(_) => EXIT_OTHER,
        }
    }
}

fn is_job_not_found(err: &TauError) -> bool {
    err.code == ErrorCode::NotFound && err.message.to_ascii_lowercase().contains("not found")
}

/// One line, bounded, for events and error objects.
pub fn one_line(msg: &str, max: usize) -> String {
    let first = msg
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if first.chars().count() <= max {
        first.to_string()
    } else {
        let cut: String = first.chars().take(max).collect();
        format!("{cut}…")
    }
}

pub(crate) fn backoff(poll: Duration, failures: u32) -> Duration {
    let cap = Duration::from_secs(BACKOFF_CAP_SECS);
    let mult = 1u32.checked_shl(failures.min(16)).unwrap_or(u32::MAX);
    poll.saturating_mul(mult).min(cap.max(poll))
}

fn sleep_clipped<C: WaitClock>(clock: &C, opts: &WaitOptions, d: Duration) {
    let d = match opts.timeout {
        Some(t) => d.min(t.saturating_sub(clock.elapsed())),
        None => d,
    };
    if !d.is_zero() {
        clock.sleep(d);
    }
}

const PHASES: &[(&str, &str)] = &[
    ("Analysis & Synthesis", "map"),
    ("Fitter", "fit"),
    ("Assembler", "asm"),
    ("Timing Analyzer", "sta"),
];

fn parse_hms(raw: &str) -> Option<u64> {
    let mut it = raw.trim().split(':');
    let h: u64 = it.next()?.trim().parse().ok()?;
    let m: u64 = it.next()?.trim().parse().ok()?;
    let s: u64 = it.next()?.trim().parse().ok()?;
    Some(h * 3600 + m * 60 + s)
}

/// Phases whose `... was successful` line is visible in `log_tail`, with the
/// closest preceding `Elapsed time:` value when present.
fn finished_phases(status: &Value) -> Vec<(String, Option<u64>)> {
    let Some(tail) = status.get("log_tail").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut last_elapsed: Option<u64> = None;
    for line in tail.iter().filter_map(Value::as_str) {
        if let Some(idx) = line.find("Elapsed time:") {
            last_elapsed = parse_hms(&line[idx + "Elapsed time:".len()..]);
        }
        if line.contains("was successful") {
            for (needle, id) in PHASES {
                if line.contains(&format!("Quartus Prime {needle} was successful")) {
                    out.push(((*id).to_string(), last_elapsed));
                }
            }
        }
    }
    out
}

/// Polls `poll` until the job is terminal, the timeout elapses, the VM stays
/// unreachable too long, or a non-transient error occurs.
pub fn wait_for_job<C, P, N>(
    clock: &C,
    opts: &WaitOptions,
    mut poll: P,
    mut notify: N,
) -> WaitOutcome
where
    C: WaitClock,
    P: FnMut() -> Result<Value, TauError>,
    N: FnMut(WaitEvent),
{
    let mut last_ok = clock.elapsed();
    let mut down = false;
    let mut failures: u32 = 0;
    let mut last_state: Option<String> = None;
    let mut announced_phases: BTreeSet<String> = BTreeSet::new();
    loop {
        match poll() {
            Ok(status) => {
                let now = clock.elapsed();
                if down {
                    notify(WaitEvent::Reachable {
                        down_secs: now.saturating_sub(last_ok).as_secs(),
                    });
                    down = false;
                }
                failures = 0;
                last_ok = now;
                let state = status
                    .pointer("/job/state")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_string();
                if last_state.as_deref() != Some(state.as_str()) {
                    notify(WaitEvent::State {
                        from: last_state.clone(),
                        to: state.clone(),
                    });
                    last_state = Some(state.clone());
                }
                for (phase, elapsed_secs) in finished_phases(&status) {
                    if announced_phases.insert(phase.clone()) {
                        notify(WaitEvent::PhaseDone {
                            phase,
                            elapsed_secs,
                        });
                    }
                }
                if is_terminal_state(&state) {
                    return WaitOutcome::Terminal { state, status };
                }
                if opts.timeout.is_some_and(|t| clock.elapsed() >= t) {
                    return WaitOutcome::Timeout { last_state: state };
                }
                sleep_clipped(clock, opts, opts.poll);
            }
            Err(err) => {
                if is_job_not_found(&err) {
                    return WaitOutcome::NotFound(err);
                }
                if !is_transient_transport_error(&err) {
                    return WaitOutcome::Error(err);
                }
                let now = clock.elapsed();
                let msg = one_line(&err.message, 200);
                if !down {
                    down = true;
                    notify(WaitEvent::Unreachable { error: msg.clone() });
                }
                let down_for = now.saturating_sub(last_ok);
                let state_str = last_state.clone().unwrap_or_else(|| "unknown".into());
                if down_for >= opts.max_unreachable {
                    return WaitOutcome::Unreachable {
                        down_secs: down_for.as_secs(),
                        last_error: msg,
                        last_state: state_str,
                    };
                }
                if opts.timeout.is_some_and(|t| now >= t) {
                    return WaitOutcome::Timeout {
                        last_state: state_str,
                    };
                }
                failures = failures.saturating_add(1);
                sleep_clipped(clock, opts, backoff(opts.poll, failures));
            }
        }
    }
}

/// Why [`retry_transient`] gave up.
#[derive(Debug, Clone, PartialEq)]
pub enum RetryFailure {
    Unreachable { down_secs: u64, last_error: String },
    Error(TauError),
}

/// Runs `op`, retrying transient transport errors with the same back-off and
/// `max_unreachable` budget as [`wait_for_job`] (used for the post-wait pull).
pub fn retry_transient<C, T, F, N>(
    clock: &C,
    opts: &WaitOptions,
    mut op: F,
    mut notify: N,
) -> Result<T, RetryFailure>
where
    C: WaitClock,
    F: FnMut() -> Result<T, TauError>,
    N: FnMut(WaitEvent),
{
    let first_try = clock.elapsed();
    let mut down = false;
    let mut failures: u32 = 0;
    loop {
        match op() {
            Ok(v) => {
                if down {
                    notify(WaitEvent::Reachable {
                        down_secs: clock.elapsed().saturating_sub(first_try).as_secs(),
                    });
                }
                return Ok(v);
            }
            Err(err) => {
                if !is_transient_transport_error(&err) {
                    return Err(RetryFailure::Error(err));
                }
                let msg = one_line(&err.message, 200);
                if !down {
                    down = true;
                    notify(WaitEvent::Unreachable { error: msg.clone() });
                }
                let down_for = clock.elapsed().saturating_sub(first_try);
                if down_for >= opts.max_unreachable {
                    return Err(RetryFailure::Unreachable {
                        down_secs: down_for.as_secs(),
                        last_error: msg,
                    });
                }
                failures = failures.saturating_add(1);
                clock.sleep(backoff(opts.poll, failures));
            }
        }
    }
}
