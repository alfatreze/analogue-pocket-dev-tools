//! Installs the skill into an AI client's skill folder, and replaces it there, without losing what only exists in that folder:
//! the user's own knowledge-base entries and notes, and the documents fetched by the skill's `bootstrap.py`.
//!
//! The new folder is built next to the old one and swapped in with a rename, so a failure leaves the old one in place. The replaced
//! folder is kept as one previous copy per client.

use crate::{ErrorCode, TauError, skill_kb};
use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

/// What the skill's `.gitignore` keeps out of the repository: it can never come back from GitHub.
pub const LOCAL_PATHS: [&str; 5] = [
    "references/knowledge-base/local-entries",
    "references/knowledge-base/local",
    "references/knowledge-base/INDEX.local.md",
    "references/docs-snapshot",
    "references/repo-src",
];

fn refused(msg: String) -> TauError {
    TauError {
        code: ErrorCode::InstallRefused,
        message: msg,
    }
}

fn present(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

fn is_link(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

fn remove_any(p: &Path) -> io::Result<()> {
    match fs::symlink_metadata(p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(m) if m.is_dir() => fs::remove_dir_all(p),
        Ok(_) => fs::remove_file(p),
    }
}

/// Copies a file or folder. Files that are already there are overwritten, others stay.
fn copy_tree(src: &Path, dst: &Path, skip_hidden: bool) -> io::Result<()> {
    if !src.is_dir() {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        return fs::copy(src, dst).map(|_| ());
    }
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        if skip_hidden && name.to_string_lossy().starts_with('.') {
            continue;
        }
        copy_tree(&entry.path(), &dst.join(&name), skip_hidden)?;
    }
    Ok(())
}

/// Moves a folder; copies it when the two places are on different disks.
fn move_tree(src: &Path, dst: &Path) -> io::Result<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    copy_tree(src, dst, false)?;
    fs::remove_dir_all(src)
}

/// Makes `dst` the previous copy, in place of the one before.
fn keep_as_previous(dst: &Path, previous: &Path) -> io::Result<()> {
    remove_any(previous)?;
    move_tree(dst, previous)
}

fn sibling(dst: &Path, tag: &str) -> PathBuf {
    let mut name = OsString::from(".apdt-");
    name.push(tag);
    name.push("-");
    name.push(dst.file_name().unwrap_or_default());
    dst.with_file_name(name)
}

/// Removes everything in `root` except hidden `.apdt-*` files and [`LOCAL_PATHS`].
pub(crate) fn clear_upstream_files(root: &Path) -> io::Result<()> {
    fn clear(dir: &Path, rel: &str) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            if (rel.is_empty() && name.starts_with(".apdt-")) || LOCAL_PATHS.contains(&&*path) {
                continue;
            }
            if LOCAL_PATHS
                .iter()
                .any(|l| l.starts_with(&format!("{path}/")))
                && entry.file_type()?.is_dir()
            {
                clear(&entry.path(), &path)?;
            } else {
                remove_any(&entry.path())?;
            }
        }
        Ok(())
    }
    clear(root, "")
}

/// True when `dst` holds the same upstream version as `src`.
pub fn is_current(src: &Path, dst: &Path) -> bool {
    match (skill_kb::read_sync_meta(src), skill_kb::read_sync_meta(dst)) {
        (Some(a), Some(b)) => a.commit_sha == b.commit_sha,
        _ => false,
    }
}

/// Installs the skill `src` as `dst`, or replaces it there. Local files come from the old folder, or from `previous` when there is none.
pub fn install(src: &Path, dst: &Path, previous: &Path) -> Result<(), TauError> {
    if is_link(dst) {
        return Err(refused(format!(
            "{} is a link: update the folder it points to instead.",
            dst.display()
        )));
    }
    if present(&dst.join(".git")) {
        return Err(refused(format!(
            "{} is a git checkout: update it with `git pull`.",
            dst.display()
        )));
    }
    let staging = sibling(dst, "new");
    remove_any(&staging)?;
    let built = (|| -> io::Result<()> {
        copy_tree(src, &staging, true)?;
        let meta = src.join(".apdt-sync.json");
        if meta.is_file() {
            fs::copy(&meta, staging.join(".apdt-sync.json"))?;
        }
        let old = if dst.is_dir() { dst } else { previous };
        for rel in LOCAL_PATHS {
            if present(&old.join(rel)) {
                copy_tree(&old.join(rel), &staging.join(rel), false)?;
            }
        }
        Ok(())
    })();
    if let Err(e) = built {
        let _ = remove_any(&staging);
        return Err(e.into());
    }
    if !present(dst) {
        return Ok(fs::rename(&staging, dst)?);
    }
    let old = sibling(dst, "old");
    remove_any(&old)?;
    fs::rename(dst, &old)?;
    if let Err(e) = fs::rename(&staging, dst) {
        let _ = fs::rename(&old, dst);
        let _ = remove_any(&staging);
        return Err(e.into());
    }
    Ok(keep_as_previous(&old, previous)?)
}

