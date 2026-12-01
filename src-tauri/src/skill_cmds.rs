//! Skill & Knowledge Base lifecycle (`analogue-pocket-dev-skill`):
//! embedded seed, GitHub auto-update, local AI client skill sync, HTTP/MCP
//! integration, and `/learn` GitHub Pull Request submission.

use super::{config_dir, data_dir, github_cmds, mcp_cmds, read_prefs, write_prefs};
use apdt_core::{
    ErrorCode, TauError,
    skill_kb::{
        self, LearningDraft, LearningKind, SKILL_NAME, SkillGitHubApi, SkillOverview,
        SkillPrOutcome, SkillSearchHit,
    },
};
use serde::Serialize;
use serde_json::Value;
use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    thread,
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
    let mut req = agent.get(url).header(
        "User-Agent",
        concat!("analogue-pocket-dev-tools/", env!("CARGO_PKG_VERSION")),
    );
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

struct TauriSkillGitHub<'a> {
    token: Option<&'a str>,
}

impl SkillGitHubApi for TauriSkillGitHub<'_> {
    fn get_json(&self, url: &str) -> Result<Value, TauError> {
        github_cmds::github_get_json(url, self.token)
    }

    fn post_json(&self, url: &str, payload: Value) -> Result<Value, TauError> {
        github_cmds::post_json_bytes(url, "application/vnd.github+json", self.token, payload)
    }

    fn put_json(&self, url: &str, payload: Value) -> Result<Value, TauError> {
        let tok = self.token.filter(|s| !s.is_empty()).ok_or_else(|| {
            err(
                ErrorCode::InstallRefused,
                "GitHub token is required for PUT requests.",
            )
        })?;
        github_cmds::put_json_bytes(url, tok, payload)
    }

    fn download_bytes(&self, url: &str) -> Result<Vec<u8>, TauError> {
        download_bytes(url, self.token)
    }
}

pub(crate) fn sync_skill_from_dir(
    root: &Path,
    token: Option<&str>,
    force: bool,
    check_only: bool,
) -> Result<Value, TauError> {
    let api = TauriSkillGitHub { token };
    let outcome = skill_kb::sync_from_github(root, &api, force, check_only)?;
    if outcome.updated {
        resync_installed_targets(root);
    }
    serde_json::to_value(outcome).map_err(|e| err(ErrorCode::Json, e.to_string()))
}

fn check_and_pull_github(
    root: &Path,
    token: Option<&str>,
    force: bool,
) -> Result<(bool, String, String), TauError> {
    let api = TauriSkillGitHub { token };
    let outcome = skill_kb::sync_from_github(root, &api, force, false)?;
    if outcome.updated {
        resync_installed_targets(root);
    }
    Ok((
        outcome.updated,
        outcome.upstream_commit_sha,
        outcome.upstream_commit_message,
    ))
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

pub(crate) fn submit_skill_pr_from_dir(
    root: &Path,
    token: &str,
    id: &str,
) -> Result<SkillPrResult, TauError> {
    let api = TauriSkillGitHub { token: Some(token) };
    let SkillPrOutcome {
        pr_number,
        html_url,
        branch,
        kb_id,
        learning,
    } = skill_kb::submit_learning_pr(root, &api, id)?;
    Ok(SkillPrResult {
        pr_number,
        html_url,
        branch,
        kb_id,
        learning,
    })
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
    submit_skill_pr_from_dir(&root, &token, &id)
}
