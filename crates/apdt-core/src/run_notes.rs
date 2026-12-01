//! Run notes for developers (`docs/DEV_LOOP_SPEC.md`, D4): one note per install of a test build, kept by Omega on this computer (never on the card): which
//! package went on (its hashes), when, where the backup is, one free line of the developer's own, and a snapshot of what the Pocket reported afterwards
//! (the Results page's runs). A note exports as a plain Markdown report, the per-iteration record the loop used to keep by hand.

use crate::{
    ErrorCode, TauError,
    results::{DiffLine, Run},
};
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::Path};

/// Notes kept; the oldest are dropped past this.
pub const MAX_NOTES: usize = 500;
/// Longest free-text line accepted.
pub const MAX_TEXT: usize = 4000;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RunResult {
    pub profile: String,
    pub captured_at: String,
    pub verdict: String,
    pub failing: Vec<String>,
    pub firmware: String,
    pub bitstream: String,
    pub changes: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RunNote {
    pub id: String,
    /// The card's volume name.
    pub card: String,
    /// When the install finished, in the host's local clock and the Pocket's stamp shape (`YYYY-MM-DDTHH:MM:SS`).
    pub stamp: String,
    pub core_id: String,
    pub shortname: String,
    pub version: String,
    /// The package's file name.
    pub package: String,
    pub package_sha256: String,
    /// `(file name inside the package, SHA-256)` for each bitstream.
    pub bitstreams: Vec<(String, String)>,
    pub backup_dir: String,
    pub files_written: u64,
    /// The developer's own line.
    pub text: String,
    /// Core-check errors the developer chose to install over ("L09: message"); empty when none were overridden.
    #[cfg_attr(feature = "serde", serde(default))]
    pub lint_overrides: Vec<String>,
    pub results: Vec<RunResult>,
    /// When the results were last attached (stamp), if ever.
    pub results_at: Option<String>,
}

fn io(e: impl std::fmt::Display) -> TauError {
    TauError::e(ErrorCode::Io, e.to_string())
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The SHA-256 of a package zip, and of each bitstream (`*.rbf_r`, `*.rbf`) inside it.
pub fn package_facts(zip_path: &Path) -> Result<(String, Vec<(String, String)>), TauError> {
    let mut f = fs::File::open(zip_path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let zip_hash = hex(&h.finalize());
    let mut bits = Vec::new();
    let mut archive = zip::ZipArchive::new(fs::File::open(zip_path)?).map_err(io)?;
    for i in 0..archive.len() {
        let mut e = archive.by_index(i).map_err(io)?;
        let name = e.name().to_string();
        let lower = name.to_ascii_lowercase();
        if e.is_file()
            && (lower.ends_with(".rbf_r") || lower.ends_with(".rbf"))
            && e.size() <= 64 << 20
        {
            let mut h = Sha256::new();
            loop {
                let n = e.read(&mut buf).map_err(io)?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
            }
            bits.push((name, hex(&h.finalize())));
        }
    }
    Ok((zip_hash, bits))
}

#[cfg(feature = "serde")]
fn load(path: &Path) -> Vec<RunNote> {
    fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

#[cfg(feature = "serde")]
fn save(path: &Path, notes: &[RunNote]) -> Result<(), TauError> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.part");
    fs::write(
        &tmp,
        serde_json::to_vec_pretty(notes)
            .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?,
    )?;
    fs::rename(&tmp, path)?;
    Ok(())
}

/// The notes of one card, newest first.
#[cfg(feature = "serde")]
pub fn list(store: &Path, card: &str) -> Vec<RunNote> {
    let mut v: Vec<RunNote> = load(store).into_iter().filter(|n| n.card == card).collect();
    v.sort_by(|a, b| b.stamp.cmp(&a.stamp).then_with(|| b.id.cmp(&a.id)));
    v
}

/// Every note on this computer (any card), in storage order.
#[cfg(feature = "serde")]
pub fn list_all(store: &Path) -> Vec<RunNote> {
    load(store)
}

/// Adds a note; the id is `<stamp digits>-<n>` so two installs in one second stay distinct.
#[cfg(feature = "serde")]
pub fn add(store: &Path, mut note: RunNote) -> Result<RunNote, TauError> {
    let mut all = load(store);
    let base: String = note.stamp.chars().filter(char::is_ascii_digit).collect();
    let n = all.iter().filter(|x| x.id.starts_with(&base)).count();
    note.id = format!("{base}-{n}");
    note.text = note.text.chars().take(MAX_TEXT).collect();
    all.push(note.clone());
    if all.len() > MAX_NOTES {
        all.sort_by(|a, b| a.stamp.cmp(&b.stamp));
        let cut = all.len() - MAX_NOTES;
        all.drain(..cut);
    }
    save(store, &all)?;
    Ok(note)
}

#[cfg(feature = "serde")]
fn edit(store: &Path, id: &str, f: impl FnOnce(&mut RunNote)) -> Result<RunNote, TauError> {
    let mut all = load(store);
    let Some(n) = all.iter_mut().find(|n| n.id == id) else {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            "That run note no longer exists.",
        ));
    };
    f(n);
    let out = n.clone();
    save(store, &all)?;
    Ok(out)
}

#[cfg(feature = "serde")]
pub fn set_text(store: &Path, id: &str, text: &str) -> Result<RunNote, TauError> {
    let text: String = text.chars().take(MAX_TEXT).collect();
    edit(store, id, |n| n.text = text)
}

/// Stores a snapshot of what the Pocket reported (the Results page's runs) so the note keeps it after the card is used for something else.
#[cfg(feature = "serde")]
pub fn attach_results(
    store: &Path,
    id: &str,
    results: Vec<RunResult>,
    at: &str,
) -> Result<RunNote, TauError> {
    edit(store, id, |n| {
        n.results = results;
        n.results_at = Some(at.to_string());
    })
}

#[cfg(feature = "serde")]
pub fn delete(store: &Path, id: &str) -> Result<(), TauError> {
    let mut all = load(store);
    let before = all.len();
    all.retain(|n| n.id != id);
    if all.len() == before {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            "That run note no longer exists.",
        ));
    }
    save(store, &all)
}

