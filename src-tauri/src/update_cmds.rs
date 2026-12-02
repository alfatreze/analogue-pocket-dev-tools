//! Built-in GitHub Releases auto-updater with SHA-256 verification and
//! in-place bundle replacement across macOS, Windows, and Linux.

use super::{github_cmds, mcp_cmds, read_prefs, request_quit, write_prefs};
use apdt_core::{
    ErrorCode, TauError,
    app_update::{self, ReleaseInfo, StreamHasher},
};
use serde::Serialize;
use std::{
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::Emitter;

const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const USER_AGENT: &str = concat!("analogue-pocket-dev-tools/", env!("CARGO_PKG_VERSION"));

static LAST_STATUS: Mutex<Option<AppUpdateStatus>> = Mutex::new(None);
static LAST_HISTORY: Mutex<Option<Vec<app_update::ReleaseHistoryEntry>>> = Mutex::new(None);
static CHECK_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static INSTALL_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Serialize)]
pub struct AppUpdateStatus {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub auto_check: bool,
    pub release_url: String,
    pub release_title: String,
    pub release_notes: String,
    pub published_at: String,
    pub asset_name: Option<String>,
    pub asset_size: Option<u64>,
    pub can_install_in_place: bool,
    pub checked_at: u64,
    pub error: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct AppUpdateProgress {
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: u8,
    pub message: String,
}

#[derive(Clone, Serialize)]
pub struct AppUpdateInstallResult {
    pub installed_in_place: bool,
    pub relaunching: bool,
    pub downloaded_path: Option<String>,
    pub message: String,
}

fn err(code: ErrorCode, msg: impl Into<String>) -> TauError {
    TauError {
        code,
        message: msg.into(),
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn default_releases_url() -> String {
    format!("https://github.com/{}/releases", app_update::RELEASE_REPO)
}

fn latest_api_url() -> String {
    format!(
        "https://api.github.com/repos/{}/releases/latest",
        app_update::RELEASE_REPO
    )
}

fn releases_list_api_url() -> String {
    format!(
        "https://api.github.com/repos/{}/releases?per_page=20",
        app_update::RELEASE_REPO
    )
}

fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".apdt-write-probe-{}", std::process::id()));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

#[cfg(target_os = "macos")]
fn app_bundle_path() -> Option<PathBuf> {
    let exe = env::current_exe().ok()?;
    let macos_dir = exe.parent()?;
    if macos_dir.file_name().and_then(|n| n.to_str()) != Some("MacOS") {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name().and_then(|n| n.to_str()) != Some("Contents") {
        return None;
    }
    let bundle = contents_dir.parent()?;
    if bundle.extension().and_then(|e| e.to_str()) == Some("app") {
        Some(bundle.to_path_buf())
    } else {
        None
    }
}

fn detect_can_install_in_place() -> bool {
    #[cfg(target_os = "macos")]
    {
        if let Some(bundle) = app_bundle_path() {
            if bundle.starts_with("/Volumes/") {
                return false;
            }
            return bundle.parent().is_some_and(is_dir_writable);
        }
        false
    }
    #[cfg(target_os = "windows")]
    {
        true
    }
    #[cfg(target_os = "linux")]
    {
        env::var_os("APPIMAGE")
            .map(PathBuf::from)
            .is_some_and(|p| p.is_file() && p.parent().is_some_and(is_dir_writable))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        false
    }
}

fn baseline_status(app: &tauri::AppHandle) -> AppUpdateStatus {
    let auto_check = read_prefs(app).map(|p| p.app_auto_update).unwrap_or(true);
    AppUpdateStatus {
        current_version: CURRENT_VERSION.to_string(),
        latest_version: None,
        update_available: false,
        auto_check,
        release_url: default_releases_url(),
        release_title: String::new(),
        release_notes: String::new(),
        published_at: String::new(),
        asset_name: None,
        asset_size: None,
        can_install_in_place: detect_can_install_in_place(),
        checked_at: 0,
        error: None,
    }
}

fn status_from_release(
    app: &tauri::AppHandle,
    release: &ReleaseInfo,
    checked_at: u64,
) -> AppUpdateStatus {
    let auto_check = read_prefs(app).map(|p| p.app_auto_update).unwrap_or(true);
    let update_available = app_update::is_newer(&release.version, CURRENT_VERSION);
    let asset = app_update::select_asset(&release.assets, env::consts::OS, env::consts::ARCH);
    AppUpdateStatus {
        current_version: CURRENT_VERSION.to_string(),
        latest_version: Some(release.version.clone()),
        update_available,
        auto_check,
        release_url: if release.html_url.is_empty() {
            default_releases_url()
        } else {
            release.html_url.clone()
        },
        release_title: release.title.clone(),
        release_notes: release.notes.clone(),
        published_at: release.published_at.clone(),
        asset_name: asset.map(|a| a.name.clone()),
        asset_size: asset.map(|a| a.size),
        can_install_in_place: detect_can_install_in_place(),
        checked_at,
        error: None,
    }
}

fn fetch_latest_release(app: &tauri::AppHandle) -> Result<ReleaseInfo, TauError> {
    let token = github_cmds::resolve_token(app);
    let json = github_cmds::github_get_json(&latest_api_url(), token.as_deref())?;
    app_update::parse_github_release(&json)
}

fn check_internal(app: &tauri::AppHandle) -> Result<AppUpdateStatus, TauError> {
    let release = fetch_latest_release(app)?;
    let status = status_from_release(app, &release, unix_now());
    if let Ok(mut guard) = LAST_STATUS.lock() {
        *guard = Some(status.clone());
    }
    if let Ok(mut hist_guard) = LAST_HISTORY.lock() {
        *hist_guard = None;
    }
    if status.update_available {
        let _ = app.emit("app-update-available", &status);
    }
    Ok(status)
}

pub(crate) fn maybe_check_on_startup(app: tauri::AppHandle) {
    let auto_check = read_prefs(&app).map(|p| p.app_auto_update).unwrap_or(true);
    if !auto_check || CHECK_IN_FLIGHT.swap(true, Ordering::SeqCst) {
        return;
    }
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(4));
        if let Err(e) = check_internal(&app) {
            let mut st = LAST_STATUS
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .unwrap_or_else(|| baseline_status(&app));
            st.checked_at = unix_now();
            st.error = Some(e.message);
            if let Ok(mut guard) = LAST_STATUS.lock() {
                *guard = Some(st);
            }
        }
        CHECK_IN_FLIGHT.store(false, Ordering::SeqCst);
    });
}

