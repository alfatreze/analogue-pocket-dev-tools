//! Secure user-owned GitHub account linking (`gh` CLI detection, Personal Access Token,
//! or GitHub OAuth Device Flow RFC 8628) and openFPGA Library issue submission.

use super::config_dir;
use apdt_core::{
    ErrorCode, TauError,
    github_oauth::{
        self, ACCESS_TOKEN_URL, DEFAULT_SCOPE, DEVICE_CODE_URL, DevicePollOutcome,
        ENV_OAUTH_CLIENT_ID, OAuthClientIdSource, OAuthConfig, StoredGitHubAuth,
    },
    openfpga_submit::{self, LIBRARY_REPO, SubmissionDraft},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const USER_AGENT: &str = concat!("analogue-pocket-dev-tools/", env!("CARGO_PKG_VERSION"));

#[derive(Serialize)]
pub struct GitHubAuthStatus {
    pub connected: bool,
    pub method: String,
    pub login: String,
    pub name: String,
    pub avatar_url: String,
    pub gh_cli_available: bool,
    pub oauth_configured: bool,
    pub oauth_source: OAuthClientIdSource,
    pub oauth_client_id_hint: String,
}

#[derive(Serialize)]
pub struct DeviceFlowStart {
    pub user_code: String,
    pub verification_uri: String,
    pub device_code: String,
    pub expires_in: u64,
    pub interval: u64,
    pub client_id_used: String,
}

#[derive(Serialize)]
pub struct DevicePollResponse {
    pub status: String,
    pub interval: u64,
    pub auth: Option<GitHubAuthStatus>,
}

#[derive(Serialize)]
pub struct RepoVerifyResult {
    pub repository: String,
    pub default_branch: String,
    pub is_private: bool,
    pub latest_release_tag: Option<String>,
    pub matched_assets: Vec<String>,
    pub content_path_found: Option<bool>,
    pub notes: Vec<String>,
}

#[derive(Serialize)]
pub struct SubmissionResult {
    pub issue_number: u64,
    pub html_url: String,
    pub title: String,
    pub submitted_as: String,
}

fn err(code: ErrorCode, msg: impl Into<String>) -> TauError {
    TauError {
        code,
        message: msg.into(),
    }
}

pub(crate) fn auth_dir(app: &tauri::AppHandle) -> PathBuf {
    config_dir(app).unwrap_or_else(|_| github_oauth::default_config_dir())
}

pub(crate) fn resolve_token(app: &tauri::AppHandle) -> Option<String> {
    if let Some(saved) = github_oauth::read_stored_auth(&auth_dir(app))
        && !saved.token.trim().is_empty()
    {
        return Some(saved.token);
    }
    if let Ok(out) = Command::new("gh").args(["auth", "token"]).output()
        && out.status.success()
    {
        let tok = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !tok.is_empty() {
            return Some(tok);
        }
    }
    None
}

fn resolve_oauth_client_id(
    app: &tauri::AppHandle,
    explicit: Option<&str>,
) -> Option<github_oauth::ResolvedClientId> {
    let env_val = env::var(ENV_OAUTH_CLIENT_ID).ok();
    let dir = auth_dir(app);
    let saved = github_oauth::read_oauth_config(&dir);
    github_oauth::resolve_client_id(
        explicit,
        env_val.as_deref(),
        saved.as_ref().map(|c| c.client_id.as_str()),
        option_env!("APDT_GITHUB_OAUTH_CLIENT_ID"),
    )
}

pub(crate) fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .new_agent()
}

pub(crate) fn github_get_json(url: &str, token: Option<&str>) -> Result<Value, TauError> {
    let agent = http_agent();
    let mut req = agent
        .get(url)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(tok) = token.filter(|s| !s.is_empty()) {
        req = req.header("Authorization", &format!("Bearer {tok}"));
    }
    let mut resp = req
        .call()
        .map_err(|e| err(ErrorCode::Io, format!("GitHub request failed: {e}")))?;
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| err(ErrorCode::Io, e.to_string()))?;
    serde_json::from_str(&body).map_err(|e| err(ErrorCode::Json, e.to_string()))
}

pub(crate) fn post_json_bytes(
    url: &str,
    accept: &str,
    token: Option<&str>,
    payload: Value,
) -> Result<Value, TauError> {
    let agent = http_agent();
    let raw = serde_json::to_vec(&payload).map_err(|e| err(ErrorCode::Json, e.to_string()))?;
    let mut req = agent
        .post(url)
        .header("User-Agent", USER_AGENT)
        .header("Accept", accept)
        .header("Content-Type", "application/json");
    if let Some(tok) = token.filter(|s| !s.is_empty()) {
        req = req
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("Authorization", &format!("Bearer {tok}"));
    }
    let mut resp = req
        .send(&raw)
        .map_err(|e| err(ErrorCode::Io, format!("GitHub POST failed: {e}")))?;
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| err(ErrorCode::Io, e.to_string()))?;
    serde_json::from_str(&body).map_err(|e| err(ErrorCode::Json, e.to_string()))
}

