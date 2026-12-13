#![allow(clippy::too_many_arguments)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod builder_cmds;
mod builds_cmds;
mod check_cmds;
mod cli_sync_cmds;
mod device;
mod diag_cmds;
mod dock_badge;
mod github_cmds;
mod image_convert_cmds;
mod mcp_cmds;
mod package_editor_cmds;
mod quartus_notify;
mod results_cmds;
mod role_cmds;
mod skill_cmds;
mod tray_badge;
mod tray_popover;
mod update_cmds;

use apdt_core::{ErrorCode, TauError, build_series, core_install, core_state, corehub};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{
    Emitter, Manager, WebviewWindowBuilder,
    menu::{MenuBuilder, MenuItemBuilder},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

pub(crate) const PREFS_FILE: &str = "prefs.json";
const TRAY_ID: &str = "apdt-tray";

static RUN_IN_BACKGROUND: AtomicBool = AtomicBool::new(true);
static QUITTING: AtomicBool = AtomicBool::new(false);
static UI_PAINTED: AtomicBool = AtomicBool::new(false);
static RECREATING_MAIN: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Prefs {
    pub builds_dir: Option<String>,
    pub build_schemes: Vec<build_series::Scheme>,
    pub last_install: BTreeMap<String, String>,
    pub confirm_real_card: bool,
    pub recent_cards: Vec<String>,
    pub mcp_auto_start: bool,
    pub mcp_expose_lan: bool,
    pub mcp_port: u16,
    pub skill_auto_update: bool,
    pub app_auto_update: bool,
    pub run_in_background: bool,
    pub tray_background_poll: bool,
    /// Opt-in desktop notifications for Quartus VM jobs (off by default).
    pub quartus_notify: bool,
    /// `mine` (registry) or `all` (every job on the VM).
    pub quartus_notify_scope: String,
    /// macOS widget: keep the fit snapshot file fresh (off by default; polls the VM).
    pub quartus_widget: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            builds_dir: None,
            build_schemes: Vec::new(),
            last_install: BTreeMap::new(),
            confirm_real_card: true,
            recent_cards: Vec::new(),
            mcp_auto_start: true,
            mcp_expose_lan: false,
            mcp_port: apdt_core::mcp_http::DEFAULT_PORT,
            skill_auto_update: true,
            app_auto_update: true,
            run_in_background: true,
            tray_background_poll: false,
            quartus_notify: false,
            quartus_notify_scope: "mine".into(),
            quartus_widget: false,
        }
    }
}

pub(crate) fn request_quit(app: &tauri::AppHandle) {
    QUITTING.store(true, Ordering::Relaxed);
    mcp_cmds::stop_internal(app);
    app.exit(0);
}

pub(crate) fn config_dir(app: &tauri::AppHandle) -> Result<PathBuf, TauError> {
    app.path().app_config_dir().map_err(|e| TauError {
        code: ErrorCode::Io,
        message: e.to_string(),
    })
}

pub(crate) fn data_dir(app: &tauri::AppHandle) -> Result<PathBuf, TauError> {
    app.path().app_data_dir().map_err(|e| TauError {
        code: ErrorCode::Io,
        message: e.to_string(),
    })
}

pub(crate) fn read_prefs(app: &tauri::AppHandle) -> Result<Prefs, TauError> {
    match std::fs::read(config_dir(app)?.join(PREFS_FILE)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).unwrap_or_default()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Prefs::default()),
        Err(e) => Err(TauError::from(e)),
    }
}

pub(crate) fn write_prefs(app: &tauri::AppHandle, prefs: &Prefs) -> Result<(), TauError> {
    let dir = config_dir(app)?;
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join(PREFS_FILE),
        serde_json::to_vec_pretty(prefs).map_err(|e| TauError {
            code: ErrorCode::Json,
            message: e.to_string(),
        })?,
    )?;
    Ok(())
}

pub(crate) fn begin_card_write(
    _app: &tauri::AppHandle,
    _card: &str,
) -> Result<MutexGuard<'static, ()>, TauError> {
    core_install::try_lock_card_write()
}

#[tauri::command(async)]
fn get_prefs(app: tauri::AppHandle) -> Result<Prefs, TauError> {
    read_prefs(&app)
}

#[tauri::command(async)]
fn remember_recent_card(app: tauri::AppHandle, card: String) -> Result<Vec<String>, TauError> {
    let trimmed = card.trim().to_string();
    let mut prefs = read_prefs(&app)?;
    if !trimmed.is_empty() {
        prefs.recent_cards.retain(|c| c != &trimmed);
        prefs.recent_cards.insert(0, trimmed);
        prefs.recent_cards.truncate(6);
        write_prefs(&app, &prefs)?;
    }
    Ok(prefs.recent_cards)
}