fn pct_of(done: u64, total: u64) -> u8 {
    done.saturating_mul(100)
        .checked_div(total)
        .unwrap_or(0)
        .min(100) as u8
}

fn emit_progress(
    app: &tauri::AppHandle,
    stage: &str,
    downloaded_bytes: u64,
    total_bytes: u64,
    message: impl Into<String>,
) {
    let percent = pct_of(downloaded_bytes, total_bytes);
    let _ = app.emit(
        "app-update-progress",
        AppUpdateProgress {
            stage: stage.to_string(),
            downloaded_bytes,
            total_bytes,
            percent,
            message: message.into(),
        },
    );
}

fn download_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(300)))
        .build()
        .new_agent()
}

fn fetch_text_allowlisted(url: &str, cap_bytes: u64) -> Result<String, TauError> {
    app_update::validate_download_url(url)?;
    let mut resp = download_agent()
        .get(url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|e| err(ErrorCode::Io, format!("Failed to download {url}: {e}")))?;
    let mut buf = Vec::new();
    resp.body_mut()
        .as_reader()
        .take(cap_bytes + 1)
        .read_to_end(&mut buf)
        .map_err(|e| err(ErrorCode::Io, e.to_string()))?;
    if buf.len() as u64 > cap_bytes {
        return Err(err(
            ErrorCode::Io,
            "Checksum manifest exceeded 1 MiB limit.",
        ));
    }
    String::from_utf8(buf).map_err(|e| err(ErrorCode::Json, format!("Invalid UTF-8 text: {e}")))
}