pub(crate) fn put_json_bytes(url: &str, token: &str, payload: Value) -> Result<Value, TauError> {
    let agent = http_agent();
    let raw = serde_json::to_vec(&payload).map_err(|e| err(ErrorCode::Json, e.to_string()))?;
    let mut resp = agent
        .put(url)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("Authorization", &format!("Bearer {token}"))
        .header("Content-Type", "application/json")
        .send(&raw)
        .map_err(|e| err(ErrorCode::Io, format!("GitHub PUT failed: {e}")))?;
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| err(ErrorCode::Io, e.to_string()))?;
    serde_json::from_str(&body).map_err(|e| err(ErrorCode::Json, e.to_string()))
}

fn fetch_user(token: &str) -> Result<(String, String, String), TauError> {
    let v = github_get_json("https://api.github.com/user", Some(token))?;
    let login = v
        .get("login")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            err(
                ErrorCode::Io,
                "GitHub did not accept that token (missing login).",
            )
        })?
        .to_string();
    let name = v
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(&login)
        .to_string();
    let avatar_url = v
        .get("avatar_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Ok((login, name, avatar_url))
}

fn detect_gh_cli_user() -> (bool, Option<(String, String, String)>) {
    let ok = Command::new("gh")
        .args(["auth", "status"])
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        return (false, None);
    }
    let user_out = Command::new("gh")
        .args([
            "api",
            "user",
            "--jq",
            "[.login, (.name // .login), (.avatar_url // \"\")] | @tsv",
        ])
        .output();
    if let Ok(o) = user_out
        && o.status.success()
    {
        let text = String::from_utf8_lossy(&o.stdout);
        let parts: Vec<&str> = text.trim().split('\t').collect();
        if let Some(login) = parts.first().filter(|s| !s.is_empty()) {
            let name = parts.get(1).copied().unwrap_or(login);
            let avatar = parts.get(2).copied().unwrap_or("");
            return (true, Some(((*login).into(), name.into(), avatar.into())));
        }
    }
    (true, None)
}

#[tauri::command(async)]
pub fn github_auth_status(app: tauri::AppHandle) -> GitHubAuthStatus {
    let dir = auth_dir(&app);
    let resolved = resolve_oauth_client_id(&app, None);
    let (oauth_configured, oauth_source, oauth_client_id_hint) = match &resolved {
        Some(r) => (true, r.source, github_oauth::mask_client_id(&r.client_id)),
        None => (false, OAuthClientIdSource::None, String::new()),
    };

    if let Some(saved) = github_oauth::read_stored_auth(&dir) {
        let (gh_avail, _) = detect_gh_cli_user();
        return GitHubAuthStatus {
            connected: true,
            method: saved.method,
            login: saved.login,
            name: saved.name,
            avatar_url: saved.avatar_url,
            gh_cli_available: gh_avail,
            oauth_configured,
            oauth_source,
            oauth_client_id_hint,
        };
    }
    let (gh_avail, gh_user) = detect_gh_cli_user();
    if let Some((login, name, avatar_url)) = gh_user {
        return GitHubAuthStatus {
            connected: true,
            method: "gh_cli".into(),
            login,
            name,
            avatar_url,
            gh_cli_available: true,
            oauth_configured,
            oauth_source,
            oauth_client_id_hint,
        };
    }
    GitHubAuthStatus {
        connected: false,
        method: "none".into(),
        login: String::new(),
        name: String::new(),
        avatar_url: String::new(),
        gh_cli_available: gh_avail,
        oauth_configured,
        oauth_source,
        oauth_client_id_hint,
    }
}

#[tauri::command(async)]
pub fn github_save_oauth_client_id(
    app: tauri::AppHandle,
    client_id: Option<String>,
) -> Result<GitHubAuthStatus, TauError> {
    let dir = auth_dir(&app);
    let cleaned = client_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match cleaned {
        Some(cid) => {
            let valid = github_oauth::validate_client_id(cid)?;
            github_oauth::write_oauth_config(&dir, Some(&OAuthConfig { client_id: valid }))?;
        }
        None => {
            github_oauth::write_oauth_config(&dir, None)?;
        }
    }
    Ok(github_auth_status(app))
}

