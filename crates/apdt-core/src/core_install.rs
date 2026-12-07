//! Standalone Pocket core package installer & older-build remover for
//! Analogue Pocket Dev Tools (`BuildsView` / `UpdatePlanView`).

use crate::{ErrorCode, TauError, core_pack, core_package::Limits, update};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, TryLockError},
};
use zip::ZipArchive;

static CARD_WRITE: Mutex<()> = Mutex::new(());

pub fn try_lock_card_write() -> Result<MutexGuard<'static, ()>, TauError> {
    match CARD_WRITE.try_lock() {
        Ok(g) => Ok(g),
        Err(TryLockError::Poisoned(p)) => Ok(p.into_inner()),
        Err(TryLockError::WouldBlock) => Err(TauError::e(
            ErrorCode::Io,
            "another change to a card is already running; wait for it to finish",
        )),
    }
}

pub fn validate_core_id(core_id: &str) -> Result<(), TauError> {
    let trimmed = core_id.trim();
    if trimmed.is_empty()
        || trimmed.contains(['/', '\\', ':', '\0'])
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains("..")
    {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("Invalid core_id '{core_id}'."),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct InstallOptions {
    /// Keep any existing `Assets/...` file already present on the card; still install new assets that do not yet exist.
    #[cfg_attr(feature = "serde", serde(default))]
    pub preserve_assets: bool,
    /// Skip all `Assets/...` entries from the package unconditionally (firmware/core + platform update only).
    #[cfg_attr(feature = "serde", serde(default))]
    pub skip_assets: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct InstallPlan {
    pub id: String,
    #[cfg_attr(feature = "serde", serde(default))]
    pub confirmation_token: String,
    pub core_id: String,
    pub version: String,
    pub already_installed: bool,
    pub files: usize,
    pub asset_files: usize,
    pub uncompressed_bytes: u64,
    #[cfg_attr(feature = "serde", serde(default))]
    pub preserve_assets: bool,
    #[cfg_attr(feature = "serde", serde(default))]
    pub skip_assets: bool,
    #[cfg_attr(feature = "serde", serde(default))]
    pub files_to_write: usize,
    #[cfg_attr(feature = "serde", serde(default))]
    pub skipped_asset_files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct InstallReport {
    pub core_id: String,
    pub version: String,
    pub files_written: u64,
    pub bytes_written: u64,
    pub backup_dir: String,
    #[cfg_attr(feature = "serde", serde(default))]
    pub verified_files: u64,
    #[cfg_attr(feature = "serde", serde(default))]
    pub cleared_caches: Vec<String>,
    #[cfg_attr(feature = "serde", serde(default))]
    pub bitstream_sha256s: BTreeMap<String, String>,
    #[cfg_attr(feature = "serde", serde(default))]
    pub skipped_assets: Vec<String>,
    /// macOS `._*` AppleDouble sidecars removed from beside the files and folders this install wrote.
    #[cfg_attr(feature = "serde", serde(default))]
    pub appledouble_removed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RemovePlan {
    pub id: String,
    pub core_id: String,
    pub files_to_remove: usize,
    pub bytes_to_remove: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RemoveReport {
    pub core_id: String,
    pub files_removed: usize,
    pub backup_dir: String,
}

fn confirm_token(tag: &str, card: &Path, core_id: &str, extra: &str) -> String {
    let mut h = Sha256::new();
    h.update(tag.as_bytes());
    h.update([0]);
    h.update(card.to_string_lossy().as_bytes());
    h.update([0]);
    h.update(core_id.as_bytes());
    h.update([0]);
    h.update(extra.as_bytes());
    format!("{:x}", h.finalize())[..16].to_string()
}

fn is_asset_path(rel: &Path) -> bool {
    rel.components()
        .next()
        .and_then(|c| c.as_os_str().to_str())
        .is_some_and(|first| first.eq_ignore_ascii_case("Assets"))
}

pub fn plan_install(zip_path: &Path, card: &Path) -> Result<InstallPlan, TauError> {
    plan_install_with_options(zip_path, card, InstallOptions::default())
}

pub fn plan_install_with_options(
    zip_path: &Path,
    card: &Path,
    options: InstallOptions,
) -> Result<InstallPlan, TauError> {
    if !card.is_dir() {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            "Choose an existing Pocket SD card folder first.",
        ));
    }
    let vetted = core_pack::vet_any(zip_path, Limits::default())?;
    let zip_sha256 = crate::sync::sha256_file(zip_path)?;
    let already_installed = card.join("Cores").join(&vetted.core_id).is_dir();

    let mut skipped_asset_files = Vec::new();
    if options.skip_assets || options.preserve_assets {
        let file = fs::File::open(zip_path)?;
        let mut archive = ZipArchive::new(file)
            .map_err(|e| TauError::e(ErrorCode::InstallRefused, e.to_string()))?;
        for i in 0..archive.len() {
            let entry = archive
                .by_index(i)
                .map_err(|e| TauError::e(ErrorCode::InstallRefused, e.to_string()))?;
            if entry.is_dir() {
                continue;
            }
            let Some(rel) = safe_rel(entry.name()) else {
                continue;
            };
            if is_asset_path(&rel) && (options.skip_assets || card.join(&rel).exists()) {
                skipped_asset_files.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
        skipped_asset_files.sort();
    }

    let files_to_write = vetted.files.saturating_sub(skipped_asset_files.len());
    let token_extra = if !options.skip_assets && !options.preserve_assets {
        zip_sha256
    } else {
        format!(
            "{zip_sha256}|skip_assets={}|preserve_assets={}",
            options.skip_assets, options.preserve_assets
        )
    };
    let token = confirm_token("install", card, &vetted.core_id, &token_extra);
    Ok(InstallPlan {
        id: token.clone(),
        confirmation_token: token,
        core_id: vetted.core_id,
        version: vetted.version,
        already_installed,
        files: vetted.files,
        asset_files: vetted.asset_files,
        uncompressed_bytes: vetted.uncompressed_bytes,
        preserve_assets: options.preserve_assets,
        skip_assets: options.skip_assets,
        files_to_write,
        skipped_asset_files,
    })
}

pub fn execute_install(
    zip_path: &Path,
    card: &Path,
    backup_root: &Path,
    confirmation: &str,
    stamp: &str,
) -> Result<InstallReport, TauError> {
    execute_install_with_options(
        zip_path,
        card,
        backup_root,
        confirmation,
        stamp,
        InstallOptions::default(),
    )
}

pub fn execute_install_with_options(
    zip_path: &Path,
    card: &Path,
    backup_root: &Path,
    confirmation: &str,
    stamp: &str,
    options: InstallOptions,
) -> Result<InstallReport, TauError> {
    let plan = plan_install_with_options(zip_path, card, options)?;
    if plan.id != confirmation {
        return Err(TauError::e(
            ErrorCode::ConfirmationMismatch,
            "Install confirmation token mismatch (if --preserve-assets or --skip-assets was used in install-plan, pass the same flag(s) to install).",
        ));
    }
    let safe_stamp: String = stamp
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let backup_dir = backup_root.join(format!("{}-{safe_stamp}", plan.core_id));
    let existing_core = card.join("Cores").join(&plan.core_id);
    if existing_core.is_dir() {
        copy_dir_all(
            &existing_core,
            &backup_dir.join("Cores").join(&plan.core_id),
        )?;
    }

    let file = fs::File::open(zip_path)?;
    let mut archive =
        ZipArchive::new(file).map_err(|e| TauError::e(ErrorCode::InstallRefused, e.to_string()))?;
    let mut files_written = 0u64;
    let mut bytes_written = 0u64;
    let mut verified_files = 0u64;
    let mut bitstream_sha256s = BTreeMap::new();
    let mut skipped_assets = Vec::new();
    let mut written_paths: Vec<PathBuf> = Vec::new();

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| TauError::e(ErrorCode::InstallRefused, e.to_string()))?;
        let Some(rel) = safe_rel(entry.name()) else {
            continue;
        };
        let dest = card.join(&rel);
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if is_asset_path(&rel) {
            if entry.is_dir() {
                if options.skip_assets {
                    continue;
                }
            } else if options.skip_assets || (options.preserve_assets && dest.exists()) {
                skipped_assets.push(rel_str);
                continue;
            }
        }
        if entry.is_dir() {
            fs::create_dir_all(&dest)?;
            written_paths.push(dest);
            continue;
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut buf = Vec::new();
        entry.read_to_end(&mut buf)?;
        bytes_written += buf.len() as u64;
        let expected_sha = {
            let mut h = Sha256::new();
            h.update(&buf);
            format!("{:x}", h.finalize())
        };
        fs::write(&dest, buf)?;
        let actual_sha = crate::sync::sha256_file(&dest)?;
        if actual_sha != expected_sha {
            return Err(TauError::e(
                ErrorCode::Io,
                format!(
                    "SHA-256 verification failed after writing '{}' (expected {expected_sha}, got {actual_sha}).",
                    rel.display()
                ),
            ));
        }
        verified_files += 1;
        written_paths.push(dest.clone());
        if rel_str.to_ascii_lowercase().ends_with(".rbf_r") {
            bitstream_sha256s.insert(rel_str, actual_sha);
        }
        files_written += 1;
    }
    skipped_assets.sort();

    // macOS writes `._name` AppleDouble companions beside files copied onto FAT/exFAT cards. Remove
    // only the companions of the files and folders this install wrote, never other `._` files.
    let mut appledouble_removed = 0usize;
    for path in &written_paths {
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
            let mut side = std::ffi::OsString::from("._");
            side.push(name);
            if fs::remove_file(parent.join(side)).is_ok() {
                appledouble_removed += 1;
            }
        }
    }

    let mut cleared_caches = Vec::new();
    for rel in update::CATALOG_CACHES {
        let cache_path = card.join(rel);
        if cache_path.exists() && fs::remove_file(&cache_path).is_ok() {
            cleared_caches.push(rel.to_string());
        }
    }

    Ok(InstallReport {
        core_id: plan.core_id,
        version: plan.version,
        files_written,
        bytes_written,
        backup_dir: backup_dir.to_string_lossy().into_owned(),
        verified_files,
        cleared_caches,
        bitstream_sha256s,
        skipped_assets,
        appledouble_removed,
    })
}

pub fn plan_remove_core(card: &Path, core_id: &str) -> Result<RemovePlan, TauError> {
    validate_core_id(core_id)?;
    let dir = card.join("Cores").join(core_id);
    if !dir.is_dir() {
        return Err(TauError::e(
            ErrorCode::NotFound,
            format!("Core {core_id} is not installed on this card."),
        ));
    }
    let (files_to_remove, bytes_to_remove) = dir_stats(&dir)?;
    Ok(RemovePlan {
        id: confirm_token("remove", card, core_id, ""),
        core_id: core_id.to_string(),
        files_to_remove,
        bytes_to_remove,
    })
}

pub fn execute_remove_core(
    card: &Path,
    core_id: &str,
    backup_root: &Path,
    confirmation: &str,
    stamp: &str,
) -> Result<RemoveReport, TauError> {
    validate_core_id(core_id)?;
    let plan = plan_remove_core(card, core_id)?;
    if plan.id != confirmation {
        return Err(TauError::e(
            ErrorCode::ConfirmationMismatch,
            "Removal confirmation token mismatch.",
        ));
    }
    let safe_stamp: String = stamp
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let backup_dir = backup_root.join(format!("removed-{core_id}-{safe_stamp}"));
    let src = card.join("Cores").join(core_id);
    let dst = backup_dir.join("Cores").join(core_id);
    copy_dir_all(&src, &dst)?;
    fs::remove_dir_all(&src)?;
    for rel in update::CATALOG_CACHES {
        let _ = fs::remove_file(card.join(rel));
    }
    Ok(RemoveReport {
        core_id: core_id.to_string(),
        files_removed: plan.files_to_remove,
        backup_dir: backup_dir.to_string_lossy().into_owned(),
    })
}

fn safe_rel(name: &str) -> Option<PathBuf> {
    let clean = name.trim_start_matches("./");
    if clean.is_empty()
        || clean.contains(['\0', '\\', ':'])
        || clean.starts_with('/')
        || clean.split('/').any(|p| p == "..")
    {
        return None;
    }
    let first = clean.split('/').next()?;
    if !matches!(first, "Cores" | "Assets" | "Platforms") {
        return None;
    }
    Some(PathBuf::from(clean))
}

fn dir_stats(root: &Path) -> Result<(usize, u64), io::Error> {
    let mut files = 0usize;
    let mut bytes = 0u64;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        if meta.is_dir() {
            let (f, b) = dir_stats(&entry.path())?;
            files += f;
            bytes += b;
        } else {
            files += 1;
            bytes += meta.len();
        }
    }
    Ok((files, bytes))
}

fn copy_dir_all(src: &Path, dst: &Path) -> Result<(), io::Error> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_all(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}