fn download_and_hash_asset(
    app: &tauri::AppHandle,
    url: &str,
    dest: &Path,
    expected_size: u64,
    asset_name: &str,
) -> Result<(u64, String), TauError> {
    app_update::validate_download_url(url)?;
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let part = dest.with_extension("download.part");
    let mut file = fs::File::create(&part)?;
    let mut resp = download_agent()
        .get(url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|e| err(ErrorCode::Io, format!("Failed to download update: {e}")))?;

    let total = if expected_size > 0 { expected_size } else { 0 };
    let mut hasher = StreamHasher::new();
    let mut reader = resp
        .body_mut()
        .as_reader()
        .take(app_update::MAX_UPDATE_BYTES + 1);
    let mut buf = [0u8; 64 * 1024];
    let mut downloaded = 0u64;
    let mut last_pct = 255u8;

    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| err(ErrorCode::Io, e.to_string()))?;
        if n == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(n as u64);
        if downloaded > app_update::MAX_UPDATE_BYTES {
            let _ = fs::remove_file(&part);
            return Err(err(
                ErrorCode::Io,
                "Update package exceeds 256 MiB safety limit.",
            ));
        }
        file.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
        let pct = pct_of(downloaded, total);
        if pct != last_pct {
            last_pct = pct;
            emit_progress(
                app,
                "downloading",
                downloaded,
                total,
                format!("Downloading {asset_name}…"),
            );
        }
    }
    file.flush()?;
    drop(file);
    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    fs::rename(&part, dest)?;
    Ok((downloaded, hasher.finalize_hex()))
}

#[cfg(target_os = "macos")]
fn find_app_in_mount(mount_dir: &Path) -> Option<PathBuf> {
    let preferred = mount_dir.join("Analogue Pocket Dev Tools.app");
    if preferred.is_dir() {
        return Some(preferred);
    }
    fs::read_dir(mount_dir).ok()?.flatten().find_map(|entry| {
        let p = entry.path();
        if p.is_dir() && p.extension().and_then(|e| e.to_str()) == Some("app") {
            Some(p)
        } else {
            None
        }
    })
}