#[tauri::command(async)]
pub fn github_connect_pat(
    app: tauri::AppHandle,
    token: String,
) -> Result<GitHubAuthStatus, TauError> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return Err(err(
            ErrorCode::InvalidPathReference,
            "Paste a GitHub Personal Access Token first.",
        ));
    }
    let (login, name, avatar_url) = fetch_user(trimmed)?;
    let stored = StoredGitHubAuth {
        token: trimmed.to_string(),
        method: "pat".into(),
        login,
        name,
        avatar_url,
    };
    github_oauth::write_stored_auth(&auth_dir(&app), &stored)?;
    Ok(github_auth_status(app))
}

#[tauri::command(async)]
pub fn github_disconnect(app: tauri::AppHandle) -> Result<GitHubAuthStatus, TauError> {
    github_oauth::clear_stored_auth(&auth_dir(&app))?;
    Ok(github_auth_status(app))
}

#[tauri::command(async)]
pub fn github_device_start(
    app: tauri::AppHandle,
    client_id: Option<String>,
) -> Result<DeviceFlowStart, TauError> {
    let resolved = resolve_oauth_client_id(&app, client_id.as_deref()).ok_or_else(|| {
        err(
            ErrorCode::InvalidPathReference,
            "No GitHub OAuth App Client ID configured yet. Enter a GitHub OAuth Client ID (Device Flow enabled) to sign in.",
        )
    })?;
    let cid = github_oauth::validate_client_id(&resolved.client_id)?;
    let v = post_json_bytes(
        DEVICE_CODE_URL,
        "application/json",
        None,
        json!({ "client_id": cid, "scope": DEFAULT_SCOPE }),
    )?;
    let start = github_oauth::parse_device_code_response(&v)?;
    Ok(DeviceFlowStart {
        user_code: start.user_code,
        verification_uri: start.verification_uri,
        device_code: start.device_code,
        expires_in: start.expires_in,
        interval: start.interval,
        client_id_used: cid,
    })
}

#[tauri::command(async)]
pub fn github_device_poll(
    app: tauri::AppHandle,
    client_id: Option<String>,
    device_code: String,
    current_interval: Option<u64>,
) -> Result<DevicePollResponse, TauError> {
    let resolved = resolve_oauth_client_id(&app, client_id.as_deref()).ok_or_else(|| {
        err(
            ErrorCode::InvalidPathReference,
            "No GitHub OAuth App Client ID configured for polling.",
        )
    })?;
    let v = post_json_bytes(
        ACCESS_TOKEN_URL,
        "application/json",
        None,
        json!({
            "client_id": resolved.client_id,
            "device_code": device_code.trim(),
            "grant_type": "urn:ietf:params:oauth:grant-type:device_code"
        }),
    )?;

    let interval_now = current_interval.unwrap_or(5);
    match github_oauth::parse_device_poll_response(&v, interval_now) {
        DevicePollOutcome::Pending { interval } => Ok(DevicePollResponse {
            status: "pending".into(),
            interval,
            auth: None,
        }),
        DevicePollOutcome::SlowDown { interval } => Ok(DevicePollResponse {
            status: "slow_down".into(),
            interval,
            auth: None,
        }),
        DevicePollOutcome::Error { code, message } => Err(err(
            ErrorCode::Io,
            format!("GitHub OAuth ({code}): {message}"),
        )),
        DevicePollOutcome::Authorized { access_token, .. } => {
            let (login, name, avatar_url) = fetch_user(&access_token)?;
            github_oauth::write_stored_auth(
                &auth_dir(&app),
                &StoredGitHubAuth {
                    token: access_token,
                    method: "device_oauth".into(),
                    login,
                    name,
                    avatar_url,
                },
            )?;
            Ok(DevicePollResponse {
                status: "authorized".into(),
                interval: interval_now,
                auth: Some(github_auth_status(app)),
            })
        }
    }
}