/// Turns the Results page's runs into the snapshot a note keeps. `describe` gives a run's report details (time, verdict, failing tests, build).
pub fn snapshot(
    runs: &[Run],
    describe: impl Fn(&Run) -> Option<(String, String, Vec<String>, String, String)>,
) -> Vec<RunResult> {
    runs.iter()
        .filter_map(|r| {
            let (captured_at, verdict, failing, firmware, bitstream) = describe(r)?;
            Some(RunResult {
                profile: r.profile.clone(),
                captured_at,
                verdict,
                failing,
                firmware,
                bitstream,
                changes: r.diff.clone(),
            })
        })
        .collect()
}

/// The note as a plain Markdown report.
pub fn markdown(n: &RunNote) -> String {
    let mut s = format!("# {} {} on {}\n\n", n.shortname, n.version, n.card);
    s.push_str(&format!(
        "- Installed: {}\n- Core: `{}`\n- Package: `{}`\n- Package SHA-256: `{}`\n",
        n.stamp.replace('T', " "),
        n.core_id,
        n.package,
        n.package_sha256
    ));
    for (name, h) in &n.bitstreams {
        s.push_str(&format!("- Bitstream `{name}` SHA-256: `{h}`\n"));
    }
    s.push_str(&format!(
        "- Files written: {}\n- Backup: `{}`\n\n",
        n.files_written, n.backup_dir
    ));
    if !n.lint_overrides.is_empty() {
        s.push_str("- **Core check errors overridden for this install:**\n");
        for o in &n.lint_overrides {
            s.push_str(&format!("  - {o}\n"));
        }
        s.push('\n');
    }
    s.push_str("## Note\n\n");
    s.push_str(if n.text.trim().is_empty() {
        "(none)"
    } else {
        n.text.trim()
    });
    s.push_str("\n\n## What the Pocket reported\n\n");
    if n.results.is_empty() {
        s.push_str("No results were attached to this run.\n");
    } else {
        if let Some(at) = &n.results_at {
            s.push_str(&format!("Attached {}.\n\n", at.replace('T', " ")));
        }
        for r in &n.results {
            s.push_str(&format!(
                "### {} ({})\n\n- Verdict: {}\n",
                r.profile,
                r.captured_at.replace('T', " "),
                r.verdict
            ));
            if !r.firmware.is_empty() || !r.bitstream.is_empty() {
                s.push_str(&format!(
                    "- Build: firmware {}, bitstream {}\n",
                    r.firmware, r.bitstream
                ));
            }
            if !r.failing.is_empty() {
                s.push_str(&format!("- Failing: {}\n", r.failing.join(", ")));
            }
            if r.changes.is_empty() {
                s.push_str("- Against the previous run of this profile: no measurable change\n");
            } else {
                s.push_str("- Against the previous run of this profile:\n");
                for c in &r.changes {
                    s.push_str(&format!(
                        "  - {:?}: {} {} → {}\n",
                        c.change, c.label, c.before, c.after
                    ));
                }
            }
            s.push('\n');
        }
    }
    s
}

/// A file name for the exported report: `run-<core>-<stamp digits>.md`, safe on every file system.
pub fn report_file_name(n: &RunNote) -> String {
    let core: String = n
        .shortname
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let stamp: String = n.stamp.chars().filter(char::is_ascii_digit).collect();
    format!("run-{core}-{stamp}.md")
}