#[cfg(target_os = "macos")]
fn install_macos_dmg(
    app: &tauri::AppHandle,
    dmg_path: &Path,
    version: &str,
) -> Result<AppUpdateInstallResult, TauError> {
    let Some(current_bundle) = app_bundle_path().filter(|b| !b.starts_with("/Volumes/")) else {
        let status = Command::new("open").arg(dmg_path).status()?;
        if !status.success() {
            return Err(err(ErrorCode::Io, "Could not open downloaded DMG."));
        }
        return Ok(AppUpdateInstallResult {
            installed_in_place: false,
            relaunching: false,
            downloaded_path: Some(dmg_path.to_string_lossy().into_owned()),
            message: format!(
                "Verified v{version} DMG and opened it; drag the app into Applications to complete installation."
            ),
        });
    };

    let Some(parent_dir) = current_bundle.parent() else {
        return Err(err(ErrorCode::Io, "Cannot locate app bundle directory."));
    };
    if !is_dir_writable(parent_dir) {
        let _ = Command::new("open").arg(dmg_path).status();
        return Ok(AppUpdateInstallResult {
            installed_in_place: false,
            relaunching: false,
            downloaded_path: Some(dmg_path.to_string_lossy().into_owned()),
            message: format!(
                "Applications folder is read-only; verified v{version} DMG and opened it for manual copy."
            ),
        });
    }

    emit_progress(app, "installing", 0, 0, "Mounting verified disk image…");
    let mount_dir = dmg_path
        .parent()
        .unwrap_or_else(|| Path::new("/tmp"))
        .join("mount");
    let _ = fs::remove_dir_all(&mount_dir);
    fs::create_dir_all(&mount_dir)?;

    let attach = Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-mountpoint"])
        .arg(&mount_dir)
        .arg(dmg_path)
        .output()?;
    if !attach.status.success() {
        return Err(err(
            ErrorCode::Io,
            format!(
                "Failed to mount update DMG: {}",
                String::from_utf8_lossy(&attach.stderr).trim()
            ),
        ));
    }

    let file_name = current_bundle
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Analogue Pocket Dev Tools.app");
    let staged_new = parent_dir.join(format!(".{file_name}.new"));
    let staged_old = parent_dir.join(format!(".{file_name}.old"));
    let _ = fs::remove_dir_all(&staged_new);

    let copy_res = (|| -> Result<(), TauError> {
        let Some(src_app) = find_app_in_mount(&mount_dir) else {
            return Err(err(
                ErrorCode::NotFound,
                "Update DMG did not contain an .app bundle.",
            ));
        };
        emit_progress(app, "installing", 0, 0, "Copying updated app bundle…");
        let ditto = Command::new("ditto")
            .arg(&src_app)
            .arg(&staged_new)
            .output()?;
        if !ditto.status.success() {
            return Err(err(
                ErrorCode::Io,
                format!(
                    "Failed to stage updated app bundle: {}",
                    String::from_utf8_lossy(&ditto.stderr).trim()
                ),
            ));
        }
        Ok(())
    })();

    let _ = Command::new("hdiutil")
        .arg("detach")
        .arg(&mount_dir)
        .arg("-force")
        .output();
    let _ = fs::remove_dir_all(&mount_dir);
    copy_res?;

    emit_progress(app, "verifying", 0, 0, "Verifying macOS bundle signature…");
    let verify_sig = Command::new("codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(&staged_new)
        .output()?;
    if !verify_sig.status.success() {
        let _ = fs::remove_dir_all(&staged_new);
        return Err(err(
            ErrorCode::VerificationFailed,
            format!(
                "Updated bundle failed codesign verification: {}",
                String::from_utf8_lossy(&verify_sig.stderr).trim()
            ),
        ));
    }
    let _ = Command::new("xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(&staged_new)
        .output();

    emit_progress(app, "installing", 0, 0, "Swapping bundle and restarting…");
    mcp_cmds::stop_internal(app);

    let _ = fs::remove_dir_all(&staged_old);
    if current_bundle.exists() {
        fs::rename(&current_bundle, &staged_old)?;
    }
    if let Err(rename_err) = fs::rename(&staged_new, &current_bundle) {
        if staged_old.exists() {
            let _ = fs::rename(&staged_old, &current_bundle);
        }
        let _ = fs::remove_dir_all(&staged_new);
        return Err(err(
            ErrorCode::Io,
            format!("Failed to replace existing app bundle: {rename_err}"),
        ));
    }
    let _ = fs::remove_dir_all(&staged_old);
    let _ = fs::remove_file(dmg_path);

    let relaunch_str = current_bundle.to_string_lossy().into_owned();
    let app_handle = app.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        let _ = Command::new("/bin/sh")
            .args(["-c", "sleep 0.9; open \"$1\"", "_", &relaunch_str])
            .spawn();
        request_quit(&app_handle);
    });

    Ok(AppUpdateInstallResult {
        installed_in_place: true,
        relaunching: true,
        downloaded_path: None,
        message: format!("Updated to v{version} and relaunching…"),
    })
}

#[cfg(target_os = "windows")]
fn install_windows_installer(
    app: &tauri::AppHandle,
    installer_path: &Path,
    version: &str,
) -> Result<AppUpdateInstallResult, TauError> {
    emit_progress(app, "installing", 0, 0, "Launching verified installer…");
    mcp_cmds::stop_internal(app);
    let ext = installer_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if ext == "msi" {
        Command::new("msiexec")
            .arg("/i")
            .arg(installer_path)
            .spawn()?;
    } else {
        Command::new(installer_path).spawn()?;
    }
    let app_handle = app.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(350));
        request_quit(&app_handle);
    });
    Ok(AppUpdateInstallResult {
        installed_in_place: true,
        relaunching: false,
        downloaded_path: Some(installer_path.to_string_lossy().into_owned()),
        message: format!("Verified v{version} installer launched; exiting current window…"),
    })
}