#[tauri::command(async)]
fn mounted_cards() -> Vec<device::MountedCard> {
    device::discover_mounted_cards()
}

#[tauri::command(async)]
fn platform_tree(card: String) -> Result<Vec<corehub::PlatformNode>, TauError> {
    corehub::platform_tree(Path::new(&card))
}

#[tauri::command(async)]
fn disabled_cores(card: String) -> Vec<core_state::DisabledCore> {
    core_state::list_disabled(Path::new(&card))
}

#[tauri::command(async)]
fn plan_core_install(zip: String, card: String) -> Result<core_install::InstallPlan, TauError> {
    core_install::plan_install(Path::new(&zip), Path::new(&card))
}

#[tauri::command(async)]
fn execute_core_install(
    app: tauri::AppHandle,
    zip: String,
    card: String,
    confirmation: String,
    stamp: String,
) -> Result<core_install::InstallReport, TauError> {
    let _write = begin_card_write(&app, &card)?;
    let backup_root = data_dir(&app)?.join("backups");
    core_install::execute_install(
        Path::new(&zip),
        Path::new(&card),
        &backup_root,
        &confirmation,
        &stamp,
    )
}

#[tauri::command(async)]
fn plan_remove_core(card: String, core_id: String) -> Result<core_install::RemovePlan, TauError> {
    core_install::plan_remove_core(Path::new(&card), &core_id)
}

#[tauri::command(async)]
fn execute_remove_core(
    app: tauri::AppHandle,
    card: String,
    core_id: String,
    confirmation: String,
    stamp: String,
) -> Result<core_install::RemoveReport, TauError> {
    let _write = begin_card_write(&app, &card)?;
    let backup_root = data_dir(&app)?.join("backups");
    core_install::execute_remove_core(
        Path::new(&card),
        &core_id,
        &backup_root,
        &confirmation,
        &stamp,
    )
}

#[tauri::command(async)]
fn persist_names() -> BTreeMap<u64, String> {
    BTreeMap::new()
}

#[tauri::command]
fn ui_painted() {
    UI_PAINTED.store(true, Ordering::Release);
}

fn reload_main_window(app: &tauri::AppHandle) {
    if let Some(win) = app.get_webview_window("main")
        && win.reload().is_err()
    {
        let _ = win.eval("window.location.reload()");
    }
}

fn recreate_main_window(app: &tauri::AppHandle) {
    let app_for_main = app.clone();
    let _ = app.run_on_main_thread(move || {
        if QUITTING.load(Ordering::Acquire) || UI_PAINTED.load(Ordering::Acquire) {
            return;
        }
        let Some(win_cfg) = app_for_main.config().app.windows.first().cloned() else {
            return;
        };
        RECREATING_MAIN.store(true, Ordering::Release);
        if let Some(old) = app_for_main.get_webview_window("main") {
            let _ = old.destroy();
        }
        RECREATING_MAIN.store(false, Ordering::Release);
        UI_PAINTED.store(false, Ordering::Release);
        if let Ok(builder) = WebviewWindowBuilder::from_config(&app_for_main, &win_cfg) {
            let _ = builder.build();
        }
    });
}

fn spawn_paint_watchdog(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(5));
        if QUITTING.load(Ordering::Acquire) || UI_PAINTED.load(Ordering::Acquire) {
            return;
        }
        let visible = app
            .get_webview_window("main")
            .and_then(|w| w.is_visible().ok())
            .unwrap_or(true);
        if visible {
            reload_main_window(&app);
        }

        std::thread::sleep(std::time::Duration::from_secs(6));
        if QUITTING.load(Ordering::Acquire) || UI_PAINTED.load(Ordering::Acquire) {
            return;
        }
        recreate_main_window(&app);
    });
}

