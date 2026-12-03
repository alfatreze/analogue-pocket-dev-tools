//! Opt-in desktop notifications for Quartus VM jobs.
//!
//! A background thread (independent of the Quartus view being open) polls the
//! VM once a minute with the same saved SSH settings the view uses, but only
//! while the user has enabled "Notify about Quartus jobs" (off by default).
//! Decision rules live in `apdt_core::quartus_notice`; this file only does the
//! I/O: poll, record terminal jobs in the local registry, show notifications.
//!
//! Limitations (desktop notification plugin): there is no reliable click
//! callback, so the clicked job is handed to the UI via `quartus-focus-job` and
//! `quartus_notify_take_focus` (the UI also checks when the window regains
//! focus), and permission cannot be read back on desktop.

use crate::{read_prefs, write_prefs};
use apdt_core::{
    TauError,
    quartus_fit::{self, FitStatusInput, SystemSshTransport},
    quartus_notice::{Notice, NoticeState},
    quartus_registry, quartus_widget,
};
use serde::Serialize;
use std::{collections::BTreeSet, sync::Mutex, thread, time::Duration};
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;

const POLL_INTERVAL: Duration = Duration::from_secs(60);
const SCOPE_MINE: &str = "mine";
const SCOPE_ALL: &str = "all";

static STATE: Mutex<Option<NoticeState>> = Mutex::new(None);
static PENDING_FOCUS: Mutex<Option<String>> = Mutex::new(None);
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);

#[derive(Serialize)]
pub struct NotifySettings {
    pub enabled: bool,
    /// `mine` (jobs started from this Mac, via the registry) or `all` (every job on the VM).
    pub scope: String,
    pub poll_secs: u64,
    pub last_error: Option<String>,
}

fn settings(app: &AppHandle) -> NotifySettings {
    let p = read_prefs(app).unwrap_or_default();
    NotifySettings {
        enabled: p.quartus_notify,
        scope: normalize_scope(&p.quartus_notify_scope),
        poll_secs: POLL_INTERVAL.as_secs(),
        last_error: LAST_ERROR.lock().ok().and_then(|g| g.clone()),
    }
}

fn normalize_scope(s: &str) -> String {
    if s == SCOPE_ALL {
        SCOPE_ALL
    } else {
        SCOPE_MINE
    }
    .to_string()
}

fn show(app: &AppHandle, n: &Notice) {
    if app
        .notification()
        .builder()
        .title(&n.title)
        .body(&n.body)
        .show()
        .is_err()
    {
        return;
    }
    if let Some(id) = &n.job_id {
        if let Ok(mut g) = PENDING_FOCUS.lock() {
            *g = Some(id.clone());
        }
        let _ = app.emit_to("main", "quartus-job-notified", id.clone());
    }
}

/// The widget snapshot only exists on macOS (the widget is a macOS extension).
const WIDGET_SUPPORTED: bool = cfg!(target_os = "macos");

fn tick(app: &AppHandle) {
    let prefs = read_prefs(app).unwrap_or_default();
    let notify_on = prefs.quartus_notify;
    let widget_on = prefs.quartus_widget && WIDGET_SUPPORTED;
    if !notify_on && let Ok(mut g) = STATE.lock() {
        *g = None; // re-enabling re-seeds silently
    }
    if !notify_on && !widget_on {
        return;
    }
    let cfg_dir = quartus_fit::resolve_default_config_dir();
    // No saved VM host: nothing to poll (not an outage).
    if quartus_fit::read_vm_config(&cfg_dir).map_or(true, |c| c.host.is_none()) {
        return;
    }
    let now = quartus_registry::now_secs();
    let input = FitStatusInput {
        limit: Some(100),
        ..FitStatusInput::default()
    };
    let result = quartus_fit::check_status(&SystemSshTransport, &cfg_dir, &input);
    match &result {
        Ok(res) => {
            if let Ok(mut g) = LAST_ERROR.lock() {
                *g = None;
            }
            if widget_on {
                let snap = quartus_widget::build_snapshot(&cfg_dir, res, now);
                let _ = quartus_widget::write_snapshot(&cfg_dir, &snap);
            }
        }
        Err(e) => {
            let line = e.message.lines().next().unwrap_or("").to_string();
            if let Ok(mut g) = LAST_ERROR.lock() {
                *g = Some(line.clone());
            }
            if widget_on {
                let snap = quartus_widget::unreachable_snapshot(&line, now);
                let _ = quartus_widget::write_snapshot(&cfg_dir, &snap);
            }
        }
    }
    if !notify_on {
        if let Ok(res) = &result {
            quartus_registry::record_status(&cfg_dir, res);
        }
        return;
    }
    let Ok(mut guard) = STATE.lock() else { return };
    let state = guard.get_or_insert_with(NoticeState::default);
    match result {
        Ok(res) => {
            let merged = quartus_registry::merged_jobs(&cfg_dir);
            let pending: BTreeSet<String> = merged
                .iter()
                .filter(|e| !quartus_registry::is_terminal(&e.state))
                .map(|e| e.job_id.clone())
                .collect();
            let scope_ids: Option<BTreeSet<String>> =
                (normalize_scope(&prefs.quartus_notify_scope) == SCOPE_MINE)
                    .then(|| merged.iter().map(|e| e.job_id.clone()).collect());
            let notices = state.evaluate(&res, &pending, scope_ids.as_ref(), now);
            // Record after evaluating so `pending` still saw the pre-terminal state.
            quartus_registry::record_status(&cfg_dir, &res);
            drop(guard);
            for n in &notices {
                show(app, n);
            }
        }
        Err(e) => {
            let line = e.message.lines().next().unwrap_or("").to_string();
            let notice = state.on_failure(&line, now);
            drop(guard);
            if let Some(n) = notice {
                show(app, &n);
            }
        }
    }
}

