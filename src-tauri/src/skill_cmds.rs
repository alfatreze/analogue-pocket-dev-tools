//! Skill & Knowledge Base lifecycle (`analogue-pocket-dev-skill`):
//! embedded seed, GitHub auto-update, local AI client skill sync, HTTP/MCP
//! integration, and `/learn` GitHub Pull Request submission.

use super::{config_dir, data_dir, github_cmds, mcp_cmds, read_prefs, write_prefs};
use apdt_core::{
    ErrorCode, TauError,
    skill_kb::{
        self, KbEntrySummary, LearningDraft, LearningKind, SKILL_NAME, SkillOverview,
        SkillSearchHit, SkillSyncMeta, UPSTREAM_BRANCH, UPSTREAM_REPO,
    },
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

#[derive(Serialize)]
pub struct SkillSyncTarget {
    pub id: String,
    pub name: String,
    pub path: String,
    pub installed: bool,
    pub parent_exists: bool,
}

#[derive(Serialize)]
pub struct SkillOverviewDto {
    pub overview: SkillOverview,
    pub auto_update: bool,
    pub skill_url: String,
    pub learnings: Vec<LearningDraft>,
    pub installed_targets: Vec<SkillSyncTarget>,
}

#[derive(Serialize)]
pub struct SkillDocContent {
    pub path: String,
    pub content: String,
}

#[derive(Serialize)]
pub struct SkillUpdateResult {
    pub updated: bool,
    pub commit_sha: String,
    pub commit_message: String,
    pub overview: SkillOverviewDto,
}

#[derive(Serialize)]
pub struct LearningPreview {
    pub filename: String,
    pub markdown: String,
    pub duplicates: Vec<SkillSearchHit>,
}

#[derive(Serialize)]
pub struct SkillPrResult {
    pub pr_number: u64,
    pub html_url: String,
    pub branch: String,
    pub kb_id: String,
    pub learning: LearningDraft,
}

fn err(code: ErrorCode, msg: impl Into<String>) -> TauError {
    TauError {
        code,
        message: msg.into(),
    }
}

pub(crate) fn skill_dir(app: &tauri::AppHandle) -> PathBuf {
    data_dir(app)
        .or_else(|_| config_dir(app))
        .map(|d| d.join("skills").join(SKILL_NAME))
        .unwrap_or_else(|_| skill_kb::default_skill_root())
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn local_skill_targets() -> Vec<(&'static str, &'static str, PathBuf)> {
    let Some(home) = home_dir() else {
        return Vec::new();
    };
    vec![
        (
            "antigravity",
            "Antigravity Skills",
            home.join(".gemini")
                .join("antigravity")
                .join("skills")
                .join(SKILL_NAME),
        ),
        (
            "claude-code",
            "Claude Code Skills",
            home.join(".claude").join("skills").join(SKILL_NAME),
        ),
        (
            "codex",
            "Codex Skills",
            home.join(".codex").join("skills").join(SKILL_NAME),
        ),
    ]
}

fn inspect_targets() -> Vec<SkillSyncTarget> {
    local_skill_targets()
        .into_iter()
        .map(|(id, name, path)| SkillSyncTarget {
            id: id.to_string(),
            name: name.to_string(),
            installed: path.join("SKILL.md").is_file(),
            parent_exists: path.parent().is_some_and(Path::exists),
            path: path.to_string_lossy().into_owned(),
        })
        .collect()
}

fn copy_dir_filtered(src: &Path, dst: &Path) -> Result<(), TauError> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with(".apdt-") || name_str.starts_with('.') {
            continue;
        }
        let s = entry.path();
        let d = dst.join(&name);
        if s.is_dir() {
            copy_dir_filtered(&s, &d)?;
        } else {
            fs::copy(&s, &d)?;
        }
    }
    Ok(())
}

fn sync_one_target(src_skill_root: &Path, dst: &Path) -> Result<(), TauError> {
    let _ = skill_kb::ensure_seeded(src_skill_root)?;
    if dst.exists() {
        fs::remove_dir_all(dst)?;
    }
    copy_dir_filtered(src_skill_root, dst)
}

fn resync_installed_targets(src_skill_root: &Path) {
    for (_id, _name, path) in local_skill_targets() {
        if path.join("SKILL.md").is_file() {
            let _ = sync_one_target(src_skill_root, &path);
        }
    }
}

