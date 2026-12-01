//! Embedded & GitHub-synced `analogue-pocket-dev` skill and evidence-graded
//! knowledge base (`alfatreze/analogue-pocket-dev-skill`), plus structured
//! `/learn` draft capture and `INDEX.md` regeneration.

use crate::{ErrorCode, TauError, github_oauth};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const UPSTREAM_REPO: &str = "alfatreze/analogue-pocket-dev-skill";
pub const UPSTREAM_BRANCH: &str = "main";
pub const SKILL_NAME: &str = "analogue-pocket-dev";
pub const ENV_SKILL_DIR: &str = "APDT_SKILL_DIR";

const SEED_ZIP: &[u8] = include_bytes!("../data/analogue-pocket-dev-seed.zip");

pub const VALID_STATUSES: [&str; 6] = [
    "community-reported",
    "docs-verified",
    "source-verified",
    "hardware-validated",
    "disputed",
    "refuted",
];

pub const VALID_CONFIDENCES: [&str; 3] = ["low", "medium", "high"];

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct SkillSyncMeta {
    pub repo: String,
    pub branch: String,
    pub commit_sha: String,
    pub commit_date: String,
    pub commit_message: String,
    pub synced_at: u64,
    /// `"seed"` or `"github"`.
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct KbEntrySummary {
    pub id: String,
    pub path: String,
    pub title: String,
    pub status: String,
    pub confidence: String,
    pub first_seen: String,
    pub last_verified: String,
    pub tags: Vec<String>,
    pub applies_to: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SkillDocSummary {
    pub path: String,
    pub title: String,
    /// `"skill"`, `"reference"`, or `"kb"`.
    pub kind: String,
    pub kb: Option<KbEntrySummary>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SkillSearchHit {
    pub path: String,
    pub title: String,
    pub kind: String,
    pub id: Option<String>,
    pub status: Option<String>,
    pub confidence: Option<String>,
    pub tags: Vec<String>,
    pub score: u32,
    pub excerpt: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SkillOverview {
    pub root: String,
    pub sync: SkillSyncMeta,
    pub total_docs: usize,
    pub kb_count: usize,
    pub docs: Vec<SkillDocSummary>,
    pub status_counts: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum LearningKind {
    #[default]
    NewEntry,
    EvidenceUpdate,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct LearningDraft {
    pub id: String,
    pub kind: LearningKind,
    pub target_kb_id: Option<String>,
    pub title: String,
    pub status: String,
    pub confidence: String,
    pub tags: Vec<String>,
    pub applies_to: String,
    pub claim: String,
    pub evidence: String,
    pub how_to_validate: String,
    pub sources: Vec<String>,
    pub created_at: u64,
    pub created_by: String,
    pub pr_url: Option<String>,
    pub pr_number: Option<u64>,
    pub assigned_kb_id: Option<String>,
    pub local_only: bool,
    pub project_note: Option<String>,
    pub title_contains: Option<String>,
    pub private_patterns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LearningValidation {
    pub valid: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub matched_private_patterns: Vec<String>,
    pub target_kb_title: Option<String>,
    pub duplicate_candidates: Vec<SkillSearchHit>,
}

fn err(code: ErrorCode, msg: impl Into<String>) -> TauError {
    TauError::e(code, msg)
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Returns `YYYY-MM-DD` UTC from a UNIX timestamp using Howard Hinnant's civil-from-days algorithm.
pub fn utc_date_from_secs(secs: u64) -> String {
    let days = (secs / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}")
}

pub fn today_utc() -> String {
    utc_date_from_secs(unix_now())
}

pub fn default_skill_root() -> PathBuf {
    if let Some(v) = env::var_os(ENV_SKILL_DIR) {
        let p = PathBuf::from(v);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    github_oauth::default_config_dir()
        .join("skills")
        .join(SKILL_NAME)
}

pub fn learnings_dir(skill_root: &Path) -> PathBuf {
    skill_root.join(".apdt-learnings")
}

fn sync_meta_path(skill_root: &Path) -> PathBuf {
    skill_root.join(".apdt-sync.json")
}

fn validate_rel_path(rel: &str) -> Result<String, TauError> {
    let normalized = rel.trim().replace('\\', "/");
    if normalized.is_empty()
        || normalized.starts_with('/')
        || normalized.contains(':')
        || normalized.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err(err(
            ErrorCode::InvalidPathReference,
            format!("Invalid relative skill path '{rel}'"),
        ));
    }
    let parts: Vec<&str> = normalized.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == ".." || p.starts_with(".apdt-"))
    {
        return Err(err(
            ErrorCode::InvalidPathReference,
            format!("Unsafe skill path '{rel}'"),
        ));
    }
    Ok(parts.join("/"))
}

pub fn extract_repo_zip(
    zip_bytes: &[u8],
    dest_root: &Path,
    meta: &SkillSyncMeta,
) -> Result<usize, TauError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes)).map_err(|e| {
        err(
            ErrorCode::InvalidPathReference,
            format!("Invalid skill zip: {e}"),
        )
    })?;

    let mut raw_entries: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| err(ErrorCode::InvalidPathReference, e.to_string()))?;
        if !entry.is_file() {
            continue;
        }
        let name = entry.name().replace('\\', "/");
        if name.is_empty() {
            continue;
        }
        let mut buf = Vec::new();
        entry.read_to_end(&mut buf)?;
        raw_entries.push((name, buf));
    }

    if raw_entries.is_empty() {
        return Err(err(
            ErrorCode::InvalidPathReference,
            "Skill archive contained no files.",
        ));
    }

    // Strip shared GitHub archive prefix if every entry sits under `<repo>-<ref>/...`
    let first_seg = raw_entries[0].0.split('/').next().unwrap_or("").to_string();
    let has_shared_prefix = !first_seg.is_empty()
        && raw_entries
            .iter()
            .all(|(n, _)| n.starts_with(&format!("{first_seg}/")));

    let staging = dest_root.join(".apdt-staging");
    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    fs::create_dir_all(&staging)?;

    let mut cleaned_entries: Vec<(String, Vec<u8>)> = Vec::with_capacity(raw_entries.len());
    for (raw_name, bytes) in raw_entries {
        let trimmed = if has_shared_prefix {
            raw_name
                .strip_prefix(&format!("{first_seg}/"))
                .unwrap_or(&raw_name)
        } else {
            raw_name.as_str()
        };
        if trimmed.is_empty() || trimmed.starts_with(".git/") {
            continue;
        }
        let rel = validate_rel_path(trimmed)?;
        let out = staging.join(&rel);
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&out, &bytes)?;
        cleaned_entries.push((rel, bytes));
    }

    fs::create_dir_all(dest_root)?;
    // Remove previous upstream directories while preserving `.apdt-learnings`, `.apdt-sync.json`, `.apdt-staging`.
    for entry in fs::read_dir(dest_root)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with(".apdt-") {
            continue;
        }
        let p = entry.path();
        if p.is_dir() {
            fs::remove_dir_all(&p)?;
        } else {
            fs::remove_file(&p)?;
        }
    }

    for (rel, _) in &cleaned_entries {
        let src = staging.join(rel);
        let dst = dest_root.join(rel);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(&src, &dst).or_else(|_| fs::copy(&src, &dst).map(|_| ()))?;
    }
    let _ = fs::remove_dir_all(&staging);

    let meta_bytes =
        serde_json::to_vec_pretty(meta).map_err(|e| err(ErrorCode::Json, e.to_string()))?;
    fs::write(sync_meta_path(dest_root), meta_bytes)?;

    Ok(cleaned_entries.len())
}

