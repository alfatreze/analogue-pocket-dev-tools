//! macOS TCC (Transparency, Consent, and Control) fast-fail path guard.
//!
//! When an unsigned or rebuilt macOS app loses its TCC grant for protected
//! locations (`~/Downloads`, `~/Desktop`, `~/Documents`, or `/Volumes/<vol>`),
//! blocking filesystem calls inside background worker threads can stall for
//! `30s+` until the client times out instead of returning an error.
//!
//! This module lexically classifies paths under TCC-protected roots (without
//! touching the filesystem first) and runs a single bounded-timeout probe on a
//! helper thread so callers fail fast with an actionable System Settings error.

use crate::{ErrorCode, TauError};
use serde_json::Value;
use std::{
    collections::HashSet,
    io,
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

/// Default timeout before treating an unresponsive TCC folder probe as blocked.
pub const DEFAULT_TCC_PROBE_TIMEOUT: Duration = Duration::from_millis(2500);

/// Longer timeout for `/Volumes/*` because FSKit/exFAT SD cards and USB readers
/// can take several seconds to spin up or wake before answering `read_dir`.
pub const REMOVABLE_VOLUME_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

static STALLED_TCC_ROOTS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

fn stalled_roots() -> &'static Mutex<HashSet<PathBuf>> {
    STALLED_TCC_ROOTS.get_or_init(|| Mutex::new(HashSet::new()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TccRoot {
    pub label: String,
    pub setting_pane: &'static str,
    pub root: PathBuf,
}

impl TccRoot {
    /// Returns the appropriate probe timeout for this protected root.
    pub fn default_timeout(&self) -> Duration {
        if self.setting_pane == "Removable Volumes" {
            REMOVABLE_VOLUME_PROBE_TIMEOUT
        } else {
            DEFAULT_TCC_PROBE_TIMEOUT
        }
    }
}

fn expand_tilde(path: &Path, home: Option<&Path>) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(h) = home {
        if raw == "~" {
            return h.to_path_buf();
        }
        if let Some(rest) = raw.strip_prefix("~/") {
            return h.join(rest);
        }
    }
    path.to_path_buf()
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    // Nothing left to pop above root; ignore redundant `..`.
                }
            }
            Component::Normal(part) => out.push(part),
        }
    }
    out
}

fn norm_components(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

fn components_match_prefix(path_comps: &[String], prefix_comps: &[String]) -> bool {
    path_comps.len() >= prefix_comps.len()
        && path_comps
            .iter()
            .zip(prefix_comps.iter())
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// Purely lexical classification of macOS TCC-protected roots.
///
/// Must NEVER hit the filesystem (`canonicalize` / `metadata` / `exists`), because
/// those syscalls can themselves stall when TCC blocks the directory.
pub fn tcc_protected_root(path: &Path, home: Option<&Path>) -> Option<TccRoot> {
    let expanded = expand_tilde(path, home);
    let norm = normalize_lexical(&expanded);
    if !norm.is_absolute() {
        return None;
    }
    let path_comps = norm_components(&norm);

    if let Some(h) = home {
        let norm_home = normalize_lexical(h);
        if norm_home.is_absolute() {
            let home_comps = norm_components(&norm_home);
            for (folder, label) in [
                ("Downloads", "~/Downloads"),
                ("Desktop", "~/Desktop"),
                ("Documents", "~/Documents"),
            ] {
                let mut target_comps = home_comps.clone();
                target_comps.push(folder.to_string());
                if components_match_prefix(&path_comps, &target_comps) {
                    return Some(TccRoot {
                        label: label.to_string(),
                        setting_pane: "Files & Folders",
                        root: norm_home.join(folder),
                    });
                }
            }
        }
    }

    if path_comps.len() >= 2 && path_comps[0].eq_ignore_ascii_case("Volumes") {
        let vol = &path_comps[1];
        if !vol.is_empty() {
            return Some(TccRoot {
                label: format!("/Volumes/{vol}"),
                setting_pane: "Removable Volumes",
                root: PathBuf::from("/Volumes").join(vol),
            });
        }
    }

    None
}

/// Formats an actionable macOS System Settings error for a blocked or timed-out TCC folder.
pub fn format_tcc_error(tcc: &TccRoot, timed_out: bool) -> TauError {
    let reason = if timed_out && tcc.setting_pane == "Removable Volumes" {
        "timed out waiting for macOS Removable Volumes permission prompt or slow SD card/USB wake"
    } else if timed_out {
        "timed out waiting for macOS folder permission prompt"
    } else {
        "permission denied"
    };
    let msg = if tcc.setting_pane == "Removable Volumes" {
        format!(
            "macOS blocked access to {} — grant permission in System Settings > Privacy & Security > Files & Folders (Removable Volumes) for Analogue Pocket Dev Tools (or the host app running `apdt mcp`), then retry — or copy target files into /tmp as a workaround ({reason}).",
            tcc.label
        )
    } else {
        format!(
            "macOS blocked access to {} — grant permission in System Settings > Privacy & Security > Files & Folders for Analogue Pocket Dev Tools (or the host app running `apdt mcp`), then retry — or copy target files into /tmp as a workaround ({reason}).",
            tcc.label
        )
    };
    TauError::e(ErrorCode::Io, msg)
}

/// Runs `probe_fn` on a helper thread bounded by `timeout`, tracking currently stalled
/// TCC roots so repeated calls fail immediately without leaking unbounded probe threads.
pub fn probe_path_with<F>(tcc: &TccRoot, timeout: Duration, probe_fn: F) -> Result<(), TauError>
where
    F: FnOnce(&Path) -> io::Result<()> + Send + 'static,
{
    {
        let guard = stalled_roots().lock().unwrap_or_else(|p| p.into_inner());
        if guard.contains(&tcc.root) {
            return Err(format_tcc_error(tcc, true));
        }
    }

    let (tx, rx) = mpsc::sync_channel(1);
    let finished = Arc::new(AtomicBool::new(false));
    let finished_bg = Arc::clone(&finished);
    let root_bg = tcc.root.clone();

    let spawn_res = thread::Builder::new()
        .name("apdt-tcc-probe".to_string())
        .spawn(move || {
            let res = probe_fn(&root_bg);
            finished_bg.store(true, Ordering::SeqCst);
            if let Ok(mut guard) = stalled_roots().lock() {
                guard.remove(&root_bg);
            } else {
                stalled_roots()
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&root_bg);
            }
            let _ = tx.send(res);
        });

    if let Err(e) = spawn_res {
        return Err(TauError::e(
            ErrorCode::Io,
            format!("failed to spawn macOS TCC probe thread: {e}"),
        ));
    }

    match rx.recv_timeout(timeout) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) if e.kind() == io::ErrorKind::PermissionDenied => {
            Err(format_tcc_error(tcc, false))
        }
        Ok(Err(_)) => Ok(()),
        Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => {
            let mut guard = stalled_roots().lock().unwrap_or_else(|p| p.into_inner());
            if !finished.load(Ordering::SeqCst) {
                guard.insert(tcc.root.clone());
            }
            Err(format_tcc_error(tcc, true))
        }
    }
}