#[cfg(target_os = "linux")]
fn install_linux_package(
    app: &tauri::AppHandle,
    pkg_path: &Path,
    version: &str,
) -> Result<AppUpdateInstallResult, TauError> {
    use std::os::unix::fs::PermissionsExt;
    let is_appimage = pkg_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("appimage"));
    if is_appimage
        && let Some(cur_appimage) = env::var_os("APPIMAGE").map(PathBuf::from)
        && cur_appimage.parent().is_some_and(is_dir_writable)
    {
        emit_progress(
            app,
            "installing",
            0,
            0,
            "Replacing AppImage and relaunching…",
        );
        let mut perms = fs::metadata(pkg_path)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(pkg_path, perms)?;

        let parent = cur_appimage.parent().unwrap_or_else(|| Path::new("/tmp"));
        let staged = parent.join(".apdt.AppImage.new");
        fs::copy(pkg_path, &staged)?;
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
        let _ = fs::remove_file(pkg_path);
        fs::rename(&staged, &cur_appimage)?;

        mcp_cmds::stop_internal(app);
        let target = cur_appimage.clone();
        let app_handle = app.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(350));
            let _ = Command::new(&target).spawn();
            thread::sleep(Duration::from_millis(150));
            request_quit(&app_handle);
        });
        return Ok(AppUpdateInstallResult {
            installed_in_place: true,
            relaunching: true,
            downloaded_path: None,
            message: format!("Updated to v{version} AppImage and relaunching…"),
        });
    }

    if let Some(dir) = pkg_path.parent() {
        let _ = Command::new("xdg-open").arg(dir).spawn();
    }
    Ok(AppUpdateInstallResult {
        installed_in_place: false,
        relaunching: false,
        downloaded_path: Some(pkg_path.to_string_lossy().into_owned()),
        message: format!(
            "Verified v{version} package saved to {}. Install manually via your package manager.",
            pkg_path.display()
        ),
    })
}

#[tauri::command(async)]
pub fn app_update_status(app: tauri::AppHandle) -> AppUpdateStatus {
    let auto_check = read_prefs(&app).map(|p| p.app_auto_update).unwrap_or(true);
    if let Ok(guard) = LAST_STATUS.lock()
        && let Some(cached) = guard.as_ref()
    {
        let mut out = cached.clone();
        out.auto_check = auto_check;
        out.can_install_in_place = detect_can_install_in_place();
        return out;
    }
    baseline_status(&app)
}

#[tauri::command(async)]
pub fn app_update_check(app: tauri::AppHandle) -> Result<AppUpdateStatus, TauError> {
    match check_internal(&app) {
        Ok(st) => Ok(st),
        Err(e) => {
            let mut st = LAST_STATUS
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .unwrap_or_else(|| baseline_status(&app));
            st.checked_at = unix_now();
            st.error = Some(e.message.clone());
            if let Ok(mut guard) = LAST_STATUS.lock() {
                *guard = Some(st);
            }
            Err(e)
        }
    }
}

#[tauri::command(async)]
pub fn app_update_set_auto_check(
    app: tauri::AppHandle,
    enabled: bool,
) -> Result<AppUpdateStatus, TauError> {
    let mut prefs = read_prefs(&app).unwrap_or_default();
    prefs.app_auto_update = enabled;
    write_prefs(&app, &prefs)?;
    Ok(app_update_status(app))
}

