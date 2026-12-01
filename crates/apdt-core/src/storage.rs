//! Read-only storage capacity checks: whether a plan's `bytes_to_write`
//! would actually fit on its destination volume. Nothing here writes to
//! disk or reserves space -- a caller re-checks at execute time the same
//! way every other plan in this crate is only as fresh as its own inputs.

use crate::{ErrorCode, TauError};
use std::path::{Path, PathBuf};

/// A safety cushion reserved for filesystem overhead (journal blocks,
/// directory entries, wear-levelling on SD cards) and any concurrent
/// writes, on top of the bytes a plan says it needs. Deliberately generous:
/// SD cards commonly reserve their own spare area, but this crate has no way
/// to know a specific card's actual overhead, so it stays a fixed, named
/// constant rather than a guess embedded in call sites.
pub const DEFAULT_MARGIN_BYTES: u64 = 16 * 1024 * 1024;

/// Free/total space on the volume containing a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct VolumeSpace {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

/// Reads the free/total space of the volume containing `path`. `path` need
/// not exist yet (a plan's destination is often a file or folder that
/// hasn't been created) -- the nearest existing ancestor directory is
/// queried instead, which is always on the same volume.
pub fn volume_space(path: &Path) -> Result<VolumeSpace, TauError> {
    let existing = nearest_existing_ancestor(path)?;
    Ok(VolumeSpace {
        total_bytes: total_space(&existing)?,
        available_bytes: available_space(&existing)?,
    })
}

// The three disk-space questions the engine asks. On a computer they go to the operating system (`fs4`). WebAssembly (WASI) has no such call,
// so there they answer "unsupported"; every caller outside `volume_space` already treats a failed measurement as "cannot measure: do not
// block" (a 4096-byte cluster guess, or no space check), so a WebAssembly host (the Pocket Sync plugin) loses nothing it uses.
#[cfg(not(target_os = "wasi"))]
pub(crate) fn total_space(path: &Path) -> std::io::Result<u64> {
    fs4::total_space(path)
}
#[cfg(not(target_os = "wasi"))]
pub(crate) fn available_space(path: &Path) -> std::io::Result<u64> {
    fs4::available_space(path)
}
#[cfg(not(target_os = "wasi"))]
#[allow(dead_code)]
pub(crate) fn allocation_granularity(path: &Path) -> std::io::Result<u64> {
    fs4::allocation_granularity(path)
}
#[cfg(target_os = "wasi")]
pub(crate) fn total_space(_path: &Path) -> std::io::Result<u64> {
    Err(std::io::ErrorKind::Unsupported.into())
}
#[cfg(target_os = "wasi")]
pub(crate) fn available_space(_path: &Path) -> std::io::Result<u64> {
    Err(std::io::ErrorKind::Unsupported.into())
}
#[cfg(target_os = "wasi")]
pub(crate) fn allocation_granularity(_path: &Path) -> std::io::Result<u64> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Whether `bytes_needed` fits in the available space at `path`'s volume,
/// after reserving `margin_bytes` on top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CapacityCheck {
    pub space: VolumeSpace,
    pub bytes_needed: u64,
    pub margin_bytes: u64,
    pub fits: bool,
}

/// Checks whether a plan's `bytes_needed` fits at `path`'s volume. Read-only:
/// this reports what the volume looks like right now, it reserves nothing,
/// so a caller should still handle a full-disk failure at execute time --
/// the same "plan is only as fresh as when it was made" rule every other
/// plan in this crate already lives under.
pub fn check_capacity(
    path: &Path,
    bytes_needed: u64,
    margin_bytes: u64,
) -> Result<CapacityCheck, TauError> {
    let space = volume_space(path)?;
    let fits = space.available_bytes >= bytes_needed.saturating_add(margin_bytes);
    Ok(CapacityCheck {
        space,
        bytes_needed,
        margin_bytes,
        fits,
    })
}

pub(crate) fn nearest_existing_ancestor(path: &Path) -> Result<PathBuf, TauError> {
    let mut candidate = path.to_path_buf();
    loop {
        if candidate.as_os_str().is_empty() {
            candidate = std::env::current_dir()?;
        }
        if candidate.is_dir() {
            return Ok(candidate);
        }
        match candidate.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => candidate = parent.to_path_buf(),
            _ => {
                return Err(TauError::e(
                    ErrorCode::InvalidPathReference,
                    "no existing directory found on this path to check capacity against",
                ));
            }
        }
    }
}
