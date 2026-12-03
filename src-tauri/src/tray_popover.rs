//! Menu-bar (tray) popover: a small frameless window anchored under the tray
//! icon showing Quartus VM usage, MCP server state and update notices.
//!
//! The window loads the regular UI bundle with `?view=tray`; the UI polls the
//! existing `quartus_vm_status` / `mcp_server_status` / `app_update_status`
//! commands only while the popover is visible (or when the user opted into
//! background polling).

use crate::{mcp_cmds, read_prefs, restore_main_window, write_prefs};
use apdt_core::{ErrorCode, TauError};
use serde::Serialize;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU32, Ordering},
};
use std::time::{Duration, Instant};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Rect, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

pub(crate) const POPOVER_LABEL: &str = "tray";
const POPOVER_WIDTH: f64 = 360.0;
const POPOVER_HEIGHT: f64 = 520.0;
/// A click on the tray icon blurs (and hides) the popover first; ignore the
/// click that follows so it does not immediately reopen.
const REOPEN_GUARD: Duration = Duration::from_millis(250);

static VISIBLE: AtomicBool = AtomicBool::new(false);
/// Last content-fitted popover height in logical points (0 = use the default).
static FIT_HEIGHT: AtomicU32 = AtomicU32::new(0);
const MIN_HEIGHT: f64 = 140.0;

fn current_height() -> f64 {
    match FIT_HEIGHT.load(Ordering::Relaxed) {
        0 => POPOVER_HEIGHT,
        h => f64::from(h).clamp(MIN_HEIGHT, POPOVER_HEIGHT),
    }
}
static LAST_HIDDEN: Mutex<Option<Instant>> = Mutex::new(None);

fn io_err(e: impl ToString) -> TauError {
    TauError {
        code: ErrorCode::Io,
        message: e.to_string(),
    }
}

fn popover(app: &AppHandle) -> Result<WebviewWindow, TauError> {
    if let Some(win) = app.get_webview_window(POPOVER_LABEL) {
        return Ok(win);
    }
    let win = WebviewWindowBuilder::new(
        app,
        POPOVER_LABEL,
        WebviewUrl::App("index.html?view=tray".into()),
    )
    .title("Analogue Pocket Dev Tools")
    .inner_size(POPOVER_WIDTH, POPOVER_HEIGHT)
    .resizable(false)
    .decorations(false)
    .transparent(true)
    .shadow(true)
    .effects(tauri::utils::config::WindowEffectsConfig {
        effects: vec![tauri::utils::WindowEffect::Popover],
        state: Some(tauri::utils::WindowEffectState::Active),
        radius: Some(14.0),
        interactive: false,
        color: None,
    })
    .always_on_top(true)
    .skip_taskbar(true)
    .visible(false)
    .focused(false)
    .maximizable(false)
    .minimizable(false)
    .accept_first_mouse(true)
    .build()
    .map_err(io_err)?;
    let handle = app.clone();
    win.on_window_event(move |ev| {
        if let tauri::WindowEvent::Focused(false) = ev {
            hide(&handle);
        }
    });
    Ok(win)
}

/// Create the (hidden) popover window up front so the first click is instant.
pub(crate) fn prepare(app: &AppHandle) {
    let _ = popover(app);
}

pub(crate) fn hide(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(POPOVER_LABEL) {
        let _ = win.hide();
    }
    if VISIBLE.swap(false, Ordering::AcqRel) {
        if let Ok(mut g) = LAST_HIDDEN.lock() {
            *g = Some(Instant::now());
        }
        let _ = app.emit_to(POPOVER_LABEL, "tray-popover-visible", false);
    }
}

fn place_under_tray(win: &WebviewWindow, rect: &Rect) {
    // Everything is computed in logical points on the display that holds the tray icon, using that
    // display's own scale. The hidden window's scale/size can belong to a different display (from the
    // last time it was shown), which made the popover land somewhere new on every toggle.
    let anchor = rect.position.to_physical::<f64>(1.0);
    let anchor_size = rect.size.to_physical::<f64>(1.0);
    let monitors = win.available_monitors().unwrap_or_default();
    let contains = |m: &tauri::Monitor| {
        let (p, s) = (m.position(), m.size());
        anchor.x >= f64::from(p.x)
            && anchor.x <= f64::from(p.x) + f64::from(s.width)
            && anchor.y >= f64::from(p.y)
            && anchor.y <= f64::from(p.y) + f64::from(s.height)
    };
    let mon = monitors
        .iter()
        .find(|m| contains(m))
        .cloned()
        .or_else(|| win.primary_monitor().ok().flatten());
    let scale = mon.as_ref().map_or(1.0, tauri::Monitor::scale_factor);
    let (ax, ay) = (anchor.x / scale, anchor.y / scale);
    let (aw, ah) = (anchor_size.width / scale, anchor_size.height / scale);
    let (w, h) = (POPOVER_WIDTH, current_height());
    let mut x = ax + aw / 2.0 - w / 2.0;
    let mut y = ay + ah + 6.0;
    if let Some(mon) = &mon {
        let (mp, ms) = (mon.position(), mon.size());
        let (left, top) = (f64::from(mp.x) / scale, f64::from(mp.y) / scale);
        let (right, bottom) = (
            left + f64::from(ms.width) / scale,
            top + f64::from(ms.height) / scale,
        );
        // Tray in the lower half (Windows/Linux taskbars): open upwards.
        if ay > top + (bottom - top) / 2.0 {
            y = ay - h - 6.0;
        }
        x = x.clamp(left + 8.0, (right - w - 8.0).max(left));
        y = y.clamp(top, (bottom - h).max(top));
    }
    let _ = win.set_size(LogicalSize::new(w, h));
    let _ = win.set_position(LogicalPosition::new(x.round(), y.round()));
}

