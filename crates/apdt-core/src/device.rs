//! Cross-platform mounted Pocket SD card discovery and safe volume ejection.

use crate::{ErrorCode, TauError, tcc_guard};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MountedCard {
    pub path: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BlockedVolume {
    pub path: String,
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MountedCardsReport {
    pub cards: Vec<MountedCard>,
    pub blocked_volumes: Vec<BlockedVolume>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EjectReport {
    pub card_root: String,
    pub ejected: bool,
    pub method: String,
    pub message: String,
}

fn looks_like_pocket_card(root: &Path) -> bool {
    if !root.is_dir() {
        return false;
    }
    if fs::canonicalize(root).is_ok_and(|c| c == Path::new("/")) {
        return false;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        matches!(name.as_ref(), "Cores" | "Assets" | "Platforms") && entry.path().is_dir()
    })
}

fn volume_name(dir: &Path) -> String {
    dir.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| dir.to_string_lossy().into_owned())
}

fn push_if_pocket(out: &mut Vec<MountedCard>, dir: &Path) {
    if looks_like_pocket_card(dir) {
        let name = volume_name(dir);
        let path = dir.to_string_lossy().into_owned();
        if !out.iter().any(|c| c.path == path) {
            out.push(MountedCard { path, name });
        }
    }
}

/// Discovers mounted Analogue Pocket SD cards while surfacing macOS TCC-blocked volumes
/// fast instead of stalling directory scans.
pub fn discover_mounted_cards_report() -> MountedCardsReport {
    let mut cards = Vec::new();
    let mut blocked_volumes: Vec<BlockedVolume> = Vec::new();

    #[cfg(target_os = "windows")]
    {
        for letter in b'D'..=b'Z' {
            let root = PathBuf::from(format!("{}:\\", letter as char));
            push_if_pocket(&mut cards, &root);
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let mut scan_roots: Vec<PathBuf> = Vec::new();

        #[cfg(target_os = "macos")]
        {
            scan_roots.push(PathBuf::from("/Volumes"));
        }

        #[cfg(target_os = "linux")]
        {
            scan_roots.push(PathBuf::from("/media"));
            scan_roots.push(PathBuf::from("/run/media"));
            scan_roots.push(PathBuf::from("/mnt"));
            if let Ok(user) = std::env::var("USER") {
                scan_roots.push(PathBuf::from("/media").join(&user));
                scan_roots.push(PathBuf::from("/run/media").join(&user));
            }
        }

        for parent in scan_roots {
            if let Ok(entries) = fs::read_dir(parent) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    #[cfg(target_os = "macos")]
                    {
                        if fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink())
                            && fs::read_link(&p).is_ok_and(|t| t == Path::new("/"))
                        {
                            continue;
                        }
                        if let Err(err) = tcc_guard::check_path_accessible_default(&p) {
                            blocked_volumes.push(BlockedVolume {
                                path: p.to_string_lossy().into_owned(),
                                name: volume_name(&p),
                                reason: err.message,
                            });
                            continue;
                        }
                    }
                    if p.is_dir() {
                        push_if_pocket(&mut cards, &p);
                    }
                }
            }
        }
    }

    cards.sort_by_key(|a| a.name.to_lowercase());
    blocked_volumes.sort_by_key(|a| a.name.to_lowercase());
    MountedCardsReport {
        cards,
        blocked_volumes,
    }
}

pub fn discover_mounted_cards() -> Vec<MountedCard> {
    discover_mounted_cards_report().cards
}

