//! Secure user-owned GitHub account linking (`gh` CLI detection, Personal Access Token,
//! or GitHub OAuth Device Flow RFC 8628) and openFPGA Library issue submission.

use super::config_dir;
use apdt_core::{
    ErrorCode, TauError,
    openfpga_submit::{self, LIBRARY_REPO, SubmissionDraft},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Command, time::Duration};

const AUTH_FILE: &str = "github_auth.json";
const USER_AGENT: &str = "analogue-pocket-dev-tools/0.1";

#[derive(Clone, Serialize, Deserialize, Default)]
struct StoredAuth {
    token: String,
    method: String,
    login: String,
    name: String,
    avatar_url: String,
}

#[derive(Serialize)]
pub struct GitHubAuthStatus {
    pub connected: bool,
    pub method: String,
    pub login: String,
    pub name: String,
    pub avatar_url: String,
    pub gh_cli_available: bool,
}

#[derive(Serialize)]
pub struct DeviceFlowStart {
    pub user_code: String,
    pub verification_uri: String,
    pub device_code: String,
    pub expires_in: u64,
    pub interval: u64,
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

fn auth_path(app: &tauri::AppHandle) -> Result<PathBuf, TauError> {
    Ok(config_dir(app)?.join(AUTH_FILE))
}

fn read_stored_auth(app: &tauri::AppHandle) -> Option<StoredAuth> {
    let p = auth_path(app).ok()?;
    let bytes = fs::read(p).ok()?;
    serde_json::from_slice::<StoredAuth>(&bytes).ok()
}

fn write_stored_auth(app: &tauri::AppHandle, auth: &StoredAuth) -> Result<(), TauError> {
    let p = auth_path(app)?;
    if let Some(dir) = p.parent() {
        fs::create_dir_all(dir)?;
    }
    let data =
        serde_json::to_vec_pretty(auth).map_err(|e| err(ErrorCode::Json, e.to_string()))?;
    fs::write(&p, data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .new_agent()
}

fn github_get_json(url: &str, token: Option<&str>) -> Result<Value, TauError> {
    let agent = http_agent();
    let mut req = agent
        .get(url)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(tok) = token.filter(|s| !s.is_empty()) {
        req = req.header("Authorization", &format!("Bearer {tok}"));
    }
    let mut resp = req.call().map_err(|e| err(ErrorCode::Io, format!("GitHub request failed: {e}")))?;
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| err(ErrorCode::Io, e.to_string()))?;
    serde_json::from_str(&body).map_err(|e| err(ErrorCode::Json, e.to_string()))
}

fn post_json_bytes(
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

fn fetch_user(token: &str) -> Result<(String, String, String), TauError> {
    let v = github_get_json("https://api.github.com/user", Some(token))?;
    let login = v
        .get("login")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err(ErrorCode::Io, "GitHub did not accept that token (missing login)."))?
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
        .args(["api", "user", "--jq", "[.login, (.name // .login), (.avatar_url // \"\")] | @tsv"])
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
    if let Some(saved) = read_stored_auth(&app)
        && !saved.token.is_empty()
    {
        let (gh_avail, _) = detect_gh_cli_user();
        return GitHubAuthStatus {
            connected: true,
            method: saved.method,
            login: saved.login,
            name: saved.name,
            avatar_url: saved.avatar_url,
            gh_cli_available: gh_avail,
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
        };
    }
    GitHubAuthStatus {
        connected: false,
        method: "none".into(),
        login: String::new(),
        name: String::new(),
        avatar_url: String::new(),
        gh_cli_available: gh_avail,
    }
}

#[tauri::command(async)]
pub fn github_connect_pat(app: tauri::AppHandle, token: String) -> Result<GitHubAuthStatus, TauError> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return Err(err(
            ErrorCode::InvalidPathReference,
            "Paste a GitHub Personal Access Token first.",
        ));
    }
    let (login, name, avatar_url) = fetch_user(trimmed)?;
    let stored = StoredAuth {
        token: trimmed.to_string(),
        method: "pat".into(),
        login,
        name,
        avatar_url,
    };
    write_stored_auth(&app, &stored)?;
    Ok(github_auth_status(app))
}

#[tauri::command(async)]
pub fn github_disconnect(app: tauri::AppHandle) -> Result<GitHubAuthStatus, TauError> {
    if let Ok(p) = auth_path(&app)
        && p.exists()
    {
        fs::remove_file(p)?;
    }
    Ok(github_auth_status(app))
}