fn build_overview_dto(app: &tauri::AppHandle) -> Result<SkillOverviewDto, TauError> {
    let root = skill_dir(app);
    let overview = skill_kb::overview(&root)?;
    let learnings = skill_kb::list_learnings(&root).unwrap_or_default();
    let prefs = read_prefs(app).unwrap_or_default();
    let base_url = mcp_cmds::current_url_for_app(app);
    let skill_url = format!(
        "{}/skill/SKILL.md",
        base_url.strip_suffix("/mcp").unwrap_or(&base_url)
    );
    Ok(SkillOverviewDto {
        overview,
        auto_update: prefs.skill_auto_update,
        skill_url,
        learnings,
        installed_targets: inspect_targets(),
    })
}

fn download_bytes(url: &str, token: Option<&str>) -> Result<Vec<u8>, TauError> {
    let agent = github_cmds::http_agent();
    let mut req = agent
        .get(url)
        .header("User-Agent", "analogue-pocket-dev-tools/0.1");
    if let Some(tok) = token.filter(|s| !s.is_empty()) {
        req = req.header("Authorization", &format!("Bearer {tok}"));
    }
    let mut resp = req
        .call()
        .map_err(|e| err(ErrorCode::Io, format!("Download failed: {e}")))?;
    let mut buf = Vec::new();
    resp.body_mut()
        .as_reader()
        .take(32 << 20)
        .read_to_end(&mut buf)
        .map_err(|e| err(ErrorCode::Io, e.to_string()))?;
    Ok(buf)
}

fn check_and_pull_github(
    root: &Path,
    token: Option<&str>,
    force: bool,
) -> Result<(bool, String, String), TauError> {
    let _ = skill_kb::ensure_seeded(root)?;
    let commit_url =
        format!("https://api.github.com/repos/{UPSTREAM_REPO}/commits/{UPSTREAM_BRANCH}");
    let commit_val = github_cmds::github_get_json(&commit_url, token)?;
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

    let current = skill_kb::read_sync_meta(root);
    if !force
        && let Some(cur) = current
        && cur.commit_sha == sha
    {
        return Ok((false, sha, msg));
    }

    let zip_url =
        format!("https://codeload.github.com/{UPSTREAM_REPO}/zip/refs/heads/{UPSTREAM_BRANCH}");
    let zip_bytes = download_bytes(&zip_url, token)?;
    let meta = SkillSyncMeta {
        repo: UPSTREAM_REPO.to_string(),
        branch: UPSTREAM_BRANCH.to_string(),
        commit_sha: sha.clone(),
        commit_date,
        commit_message: msg.clone(),
        synced_at: skill_kb::unix_now(),
        source: "github".to_string(),
    };
    skill_kb::extract_repo_zip(&zip_bytes, root, &meta)?;
    resync_installed_targets(root);
    Ok((true, sha, msg))
}

pub(crate) fn seed_and_maybe_autoupdate(app: tauri::AppHandle) {
    let root = skill_dir(&app);
    let auto_update = read_prefs(&app)
        .map(|p| p.skill_auto_update)
        .unwrap_or(true);
    thread::spawn(move || {
        let _ = skill_kb::ensure_seeded(&root);
        if auto_update {
            let tok = github_cmds::resolve_token(&app);
            let _ = check_and_pull_github(&root, tok.as_deref(), false);
        }
    });
}

#[tauri::command(async)]
pub fn skill_overview(app: tauri::AppHandle) -> Result<SkillOverviewDto, TauError> {
    build_overview_dto(&app)
}

#[tauri::command(async)]
pub fn skill_read_doc(app: tauri::AppHandle, target: String) -> Result<SkillDocContent, TauError> {
    let root = skill_dir(&app);
    let (path, content) = skill_kb::read_file(&root, &target)?;
    Ok(SkillDocContent { path, content })
}

#[tauri::command(async)]
pub fn skill_search(
    app: tauri::AppHandle,
    query: String,
    status: Option<String>,
) -> Result<Vec<SkillSearchHit>, TauError> {
    let root = skill_dir(&app);
    skill_kb::search(&root, &query, status.as_deref(), 50)
}

#[tauri::command(async)]
pub fn skill_check_update(
    app: tauri::AppHandle,
    force: bool,
) -> Result<SkillUpdateResult, TauError> {
    let root = skill_dir(&app);
    let tok = github_cmds::resolve_token(&app);
    let (updated, commit_sha, commit_message) =
        check_and_pull_github(&root, tok.as_deref(), force)?;
    let overview = build_overview_dto(&app)?;
    Ok(SkillUpdateResult {
        updated,
        commit_sha,
        commit_message,
        overview,
    })
}

