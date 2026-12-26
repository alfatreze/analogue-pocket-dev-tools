//! Analogue Pocket Dev Tools core library.
//!
//! Provides Analogue Pocket core building & linting, build series tracking,
//! QR/TPG diagnostics & check-summary decoding, SD-card role detection, and
//! monochrome `.bin` image conversion (`icon.bin` 36×36, `platform.bin` 521×165).

pub mod app_update;
pub mod build_series;
pub mod builder;
pub mod builds;
mod card;
pub mod card_role;
pub mod cardlayout;
pub mod carry;
pub mod compat;
pub mod core_files;
pub mod core_install;
pub mod core_lint;
pub mod core_pack;
pub mod core_package;
pub mod core_preview;
pub mod core_state;
pub mod core_version;
pub mod corehub;
pub mod device;
pub mod diag;
pub mod diagnostics;
mod error;
pub mod file_purpose;
pub mod github_oauth;
pub mod icon;
pub mod image;
pub mod image_convert;
pub mod image_edit;
mod index_read;
pub mod jtag;
pub mod mcp;
pub mod mcp_http;
pub mod menu_symptoms;
pub mod openfpga_submit;
pub mod package_editor;
pub mod persist_layout;
pub mod quartus_capacity;
pub mod quartus_events;
pub mod quartus_fit;
pub mod quartus_notice;
pub mod quartus_param;
pub mod quartus_registry;
pub mod quartus_report;
pub mod quartus_wait;
pub mod quartus_widget;
pub mod results;
pub mod run_notes;
pub mod screenshots;
pub mod skill_install;
pub mod skill_kb;
pub mod storage;
pub mod taud;
pub mod taxonomy;
pub mod tcc_guard;
pub mod tpg;

pub use card::*;
pub use error::*;
pub use index_read::*;

use crc32fast::hash as crc32;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

pub(crate) mod update {
    pub const CATALOG_CACHES: [&str; 5] = [
        "System/core_viewby_platform.bin",
        "System/corelist_cache.bin",
        "System/cores_cache.bin",
        "System/platform_viewby_category.bin",
        "System/platforms_cache.bin",
    ];
}

const MAGIC: u32 = 0x4249_4c54;
const HEADER: usize = 128;
const SECTIONS: [&str; 8] = [
    "artists",
    "albums",
    "tracks",
    "strings",
    "album_by_title",
    "track_by_title",
    "letters",
    "playlists",
];
pub const MAX_TRACKS: usize = 16_384;
pub const MAX_ALBUMS: usize = 2_048;
pub const MAX_ARTISTS: usize = 1_024;
const MAX_PLAYLISTS: usize = 64;
const MAX_FILE: usize = 4 << 20;
const MAX_STRINGS: usize = 3 << 20;

pub(crate) mod sync {
    use crate::TauError;
    use sha2::{Digest, Sha256};
    use std::{
        fs,
        io::Read,
        path::{Path, PathBuf},
    };

    /// Resolves `path` for containment comparisons even when it does not exist yet.
    pub(crate) fn resolve_for_compare(path: &Path) -> PathBuf {
        if let Ok(real) = path.canonicalize() {
            return real;
        }
        let mut tail = Vec::new();
        let mut cursor = path;
        while let Some(parent) = cursor.parent() {
            if let Some(name) = cursor.file_name() {
                tail.push(name.to_os_string());
            }
            if let Ok(real) = parent.canonicalize() {
                return tail.iter().rev().fold(real, |acc, part| acc.join(part));
            }
            cursor = parent;
        }
        path.to_path_buf()
    }

    pub fn backup_is_inside(backup: &Path, root: &Path) -> bool {
        resolve_for_compare(backup).starts_with(resolve_for_compare(root))
    }

    pub(crate) fn sha256_file(path: &Path) -> Result<String, TauError> {
        let mut file = fs::File::open(path)?;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        Ok(format!("{:x}", h.finalize()))
    }
}