/// Checks whether `path` is accessible on macOS without hanging on TCC prompts.
///
/// No-op (`Ok(())`) on non-macOS platforms and for paths outside TCC-protected roots.
pub fn check_path_accessible(path: &Path, timeout: Duration) -> Result<(), TauError> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (path, timeout);
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let Some(tcc) = tcc_protected_root(path, home.as_deref()) else {
            return Ok(());
        };
        if tcc.setting_pane == "Removable Volumes"
            && let Ok(meta) = std::fs::symlink_metadata(&tcc.root)
            && meta.file_type().is_symlink()
            && std::fs::read_link(&tcc.root).is_ok_and(|target| target == Path::new("/"))
        {
            return Ok(());
        }
        probe_path_with(&tcc, timeout, |root| {
            let mut rd = std::fs::read_dir(root)?;
            let _ = rd.next();
            Ok(())
        })
    }
}

/// Checks whether `path` is accessible on macOS using the default timeout for its TCC root.
///
/// No-op (`Ok(())`) on non-macOS platforms and for paths outside TCC-protected roots.
pub fn check_path_accessible_default(path: &Path) -> Result<(), TauError> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let Some(tcc) = tcc_protected_root(path, home.as_deref()) else {
            return Ok(());
        };
        check_path_accessible(path, tcc.default_timeout())
    }
}

/// Walks a JSON value recursively and collects string values that look like filesystem paths.
pub fn collect_candidate_paths(val: &Value, out: &mut Vec<PathBuf>) {
    match val {
        Value::Object(map) => {
            for v in map.values() {
                collect_candidate_paths(v, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_candidate_paths(item, out);
            }
        }
        Value::String(s) => {
            let t = s.trim();
            if t == "~" || t.starts_with("~/") || t.starts_with('/') {
                out.push(PathBuf::from(t));
            }
        }
        _ => {}
    }
}

/// Checks all path-like MCP tool arguments against the macOS TCC guard before running the tool.
pub fn check_mcp_args_tcc(args: &Value) -> Result<(), TauError> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = args;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let mut candidates = Vec::new();
        collect_candidate_paths(args, &mut candidates);
        let mut seen_roots = HashSet::new();
        for cand in candidates {
            if let Some(tcc) = tcc_protected_root(&cand, home.as_deref())
                && seen_roots.insert(tcc.root.clone())
            {
                check_path_accessible(&cand, tcc.default_timeout())?;
            }
        }
        Ok(())
    }
}