#[tauri::command(async)]
pub fn github_device_start(client_id: String) -> Result<DeviceFlowStart, TauError> {
    let cid = client_id.trim();
    if cid.is_empty() {
        return Err(err(
            ErrorCode::InvalidPathReference,
            "Provide a GitHub OAuth App Client ID to start Device Flow sign-in.",
        ));
    }
    let v = post_json_bytes(
        "https://github.com/login/device/code",
        "application/json",
        None,
        json!({ "client_id": cid, "scope": "public_repo" }),
    )?;

    if let Some(msg) = v.get("error_description").and_then(Value::as_str) {
        return Err(err(ErrorCode::Io, msg));
    }
    Ok(DeviceFlowStart {
        user_code: v["user_code"].as_str().unwrap_or_default().to_string(),
        verification_uri: v["verification_uri"]
            .as_str()
            .unwrap_or("https://github.com/login/device")
            .to_string(),
        device_code: v["device_code"].as_str().unwrap_or_default().to_string(),
        expires_in: v["expires_in"].as_u64().unwrap_or(900),
        interval: v["interval"].as_u64().unwrap_or(5),
    })
}

#[tauri::command(async)]
pub fn github_device_poll(
    app: tauri::AppHandle,
    client_id: String,
    device_code: String,
) -> Result<Option<GitHubAuthStatus>, TauError> {
    let v = post_json_bytes(
        "https://github.com/login/oauth/access_token",
        "application/json",
        None,
        json!({
            "client_id": client_id.trim(),
            "device_code": device_code.trim(),
            "grant_type": "urn:ietf:params:oauth:grant-type:device_code"
        }),
    )?;

    if let Some(err_code) = v.get("error").and_then(Value::as_str) {
        if err_code == "authorization_pending" || err_code == "slow_down" {
            return Ok(None);
        }
        let msg = v
            .get("error_description")
            .and_then(Value::as_str)
            .unwrap_or(err_code);
        return Err(err(ErrorCode::Io, msg));
    }
    let token = v["access_token"].as_str().unwrap_or_default();
    if token.is_empty() {
        return Ok(None);
    }
    let (login, name, avatar_url) = fetch_user(token)?;
    write_stored_auth(
        &app,
        &StoredAuth {
            token: token.to_string(),
            method: "device_oauth".into(),
            login,
            name,
            avatar_url,
        },
    )?;
    Ok(Some(github_auth_status(app)))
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
    let token = read_stored_auth(&app).map(|a| a.token);
    let repo_json = github_get_json(&format!("https://api.github.com/repos/{repo}"), token.as_deref())?;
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
        notes.push("Repository is private — openFPGA Library automation can only fetch public repositories.".into());
    }

    let mut latest_release_tag = None;
    let mut matched_assets = Vec::new();
    if let Ok(rel) = github_get_json(
        &format!("https://api.github.com/repos/{repo}/releases/latest"),
        token.as_deref(),
    ) {
        latest_release_tag = rel.get("tag_name").and_then(Value::as_str).map(str::to_string);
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
        if let Some(f) = asset_filter.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            matched_assets = assets.into_iter().filter(|n| n.contains(f)).collect();
            if matched_assets.is_empty() {
                notes.push(format!("No release asset matched filter '{f}'."));
            }
        } else {
            matched_assets = assets;
        }
    }

    let mut content_path_found = None;
    if let Some(cp) = content_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let found = github_get_json(
            &format!("https://api.github.com/repos/{repo}/contents/{}", cp.trim_start_matches('/')),
            token.as_deref(),
        )
        .is_ok();
        content_path_found = Some(found);
        if !found {
            notes.push(format!("File path '{cp}' was not found in {repo}."));
        }
    } else if latest_release_tag.is_none() {
        notes.push("No published GitHub Release found yet (specify Path if distributing directly from git).".into());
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

#[tauri::command(async)]
pub fn github_submit_openfpga_core(
    app: tauri::AppHandle,
    draft: SubmissionDraft,
) -> Result<SubmissionResult, TauError> {
    let (title, body) = openfpga_submit::format_new_core_issue(&draft)?;

    if let Some(saved) = read_stored_auth(&app)
        && !saved.token.is_empty()
    {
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
    if gh_avail
        && let Some((login, _, _)) = gh_user
    {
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
        "No GitHub account linked yet. Sign in with gh CLI, connect a Personal Access Token / Device Flow, or use the pre-filled browser button.",
    ))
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
    let status = Command::new("cmd").args(["/C", "start", "", trimmed]).status();
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = Command::new("xdg-open").arg(trimmed).status();

    let s = status.map_err(|e| err(ErrorCode::Io, format!("Failed to open browser: {e}")))?;
    if !s.success() {
        return Err(err(ErrorCode::Io, "Browser launcher returned an error."));
    }
    Ok(())
}