/// Takes the skill out of a client's folder. The folder is kept as the previous copy; a link is only unlinked.
pub fn uninstall(dst: &Path, previous: &Path) -> Result<(), TauError> {
    if is_link(dst) {
        return Ok(fs::remove_file(dst)?);
    }
    if dst.is_dir() {
        keep_as_previous(dst, previous)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    const ENTRY: &str = "references/knowledge-base/local-entries/KB-900-mine.md";

    struct Dirs(PathBuf);
    impl Dirs {
        fn new() -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let n = N.fetch_add(1, Ordering::Relaxed);
            let d = std::env::temp_dir().join(format!("apdt-install-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            let s = Self(d);
            s.put("src/SKILL.md", "v2");
            s.put("src/references/new.md", "new");
            s.version("src", "sha2");
            s
        }
        fn p(&self, rel: &str) -> PathBuf {
            self.0.join(rel)
        }
        fn put(&self, rel: &str, text: &str) {
            fs::create_dir_all(self.p(rel).parent().unwrap()).unwrap();
            fs::write(self.p(rel), text).unwrap();
        }
        fn get(&self, rel: &str) -> Option<String> {
            fs::read_to_string(self.p(rel)).ok()
        }
        fn version(&self, dir: &str, sha: &str) {
            self.put(
                &format!("{dir}/.apdt-sync.json"),
                &format!(
                    r#"{{"repo":"r","branch":"main","commit_sha":"{sha}","commit_date":"","commit_message":"","synced_at":0,"source":"github"}}"#
                ),
            );
        }
        /// An installed older version with every kind of local file, and one file the new version no longer has.
        fn old_install(&self) {
            self.put("dst/SKILL.md", "v1");
            self.put("dst/references/gone.md", "old");
            self.put(&format!("dst/{ENTRY}"), "my entry");
            self.put("dst/references/knowledge-base/local/relevance.md", "notes");
            self.put("dst/references/knowledge-base/INDEX.local.md", "index");
            self.put("dst/references/docs-snapshot/a.txt", "doc");
            self.put("dst/references/repo-src/core.v", "rtl");
        }
        fn install(&self) -> Result<(), TauError> {
            install(&self.p("src"), &self.p("dst"), &self.p("prev"))
        }
        fn assert_local_files(&self) {
            for (f, t) in [
                (ENTRY, "my entry"),
                ("references/knowledge-base/local/relevance.md", "notes"),
                ("references/knowledge-base/INDEX.local.md", "index"),
                ("references/docs-snapshot/a.txt", "doc"),
                ("references/repo-src/core.v", "rtl"),
            ] {
                assert_eq!(self.get(&format!("dst/{f}")).as_deref(), Some(t), "{f}");
            }
        }
    }
    impl Drop for Dirs {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_update_keeps_local_files_and_drops_old_upstream_files() {
        let d = Dirs::new();
        d.old_install();
        assert!(!is_current(&d.p("src"), &d.p("dst")));
        d.install().unwrap();
        d.assert_local_files();
        assert_eq!(d.get("dst/SKILL.md").as_deref(), Some("v2"));
        assert_eq!(d.get("dst/references/new.md").as_deref(), Some("new"));
        assert_eq!(d.get("dst/references/gone.md"), None);
        assert!(is_current(&d.p("src"), &d.p("dst")));
        assert_eq!(d.get("prev/SKILL.md").as_deref(), Some("v1"));
        assert_eq!(d.get("prev/references/gone.md").as_deref(), Some("old"));
        let left: Vec<_> = fs::read_dir(&d.0).unwrap().flatten().collect();
        assert_eq!(left.len(), 3, "nothing but src, dst and prev: {left:?}");
        d.version("src", "sha3");
        assert!(!is_current(&d.p("src"), &d.p("dst")));
    }

    #[test]
    fn a_first_install_has_no_local_files() {
        let d = Dirs::new();
        d.install().unwrap();
        assert_eq!(d.get("dst/SKILL.md").as_deref(), Some("v2"));
        assert!(!d.p("dst/references/knowledge-base").exists());
        assert!(!d.p("prev").exists());
    }

    #[test]
    fn removing_and_installing_again_brings_the_local_files_back() {
        let d = Dirs::new();
        d.old_install();
        uninstall(&d.p("dst"), &d.p("prev")).unwrap();
        assert!(!d.p("dst").exists());
        d.install().unwrap();
        d.assert_local_files();
    }

    #[test]
    fn a_failed_update_leaves_the_old_folder_alone() {
        let d = Dirs::new();
        d.old_install();
        fs::remove_dir_all(d.p("src")).unwrap();
        assert!(d.install().is_err());
        d.assert_local_files();
        assert_eq!(d.get("dst/SKILL.md").as_deref(), Some("v1"));
    }

    #[test]
    fn a_git_checkout_is_not_replaced() {
        let d = Dirs::new();
        d.old_install();
        d.put("dst/.git/HEAD", "ref");
        assert!(d.install().unwrap_err().message.contains("git pull"));
        assert_eq!(d.get("dst/SKILL.md").as_deref(), Some("v1"));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_not_followed() {
        let d = Dirs::new();
        d.put("real/SKILL.md", "mine");
        std::os::unix::fs::symlink(d.p("real"), d.p("dst")).unwrap();
        assert!(d.install().is_err());
        uninstall(&d.p("dst"), &d.p("prev")).unwrap();
        assert!(!present(&d.p("dst")));
        assert_eq!(d.get("real/SKILL.md").as_deref(), Some("mine"));
    }

    #[test]
    fn clearing_the_apps_own_copy_keeps_local_files() {
        let d = Dirs::new();
        d.old_install();
        d.put("dst/.apdt-learnings/x.json", "draft");
        clear_upstream_files(&d.p("dst")).unwrap();
        d.assert_local_files();
        assert_eq!(d.get("dst/SKILL.md"), None);
        assert_eq!(d.get("dst/references/gone.md"), None);
        assert_eq!(
            d.get("dst/.apdt-learnings/x.json").as_deref(),
            Some("draft")
        );
    }
}