#[tauri::command(async)]
pub fn skill_set_auto_update(
    app: tauri::AppHandle,
    enabled: bool,
) -> Result<SkillOverviewDto, TauError> {
    let mut prefs = read_prefs(&app).unwrap_or_default();
    prefs.skill_auto_update = enabled;
    write_prefs(&app, &prefs)?;
    build_overview_dto(&app)
}

#[tauri::command(async)]
pub fn skill_sync_target(
    app: tauri::AppHandle,
    target_id: String,
    remove: bool,
) -> Result<Vec<SkillSyncTarget>, TauError> {
    let targets = local_skill_targets();
    let Some((_id, _name, dst)) = targets.into_iter().find(|(id, _, _)| *id == target_id) else {
        return Err(err(
            ErrorCode::InvalidPathReference,
            format!("Unknown local AI skill target '{target_id}'"),
        ));
    };
    if remove {
        if dst.exists() {
            fs::remove_dir_all(&dst)?;
        }
    } else {
        let root = skill_dir(&app);
        sync_one_target(&root, &dst)?;
    }
    Ok(inspect_targets())
}

#[tauri::command(async)]
pub fn skill_learnings_list(app: tauri::AppHandle) -> Result<Vec<LearningDraft>, TauError> {
    skill_kb::list_learnings(&skill_dir(&app))
}

#[tauri::command(async)]
pub fn skill_learning_save(
    app: tauri::AppHandle,
    draft: LearningDraft,
) -> Result<LearningDraft, TauError> {
    skill_kb::save_learning(&skill_dir(&app), draft)
}

#[tauri::command(async)]
pub fn skill_learning_delete(
    app: tauri::AppHandle,
    id: String,
) -> Result<Vec<LearningDraft>, TauError> {
    let root = skill_dir(&app);
    skill_kb::delete_learning(&root, &id)?;
    skill_kb::list_learnings(&root)
}

#[tauri::command(async)]
pub fn skill_learning_preview(
    app: tauri::AppHandle,
    draft: LearningDraft,
) -> Result<LearningPreview, TauError> {
    let root = skill_dir(&app);
    let (filename, markdown) = skill_kb::preview_learning_markdown(&root, &draft)?;
    let duplicates = if draft.kind == LearningKind::NewEntry && !draft.title.trim().is_empty() {
        skill_kb::search(&root, &draft.title, None, 5).unwrap_or_default()
    } else {
        Vec::new()
    };
    Ok(LearningPreview {
        filename,
        markdown,
        duplicates,
    })
}

fn fetch_file_content_and_sha(
    owner_repo: &str,
    path: &str,
    branch: &str,
    token: &str,
) -> Result<(String, String), TauError> {
    let url = format!("https://api.github.com/repos/{owner_repo}/contents/{path}?ref={branch}");
    let v = github_cmds::github_get_json(&url, Some(token))?;
    let sha = v["sha"].as_str().unwrap_or("").to_string();
    let b64 = v["content"]
        .as_str()
        .unwrap_or("")
        .lines()
        .collect::<String>();
    let raw = STANDARD
        .decode(b64)
        .map_err(|e| err(ErrorCode::Io, format!("GitHub base64 decode failed: {e}")))?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    Ok((text, sha))
}