pub fn read_sync_meta(skill_root: &Path) -> Option<SkillSyncMeta> {
    let bytes = fs::read(sync_meta_path(skill_root)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn ensure_seeded(skill_root: &Path) -> Result<SkillSyncMeta, TauError> {
    if skill_root.join("SKILL.md").is_file() {
        return Ok(read_sync_meta(skill_root).unwrap_or_else(|| SkillSyncMeta {
            repo: UPSTREAM_REPO.to_string(),
            branch: UPSTREAM_BRANCH.to_string(),
            commit_sha: "bundled-seed".to_string(),
            commit_date: String::new(),
            commit_message: "Embedded upstream skill seed".to_string(),
            synced_at: unix_now(),
            source: "seed".to_string(),
        }));
    }

    let meta = SkillSyncMeta {
        repo: UPSTREAM_REPO.to_string(),
        branch: UPSTREAM_BRANCH.to_string(),
        commit_sha: "bundled-seed".to_string(),
        commit_date: String::new(),
        commit_message: "Embedded upstream skill seed".to_string(),
        synced_at: unix_now(),
        source: "seed".to_string(),
    };
    extract_repo_zip(SEED_ZIP, skill_root, &meta)?;
    Ok(meta)
}

fn unquote(s: &str) -> String {
    let t = s.trim();
    if t.starts_with('"') && t.ends_with('"') && t.len() >= 2 {
        t[1..t.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\n", "\n")
            .replace("\\r", "\r")
            .replace("\\\\", "\\")
    } else if t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2 {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn parse_inline_list(s: &str) -> Vec<String> {
    let t = s.trim();
    let inner = t
        .strip_prefix('[')
        .and_then(|x| x.strip_suffix(']'))
        .unwrap_or(t);
    inner
        .split(',')
        .map(unquote)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .collect()
}

pub fn parse_frontmatter(md: &str, rel_path: &str) -> Option<KbEntrySummary> {
    let mut lines = md.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    let mut summary = KbEntrySummary {
        path: rel_path.to_string(),
        ..KbEntrySummary::default()
    };
    let mut in_list_key: Option<&str> = None;
    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" {
            break;
        }
        if trimmed.is_empty() {
            continue;
        }
        if let Some(item) = trimmed.strip_prefix("- ") {
            if in_list_key == Some("tags") {
                let tag = unquote(item);
                if !tag.is_empty() {
                    summary.tags.push(tag);
                }
            }
            continue;
        }
        in_list_key = None;
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            match key {
                "id" => summary.id = unquote(val),
                "title" => summary.title = unquote(val),
                "status" => summary.status = unquote(val),
                "confidence" => summary.confidence = unquote(val),
                "first_seen" => summary.first_seen = unquote(val),
                "last_verified" => summary.last_verified = unquote(val),
                "applies_to" => summary.applies_to = unquote(val),
                "tags" => {
                    if val.is_empty() {
                        in_list_key = Some("tags");
                    } else {
                        summary.tags = parse_inline_list(val);
                    }
                }
                _ => {}
            }
        }
    }
    if summary.id.is_empty() && summary.title.is_empty() {
        None
    } else {
        Some(summary)
    }
}

fn extract_heading_title(md: &str, fallback: &str) -> String {
    let mut skip_fm = false;
    for (idx, line) in md.lines().enumerate() {
        let t = line.trim();
        if idx == 0 && t == "---" {
            skip_fm = true;
            continue;
        }
        if skip_fm {
            if t == "---" {
                skip_fm = false;
            }
            continue;
        }
        if let Some(h) = t.strip_prefix("# ") {
            return h.trim().to_string();
        }
    }
    fallback.to_string()
}

fn walk_markdown_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), TauError> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            walk_markdown_files(root, &path, out)?;
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("md"))
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push(rel.to_path_buf());
        }
    }
    Ok(())
}

pub fn overview(skill_root: &Path) -> Result<SkillOverview, TauError> {
    let sync = ensure_seeded(skill_root)?;
    let mut rels = Vec::new();
    walk_markdown_files(skill_root, skill_root, &mut rels)?;

    let mut docs = Vec::new();
    let mut status_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut kb_count = 0usize;

    for rel_pb in rels {
        let rel = rel_pb.to_string_lossy().replace('\\', "/");
        if rel == "README.md" {
            continue;
        }
        let abs = skill_root.join(&rel);
        let content = fs::read_to_string(&abs).unwrap_or_default();
        if rel.starts_with("references/knowledge-base/entries/") {
            let kb = parse_frontmatter(&content, &rel);
            let title = kb
                .as_ref()
                .map(|k| k.title.clone())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| extract_heading_title(&content, &rel));
            if let Some(ref info) = kb {
                kb_count += 1;
                if !info.status.is_empty() {
                    *status_counts.entry(info.status.clone()).or_insert(0) += 1;
                }
            }
            docs.push(SkillDocSummary {
                path: rel,
                title,
                kind: "kb".to_string(),
                kb,
            });
        } else {
            let kind = if rel == "SKILL.md" {
                "skill"
            } else {
                "reference"
            };
            let title = if rel == "SKILL.md" {
                "SKILL.md — Main Reference & Rules".to_string()
            } else {
                extract_heading_title(&content, &rel)
            };
            docs.push(SkillDocSummary {
                path: rel,
                title,
                kind: kind.to_string(),
                kb: None,
            });
        }
    }

    docs.sort_by(|a, b| {
        let rank = |k: &str| match k {
            "skill" => 0,
            "reference" => 1,
            _ => 2,
        };
        rank(&a.kind)
            .cmp(&rank(&b.kind))
            .then_with(|| a.path.cmp(&b.path))
    });

    let total_docs = docs.len();
    Ok(SkillOverview {
        root: skill_root.to_string_lossy().into_owned(),
        sync,
        total_docs,
        kb_count,
        docs,
        status_counts,
    })
}

