//! Embedded & GitHub-synced `analogue-pocket-dev` skill and evidence-graded
//! knowledge base (`alfatreze/analogue-pocket-dev-skill`), plus structured
//! `/learn` draft capture and `INDEX.md` regeneration.

use crate::{ErrorCode, TauError, github_oauth};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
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
    if normalized.is_empty() || normalized.starts_with('/') {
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
    if (t.starts_with('"') && t.ends_with('"') && t.len() >= 2)
        || (t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2)
    {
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
    let content = fs::read_to_string(&abs)?;
    Ok((resolved, content))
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
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let cap = limit.clamp(1, 200);

    let mut hits = Vec::new();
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

        let content = fs::read_to_string(skill_root.join(&doc.path)).unwrap_or_default();
        let body_lower = content.to_ascii_lowercase();

        let score = if tokens.is_empty() {
            if doc.kind == "skill" {
                100
            } else if doc.kind == "reference" {
                90
            } else {
                50
            }
        } else {
            let mut s = 0u32;
            let mut matched_all = true;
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
                if ts == 0 {
                    matched_all = false;
                }
                s += ts;
            }
            if matched_all { s } else { 0 }
        };

        if score == 0 {
            continue;
        }

        hits.push(SkillSearchHit {
            path: doc.path,
            title: doc.title,
            kind: doc.kind,
            id: id_str,
            status: doc.kb.as_ref().map(|k| k.status.clone()),
            confidence: doc.kb.as_ref().map(|k| k.confidence.clone()),
            tags,
            score,
            excerpt: build_excerpt(&content, &tokens),
        });
    }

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
    out.push_str(&format!("title: {}\n", draft.title.trim()));
    out.push_str(&format!("status: {status}\n"));
    out.push_str(&format!("confidence: {confidence}\n"));
    out.push_str(&format!("first_seen: {today}\n"));
    out.push_str(&format!("last_verified: {today}\n"));
    out.push_str(&format!("tags: [{}]\n", tags.join(", ")));
    out.push_str(&format!("applies_to: {applies}\n"));
    out.push_str(&format!(
        "evidence: {}\n",
        evidence_text.lines().next().unwrap_or("")
    ));
    out.push_str("sources:\n");
    for src in &sources {
        out.push_str(&format!("  - {src}\n"));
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
        let bullet = format!("  - {clean}");
        if !lines[1..limit].iter().any(|l| l.trim() == bullet.trim())
            && let Some(src_pos) = lines[1..limit].iter().position(|l| l.trim() == "sources:")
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
            if let Some(meta) = parse_frontmatter(&content, &path) {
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