#[tauri::command(async)]
pub fn skill_learning_submit_pr(
    app: tauri::AppHandle,
    id: String,
) -> Result<SkillPrResult, TauError> {
    let token = github_cmds::resolve_token(&app).ok_or_else(|| {
        err(
            ErrorCode::InstallRefused,
            "Sign in with GitHub (OAuth / PAT / gh CLI) first to open a Pull Request.",
        )
    })?;

    let root = skill_dir(&app);
    let mut draft = skill_kb::load_learning(&root, &id)?;

    let user = github_cmds::github_get_json("https://api.github.com/user", Some(&token))?;
    let login = user["login"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err(ErrorCode::Io, "Unable to read GitHub username for token."))?
        .to_string();

    let upstream_meta = github_cmds::github_get_json(
        &format!("https://api.github.com/repos/{UPSTREAM_REPO}"),
        Some(&token),
    )?;
    let has_direct_push = upstream_meta
        .pointer("/permissions/push")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let push_repo = if has_direct_push {
        UPSTREAM_REPO.to_string()
    } else {
        let fork_repo = format!("{login}/analogue-pocket-dev-skill");
        let fork_url = format!("https://api.github.com/repos/{UPSTREAM_REPO}/forks");
        let _ = github_cmds::post_json_bytes(
            &fork_url,
            "application/vnd.github+json",
            Some(&token),
            json!({}),
        );
        // Wait briefly if GitHub is provisioning a new fork.
        let mut ready = false;
        for _ in 0..8 {
            if github_cmds::github_get_json(
                &format!("https://api.github.com/repos/{fork_repo}"),
                Some(&token),
            )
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

    let ref_val = github_cmds::github_get_json(
        &format!("https://api.github.com/repos/{UPSTREAM_REPO}/git/ref/heads/{UPSTREAM_BRANCH}"),
        Some(&token),
    )?;
    let base_sha = ref_val
        .pointer("/object/sha")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err(ErrorCode::Io, "Could not resolve upstream base SHA."))?
        .to_string();

    let tree_val = github_cmds::github_get_json(
        &format!("https://api.github.com/repos/{UPSTREAM_REPO}/git/trees/{base_sha}?recursive=1"),
        Some(&token),
    )?;
    let upstream_paths: Vec<String> = tree_val["tree"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t["path"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let today = skill_kb::today_utc();
    let (kb_id, target_path, new_entry_md, existing_sha, commit_msg, pr_title) = match draft.kind {
        LearningKind::NewEntry => {
            let num = skill_kb::next_kb_number(&upstream_paths);
            let kb_id = format!("KB-{num:03}");
            let fname = format!("{kb_id}-{}.md", skill_kb::slugify(&draft.title));
            let path = format!("references/knowledge-base/entries/{fname}");
            let md = skill_kb::render_new_entry_markdown(&draft, &kb_id, &today);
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
                fetch_file_content_and_sha(UPSTREAM_REPO, &path, UPSTREAM_BRANCH, &token)?;
            let updated_md = skill_kb::render_evidence_append(&orig_md, &draft, &today)?;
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
        "learn/{}-{}",
        kb_id.to_ascii_lowercase(),
        skill_kb::slugify(&draft.title)
    );
    let _ = github_cmds::post_json_bytes(
        &format!("https://api.github.com/repos/{push_repo}/git/refs"),
        "application/vnd.github+json",
        Some(&token),
        json!({
            "ref": format!("refs/heads/{branch}"),
            "sha": base_sha,
        }),
    )?;

    // Commit the KB entry markdown file onto the branch.
    let mut entry_put = json!({
        "message": commit_msg,
        "content": STANDARD.encode(new_entry_md.as_bytes()),
        "branch": branch,
    });
    if let Some(sha) = existing_sha {
        entry_put["sha"] = Value::String(sha);
    }
    let _ = github_cmds::put_json_bytes(
        &format!("https://api.github.com/repos/{push_repo}/contents/{target_path}"),
        &token,
        entry_put,
    )?;

    // Regenerate INDEX.md using local seeded entries + our newly added/updated entry.
    let local_ov = skill_kb::overview(&root)?;
    let mut entries: Vec<KbEntrySummary> = local_ov.docs.into_iter().filter_map(|d| d.kb).collect();
    if let Some(updated_meta) = skill_kb::parse_frontmatter(&new_entry_md, &target_path) {
        if let Some(pos) = entries.iter().position(|e| e.id == updated_meta.id) {
            entries[pos] = updated_meta;
        } else {
            entries.push(updated_meta);
        }
        let new_index = skill_kb::regenerate_index_markdown(&entries);
        if let Ok((_, idx_sha)) = fetch_file_content_and_sha(
            &push_repo,
            "references/knowledge-base/INDEX.md",
            &branch,
            &token,
        ) {
            let _ = github_cmds::put_json_bytes(
                &format!(
                    "https://api.github.com/repos/{push_repo}/contents/references/knowledge-base/INDEX.md"
                ),
                &token,
                json!({
                    "message": format!("kb: regenerate INDEX.md for {kb_id}"),
                    "content": STANDARD.encode(new_index.as_bytes()),
                    "branch": branch,
                    "sha": idx_sha,
                }),
            );
        }
    }

    let head_ref = if has_direct_push {
        branch.clone()
    } else {
        format!("{login}:{branch}")
    };
    let pr_body = format!(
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
    );

    let pr_resp = github_cmds::post_json_bytes(
        &format!("https://api.github.com/repos/{UPSTREAM_REPO}/pulls"),
        "application/vnd.github+json",
        Some(&token),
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
    let saved = skill_kb::save_learning(&root, draft)?;

    Ok(SkillPrResult {
        pr_number,
        html_url,
        branch,
        kb_id,
        learning: saved,
    })
}