#[tauri::command(async)]
pub fn github_verify_submission_repo(
    app: tauri::AppHandle,
    repository: String,
    asset_filter: Option<String>,
    content_path: Option<String>,
) -> Result<RepoVerifyResult, TauError> {
    let repo = openfpga_submit::parse_github_repo(&repository).ok_or_else(|| {
        err(
            ErrorCode::InvalidPathReference,
            "Enter a valid GitHub repository (owner/repo or URL).",
        )
    })?;
    let token = github_oauth::read_stored_auth(&auth_dir(&app)).map(|a| a.token);
    let repo_json = github_get_json(
        &format!("https://api.github.com/repos/{repo}"),
        token.as_deref(),
    )?;
    let is_private = repo_json
        .get("private")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let default_branch = repo_json
        .get("default_branch")
        .and_then(Value::as_str)
        .unwrap_or("main")
        .to_string();

    let mut notes = Vec::new();
    if is_private {
        notes.push(
            "Repository is private — openFPGA Library automation can only fetch public repositories."
                .into(),
        );
    }

    let mut latest_release_tag = None;
    let mut matched_assets = Vec::new();
    if let Ok(rel) = github_get_json(
        &format!("https://api.github.com/repos/{repo}/releases/latest"),
        token.as_deref(),
    ) {
        latest_release_tag = rel
            .get("tag_name")
            .and_then(Value::as_str)
            .map(str::to_string);
        let assets: Vec<String> = rel
            .get("assets")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.get("name").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if let Some(f) = asset_filter
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            matched_assets = assets.into_iter().filter(|n| n.contains(f)).collect();
            if matched_assets.is_empty() {
                notes.push(format!("No release asset matched filter '{f}'."));
            }
        } else {
            matched_assets = assets;
        }
    }

    let mut content_path_found = None;
    if let Some(cp) = content_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let found = github_get_json(
            &format!(
                "https://api.github.com/repos/{repo}/contents/{}",
                cp.trim_start_matches('/')
            ),
            token.as_deref(),
        )
        .is_ok();
        content_path_found = Some(found);
        if !found {
            notes.push(format!("File path '{cp}' was not found in {repo}."));
        }
    } else if latest_release_tag.is_none() {
        notes.push(
            "No published GitHub Release found yet (specify Path if distributing directly from git)."
                .into(),
        );
    }

    Ok(RepoVerifyResult {
        repository: repo,
        default_branch,
        is_private,
        latest_release_tag,
        matched_assets,
        content_path_found,
        notes,
    })
}

pub(crate) fn submit_openfpga_core_from_dir(
    dir: &Path,
    draft: &SubmissionDraft,
) -> Result<SubmissionResult, TauError> {
    let (title, body) = openfpga_submit::format_new_core_issue(draft)?;

    if let Some(saved) = github_oauth::read_stored_auth(dir) {
        let v = post_json_bytes(
            &format!("https://api.github.com/repos/{LIBRARY_REPO}/issues"),
            "application/vnd.github+json",
            Some(&saved.token),
            json!({ "title": title, "body": body }),
        )?;
        let issue_number = v["number"].as_u64().unwrap_or(0);
        let html_url = v["html_url"].as_str().unwrap_or_default().to_string();
        if html_url.is_empty() {
            return Err(err(
                ErrorCode::Io,
                "GitHub did not return an issue URL; verify token has public_repo / issues:write scope.",
            ));
        }
        return Ok(SubmissionResult {
            issue_number,
            html_url,
            title,
            submitted_as: saved.login,
        });
    }

    let (gh_avail, gh_user) = detect_gh_cli_user();
    if gh_avail && let Some((login, _, _)) = gh_user {
        let out = Command::new("gh")
            .args([
                "issue",
                "create",
                "--repo",
                LIBRARY_REPO,
                "--title",
                &title,
                "--body",
                &body,
            ])
            .output()
            .map_err(|e| err(ErrorCode::Io, format!("Failed running gh CLI: {e}")))?;
        if !out.status.success() {
            let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(err(ErrorCode::Io, format!("gh issue create failed: {msg}")));
        }
        let html_url = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let issue_number = html_url
            .rsplit('/')
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        return Ok(SubmissionResult {
            issue_number,
            html_url,
            title,
            submitted_as: login,
        });
    }

    Err(err(
        ErrorCode::InstallRefused,
        "No GitHub account linked yet. Sign in with GitHub OAuth, gh CLI, a Personal Access Token, or use the pre-filled browser button.",
    ))
}

#[tauri::command(async)]
pub fn github_submit_openfpga_core(
    app: tauri::AppHandle,
    draft: SubmissionDraft,
) -> Result<SubmissionResult, TauError> {
    submit_openfpga_core_from_dir(&auth_dir(&app), &draft)
}

#[tauri::command(async)]
pub fn open_external_url(url: String) -> Result<(), TauError> {
    let trimmed = url.trim();
    if !trimmed.starts_with("https://github.com/") {
        return Err(err(
            ErrorCode::InvalidPathReference,
            "Only https://github.com/ URLs can be launched directly.",
        ));
    }
    #[cfg(target_os = "macos")]
    let status = Command::new("open").arg(trimmed).status();
    #[cfg(target_os = "windows")]
    let status = Command::new("cmd")
        .args(["/C", "start", "", trimmed])
        .status();
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = Command::new("xdg-open").arg(trimmed).status();

    let s = status.map_err(|e| err(ErrorCode::Io, format!("Failed to open browser: {e}")))?;
    if !s.success() {
        return Err(err(ErrorCode::Io, "Browser launcher returned an error."));
    }
    Ok(())
}