#[tauri::command(async)]
pub fn app_update_history(
    app: tauri::AppHandle,
    force_refresh: Option<bool>,
) -> Result<Vec<app_update::ReleaseHistoryEntry>, TauError> {
    if !force_refresh.unwrap_or(false)
        && let Ok(guard) = LAST_HISTORY.lock()
        && let Some(cached) = guard.as_ref()
    {
        return Ok(cached.clone());
    }
    let token = github_cmds::resolve_token(&app);
    let json = github_cmds::github_get_json(&releases_list_api_url(), token.as_deref())?;
    let history = app_update::parse_github_releases_history(&json, CURRENT_VERSION, 20)?;
    if let Ok(mut guard) = LAST_HISTORY.lock() {
        *guard = Some(history.clone());
    }
    Ok(history)
}

#[tauri::command(async)]
pub fn app_update_install(app: tauri::AppHandle) -> Result<AppUpdateInstallResult, TauError> {
    let _guard = INSTALL_LOCK.try_lock().map_err(|_| {
        err(
            ErrorCode::InstallRefused,
            "An update installation is already in progress.",
        )
    })?;

    emit_progress(&app, "checking", 0, 0, "Checking latest release…");
    let release = fetch_latest_release(&app)?;
    let status = status_from_release(&app, &release, unix_now());
    if let Ok(mut cached) = LAST_STATUS.lock() {
        *cached = Some(status.clone());
    }
    if !status.update_available {
        return Ok(AppUpdateInstallResult {
            installed_in_place: false,
            relaunching: false,
            downloaded_path: None,
            message: format!("Already on latest version v{CURRENT_VERSION}."),
        });
    }

    let asset = app_update::select_asset(&release.assets, env::consts::OS, env::consts::ARCH)
        .ok_or_else(|| {
            err(
                ErrorCode::NotFound,
                format!(
                    "No compatible update package found for {}/{}.",
                    env::consts::OS,
                    env::consts::ARCH
                ),
            )
        })?;
    let sums_asset = app_update::find_checksum_asset(&release.assets).ok_or_else(|| {
        err(
            ErrorCode::VerificationFailed,
            "Release is missing SHA256SUMS.txt; refusing unverified update.",
        )
    })?;

    emit_progress(&app, "verifying", 0, 0, "Fetching SHA256SUMS.txt…");
    let sums_txt = fetch_text_allowlisted(&sums_asset.download_url, 1024 * 1024)?;
    let expected_sha256 =
        app_update::parse_sha256_for_asset(&sums_txt, &asset.name).ok_or_else(|| {
            err(
                ErrorCode::VerificationFailed,
                format!(
                    "SHA256SUMS.txt does not contain an entry for '{}'.",
                    asset.name
                ),
            )
        })?;

    let dl_dir = env::temp_dir().join(format!("apdt-update-{}", release.version));
    let dl_path = dl_dir.join(&asset.name);
    emit_progress(
        &app,
        "downloading",
        0,
        asset.size,
        format!("Downloading {}…", asset.name),
    );
    let (_bytes, actual_sha256) =
        download_and_hash_asset(&app, &asset.download_url, &dl_path, asset.size, &asset.name)?;

    emit_progress(
        &app,
        "verifying",
        asset.size,
        asset.size,
        "Verifying SHA-256 checksum…",
    );
    if !app_update::verify_sha256(&actual_sha256, &expected_sha256) {
        let _ = fs::remove_file(&dl_path);
        return Err(err(
            ErrorCode::VerificationFailed,
            format!(
                "SHA-256 mismatch for {}: expected {}, got {}.",
                asset.name, expected_sha256, actual_sha256
            ),
        ));
    }

    #[cfg(target_os = "macos")]
    {
        install_macos_dmg(&app, &dl_path, &release.version)
    }
    #[cfg(target_os = "windows")]
    {
        install_windows_installer(&app, &dl_path, &release.version)
    }
    #[cfg(target_os = "linux")]
    {
        install_linux_package(&app, &dl_path, &release.version)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        Err(err(
            ErrorCode::InstallRefused,
            "Automatic install is unsupported on this OS; download the release from GitHub.",
        ))
    }
}