/// Toggle the popover anchored at the tray icon `rect`.
pub(crate) fn toggle(app: &AppHandle, rect: &Rect) {
    if VISIBLE.load(Ordering::Acquire) {
        hide(app);
        return;
    }
    if LAST_HIDDEN
        .lock()
        .ok()
        .and_then(|g| *g)
        .is_some_and(|t| t.elapsed() < REOPEN_GUARD)
    {
        return;
    }
    let Ok(win) = popover(app) else { return };
    place_under_tray(&win, rect);
    let _ = win.show();
    let _ = win.set_focus();
    VISIBLE.store(true, Ordering::Release);
    let _ = app.emit_to(POPOVER_LABEL, "tray-popover-visible", true);
}

#[derive(Serialize)]
pub struct TraySettings {
    pub background_poll: bool,
}

#[tauri::command(async)]
pub fn tray_popover_settings_get(app: AppHandle) -> TraySettings {
    TraySettings {
        background_poll: read_prefs(&app)
            .map(|p| p.tray_background_poll)
            .unwrap_or(false),
    }
}

#[tauri::command(async)]
pub fn tray_popover_set_background_poll(
    app: AppHandle,
    enabled: bool,
) -> Result<TraySettings, TauError> {
    let mut prefs = read_prefs(&app).unwrap_or_default();
    prefs.tray_background_poll = enabled;
    write_prefs(&app, &prefs)?;
    Ok(TraySettings {
        background_poll: enabled,
    })
}

/// Start/stop the MCP server with the same port/LAN prefs the MCP view uses.
#[tauri::command(async)]
pub fn tray_mcp_set_running(
    app: AppHandle,
    enabled: bool,
) -> Result<mcp_cmds::McpStatusDto, TauError> {
    let status = if enabled {
        let prefs = read_prefs(&app).unwrap_or_default();
        let port = if prefs.mcp_port == 0 {
            apdt_core::mcp_http::DEFAULT_PORT
        } else {
            prefs.mcp_port
        };
        mcp_cmds::start_internal(&app, port, prefs.mcp_expose_lan)?
    } else {
        mcp_cmds::stop_internal(&app);
        mcp_cmds::mcp_server_status(app.clone())
    };
    let _ = app.emit_to("main", "mcp-state-changed", status.running);
    Ok(status)
}

/// Bring the main window forward, optionally on a given page.
#[tauri::command(async)]
pub fn tray_open_main(app: AppHandle, page: Option<String>) {
    hide(&app);
    restore_main_window(&app);
    if let Some(page) = page {
        let _ = app.emit_to("main", "tray-navigate", page);
    }
}

/// The popover's content height (logical px): shrink the window to fit, up to the default maximum
/// (the page scrolls beyond that), so a short list leaves no empty gap.
#[tauri::command(async)]
pub fn tray_popover_fit(app: AppHandle, height: f64) {
    if !height.is_finite() {
        return;
    }
    let h = height.ceil().clamp(MIN_HEIGHT, POPOVER_HEIGHT);
    FIT_HEIGHT.store(h as u32, Ordering::Relaxed);
    if let Some(win) = app.get_webview_window(POPOVER_LABEL) {
        let _ = win.set_size(LogicalSize::new(POPOVER_WIDTH, h));
    }
}

#[tauri::command(async)]
pub fn tray_popover_hide(app: AppHandle) {
    hide(&app);
}

/// Draw (or clear, when `used` is `None`) the cores-in-use badge on the tray icon.
#[tauri::command(async)]
pub fn tray_set_cores(app: AppHandle, used: Option<u32>, total: u32) -> Result<(), TauError> {
    // Dock icon badge (colored like the tray pill): count of cores in use (cleared when idle or unknown).
    #[cfg(target_os = "macos")]
    if let Some(main) = app.get_webview_window("main") {
        // Drop the stock (always red) badge; the redrawn icon below replaces it.
        let _ = main.set_badge_label(None::<String>);
    }
    crate::dock_badge::set(&app, used.filter(|u| *u > 0), total);
    let Some(tray) = app.tray_by_id(crate::TRAY_ID) else {
        return Ok(());
    };
    let base =
        tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png")).map_err(io_err)?;
    match used {
        Some(u) => {
            let rgba = crate::tray_badge::render(
                base.rgba(),
                base.width() as usize,
                base.height() as usize,
                u,
                total,
            );
            let img = tauri::image::Image::new_owned(rgba, base.width(), base.height());
            tray.set_icon(Some(img)).map_err(io_err)?;
        }
        None => {
            tray.set_icon_templated(Some(base)).map_err(io_err)?;
        }
    }
    Ok(())
}