pub(crate) fn start(app: AppHandle) {
    thread::spawn(move || {
        loop {
            thread::sleep(POLL_INTERVAL);
            tick(&app);
        }
    });
}

#[tauri::command(async)]
pub fn quartus_notify_settings_get(app: AppHandle) -> NotifySettings {
    settings(&app)
}

#[tauri::command(async)]
pub fn quartus_notify_settings_set(
    app: AppHandle,
    enabled: bool,
    scope: String,
) -> Result<NotifySettings, TauError> {
    let mut prefs = read_prefs(&app).unwrap_or_default();
    prefs.quartus_notify = enabled;
    prefs.quartus_notify_scope = normalize_scope(&scope);
    write_prefs(&app, &prefs)?;
    if enabled {
        // Prompt for permission at the moment the user opts in.
        let _ = app.notification().request_permission();
    } else if let Ok(mut g) = STATE.lock() {
        *g = None;
    }
    Ok(settings(&app))
}

/// Permission state as the plugin reports it: `granted`, `denied` or `prompt`.
/// Desktop platforms cannot always tell, so treat `granted` as "not known to be denied".
#[tauri::command(async)]
pub fn quartus_notify_permission(app: AppHandle) -> String {
    match app.notification().permission_state() {
        Ok(tauri_plugin_notification::PermissionState::Granted) => "granted",
        Ok(tauri_plugin_notification::PermissionState::Denied) => "denied",
        _ => "prompt",
    }
    .to_string()
}

/// The job of the most recent notification, once (for opening it in the Quartus view).
#[tauri::command(async)]
pub fn quartus_notify_take_focus() -> Option<String> {
    PENDING_FOCUS.lock().ok().and_then(|mut g| g.take())
}

#[derive(Serialize)]
pub struct WidgetSettings {
    /// False off macOS: the widget is a macOS extension.
    pub available: bool,
    pub enabled: bool,
    /// Where the snapshot is written (shown in Settings).
    pub snapshot_path: String,
}

fn widget_settings(app: &AppHandle) -> WidgetSettings {
    let p = read_prefs(app).unwrap_or_default();
    WidgetSettings {
        available: WIDGET_SUPPORTED,
        enabled: p.quartus_widget && WIDGET_SUPPORTED,
        snapshot_path: quartus_widget::snapshot_path(&quartus_fit::resolve_default_config_dir())
            .to_string_lossy()
            .into_owned(),
    }
}

#[tauri::command(async)]
pub fn quartus_widget_settings_get(app: AppHandle) -> WidgetSettings {
    widget_settings(&app)
}

#[tauri::command(async)]
pub fn quartus_widget_settings_set(
    app: AppHandle,
    enabled: bool,
) -> Result<WidgetSettings, TauError> {
    let mut prefs = read_prefs(&app).unwrap_or_default();
    prefs.quartus_widget = enabled && WIDGET_SUPPORTED;
    write_prefs(&app, &prefs)?;
    if enabled && WIDGET_SUPPORTED {
        // Fill the snapshot right away instead of waiting for the next poll.
        let handle = app.clone();
        thread::spawn(move || tick(&handle));
    } else {
        quartus_widget::remove_snapshot(&quartus_fit::resolve_default_config_dir());
    }
    Ok(widget_settings(&app))
}