pub fn read_file(skill_root: &Path, id_or_rel_path: &str) -> Result<(String, String), TauError> {
    let _ = ensure_seeded(skill_root)?;
    let target = id_or_rel_path.trim();
    if target.is_empty() {
        return Err(err(
            ErrorCode::InvalidPathReference,
            "Target document path or KB id must not be empty.",
        ));
    }

    let resolved =
        if target.eq_ignore_ascii_case("SKILL.md") || target.eq_ignore_ascii_case("skill") {
            "SKILL.md".to_string()
        } else if target.eq_ignore_ascii_case("INDEX.md") || target.eq_ignore_ascii_case("index") {
            "references/knowledge-base/INDEX.md".to_string()
        } else if target.to_ascii_uppercase().starts_with("KB-") && !target.contains('/') {
            let needle = format!("{}-", target.to_ascii_uppercase());
            let entries_dir = skill_root.join("references/knowledge-base/entries");
            let mut match_rel = None;
            if entries_dir.is_dir() {
                for e in fs::read_dir(&entries_dir)? {
                    let e = e?;
                    let fname = e.file_name().to_string_lossy().into_owned();
                    if fname.to_ascii_uppercase().starts_with(&needle) && fname.ends_with(".md") {
                        match_rel = Some(format!("references/knowledge-base/entries/{fname}"));
                        break;
                    }
                }
            }
            match_rel.ok_or_else(|| {
                err(
                    ErrorCode::InvalidPathReference,
                    format!("No knowledge base entry found matching '{target}'"),
                )
            })?
        } else {
            validate_rel_path(target)?
        };

    let abs = skill_root.join(&resolved);
    if !abs.is_file() {
        return Err(err(
            ErrorCode::InvalidPathReference,
            format!("Skill document '{resolved}' does not exist"),
        ));
    }
    let canon_root = fs::canonicalize(skill_root)?;
    let canon_abs = fs::canonicalize(&abs)?;
    if !canon_abs.starts_with(&canon_root) {
        return Err(err(
            ErrorCode::InvalidPathReference,
            format!("Unsafe skill symlink outside root: '{resolved}'"),
        ));
    }
    let content = fs::read_to_string(&canon_abs)?;
    Ok((resolved, content))
}

fn tokenize_search(query: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for raw in query.split(|c: char| !c.is_ascii_alphanumeric() && c != '-') {
        let trimmed = raw.trim_matches('-').to_ascii_lowercase();
        if trimmed.is_empty() {
            continue;
        }
        let is_kb_id = trimmed
            .strip_prefix("kb-")
            .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()));
        if is_kb_id || !trimmed.contains('-') {
            if !tokens.contains(&trimmed) {
                tokens.push(trimmed);
            }
        } else {
            for part in trimmed.split('-').filter(|p| !p.is_empty()) {
                let p = part.to_string();
                if !tokens.contains(&p) {
                    tokens.push(p);
                }
            }
        }
    }
    tokens
}

fn status_trust_delta(status: Option<&str>) -> i32 {
    match status.unwrap_or_default().to_ascii_lowercase().as_str() {
        "hardware-validated" => 24,
        "source-verified" => 16,
        "docs-verified" => 10,
        "community-reported" => 0,
        "disputed" => -6,
        "refuted" => -14,
        _ => 0,
    }
}

fn build_excerpt(content: &str, tokens: &[String]) -> String {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed == "---" || trimmed.starts_with('#') {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if tokens.is_empty() || tokens.iter().any(|t| lower.contains(t)) {
            let mut out: String = trimmed.chars().take(180).collect();
            if trimmed.chars().count() > 180 {
                out.push('…');
            }
            return out;
        }
    }
    content
        .lines()
        .find(|l| !l.trim().is_empty() && l.trim() != "---")
        .unwrap_or("")
        .chars()
        .take(180)
        .collect()
}

pub fn search(
    skill_root: &Path,
    query: &str,
    status_filter: Option<&str>,
    limit: usize,
) -> Result<Vec<SkillSearchHit>, TauError> {
    let ov = overview(skill_root)?;
    let status_want = status_filter
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "all")
        .map(str::to_ascii_lowercase);
    let tokens = tokenize_search(query);
    let cap = limit.clamp(1, 200);

    struct Candidate {
        matched_tokens: usize,
        raw_score: u32,
        hit: SkillSearchHit,
    }

    let mut candidates = Vec::new();
    for doc in ov.docs {
        if let Some(ref want) = status_want {
            let doc_status = doc
                .kb
                .as_ref()
                .map(|k| k.status.to_ascii_lowercase())
                .unwrap_or_default();
            if &doc_status != want {
                continue;
            }
        }

        let title_lower = doc.title.to_ascii_lowercase();
        let id_str = doc.kb.as_ref().map(|k| k.id.clone());
        let tags = doc.kb.as_ref().map(|k| k.tags.clone()).unwrap_or_default();
        let tags_joined = tags.join(" ").to_ascii_lowercase();
        let status_str = doc.kb.as_ref().map(|k| k.status.clone());
        let confidence_str = doc.kb.as_ref().map(|k| k.confidence.clone());

        let content = fs::read_to_string(skill_root.join(&doc.path)).unwrap_or_default();
        let body_lower = content.to_ascii_lowercase();

        let (raw_score, matched_tokens) = if tokens.is_empty() {
            let base = if doc.kind == "skill" {
                100
            } else if doc.kind == "reference" {
                90
            } else {
                50
            };
            (base, 0usize)
        } else {
            let mut s = 0u32;
            let mut matched = 0usize;
            for tok in &tokens {
                let mut ts = 0u32;
                if id_str
                    .as_deref()
                    .is_some_and(|id| id.to_ascii_lowercase().contains(tok))
                {
                    ts += 40;
                }
                if title_lower.contains(tok) {
                    ts += 25;
                }
                if tags_joined.contains(tok) {
                    ts += 18;
                }
                if body_lower.contains(tok) {
                    ts += 8;
                }
                if ts > 0 {
                    matched += 1;
                    s += ts;
                }
            }
            if matched == 0 {
                continue;
            }
            (s, matched)
        };

        candidates.push(Candidate {
            matched_tokens,
            raw_score,
            hit: SkillSearchHit {
                path: doc.path,
                title: doc.title,
                kind: doc.kind,
                id: id_str,
                status: status_str,
                confidence: confidence_str,
                tags,
                score: 0,
                excerpt: build_excerpt(&content, &tokens),
            },
        });
    }

    let has_exact_all =
        !tokens.is_empty() && candidates.iter().any(|c| c.matched_tokens == tokens.len());

    let mut hits: Vec<SkillSearchHit> = candidates
        .into_iter()
        .filter(|c| tokens.is_empty() || !has_exact_all || c.matched_tokens == tokens.len())
        .map(|mut c| {
            let base = if tokens.is_empty() || has_exact_all {
                c.raw_score
            } else {
                ((c.raw_score as usize * c.matched_tokens) / tokens.len()).max(1) as u32
            };
            let delta = status_trust_delta(c.hit.status.as_deref());
            c.hit.score = (base as i32 + delta).max(1) as u32;
            c.hit
        })
        .collect();

    hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
    hits.truncate(cap);
    Ok(hits)
}

pub fn slugify(title: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = true;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 52 {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "learning".to_string()
    } else {
        out
    }
}

pub fn next_kb_number(existing_paths: &[String]) -> u32 {
    let mut max_id = 0u32;
    for p in existing_paths {
        let base = p.rsplit('/').next().unwrap_or(p);
        if let Some(rest) = base
            .strip_prefix("KB-")
            .or_else(|| base.strip_prefix("kb-"))
        {
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = digits.parse::<u32>() {
                max_id = max_id.max(n);
            }
        }
    }
    max_id + 1
}