fn restore_main_window(app: &tauri::AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

fn ensure_or_toggle_tray(app: &tauri::AppHandle, enabled: bool) -> Result<(), TauError> {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        tray.set_visible(enabled).map_err(|e| TauError {
            code: ErrorCode::Io,
            message: e.to_string(),
        })?;
        return Ok(());
    }
    if !enabled {
        return Ok(());
    }

    let show_item = MenuItemBuilder::with_id("show", "Open Analogue Pocket Dev Tools")
        .build(app)
        .map_err(|e| TauError {
            code: ErrorCode::Io,
            message: e.to_string(),
        })?;
    let hide_item = MenuItemBuilder::with_id("hide", "Hide to Background")
        .build(app)
        .map_err(|e| TauError {
            code: ErrorCode::Io,
            message: e.to_string(),
        })?;
    let reload_item = MenuItemBuilder::with_id("reload", "Reload Window")
        .build(app)
        .map_err(|e| TauError {
            code: ErrorCode::Io,
            message: e.to_string(),
        })?;
    let updates_item = MenuItemBuilder::with_id("check_updates", "Check for Updates…")
        .build(app)
        .map_err(|e| TauError {
            code: ErrorCode::Io,
            message: e.to_string(),
        })?;
    let quit_item = MenuItemBuilder::with_id("quit", "Quit Analogue Pocket Dev Tools")
        .build(app)
        .map_err(|e| TauError {
            code: ErrorCode::Io,
            message: e.to_string(),
        })?;
    let menu = MenuBuilder::new(app)
        .item(&show_item)
        .item(&hide_item)
        .item(&reload_item)
        .item(&updates_item)
        .separator()
        .item(&quit_item)
        .build()
        .map_err(|e| TauError {
            code: ErrorCode::Io,
            message: e.to_string(),
        })?;

    let icon =
        tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png")).map_err(|e| {
            TauError {
                code: ErrorCode::Io,
                message: e.to_string(),
            }
        })?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Analogue Pocket Dev Tools")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => restore_main_window(app),
            "hide" => {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.hide();
                }
            }
            "reload" => {
                restore_main_window(app);
                reload_main_window(app);
            }
            "check_updates" => {
                restore_main_window(app);
                let _ = app.emit("app-update-check-requested", ());
            }
            "quit" => request_quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            } = event
            {
                tray_popover::toggle(tray.app_handle(), &rect);
            }
        });

    #[cfg(target_os = "macos")]
    {
        builder = builder.icon_templated(icon);
    }
    #[cfg(not(target_os = "macos"))]
    {
        builder = builder.icon(icon);
    }

    builder.build(app).map_err(|e| TauError {
        code: ErrorCode::Io,
        message: e.to_string(),
    })?;

    Ok(())
}

#[tauri::command(async)]
fn set_run_in_background(app: tauri::AppHandle, enabled: bool) -> Result<bool, TauError> {
    let mut prefs = read_prefs(&app).unwrap_or_default();
    prefs.run_in_background = enabled;
    RUN_IN_BACKGROUND.store(enabled, Ordering::Relaxed);
    write_prefs(&app, &prefs)?;
    ensure_or_toggle_tray(&app, enabled)?;
    Ok(enabled)
}