/// Validates that a canonicalized path is a safe removable-volume mount root to eject.
pub fn validate_eject_path_shape(canon: &Path, home: Option<&Path>) -> Result<(), TauError> {
    if canon.as_os_str().is_empty() || canon == Path::new("/") {
        return Err(TauError::e(
            ErrorCode::InstallRefused,
            format!(
                "Refused: '{}' is not an ejectable removable volume root.",
                canon.display()
            ),
        ));
    }

    if let Some(h) = home
        && !h.as_os_str().is_empty()
        && (canon == h || canon.starts_with(h) || h.starts_with(canon))
    {
        return Err(TauError::e(
            ErrorCode::InstallRefused,
            format!(
                "Refused: '{}' is inside or overlaps the user home directory.",
                canon.display()
            ),
        ));
    }

    const FORBIDDEN_SYSTEM_PREFIXES: [&str; 10] = [
        "/tmp",
        "/private/tmp",
        "/Users",
        "/System",
        "/Applications",
        "/Library",
        "/var",
        "/etc",
        "/usr",
        "/bin",
    ];
    for prefix in FORBIDDEN_SYSTEM_PREFIXES {
        let p = Path::new(prefix);
        if canon == p || canon.starts_with(p) {
            return Err(TauError::e(
                ErrorCode::InstallRefused,
                format!(
                    "Refused: '{}' is a protected system directory, not a removable volume.",
                    canon.display()
                ),
            ));
        }
    }
    if canon == Path::new("/sbin") || canon.starts_with("/sbin") {
        return Err(TauError::e(
            ErrorCode::InstallRefused,
            format!(
                "Refused: '{}' is a protected system directory, not a removable volume.",
                canon.display()
            ),
        ));
    }

    #[cfg(target_os = "macos")]
    {
        let is_direct_volume = canon.parent() == Some(Path::new("/Volumes"))
            && canon.file_name().is_some_and(|n| !n.is_empty());
        if !is_direct_volume {
            return Err(TauError::e(
                ErrorCode::InstallRefused,
                format!(
                    "Refused: '{}' must be a mounted volume root directly under /Volumes/<volume>.",
                    canon.display()
                ),
            ));
        }
    }

    #[cfg(target_os = "linux")]
    {
        let parts: Vec<String> = canon
            .components()
            .filter_map(|c| match c {
                std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect();
        let is_mount_root = (parts.len() == 2 && matches!(parts[0].as_str(), "mnt" | "media"))
            || (parts.len() == 3 && parts[0] == "media")
            || (parts.len() == 4 && parts[0] == "run" && parts[1] == "media");
        if !is_mount_root {
            return Err(TauError::e(
                ErrorCode::InstallRefused,
                format!(
                    "Refused: '{}' must be a mounted volume root under /mnt, /media, or /run/media.",
                    canon.display()
                ),
            ));
        }
    }

    #[cfg(target_os = "windows")]
    {
        let raw = canon.to_string_lossy();
        let trimmed = raw.strip_prefix(r"\\?\").unwrap_or(raw.as_ref());
        let bytes = trimmed.as_bytes();
        let is_removable_drive = bytes.len() == 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/')
            && bytes[0].to_ascii_uppercase() >= b'D';
        if !is_removable_drive {
            return Err(TauError::e(
                ErrorCode::InstallRefused,
                format!(
                    "Refused: '{}' must be a removable drive root (D:\\ through Z:\\).",
                    canon.display()
                ),
            ));
        }
    }

    Ok(())
}

/// Verifies `path` exists as a directory, resolves its canonical path, and checks eject safety rules.
pub fn validate_eject_target(path: &Path) -> Result<PathBuf, TauError> {
    if !path.is_dir() {
        return Err(TauError::e(
            ErrorCode::InstallRefused,
            format!(
                "Refused: card_root '{}' does not exist or is not a directory.",
                path.display()
            ),
        ));
    }
    let canon = fs::canonicalize(path)?;
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    validate_eject_path_shape(&canon, home.as_deref())?;
    #[cfg(target_os = "windows")]
    refuse_windows_working_drive(&canon)?;
    Ok(canon)
}

/// Windows: a drive letter alone says nothing about removability, so also refuse any drive that
/// hosts the running app, the working directory, the temp directory or the system drive.
#[cfg(target_os = "windows")]
fn refuse_windows_working_drive(canon: &Path) -> Result<(), TauError> {
    fn drive_of(p: &Path) -> Option<u8> {
        let canon = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let raw = canon.to_string_lossy().into_owned();
        let trimmed = raw.strip_prefix(r"\\?\").unwrap_or(raw.as_str());
        let b = trimmed.as_bytes();
        (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
            .then(|| b[0].to_ascii_uppercase())
    }
    let Some(target) = drive_of(canon) else {
        return Ok(());
    };
    let mut in_use = vec![std::env::temp_dir()];
    if let Ok(p) = std::env::current_dir() {
        in_use.push(p);
    }
    if let Ok(p) = std::env::current_exe() {
        in_use.push(p);
    }
    if let Some(sys) = std::env::var_os("SystemDrive") {
        in_use.push(PathBuf::from(format!("{}\\", sys.to_string_lossy())));
    }
    if in_use.iter().any(|p| drive_of(p) == Some(target)) {
        return Err(TauError::e(
            ErrorCode::InstallRefused,
            format!(
                "Refused: '{}' is a drive this app or the system is using, not a removable card.",
                canon.display()
            ),
        ));
    }
    Ok(())
}

/// Safely ejects a mounted Pocket SD card volume after verifying path safety and TCC access.
pub fn eject_mounted_card(path: &Path) -> Result<EjectReport, TauError> {
    tcc_guard::check_path_accessible_default(path)?;
    let canon = validate_eject_target(path)?;
    let card_root = canon.to_string_lossy().into_owned();

    #[cfg(target_os = "macos")]
    {
        let out = Command::new("diskutil")
            .arg("eject")
            .arg(&canon)
            .output()
            .map_err(|e| TauError::e(ErrorCode::Io, format!("failed to invoke diskutil: {e}")))?;
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if out.status.success() {
            return Ok(EjectReport {
                card_root,
                ejected: true,
                method: "diskutil eject".to_string(),
                message: if stdout.is_empty() {
                    format!("Disk {} ejected.", canon.display())
                } else {
                    stdout
                },
            });
        }
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        Err(TauError::e(
            ErrorCode::Io,
            format!("diskutil eject failed for '{}': {detail}", canon.display()),
        ))
    }

    #[cfg(target_os = "linux")]
    {
        let out = Command::new("umount")
            .arg(&canon)
            .output()
            .map_err(|e| TauError::e(ErrorCode::Io, format!("failed to invoke umount: {e}")))?;
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if out.status.success() {
            return Ok(EjectReport {
                card_root,
                ejected: true,
                method: "umount".to_string(),
                message: if stdout.is_empty() {
                    format!("Volume {} unmounted.", canon.display())
                } else {
                    stdout
                },
            });
        }
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        Err(TauError::e(
            ErrorCode::Io,
            format!("umount failed for '{}': {detail}", canon.display()),
        ))
    }

    #[cfg(target_os = "windows")]
    {
        let raw = canon.to_string_lossy();
        let trimmed = raw.strip_prefix(r"\\?\").unwrap_or(raw.as_ref());
        let drive_letter = trimmed
            .bytes()
            .next()
            .map(|b| (b as char).to_ascii_uppercase())
            .filter(|c| ('D'..='Z').contains(c))
            .ok_or_else(|| {
                TauError::e(
                    ErrorCode::InstallRefused,
                    format!("Refused: '{}' is not an ejectable drive.", canon.display()),
                )
            })?;
        let script = format!(
            "(New-Object -ComObject Shell.Application).Namespace(17).ParseName('{drive_letter}:').InvokeVerb('Eject')"
        );
        let out = Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .output()
            .map_err(|e| TauError::e(ErrorCode::Io, format!("failed to invoke powershell: {e}")))?;
        if out.status.success() {
            return Ok(EjectReport {
                card_root,
                ejected: true,
                method: "Shell.Application Eject".to_string(),
                message: format!("Drive {drive_letter}: ejected."),
            });
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(TauError::e(
            ErrorCode::Io,
            format!("Drive eject failed for '{drive_letter}:': {stderr}"),
        ))
    }
}
