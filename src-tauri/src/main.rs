#![allow(clippy::too_many_arguments)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod builder_cmds;
mod builds_cmds;
mod check_cmds;
mod device;
mod diag_cmds;
mod github_cmds;
mod image_convert_cmds;
mod package_editor_cmds;
mod results_cmds;
mod role_cmds;

use apdt_core::{ErrorCode, TauError, build_series, core_install, core_state, corehub};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};
use tauri::Manager;

pub(crate) const PREFS_FILE: &str = "prefs.json";

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Prefs {
    pub builds_dir: Option<String>,
    pub build_schemes: Vec<build_series::Scheme>,
    pub last_install: BTreeMap<String, String>,
    pub confirm_real_card: bool,
    pub recent_cards: Vec<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            builds_dir: None,
            build_schemes: Vec::new(),
            last_install: BTreeMap::new(),
            confirm_real_card: true,
            recent_cards: Vec::new(),
        }
    }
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

static CARD_WRITE: Mutex<()> = Mutex::new(());

pub(crate) fn begin_card_write(
    _app: &tauri::AppHandle,
    _card: &str,
) -> Result<MutexGuard<'static, ()>, TauError> {
    match CARD_WRITE.try_lock() {
        Ok(g) => Ok(g),
        Err(std::sync::TryLockError::Poisoned(p)) => Ok(p.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => Err(TauError {
            code: ErrorCode::Io,
            message: "another change to a card is already running; wait for it to finish".into(),
        }),
    }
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
        let dir = config_dir(&app)?;
        std::fs::create_dir_all(&dir)?;
        std::fs::write(
            dir.join(PREFS_FILE),
            serde_json::to_vec_pretty(&prefs).map_err(|e| TauError {
                code: ErrorCode::Json,
                message: e.to_string(),
            })?,
        )?;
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

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            get_prefs,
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
            image_convert_cmds::pocket_image_batch_convert,
            image_convert_cmds::pocket_bin_inspect,
            image_convert_cmds::pocket_bin_export_png,
            package_editor_cmds::pkg_editor_open,
            package_editor_cmds::pkg_editor_save_zip,
            package_editor_cmds::pkg_editor_preview_icon,
            package_editor_cmds::pkg_editor_preview_banner,
            package_editor_cmds::openfpga_prefilled_url,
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
        ])
        .run(tauri::generate_context!())
        .expect("error while running Analogue Pocket Dev Tools");
}