fn normalize_status(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if VALID_STATUSES.contains(&lower.as_str()) {
        lower
    } else {
        "community-reported".to_string()
    }
}

fn normalize_confidence(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if VALID_CONFIDENCES.contains(&lower.as_str()) {
        lower
    } else {
        "low".to_string()
    }
}

fn yaml_quote(s: &str) -> String {
    let escaped = s
        .trim()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\r', "")
        .replace('\n', "\\n");
    format!("\"{escaped}\"")
}

pub fn render_new_entry_markdown(draft: &LearningDraft, kb_id: &str, today: &str) -> String {
    let status = normalize_status(&draft.status);
    let confidence = normalize_confidence(&draft.confidence);
    let tags: Vec<String> = draft
        .tags
        .iter()
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    let applies = if draft.applies_to.trim().is_empty() {
        "Analogue Pocket openFPGA".to_string()
    } else {
        draft.applies_to.trim().to_string()
    };
    let evidence_text = if draft.evidence.trim().is_empty() {
        "Recorded via Analogue Pocket Dev Tools.".to_string()
    } else {
        draft.evidence.trim().to_string()
    };
    let sources: Vec<String> = if draft.sources.is_empty() {
        vec![format!("first-hand: Analogue Pocket Dev Tools ({today})")]
    } else {
        draft
            .sources
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    };
    let validate_text = if draft.how_to_validate.trim().is_empty() {
        "Reproduce on Analogue Pocket hardware and verify observed behavior against firmware logs/screenshots."
            .to_string()
    } else {
        draft.how_to_validate.trim().to_string()
    };

    let mut out = String::new();
    out.push_str("---\n");
    out.push_str(&format!("id: {kb_id}\n"));
    out.push_str(&format!("title: {}\n", yaml_quote(&draft.title)));
    out.push_str(&format!("status: {status}\n"));
    out.push_str(&format!("confidence: {confidence}\n"));
    out.push_str(&format!("first_seen: {today}\n"));
    out.push_str(&format!("last_verified: {today}\n"));
    out.push_str(&format!(
        "tags: [{}]\n",
        tags.iter()
            .map(|t| yaml_quote(t))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    out.push_str(&format!("applies_to: {}\n", yaml_quote(&applies)));
    out.push_str(&format!(
        "evidence: {}\n",
        yaml_quote(evidence_text.lines().next().unwrap_or(""))
    ));
    out.push_str("sources:\n");
    for src in &sources {
        out.push_str(&format!("  - {}\n", yaml_quote(src)));
    }
    out.push_str("---\n\n");
    out.push_str("## Claim\n\n");
    out.push_str(draft.claim.trim());
    out.push_str("\n\n## Evidence\n\n");
    out.push_str(&evidence_text);
    out.push_str("\n\n## How to validate on hardware\n\n");
    out.push_str(&validate_text);
    out.push('\n');
    out
}

pub fn render_evidence_append(
    existing_md: &str,
    draft: &LearningDraft,
    today: &str,
) -> Result<String, TauError> {
    let mut lines: Vec<String> = existing_md.lines().map(str::to_string).collect();
    if lines.first().map(String::as_str).map(str::trim) != Some("---") {
        return Err(err(
            ErrorCode::InvalidPathReference,
            "Target KB entry is missing YAML frontmatter",
        ));
    }
    let Some(fm_end) = lines.iter().skip(1).position(|l| l.trim() == "---") else {
        return Err(err(
            ErrorCode::InvalidPathReference,
            "Target KB entry has unterminated YAML frontmatter",
        ));
    };
    let fm_close_idx = fm_end + 1;

    let set_fm = |fm_lines: &mut Vec<String>, key: &str, val: &str, limit: &mut usize| {
        let prefix = format!("{key}:");
        if let Some(pos) = fm_lines[1..*limit]
            .iter()
            .position(|l| l.trim_start().starts_with(&prefix))
        {
            fm_lines[1 + pos] = format!("{key}: {val}");
        } else {
            fm_lines.insert(*limit, format!("{key}: {val}"));
            *limit += 1;
        }
    };

    let mut limit = fm_close_idx;
    set_fm(&mut lines, "last_verified", today, &mut limit);
    if !draft.status.trim().is_empty() {
        set_fm(
            &mut lines,
            "status",
            &normalize_status(&draft.status),
            &mut limit,
        );
    }
    if !draft.confidence.trim().is_empty() {
        set_fm(
            &mut lines,
            "confidence",
            &normalize_confidence(&draft.confidence),
            &mut limit,
        );
    }

    for src in &draft.sources {
        let clean = src.trim();
        if clean.is_empty() {
            continue;
        }
        let quoted = yaml_quote(clean);
        let bullet = format!("  - {quoted}");
        let raw_bullet = format!("- {clean}");
        if !lines[1..limit].iter().any(|l| {
            let t = l.trim();
            t == bullet.trim() || t == raw_bullet
        }) && let Some(src_pos) = lines[1..limit].iter().position(|l| l.trim() == "sources:")
        {
            let mut insert_at = 1 + src_pos + 1;
            while insert_at < limit && lines[insert_at].trim_start().starts_with("- ") {
                insert_at += 1;
            }
            lines.insert(insert_at, bullet);
            limit += 1;
        }
    }

    let appended_block = format!("\n### Update ({today})\n\n{}", draft.evidence.trim());

    if let Some(how_idx) = lines.iter().position(|l| {
        let t = l.trim().to_ascii_lowercase();
        t.starts_with("## how to validate")
    }) {
        lines.insert(how_idx, appended_block);
    } else if lines
        .iter()
        .any(|l| l.trim().eq_ignore_ascii_case("## Evidence"))
    {
        lines.push(appended_block);
    } else {
        lines.push("\n## Evidence".to_string());
        lines.push(appended_block);
    }

    let mut out = lines.join("\n");
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

pub fn regenerate_index_markdown(entries: &[KbEntrySummary]) -> String {
    let trust_rank = |s: &str| -> usize {
        match s {
            "hardware-validated" => 0,
            "source-verified" => 1,
            "docs-verified" => 2,
            "disputed" => 3,
            "community-reported" => 4,
            "refuted" => 5,
            _ => 6,
        }
    };
    let numeric_id = |id: &str| -> u32 {
        id.strip_prefix("KB-")
            .or_else(|| id.strip_prefix("kb-"))
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(u32::MAX)
    };

    let mut sorted = entries.to_vec();
    sorted.sort_by(|a, b| {
        trust_rank(&a.status)
            .cmp(&trust_rank(&b.status))
            .then_with(|| numeric_id(&a.id).cmp(&numeric_id(&b.id)))
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut out = String::from(
        "# Knowledge base index (generated by scripts/kb.py index; do not edit)\n\n\
         Trust order: hardware-validated > source-verified > docs-verified > community-reported. Cite the entry id and status whenever you rely on one; never present community-reported as fact.\n\n\
         | id | status | conf | last verified | title | tags |\n\
         |---|---|---|---|---|---|\n",
    );
    for e in sorted {
        let rel_href = e
            .path
            .strip_prefix("references/knowledge-base/")
            .unwrap_or(&e.path);
        let title_escaped = e.title.replace('|', "\\|");
        let tags = e.tags.join(", ");
        out.push_str(&format!(
            "| [{}]({}) | {} | {} | {} | {} | {} |\n",
            e.id, rel_href, e.status, e.confidence, e.last_verified, title_escaped, tags
        ));
    }
    out
}

pub fn list_learnings(skill_root: &Path) -> Result<Vec<LearningDraft>, TauError> {
    let dir = learnings_dir(skill_root);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let p = entry.path();
        if p.extension().is_some_and(|e| e == "json") {
            let bytes = fs::read(&p)?;
            if let Ok(d) = serde_json::from_slice::<LearningDraft>(&bytes) {
                out.push(d);
            }
        }
    }
    out.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(out)
}

const BUILTIN_LEAK_CI_PATHS: [(&str, &str); 4] = [
    ("/users/", "macOS home path (/Users/)"),
    ("/home/", "Linux home path (/home/)"),
    ("c:\\users\\", "Windows home path (C:\\Users\\)"),
    ("c:/users/", "Windows home path (C:/Users/)"),
];

const BUILTIN_LEAK_SECRETS: [(&str, &str); 12] = [
    ("ghp_", "GitHub classic PAT (ghp_)"),
    ("gho_", "GitHub OAuth token (gho_)"),
    ("ghu_", "GitHub user-to-server token (ghu_)"),
    ("ghs_", "GitHub server token (ghs_)"),
    ("ghr_", "GitHub refresh token (ghr_)"),
    ("github_pat_", "GitHub fine-grained PAT (github_pat_)"),
    ("AKIA", "AWS access key ID (AKIA)"),
    ("xoxb-", "Slack bot token (xoxb-)"),
    ("-----BEGIN", "Private key / PEM header (-----BEGIN)"),
    ("AIza", "Google API key (AIza)"),
    ("sk-ant-", "Anthropic API key (sk-ant-)"),
    ("sk-proj-", "OpenAI project key (sk-proj-)"),
];

fn contains_sk_secret(haystack: &str) -> bool {
    let bytes = haystack.as_bytes();
    let mut i = 0;
    while i + 3 < bytes.len() {
        if &bytes[i..i + 3] == b"sk-" {
            let prev_boundary = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if prev_boundary {
                let suffix_len = bytes[i + 3..]
                    .iter()
                    .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_' || **b == b'-')
                    .count();
                if suffix_len >= 16 {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

pub fn load_private_patterns(skill_root: &Path) -> Vec<String> {
    let mut patterns = Vec::new();
    for p in [
        skill_root.join("references/knowledge-base/local/private-patterns.txt"),
        skill_root.join(".apdt-private-patterns.txt"),
    ] {
        let Ok(raw) = fs::read_to_string(p) else {
            continue;
        };
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if !patterns
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(trimmed))
            {
                patterns.push(trimmed.to_string());
            }
        }
    }
    patterns
}

pub fn validate_learning(
    skill_root: &Path,
    draft: &LearningDraft,
    extra_private_patterns: &[String],
) -> Result<LearningValidation, TauError> {
    let _ = ensure_seeded(skill_root)?;
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut matched_private_patterns = Vec::new();
    let mut target_kb_title: Option<String> = None;
    let mut duplicate_candidates = Vec::new();

    if draft.evidence.trim().is_empty() {
        errors.push("Evidence is required for every learning entry.".to_string());
    }
    if !draft.status.trim().is_empty()
        && !VALID_STATUSES.contains(&draft.status.trim().to_ascii_lowercase().as_str())
    {
        errors.push(format!(
            "Invalid status '{}'; expected one of {}.",
            draft.status.trim(),
            VALID_STATUSES.join(", ")
        ));
    }
    if !draft.confidence.trim().is_empty()
        && !VALID_CONFIDENCES.contains(&draft.confidence.trim().to_ascii_lowercase().as_str())
    {
        errors.push(format!(
            "Invalid confidence '{}'; expected one of {}.",
            draft.confidence.trim(),
            VALID_CONFIDENCES.join(", ")
        ));
    }

    match draft.kind {
        LearningKind::NewEntry => {
            if draft.title.trim().is_empty() || draft.claim.trim().is_empty() {
                errors.push("Title and Claim are both required for a new KB entry.".to_string());
            }
            if !draft.title.trim().is_empty() {
                duplicate_candidates =
                    search(skill_root, &draft.title, None, 5).unwrap_or_default();
            }
        }
        LearningKind::EvidenceUpdate => {
            let target = draft.target_kb_id.as_deref().map(str::trim).unwrap_or("");
            if target.is_empty() {
                errors.push(
                    "Select an existing KB entry ID (e.g. KB-260) to update with new evidence."
                        .to_string(),
                );
            } else {
                match read_file(skill_root, target) {
                    Ok((path, content)) => {
                        let actual_title = parse_frontmatter(&content, &path)
                            .map(|m| m.title)
                            .filter(|t| !t.is_empty())
                            .unwrap_or_else(|| extract_heading_title(&content, &path));
                        target_kb_title = Some(actual_title.clone());
                        if let Some(needle) = draft
                            .title_contains
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            && !actual_title
                                .to_ascii_lowercase()
                                .contains(&needle.to_ascii_lowercase())
                        {
                            errors.push(format!(
                                "title_contains guard '{needle}' did not match target entry title '{actual_title}'."
                            ));
                        }
                        if !draft.claim.trim().is_empty() {
                            warnings.push(
                                "Claims are immutable once committed; 'claim' is ignored on evidence_update."
                                    .to_string(),
                            );
                        }
                        if let Err(e) = render_evidence_append(&content, draft, &today_utc()) {
                            errors.push(e.to_string());
                        }
                    }
                    Err(e) => errors.push(e.to_string()),
                }
            }
        }
    }

    if !draft.local_only {
        let mut fields: Vec<&str> = vec![
            draft.title.as_str(),
            draft.applies_to.as_str(),
            draft.claim.as_str(),
            draft.evidence.as_str(),
            draft.how_to_validate.as_str(),
        ];
        for t in &draft.tags {
            fields.push(t.as_str());
        }
        for s in &draft.sources {
            fields.push(s.as_str());
        }
        let haystack = fields.join("\n");
        let haystack_lower = haystack.to_ascii_lowercase();

        for (pat, label) in BUILTIN_LEAK_CI_PATHS {
            if haystack_lower.contains(pat) && !matched_private_patterns.iter().any(|p| p == label)
            {
                matched_private_patterns.push(label.to_string());
            }
        }
        for (pat, label) in BUILTIN_LEAK_SECRETS {
            if haystack.contains(pat) && !matched_private_patterns.iter().any(|p| p == label) {
                matched_private_patterns.push(label.to_string());
            }
        }
        if contains_sk_secret(&haystack)
            && !matched_private_patterns.iter().any(|p| p.contains("sk-"))
        {
            matched_private_patterns.push("OpenAI-style API key (sk-...)".to_string());
        }

        let mut custom = load_private_patterns(skill_root);
        for pat_src in draft
            .private_patterns
            .iter()
            .chain(extra_private_patterns.iter())
        {
            let t = pat_src.trim();
            if !t.is_empty() && !custom.iter().any(|p| p.eq_ignore_ascii_case(t)) {
                custom.push(t.to_string());
            }
        }
        for pat in custom {
            if haystack_lower.contains(&pat.to_ascii_lowercase())
                && !matched_private_patterns
                    .iter()
                    .any(|p| p.eq_ignore_ascii_case(&pat))
            {
                matched_private_patterns.push(pat);
            }
        }

        if !matched_private_patterns.is_empty() {
            errors.push(format!(
                "Leak guard triggered for public draft: detected {}. Set local_only: true or redact sensitive identifiers.",
                matched_private_patterns.join(", ")
            ));
        }
    }

    Ok(LearningValidation {
        valid: errors.is_empty(),
        errors,
        warnings,
        matched_private_patterns,
        target_kb_title,
        duplicate_candidates,
    })
}

pub fn save_learning(
    skill_root: &Path,
    mut draft: LearningDraft,
) -> Result<LearningDraft, TauError> {
    let _ = ensure_seeded(skill_root)?;
    if draft.evidence.trim().is_empty() {
        return Err(err(
            ErrorCode::InvalidPathReference,
            "Evidence is required for every learning entry.",
        ));
    }
    match draft.kind {
        LearningKind::NewEntry => {
            if draft.title.trim().is_empty() || draft.claim.trim().is_empty() {
                return Err(err(
                    ErrorCode::InvalidPathReference,
                    "Title and Claim are both required for a new KB entry.",
                ));
            }
        }
        LearningKind::EvidenceUpdate => {
            let target = draft.target_kb_id.as_deref().map(str::trim).unwrap_or("");
            if target.is_empty() {
                return Err(err(
                    ErrorCode::InvalidPathReference,
                    "Select an existing KB entry ID (e.g. KB-260) to update with new evidence.",
                ));
            }
            let (path, content) = read_file(skill_root, target)?;
            let meta = parse_frontmatter(&content, &path);
            let actual_title = meta
                .as_ref()
                .map(|m| m.title.clone())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| extract_heading_title(&content, &path));
            if let Some(needle) = draft
                .title_contains
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && !actual_title
                    .to_ascii_lowercase()
                    .contains(&needle.to_ascii_lowercase())
            {
                return Err(err(
                    ErrorCode::InvalidPathReference,
                    format!(
                        "Target KB entry title '{actual_title}' does not contain required title_contains guard '{needle}'."
                    ),
                ));
            }
            if let Some(meta) = meta {
                draft.target_kb_id = Some(meta.id.clone());
                if draft.title.trim().is_empty() {
                    draft.title = meta.title;
                }
            }
        }
    }

    draft.status = normalize_status(&draft.status);
    draft.confidence = normalize_confidence(&draft.confidence);
    if draft.created_at == 0 {
        draft.created_at = unix_now();
    }
    if draft.created_by.trim().is_empty() {
        draft.created_by = "user".to_string();
    }
    if draft.id.trim().is_empty() {
        draft.id = format!("learn-{}-{}", draft.created_at, slugify(&draft.title));
    } else {
        draft.id = slugify(&draft.id);
    }

    let dir = learnings_dir(skill_root);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}.json", draft.id));
    let bytes =
        serde_json::to_vec_pretty(&draft).map_err(|e| err(ErrorCode::Json, e.to_string()))?;
    fs::write(&path, bytes)?;
    Ok(draft)
}

pub fn load_learning(skill_root: &Path, id: &str) -> Result<LearningDraft, TauError> {
    let clean = slugify(id);
    let path = learnings_dir(skill_root).join(format!("{clean}.json"));
    let bytes = fs::read(&path).map_err(|e| {
        err(
            ErrorCode::InvalidPathReference,
            format!("Learning draft '{id}' not found: {e}"),
        )
    })?;
    serde_json::from_slice(&bytes).map_err(|e| err(ErrorCode::Json, e.to_string()))
}

pub fn delete_learning(skill_root: &Path, id: &str) -> Result<(), TauError> {
    let clean = slugify(id);
    let path = learnings_dir(skill_root).join(format!("{clean}.json"));
    if path.is_file() {
        fs::remove_file(path)?;
    }
    Ok(())
}

pub fn preview_learning_markdown(
    skill_root: &Path,
    draft: &LearningDraft,
) -> Result<(String, String), TauError> {
    let ov = overview(skill_root)?;
    let today = today_utc();
    match draft.kind {
        LearningKind::NewEntry => {
            let paths: Vec<String> = ov.docs.iter().map(|d| d.path.clone()).collect();
            let num = next_kb_number(&paths);
            let kb_id = format!("KB-{num:03}");
            let fname = format!("{kb_id}-{}.md", slugify(&draft.title));
            let rel = format!("references/knowledge-base/entries/{fname}");
            let md = render_new_entry_markdown(draft, &kb_id, &today);
            Ok((rel, md))
        }
        LearningKind::EvidenceUpdate => {
            let target = draft.target_kb_id.as_deref().unwrap_or("");
            let (rel, existing) = read_file(skill_root, target)?;
            let updated = render_evidence_append(&existing, draft, &today)?;
            Ok((rel, updated))
        }
    }
}

pub fn encode_base64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

pub fn decode_base64_utf8(b64: &str) -> Result<String, TauError> {
    let cleaned: String = b64.lines().map(str::trim).collect();
    let raw = STANDARD
        .decode(cleaned)
        .map_err(|e| err(ErrorCode::Io, format!("GitHub base64 decode failed: {e}")))?;
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

pub fn format_pr_body(kb_id: &str, draft: &LearningDraft) -> String {
    format!(
        "## Knowledge Base Submission (`{kb_id}`)\n\n\
         - **Kind:** `{}`\n\
         - **Status:** `{}` · **Confidence:** `{}`\n\
         - **Applies to:** {}\n\n\
         ### Claim\n{}\n\n\
         ### Evidence\n{}\n\n\
         ### How to validate on hardware\n{}\n",
        if draft.kind == LearningKind::NewEntry {
            "new_entry"
        } else {
            "evidence_update"
        },
        draft.status,
        draft.confidence,
        if draft.applies_to.trim().is_empty() {
            "Analogue Pocket openFPGA"
        } else {
            draft.applies_to.trim()
        },
        if draft.claim.trim().is_empty() {
            "(Existing entry claim preserved)"
        } else {
            draft.claim.trim()
        },
        draft.evidence.trim(),
        if draft.how_to_validate.trim().is_empty() {
            "Verify against Analogue Pocket hardware / firmware trace."
        } else {
            draft.how_to_validate.trim()
        }
    )
}

pub trait SkillGitHubApi {
    fn get_json(&self, url: &str) -> Result<Value, TauError>;
    fn post_json(&self, url: &str, payload: Value) -> Result<Value, TauError>;
    fn put_json(&self, url: &str, payload: Value) -> Result<Value, TauError>;
    fn download_bytes(&self, url: &str) -> Result<Vec<u8>, TauError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SkillSyncOutcome {
    pub updated: bool,
    pub check_only: bool,
    pub up_to_date: bool,
    pub local_commit_sha: String,
    pub upstream_commit_sha: String,
    pub upstream_commit_date: String,
    pub upstream_commit_message: String,
    pub repo: String,
    pub branch: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SkillPrOutcome {
    pub pr_number: u64,
    pub html_url: String,
    pub branch: String,
    pub kb_id: String,
    pub learning: LearningDraft,
}

pub fn sync_from_github(
    root: &Path,
    api: &dyn SkillGitHubApi,
    force: bool,
    check_only: bool,
) -> Result<SkillSyncOutcome, TauError> {
    let _ = ensure_seeded(root)?;
    let commit_url =
        format!("https://api.github.com/repos/{UPSTREAM_REPO}/commits/{UPSTREAM_BRANCH}");
    let commit_val = api.get_json(&commit_url)?;
    let sha = commit_val["sha"].as_str().unwrap_or("").trim().to_string();
    if sha.is_empty() {
        return Err(err(
            ErrorCode::Io,
            "GitHub commit response did not include a commit SHA.",
        ));
    }
    let msg = commit_val
        .pointer("/commit/message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .lines()
        .next()
        .unwrap_or("")
        .to_string();
    let commit_date = commit_val
        .pointer("/commit/committer/date")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let current = read_sync_meta(root);
    let local_sha = current
        .as_ref()
        .map(|cur| cur.commit_sha.clone())
        .unwrap_or_default();
    let up_to_date = local_sha == sha;

    if check_only || (!force && up_to_date) {
        return Ok(SkillSyncOutcome {
            updated: false,
            check_only,
            up_to_date,
            local_commit_sha: local_sha,
            upstream_commit_sha: sha,
            upstream_commit_date: commit_date,
            upstream_commit_message: msg,
            repo: UPSTREAM_REPO.to_string(),
            branch: UPSTREAM_BRANCH.to_string(),
        });
    }

    let zip_url =
        format!("https://codeload.github.com/{UPSTREAM_REPO}/zip/refs/heads/{UPSTREAM_BRANCH}");
    let zip_bytes = api.download_bytes(&zip_url)?;
    let meta = SkillSyncMeta {
        repo: UPSTREAM_REPO.to_string(),
        branch: UPSTREAM_BRANCH.to_string(),
        commit_sha: sha.clone(),
        commit_date: commit_date.clone(),
        commit_message: msg.clone(),
        synced_at: unix_now(),
        source: "github".to_string(),
    };
    extract_repo_zip(&zip_bytes, root, &meta)?;

    Ok(SkillSyncOutcome {
        updated: true,
        check_only: false,
        up_to_date: true,
        local_commit_sha: sha.clone(),
        upstream_commit_sha: sha,
        upstream_commit_date: commit_date,
        upstream_commit_message: msg,
        repo: UPSTREAM_REPO.to_string(),
        branch: UPSTREAM_BRANCH.to_string(),
    })
}

fn fetch_repo_file_and_sha(
    api: &dyn SkillGitHubApi,
    owner_repo: &str,
    path: &str,
    branch: &str,
) -> Result<(String, String), TauError> {
    let url = format!("https://api.github.com/repos/{owner_repo}/contents/{path}?ref={branch}");
    let v = api.get_json(&url)?;
    let sha = v["sha"].as_str().unwrap_or("").to_string();
    let b64 = v["content"].as_str().unwrap_or("");
    let text = decode_base64_utf8(b64)?;
    Ok((text, sha))
}

fn parse_index_markdown_rows(index_md: &str) -> Vec<KbEntrySummary> {
    let mut rows = Vec::new();
    for line in index_md.lines() {
        let t = line.trim();
        if !t.starts_with('|') {
            continue;
        }
        let masked = t.replace("\\|", "\x00");
        let cols: Vec<String> = masked
            .trim_matches('|')
            .split('|')
            .map(|c| c.replace('\x00', "|").trim().to_string())
            .collect();
        if cols.len() < 6 {
            continue;
        }
        let first = &cols[0];
        if first.eq_ignore_ascii_case("id") || first.starts_with("---") {
            continue;
        }
        let (id, rel_href) = if let Some(rest) = first.strip_prefix('[')
            && let Some((id_part, link_part)) = rest.split_once("](")
        {
            (
                id_part.trim().to_string(),
                link_part.trim_end_matches(')').trim().to_string(),
            )
        } else {
            (first.trim().to_string(), String::new())
        };
        if !id.to_ascii_uppercase().starts_with("KB-") || rel_href.is_empty() {
            continue;
        }
        let path = if rel_href.starts_with("references/knowledge-base/") {
            rel_href
        } else {
            format!(
                "references/knowledge-base/{}",
                rel_href.trim_start_matches('/')
            )
        };
        let tags: Vec<String> = cols[5]
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        rows.push(KbEntrySummary {
            id,
            path,
            title: cols[4].clone(),
            status: cols[1].clone(),
            confidence: cols[2].clone(),
            first_seen: String::new(),
            last_verified: cols[3].clone(),
            tags,
            applies_to: String::new(),
        });
    }
    rows
}

pub fn submit_learning_pr(
    root: &Path,
    api: &dyn SkillGitHubApi,
    id: &str,
) -> Result<SkillPrOutcome, TauError> {
    let mut draft = load_learning(root, id)?;
    if draft.local_only {
        return Err(err(
            ErrorCode::InstallRefused,
            "Draft is marked local_only and cannot be submitted as a public Pull Request.",
        ));
    }
    let val = validate_learning(root, &draft, &[])?;
    if !val.valid {
        return Err(err(
            ErrorCode::InvalidPathReference,
            format!(
                "Learning draft failed validation: {}",
                val.errors.join("; ")
            ),
        ));
    }

    let user = api.get_json("https://api.github.com/user")?;
    let login = user["login"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err(ErrorCode::Io, "Unable to read GitHub username for token."))?
        .to_string();

    let upstream_meta = api.get_json(&format!("https://api.github.com/repos/{UPSTREAM_REPO}"))?;
    let has_direct_push = upstream_meta
        .pointer("/permissions/push")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let push_repo = if has_direct_push {
        UPSTREAM_REPO.to_string()
    } else {
        let fork_repo = format!("{login}/analogue-pocket-dev-skill");
        let fork_url = format!("https://api.github.com/repos/{UPSTREAM_REPO}/forks");
        let _ = api.post_json(&fork_url, json!({}));
        let mut ready = false;
        for _ in 0..8 {
            if api
                .get_json(&format!("https://api.github.com/repos/{fork_repo}"))
                .is_ok()
            {
                ready = true;
                break;
            }
            thread::sleep(Duration::from_millis(800));
        }
        if !ready {
            return Err(err(
                ErrorCode::Io,
                "GitHub fork is still initializing; retry submitting the PR in a few seconds.",
            ));
        }
        fork_repo
    };

    let ref_val = api.get_json(&format!(
        "https://api.github.com/repos/{UPSTREAM_REPO}/git/ref/heads/{UPSTREAM_BRANCH}"
    ))?;
    let base_sha = ref_val
        .pointer("/object/sha")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err(ErrorCode::Io, "Could not resolve upstream base SHA."))?
        .to_string();

    let tree_val = api.get_json(&format!(
        "https://api.github.com/repos/{UPSTREAM_REPO}/git/trees/{base_sha}?recursive=1"
    ))?;
    let upstream_paths: Vec<String> = tree_val["tree"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t["path"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let today = today_utc();
    let (kb_id, target_path, new_entry_md, existing_sha, commit_msg, pr_title) = match draft.kind {
        LearningKind::NewEntry => {
            let num = next_kb_number(&upstream_paths);
            let kb_id = format!("KB-{num:03}");
            let fname = format!("{kb_id}-{}.md", slugify(&draft.title));
            let path = format!("references/knowledge-base/entries/{fname}");
            let md = render_new_entry_markdown(&draft, &kb_id, &today);
            (
                kb_id.clone(),
                path,
                md,
                None,
                format!("kb: add {kb_id} — {}", draft.title.trim()),
                format!("kb: add {kb_id}: {}", draft.title.trim()),
            )
        }
        LearningKind::EvidenceUpdate => {
            let wanted_id = draft
                .target_kb_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    err(
                        ErrorCode::InvalidPathReference,
                        "Target KB entry ID is required for an evidence update.",
                    )
                })?
                .to_ascii_uppercase();
            let prefix = format!("references/knowledge-base/entries/{wanted_id}-");
            let path = upstream_paths
                .iter()
                .find(|p| {
                    p.to_ascii_uppercase()
                        .starts_with(&prefix.to_ascii_uppercase())
                        && p.ends_with(".md")
                })
                .cloned()
                .ok_or_else(|| {
                    err(
                        ErrorCode::InvalidPathReference,
                        format!("Upstream entry '{wanted_id}' not found on {UPSTREAM_REPO}."),
                    )
                })?;
            let (orig_md, blob_sha) =
                fetch_repo_file_and_sha(api, UPSTREAM_REPO, &path, UPSTREAM_BRANCH)?;
            if let Some(needle) = draft
                .title_contains
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let upstream_title = parse_frontmatter(&orig_md, &path)
                    .map(|m| m.title)
                    .unwrap_or_else(|| extract_heading_title(&orig_md, &path));
                if !upstream_title
                    .to_ascii_lowercase()
                    .contains(&needle.to_ascii_lowercase())
                {
                    return Err(err(
                        ErrorCode::InvalidPathReference,
                        format!(
                            "Upstream entry title '{upstream_title}' does not match title_contains '{needle}'."
                        ),
                    ));
                }
            }
            let updated_md = render_evidence_append(&orig_md, &draft, &today)?;
            (
                wanted_id.clone(),
                path,
                updated_md,
                Some(blob_sha),
                format!("kb: append evidence for {wanted_id}"),
                format!("kb: update {wanted_id} evidence"),
            )
        }
    };

    let branch = format!(
        "learn/{}-{}-{:04x}",
        kb_id.to_ascii_lowercase(),
        slugify(&draft.title),
        unix_now() & 0xffff
    );
    let _ = api.post_json(
        &format!("https://api.github.com/repos/{push_repo}/git/refs"),
        json!({
            "ref": format!("refs/heads/{branch}"),
            "sha": base_sha,
        }),
    )?;

    let mut entry_put = json!({
        "message": commit_msg,
        "content": encode_base64(new_entry_md.as_bytes()),
        "branch": branch,
    });
    if let Some(sha) = existing_sha {
        entry_put["sha"] = Value::String(sha);
    }
    let _ = api.put_json(
        &format!("https://api.github.com/repos/{push_repo}/contents/{target_path}"),
        entry_put,
    )?;

    let upstream_index = fetch_repo_file_and_sha(
        api,
        UPSTREAM_REPO,
        "references/knowledge-base/INDEX.md",
        UPSTREAM_BRANCH,
    );
    let (mut entries, upstream_idx_sha) = match upstream_index {
        Ok((md, sha)) => {
            let parsed = parse_index_markdown_rows(&md);
            if parsed.is_empty() {
                let local_ov = overview(root)?;
                (
                    local_ov.docs.into_iter().filter_map(|d| d.kb).collect(),
                    Some(sha),
                )
            } else {
                (parsed, Some(sha))
            }
        }
        Err(_) => {
            let local_ov = overview(root)?;
            (
                local_ov.docs.into_iter().filter_map(|d| d.kb).collect(),
                None,
            )
        }
    };
    if let Some(updated_meta) = parse_frontmatter(&new_entry_md, &target_path) {
        if let Some(pos) = entries.iter().position(|e| e.id == updated_meta.id) {
            entries[pos] = updated_meta;
        } else {
            entries.push(updated_meta);
        }
        let new_index = regenerate_index_markdown(&entries);
        let idx_sha = upstream_idx_sha.or_else(|| {
            fetch_repo_file_and_sha(
                api,
                &push_repo,
                "references/knowledge-base/INDEX.md",
                &branch,
            )
            .ok()
            .map(|(_, s)| s)
        });
        if let Some(sha) = idx_sha {
            let _ = api.put_json(
                &format!(
                    "https://api.github.com/repos/{push_repo}/contents/references/knowledge-base/INDEX.md"
                ),
                json!({
                    "message": format!("kb: regenerate INDEX.md for {kb_id}"),
                    "content": encode_base64(new_index.as_bytes()),
                    "branch": branch,
                    "sha": sha,
                }),
            );
        }
    }

    let head_ref = if has_direct_push {
        branch.clone()
    } else {
        format!("{login}:{branch}")
    };
    let pr_body = format_pr_body(&kb_id, &draft);
    let pr_resp = api.post_json(
        &format!("https://api.github.com/repos/{UPSTREAM_REPO}/pulls"),
        json!({
            "title": pr_title,
            "head": head_ref,
            "base": UPSTREAM_BRANCH,
            "body": pr_body,
        }),
    )?;

    let pr_number = pr_resp["number"].as_u64().unwrap_or(0);
    let html_url = pr_resp["html_url"].as_str().unwrap_or("").to_string();
    if html_url.is_empty() {
        let msg = pr_resp["message"]
            .as_str()
            .unwrap_or("GitHub did not return a Pull Request URL.");
        return Err(err(ErrorCode::Io, msg.to_string()));
    }

    draft.pr_number = Some(pr_number);
    draft.pr_url = Some(html_url.clone());
    draft.assigned_kb_id = Some(kb_id.clone());
    let saved = save_learning(root, draft)?;

    Ok(SkillPrOutcome {
        pr_number,
        html_url,
        branch,
        kb_id,
        learning: saved,
    })
}
