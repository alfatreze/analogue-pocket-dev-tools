//! Automatic bundling and startup/manual syncing of the standalone `apdt` CLI
//! binary so terminal agents and `apdt mcp` stay on the same version as the
//! desktop application.

use apdt_core::{ErrorCode, TauError};
use serde::Serialize;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

static AUTO_SYNCED_ON_LAUNCH: AtomicBool = AtomicBool::new(false);
static LAST_SYNC_ERROR: Mutex<Option<String>> = Mutex::new(None);

#[derive(Clone, Serialize)]
pub struct CliSyncStatus {
    pub app_version: String,
    pub bundled_available: bool,
    pub bundled_path: Option<String>,
    pub primary_path: Option<String>,
    pub installed_paths: Vec<String>,
    pub installed_version: Option<String>,
    pub in_sync: bool,
    pub auto_synced_on_launch: bool,
    pub error: Option<String>,
    /// Every `apdt` found on PATH (first = the one a shell runs), with a byte comparison to the bundled CLI.
    pub path_copies: Vec<PathCopy>,
    /// True when any `apdt` on PATH (notably the first) differs from the bundled CLI.
    pub path_mismatch: bool,
    /// Path of the first `apdt` on PATH when it differs from the bundled CLI.
    pub path_first_mismatch: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct PathCopy {
    pub path: String,
    pub first: bool,
    pub matches_bundled: bool,
    pub version: Option<String>,
}

/// Directories a login shell would normally search, appended after the process PATH
/// (a GUI-launched app often inherits a minimal PATH).
fn path_search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = env::var_os("PATH")
        .map(|p| env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(home) = home_dir() {
        dirs.push(home.join(".local").join("bin"));
        dirs.push(home.join(".cargo").join("bin"));
    }
    #[cfg(not(windows))]
    {
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    let mut seen = Vec::new();
    dirs.retain(|d| {
        let keep = !d.as_os_str().is_empty() && !seen.contains(d);
        if keep {
            seen.push(d.clone());
        }
        keep
    });
    dirs
}

/// `which -a apdt`: existing `apdt` files in PATH order, de-duplicated by path.
fn apdt_copies_on_path() -> Vec<PathBuf> {
    let name = bin_filename();
    path_search_dirs()
        .into_iter()
        .map(|d| d.join(name))
        .filter(|p| p.is_file())
        .collect()
}

fn bin_filename() -> &'static str {
    if cfg!(windows) { "apdt.exe" } else { "apdt" }
}

fn is_real_binary(path: &Path) -> bool {
    path.metadata().is_ok_and(|m| m.is_file() && m.len() > 1024)
}

fn find_bundled_apdt() -> Option<PathBuf> {
    let bin_name = bin_filename();
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sidecar = dir.join(bin_name);
        if is_real_binary(&sidecar) {
            return Some(sidecar);
        }
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for profile in ["release", "debug"] {
        let dev_bin = manifest_dir.join("../target").join(profile).join(bin_name);
        if is_real_binary(&dev_bin) {
            return Some(dev_bin);
        }
    }
    None
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        env::var_os("USERPROFILE").map(PathBuf::from)
    }
    #[cfg(not(windows))]
    {
        env::var_os("HOME").map(PathBuf::from)
    }
}

fn target_install_paths() -> Vec<PathBuf> {
    let bin_name = bin_filename();
    let mut targets = Vec::new();
    if let Some(home) = home_dir() {
        let cargo_bin = home.join(".cargo").join("bin");
        if cargo_bin.is_dir() {
            targets.push(cargo_bin.join(bin_name));
        }
        #[cfg(not(windows))]
        {
            let local_bin = home.join(".local").join("bin");
            if local_bin.is_dir() || targets.is_empty() {
                targets.push(local_bin.join(bin_name));
            }
        }
    }
    #[cfg(not(windows))]
    {
        let usr_local = PathBuf::from("/usr/local/bin").join(bin_name);
        if usr_local.is_file() {
            targets.push(usr_local);
        }
    }
    #[cfg(windows)]
    {
        if let Some(local_appdata) = env::var_os("LOCALAPPDATA") {
            let win_bin = PathBuf::from(local_appdata)
                .join("Programs")
                .join("Analogue Pocket Dev Tools")
                .join(bin_name);
            if win_bin.is_file() || targets.is_empty() {
                targets.push(win_bin);
            }
        }
    }
    targets
}

fn probe_cli_version(path: &Path) -> Option<String> {
    let out = Command::new(path)
        .args(["--version", "--json"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    val.get("version")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

fn atomic_install_binary(src_bytes: &[u8], dest: &Path) -> Result<(), TauError> {
    let parent = dest.parent().ok_or_else(|| TauError {
        code: ErrorCode::InvalidPathReference,
        message: format!("Invalid target path '{}'", dest.display()),
    })?;
    fs::create_dir_all(parent)?;
    let tmp = dest.with_extension(format!("apdt-sync-{}", std::process::id()));
    fs::write(&tmp, src_bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755));
    }
    #[cfg(windows)]
    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    if let Err(e) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(TauError::from(e));
    }
    Ok(())
}

