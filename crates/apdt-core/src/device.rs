//! Cross-platform mounted Pocket SD card discovery.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MountedCard {
    pub path: String,
    pub name: String,
}

fn looks_like_pocket_card(root: &Path) -> bool {
    if !root.is_dir() {
        return false;
    }
    if std::fs::canonicalize(root).is_ok_and(|c| c == Path::new("/")) {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        matches!(name.as_ref(), "Cores" | "Assets" | "Platforms") && entry.path().is_dir()
    })
}

fn push_if_pocket(out: &mut Vec<MountedCard>, dir: &Path) {
    if looks_like_pocket_card(dir) {
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| dir.to_string_lossy().into_owned());
        let path = dir.to_string_lossy().into_owned();
        if !out.iter().any(|c| c.path == path) {
            out.push(MountedCard { path, name });
        }
    }
}

pub fn discover_mounted_cards() -> Vec<MountedCard> {
    let mut out = Vec::new();

    #[cfg(target_os = "windows")]
    {
        for letter in b'D'..=b'Z' {
            let root = PathBuf::from(format!("{}:\\", letter as char));
            push_if_pocket(&mut out, &root);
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
            if let Ok(entries) = std::fs::read_dir(parent) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if cfg!(target_os = "macos")
                        && p.is_symlink()
                        && std::fs::canonicalize(&p).is_ok_and(|c| c == Path::new("/"))
                    {
                        continue;
                    }
                    if p.is_dir() {
                        push_if_pocket(&mut out, &p);
                    }
                }
            }
        }
    }

    out.sort_by_key(|a| a.name.to_lowercase());
    out
}