#[tauri::command(async)]
fn hide_to_background(app: tauri::AppHandle) -> Result<(), TauError> {
    if !RUN_IN_BACKGROUND.load(Ordering::Relaxed) {
        let mut prefs = read_prefs(&app).unwrap_or_default();
        prefs.run_in_background = true;
        RUN_IN_BACKGROUND.store(true, Ordering::Relaxed);
        write_prefs(&app, &prefs)?;
        ensure_or_toggle_tray(&app, true)?;
    }
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.hide();
    }
    Ok(())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let handle = app.handle().clone();
            let prefs = read_prefs(&handle).unwrap_or_default();
            RUN_IN_BACKGROUND.store(prefs.run_in_background, Ordering::Relaxed);
            let _ = ensure_or_toggle_tray(&handle, prefs.run_in_background);
            if prefs.mcp_auto_start {
                let port = if prefs.mcp_port == 0 {
                    apdt_core::mcp_http::DEFAULT_PORT
                } else {
                    prefs.mcp_port
                };
                let _ = mcp_cmds::start_internal(&handle, port, prefs.mcp_expose_lan);
            }
            if prefs.run_in_background {
                tray_popover::prepare(&handle);
            }
            skill_cmds::seed_and_maybe_autoupdate(handle.clone());
            update_cmds::maybe_check_on_startup(handle.clone());
            cli_sync_cmds::auto_sync_on_startup();
            quartus_notify::start(handle.clone());
            spawn_paint_watchdog(handle);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event
                && !QUITTING.load(Ordering::Relaxed)
                && !RECREATING_MAIN.load(Ordering::Acquire)
                && RUN_IN_BACKGROUND.load(Ordering::Relaxed)
            {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            ui_painted,
            get_prefs,
            set_run_in_background,
            hide_to_background,
            remember_recent_card,
            mounted_cards,
            platform_tree,
            disabled_cores,
            plan_core_install,
            execute_core_install,
            plan_remove_core,
            execute_remove_core,
            persist_names,
            role_cmds::card_role,
            role_cmds::set_card_role,
            role_cmds::set_confirm_real_card,
            image_convert_cmds::pocket_image_preview,
            image_convert_cmds::pocket_image_convert,
            image_convert_cmds::pocket_image_read_data_url,
            image_convert_cmds::pocket_image_save_png,
            image_convert_cmds::pocket_image_convert_data_url,
            image_convert_cmds::pocket_image_batch_convert,
            image_convert_cmds::pocket_bin_inspect,
            image_convert_cmds::pocket_bin_export_png,
            package_editor_cmds::pkg_editor_open,
            package_editor_cmds::pkg_editor_save_zip,
            package_editor_cmds::pkg_editor_save_to_builds,
            package_editor_cmds::pkg_editor_preview_icon,
            package_editor_cmds::pkg_editor_preview_banner,
            package_editor_cmds::openfpga_prefilled_url,
            tray_popover::tray_popover_settings_get,
            tray_popover::tray_popover_set_background_poll,
            tray_popover::tray_mcp_set_running,
            tray_popover::tray_open_main,
            tray_popover::tray_popover_hide,
            tray_popover::tray_popover_fit,
            tray_popover::tray_set_cores,
            mcp_cmds::mcp_server_status,
            mcp_cmds::mcp_server_start,
            mcp_cmds::mcp_server_stop,
            mcp_cmds::mcp_server_set_autostart,
            mcp_cmds::mcp_clients_list,
            mcp_cmds::mcp_client_configure,
            mcp_cmds::open_macos_folder_permissions,
            mcp_cmds::quartus_vm_config_get,
            mcp_cmds::quartus_vm_config_save,
            mcp_cmds::quartus_vm_status,
            mcp_cmds::quartus_vm_cancel_job,
            mcp_cmds::quartus_vm_start_job_now,
            mcp_cmds::quartus_vm_pause_job,
            mcp_cmds::quartus_vm_reorder_queue,
            mcp_cmds::quartus_vm_job_events,
            quartus_notify::quartus_notify_settings_get,
            quartus_notify::quartus_notify_settings_set,
            quartus_notify::quartus_notify_permission,
            quartus_notify::quartus_notify_take_focus,
            quartus_notify::quartus_widget_settings_get,
            quartus_notify::quartus_widget_settings_set,
            skill_cmds::skill_overview,
            skill_cmds::skill_read_doc,
            skill_cmds::skill_search,
            skill_cmds::skill_check_update,
            skill_cmds::skill_set_auto_update,
            skill_cmds::skill_sync_target,
            skill_cmds::skill_learnings_list,
            skill_cmds::skill_learning_save,
            skill_cmds::skill_learning_delete,
            skill_cmds::skill_learning_preview,
            skill_cmds::skill_learning_submit_pr,
            github_cmds::github_auth_status,
            github_cmds::github_save_oauth_client_id,
            github_cmds::github_connect_pat,
            github_cmds::github_disconnect,
            github_cmds::github_device_start,
            github_cmds::github_device_poll,
            github_cmds::github_verify_submission_repo,
            github_cmds::github_submit_openfpga_core,
            github_cmds::open_external_url,
            builds_cmds::builds_config,
            builds_cmds::set_builds_config,
            builds_cmds::try_scheme,
            builds_cmds::builds_list,
            builds_cmds::build_zip,
            builds_cmds::lint_package,
            builds_cmds::carry_candidates,
            builds_cmds::carry_plan,
            builds_cmds::carry_execute,
            results_cmds::results_scan,
            results_cmds::set_last_install,
            results_cmds::run_notes_list,
            results_cmds::run_note_record,
            results_cmds::run_note_text,
            results_cmds::run_note_delete,
            results_cmds::run_note_attach,
            results_cmds::run_note_report,
            results_cmds::run_note_export,
            check_cmds::check_source,
            check_cmds::check_installed,
            check_cmds::check_card,
            builder_cmds::builder_template_info,
            builder_cmds::builder_plan,
            builder_cmds::builder_build,
            builder_cmds::builder_next_name,
            builder_cmds::builder_template_view,
            builder_cmds::builder_preview_image,
            diag_cmds::read_persisted_settings,
            diag_cmds::read_check_summary,
            diag_cmds::read_qr_report,
            diag_cmds::list_screenshots,
            diag_cmds::read_image_data_url,
            diag_cmds::diag_read,
            diag_cmds::diag_zip,
            diag_cmds::read_core_icon,
            diag_cmds::read_platform_image,
            diag_cmds::describe_persisted_layout,
            update_cmds::app_update_status,
            update_cmds::app_update_check,
            update_cmds::app_update_set_auto_check,
            update_cmds::app_update_history,
            update_cmds::app_update_install,
            cli_sync_cmds::cli_sync_status,
            cli_sync_cmds::cli_sync_now,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Analogue Pocket Dev Tools")
        .run(|app, event| match event {
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => restore_main_window(app),
            tauri::RunEvent::Exit => mcp_cmds::stop_internal(app),
            _ => {}
        });
}