fn inspect_status_inner(sync_if_needed: bool) -> Result<CliSyncStatus, TauError> {
    let bundled = find_bundled_apdt();
    let mut targets = target_install_paths();
    // The copy a shell actually runs must be among the sync targets.
    if let Some(first) = apdt_copies_on_path().into_iter().next()
        && !targets.contains(&first)
    {
        targets.push(first);
    }
    let primary_path = targets.first().map(|p| p.to_string_lossy().into_owned());

    let Some(bundled_path) = bundled else {
        return Ok(CliSyncStatus {
            app_version: CURRENT_VERSION.to_string(),
            bundled_available: false,
            bundled_path: None,
            primary_path,
            installed_paths: Vec::new(),
            installed_version: targets.first().and_then(|p| probe_cli_version(p)),
            in_sync: false,
            auto_synced_on_launch: AUTO_SYNCED_ON_LAUNCH.load(Ordering::Relaxed),
            error: LAST_SYNC_ERROR.lock().ok().and_then(|g| g.clone()),
            path_copies: Vec::new(),
            path_mismatch: false,
            path_first_mismatch: None,
        });
    };

    let bundled_bytes = fs::read(&bundled_path)?;
    let mut installed_paths = Vec::new();
    let mut errors = Vec::new();

    for target in &targets {
        let matches_now = fs::read(target).ok().is_some_and(|b| b == bundled_bytes);
        if matches_now {
            installed_paths.push(target.to_string_lossy().into_owned());
            continue;
        }
        if sync_if_needed {
            match atomic_install_binary(&bundled_bytes, target) {
                Ok(()) => installed_paths.push(target.to_string_lossy().into_owned()),
                Err(e) => errors.push(format!("{}: {}", target.display(), e.message)),
            }
        }
    }

    let in_sync = !installed_paths.is_empty()
        && targets
            .first()
            .is_some_and(|p| installed_paths.contains(&p.to_string_lossy().into_owned()));
    let installed_version = targets
        .iter()
        .find(|p| installed_paths.contains(&p.to_string_lossy().into_owned()))
        .and_then(|p| probe_cli_version(p))
        .or_else(|| targets.first().and_then(|p| probe_cli_version(p)));

    let err_msg = if installed_paths.is_empty() && !errors.is_empty() {
        Some(errors.join("; "))
    } else if sync_if_needed {
        None
    } else {
        LAST_SYNC_ERROR.lock().ok().and_then(|g| g.clone())
    };
    if sync_if_needed && let Ok(mut guard) = LAST_SYNC_ERROR.lock() {
        *guard = err_msg.clone();
    }

    // Re-scan after syncing so the flag reflects what a shell would run now.
    let path_copies: Vec<PathCopy> = apdt_copies_on_path()
        .into_iter()
        .enumerate()
        .map(|(i, p)| PathCopy {
            path: p.to_string_lossy().into_owned(),
            first: i == 0,
            matches_bundled: fs::read(&p).ok().is_some_and(|b| b == bundled_bytes),
            version: probe_cli_version(&p),
        })
        .collect();
    let path_mismatch = path_copies.iter().any(|c| !c.matches_bundled);
    let path_first_mismatch = path_copies
        .first()
        .filter(|c| !c.matches_bundled)
        .map(|c| c.path.clone());

    Ok(CliSyncStatus {
        app_version: CURRENT_VERSION.to_string(),
        bundled_available: true,
        bundled_path: Some(bundled_path.to_string_lossy().into_owned()),
        primary_path,
        installed_paths,
        installed_version,
        in_sync,
        auto_synced_on_launch: AUTO_SYNCED_ON_LAUNCH.load(Ordering::Relaxed),
        error: err_msg,
        path_copies,
        path_mismatch,
        path_first_mismatch,
    })
}

pub(crate) fn auto_sync_on_startup() {
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(600));
        match inspect_status_inner(true) {
            Ok(st) if st.in_sync => {
                AUTO_SYNCED_ON_LAUNCH.store(true, Ordering::Relaxed);
            }
            Ok(st) => {
                if let Some(err) = st.error
                    && let Ok(mut guard) = LAST_SYNC_ERROR.lock()
                {
                    *guard = Some(err);
                }
            }
            Err(e) => {
                if let Ok(mut guard) = LAST_SYNC_ERROR.lock() {
                    *guard = Some(e.message);
                }
            }
        }
    });
}

#[tauri::command(async)]
pub fn cli_sync_status() -> Result<CliSyncStatus, TauError> {
    inspect_status_inner(false)
}

#[tauri::command(async)]
pub fn cli_sync_now() -> Result<CliSyncStatus, TauError> {
    inspect_status_inner(true)
}
