//! Exposed local Streamable HTTP MCP server lifecycle and one-click AI client
//! configuration commands.

use super::{config_dir, github_cmds, read_prefs, skill_cmds, write_prefs};
use apdt_core::{
    ErrorCode, TauError, github_oauth,
    mcp::{self, McpCallbacks},
    mcp_http::{self, McpHttpConfig, McpHttpServer, McpRequestLog},
    openfpga_submit,
    quartus_fit::{
        self, FitStatusInput, FitStatusResult, QuartusVmConfig, SshConn, SystemSshTransport,
        VmConfigInput, VmConfigResult,
    },
};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

const BEACON_FILE: &str = "mcp-server.json";

#[derive(Default)]
struct ManagedServer {
    server: Option<McpHttpServer>,
    expose_lan: bool,
    last_error: Option<String>,
}

static MCP_STATE: Mutex<Option<ManagedServer>> = Mutex::new(None);
static MCP_METADATA: OnceLock<(Vec<McpToolInfo>, Vec<McpResourceInfo>, Vec<McpPromptInfo>)> =
    OnceLock::new();

#[derive(Clone, Serialize)]
pub struct McpToolInfo {
    pub name: String,
    pub description: String,
}

#[derive(Clone, Serialize)]
pub struct McpResourceInfo {
    pub uri: String,
    pub name: String,
    pub description: String,
}

#[derive(Clone, Serialize)]
pub struct McpPromptInfo {
    pub name: String,
    pub description: String,
}

fn cached_metadata() -> &'static (Vec<McpToolInfo>, Vec<McpResourceInfo>, Vec<McpPromptInfo>) {
    MCP_METADATA.get_or_init(|| {
        let tools = mcp::list_tools()
            .into_iter()
            .map(|v| McpToolInfo {
                name: v["name"].as_str().unwrap_or_default().to_string(),
                description: v["description"].as_str().unwrap_or_default().to_string(),
            })
            .collect();
        let resources = mcp::list_resources()
            .into_iter()
            .map(|v| McpResourceInfo {
                uri: v["uri"].as_str().unwrap_or_default().to_string(),
                name: v["name"].as_str().unwrap_or_default().to_string(),
                description: v["description"].as_str().unwrap_or_default().to_string(),
            })
            .collect();
        let prompts = mcp::list_prompts()
            .into_iter()
            .map(|v| McpPromptInfo {
                name: v["name"].as_str().unwrap_or_default().to_string(),
                description: v["description"].as_str().unwrap_or_default().to_string(),
            })
            .collect();
        (tools, resources, prompts)
    })
}

#[derive(Serialize)]
pub struct McpStatusDto {
    pub running: bool,
    pub host: String,
    pub port: u16,
    pub url: String,
    pub expose_lan: bool,
    pub auth_required: bool,
    pub auth_token: Option<String>,
    pub auto_start: bool,
    pub started_at: u64,
    pub request_count: u64,
    pub discovery_file: String,
    pub last_error: Option<String>,
    pub macos_folder_permissions: bool,
    pub recent_requests: Vec<McpRequestLog>,
    pub tools: Vec<McpToolInfo>,
    pub resources: Vec<McpResourceInfo>,
    pub prompts: Vec<McpPromptInfo>,
}

#[derive(Serialize)]
pub struct McpClientEntry {
    pub id: String,
    pub name: String,
    pub config_path: String,
    pub exists: bool,
    pub parent_exists: bool,
    pub supports_http: bool,
    pub status: String,
    pub configured_url: Option<String>,
}

fn err(code: ErrorCode, msg: impl Into<String>) -> TauError {
    TauError {
        code,
        message: msg.into(),
    }
}

fn app_auth_dir(app: &tauri::AppHandle) -> PathBuf {
    config_dir(app).unwrap_or_else(|_| github_oauth::default_config_dir())
}

fn beacon_path(app: &tauri::AppHandle) -> Option<PathBuf> {
    config_dir(app).ok().map(|d| d.join(BEACON_FILE))
}

fn write_beacon(app: &tauri::AppHandle, url: &str, host: &str, port: u16, auth_required: bool) {
    let Some(path) = beacon_path(app) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let body = json!({
        "name": mcp::SERVER_NAME,
        "version": mcp::SERVER_VERSION,
        "protocolVersion": mcp::PROTOCOL_VERSION,
        "transport": "streamable-http",
        "url": url,
        "host": host,
        "port": port,
        "authRequired": auth_required,
        "pid": std::process::id(),
    });
    if let Ok(bytes) = serde_json::to_vec_pretty(&body) {
        let _ = fs::write(path, bytes);
    }
}

pub(crate) fn remove_beacon(app: &tauri::AppHandle) {
    if let Some(path) = beacon_path(app) {
        let _ = fs::remove_file(path);
    }
}

fn build_callbacks(app: &tauri::AppHandle) -> Arc<McpCallbacks> {
    let auth_dir = app_auth_dir(app);
    let skill_root = skill_cmds::skill_dir(app);
    let app_for_submit = app.clone();
    let app_for_sync = app.clone();
    let app_for_pr = app.clone();
    let root_for_sync = skill_root.clone();
    let root_for_pr = skill_root.clone();
    Arc::new(McpCallbacks {
        submit_openfpga_core: Some(Box::new(move |draft: &openfpga_submit::SubmissionDraft| {
            let _ = &app_for_submit;
            let res = github_cmds::submit_openfpga_core_from_dir(&auth_dir, draft)?;
            serde_json::to_value(res).map_err(|e| err(ErrorCode::Json, e.to_string()))
        })),
        sync_skill: Some(Box::new(move |force: bool, check_only: bool| {
            let tok = github_cmds::resolve_token(&app_for_sync);
            skill_cmds::sync_skill_from_dir(&root_for_sync, tok.as_deref(), force, check_only)
        })),
        submit_skill_pr: Some(Box::new(move |id: &str| {
            let tok = github_cmds::resolve_token(&app_for_pr).ok_or_else(|| {
                err(
                    ErrorCode::InstallRefused,
                    "Sign in with GitHub (OAuth / PAT / gh CLI) first to open a Pull Request.",
                )
            })?;
            let res = skill_cmds::submit_skill_pr_from_dir(&root_for_pr, &tok, id)?;
            serde_json::to_value(res).map_err(|e| err(ErrorCode::Json, e.to_string()))
        })),
        skill_root: Some(skill_root),
    })
}

fn status_from_state(app: &tauri::AppHandle) -> McpStatusDto {
    let prefs = read_prefs(app).unwrap_or_default();
    let port_pref = if prefs.mcp_port == 0 {
        mcp_http::DEFAULT_PORT
    } else {
        prefs.mcp_port
    };
    let discovery_file = beacon_path(app)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();

    let (tools, resources, prompts) = cached_metadata().clone();

    if let Ok(guard) = MCP_STATE.lock()
        && let Some(managed) = guard.as_ref()
    {
        if let Some(srv) = managed.server.as_ref() {
            let snap = srv.snapshot();
            return McpStatusDto {
                running: snap.running,
                host: snap.host,
                port: snap.port,
                url: snap.url,
                expose_lan: managed.expose_lan,
                auth_required: snap.auth_required,
                auth_token: snap.auth_token,
                auto_start: prefs.mcp_auto_start,
                started_at: snap.started_at,
                request_count: snap.request_count,
                discovery_file,
                last_error: managed.last_error.clone(),
                macos_folder_permissions: cfg!(target_os = "macos"),
                recent_requests: snap.recent_requests,
                tools,
                resources,
                prompts,
            };
        }
        return McpStatusDto {
            running: false,
            host: if prefs.mcp_expose_lan {
                "0.0.0.0".into()
            } else {
                "127.0.0.1".into()
            },
            port: port_pref,
            url: mcp_http::endpoint_url("127.0.0.1", port_pref),
            expose_lan: prefs.mcp_expose_lan,
            auth_required: false,
            auth_token: None,
            auto_start: prefs.mcp_auto_start,
            started_at: 0,
            request_count: 0,
            discovery_file,
            last_error: managed.last_error.clone(),
            macos_folder_permissions: cfg!(target_os = "macos"),
            recent_requests: Vec::new(),
            tools,
            resources,
            prompts,
        };
    }

    McpStatusDto {
        running: false,
        host: if prefs.mcp_expose_lan {
            "0.0.0.0".into()
        } else {
            "127.0.0.1".into()
        },
        port: port_pref,
        url: mcp_http::endpoint_url("127.0.0.1", port_pref),
        expose_lan: prefs.mcp_expose_lan,
        auth_required: false,
        auth_token: None,
        auto_start: prefs.mcp_auto_start,
        started_at: 0,
        request_count: 0,
        discovery_file,
        last_error: None,
        macos_folder_permissions: cfg!(target_os = "macos"),
        recent_requests: Vec::new(),
        tools,
        resources,
        prompts,
    }
}

pub(crate) fn start_internal(
    app: &tauri::AppHandle,
    port: u16,
    expose_lan: bool,
) -> Result<McpStatusDto, TauError> {
    let bind_port = if port == 0 {
        mcp_http::DEFAULT_PORT
    } else {
        port
    };
    let host = if expose_lan {
        "0.0.0.0".to_string()
    } else {
        "127.0.0.1".to_string()
    };

    // Stop any previous server outside the startup attempt so the port is freed cleanly.
    if let Ok(mut guard) = MCP_STATE.lock()
        && let Some(managed) = guard.as_mut()
    {
        if let Some(prev) = managed.server.take() {
            prev.stop();
        }
        managed.last_error = None;
    }

    let callbacks = build_callbacks(app);
    match McpHttpServer::start(
        McpHttpConfig {
            host: host.clone(),
            port: bind_port,
            auth_token: None,
        },
        Some(callbacks),
    ) {
        Ok(srv) => {
            let snap = srv.snapshot();
            write_beacon(app, &snap.url, &snap.host, snap.port, snap.auth_required);
            if let Ok(mut guard) = MCP_STATE.lock() {
                *guard = Some(ManagedServer {
                    server: Some(srv),
                    expose_lan,
                    last_error: None,
                });
            }
            Ok(status_from_state(app))
        }
        Err(e) => {
            remove_beacon(app);
            if let Ok(mut guard) = MCP_STATE.lock() {
                *guard = Some(ManagedServer {
                    server: None,
                    expose_lan,
                    last_error: Some(e.message.clone()),
                });
            }
            Err(e)
        }
    }
}

pub(crate) fn stop_internal(app: &tauri::AppHandle) {
    if let Ok(mut guard) = MCP_STATE.lock()
        && let Some(managed) = guard.as_mut()
    {
        if let Some(prev) = managed.server.take() {
            prev.stop();
        }
        managed.last_error = None;
    }
    remove_beacon(app);
}

pub(crate) fn current_url_for_app(app: &tauri::AppHandle) -> String {
    status_from_state(app).url
}

#[tauri::command(async)]
pub fn mcp_server_status(app: tauri::AppHandle) -> McpStatusDto {
    status_from_state(&app)
}

#[tauri::command(async)]
pub fn mcp_server_start(
    app: tauri::AppHandle,
    port: u16,
    expose_lan: bool,
    auto_start: bool,
) -> Result<McpStatusDto, TauError> {
    let mut prefs = read_prefs(&app).unwrap_or_default();
    prefs.mcp_port = if port == 0 {
        mcp_http::DEFAULT_PORT
    } else {
        port
    };
    prefs.mcp_expose_lan = expose_lan;
    prefs.mcp_auto_start = auto_start;
    write_prefs(&app, &prefs)?;
    start_internal(&app, prefs.mcp_port, expose_lan)
}

#[tauri::command(async)]
pub fn mcp_server_stop(app: tauri::AppHandle) -> McpStatusDto {
    stop_internal(&app);
    status_from_state(&app)
}

#[tauri::command(async)]
pub fn mcp_server_set_autostart(
    app: tauri::AppHandle,
    auto_start: bool,
) -> Result<McpStatusDto, TauError> {
    let mut prefs = read_prefs(&app).unwrap_or_default();
    prefs.mcp_auto_start = auto_start;
    write_prefs(&app, &prefs)?;
    Ok(status_from_state(&app))
}

#[tauri::command]
pub fn open_macos_folder_permissions() -> Result<(), TauError> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders")
            .spawn()
            .map_err(|e| {
                err(
                    ErrorCode::Io,
                    format!("failed to open macOS System Settings: {e}"),
                )
            })?;
    }
    Ok(())
}

#[derive(serde::Deserialize)]
pub struct QuartusVmSaveArgs {
    pub config: QuartusVmConfig,
    #[serde(default)]
    pub test: bool,
    #[serde(default)]
    pub clear: bool,
}

#[tauri::command(async)]
pub fn quartus_vm_config_get() -> Result<VmConfigResult, TauError> {
    let cfg_dir = quartus_fit::resolve_default_config_dir();
    quartus_fit::configure_vm(&SystemSshTransport, &cfg_dir, &VmConfigInput::default())
}

#[tauri::command(async)]
pub fn quartus_vm_config_save(input: QuartusVmSaveArgs) -> Result<VmConfigResult, TauError> {
    let cfg_dir = quartus_fit::resolve_default_config_dir();
    if input.clear {
        return quartus_fit::configure_vm(
            &SystemSshTransport,
            &cfg_dir,
            &VmConfigInput {
                clear: true,
                ..Default::default()
            },
        );
    }

    let clean_opt = |opt: Option<String>, what: &str| -> Result<Option<String>, TauError> {
        match opt {
            Some(ref s) if !s.trim().is_empty() => {
                quartus_fit::validate_remote_path(s, what).map(Some)
            }
            _ => Ok(None),
        }
    };
    // A blank field arrives as `null` (automatic or default); a value must be in range.
    let clean_limit =
        |v: Option<u32>, min: u32, max: u32, what: &str| -> Result<Option<u32>, TauError> {
            match v {
                None | Some(0) => Ok(None),
                Some(n) if (min..=max).contains(&n) => Ok(Some(n)),
                Some(n) => Err(err(
                    ErrorCode::InvalidPathReference,
                    format!("{what} must be between {min} and {max}, got {n}."),
                )),
            }
        };
    let host = match input.config.host {
        Some(ref h) if !h.trim().is_empty() => Some(quartus_fit::validate_ssh_host(h)?),
        _ => None,
    };
    let existing = quartus_fit::read_vm_config(&cfg_dir).unwrap_or_default();
    let cfg = QuartusVmConfig {
        host,
        port: input.config.port,
        identity_file: clean_opt(input.config.identity_file, "identity_file")?,
        remote_base_dir: clean_opt(input.config.remote_base_dir, "remote_base_dir")?,
        quartus_bin_dir: clean_opt(input.config.quartus_bin_dir, "quartus_bin_dir")?,
        lock_file: clean_opt(input.config.lock_file, "lock_file")?,
        jobs_dir: clean_opt(input.config.jobs_dir, "jobs_dir")?,
        sync_excludes: if input.config.sync_excludes.is_empty() {
            existing.sync_excludes
        } else {
            input.config.sync_excludes
        },
        max_concurrent: clean_limit(input.config.max_concurrent, 1, 16, "max_concurrent")?,
        mem_per_fit_mb: clean_limit(
            input.config.mem_per_fit_mb,
            256,
            4_194_304,
            "mem_per_fit_mb",
        )?,
        mem_reserve_mb: clean_limit(
            input.config.mem_reserve_mb,
            256,
            4_194_304,
            "mem_reserve_mb",
        )?,
        cores_per_fit: clean_limit(input.config.cores_per_fit, 1, 64, "cores_per_fit")?,
    };
    quartus_fit::write_vm_config(&cfg_dir, &cfg)?;

    let probe = if input.test {
        let host_str = cfg.host.as_deref().ok_or_else(|| {
            err(
                ErrorCode::InvalidPathReference,
                "Enter an SSH host (e.g. taualpha@127.0.0.1) before testing.",
            )
        })?;
        let conn = SshConn {
            host: host_str.to_string(),
            port: cfg.port,
            identity_file: cfg.identity_file.clone(),
        };
        Some(quartus_fit::probe_vm(
            &SystemSshTransport,
            &conn,
            cfg.quartus_bin_dir.as_deref(),
        )?)
    } else {
        None
    };

    Ok(VmConfigResult {
        config_path: quartus_fit::vm_config_path(&cfg_dir)
            .to_string_lossy()
            .into_owned(),
        config: cfg,
        probe,
    })
}

#[tauri::command(async)]
pub fn quartus_vm_status() -> Result<serde_json::Value, TauError> {
    let cfg_dir = quartus_fit::resolve_default_config_dir();
    let res = quartus_fit::check_status(&SystemSshTransport, &cfg_dir, &FitStatusInput::default())?;
    apdt_core::quartus_registry::record_status(&cfg_dir, &res);
    // Additive keys only (`eta_by_job`, each labelled `est`), same as the MCP status tool.
    let mut out = serde_json::to_value(&res).map_err(|e| TauError {
        code: apdt_core::ErrorCode::Json,
        message: e.to_string(),
    })?;
    apdt_core::quartus_registry::annotate_status_json(&cfg_dir, &res, &mut out);
    Ok(out)
}

#[tauri::command(async)]
pub fn quartus_vm_cancel_job(job_id: String) -> Result<FitStatusResult, TauError> {
    let cfg_dir = quartus_fit::resolve_default_config_dir();
    let _ = quartus_fit::check_status(
        &SystemSshTransport,
        &cfg_dir,
        &FitStatusInput {
            job_id: Some(job_id),
            cancel: true,
            tail_lines: Some(0),
            ..Default::default()
        },
    )?;
    quartus_fit::check_status(&SystemSshTransport, &cfg_dir, &FitStatusInput::default())
}

/// Start one queued job now, past the queue and capacity limits (runs in parallel).
#[tauri::command(async)]
pub fn quartus_vm_start_job_now(job_id: String) -> Result<FitStatusResult, TauError> {
    let cfg_dir = quartus_fit::resolve_default_config_dir();
    quartus_fit::force_start_job(
        &SystemSshTransport,
        &cfg_dir,
        &FitStatusInput {
            job_id: Some(job_id),
            ..Default::default()
        },
    )?;
    quartus_fit::check_status(&SystemSshTransport, &cfg_dir, &FitStatusInput::default())
}

/// Pause or resume one job: a queued job is held out of the line, a running one is frozen (it keeps its memory).
#[tauri::command(async)]
pub fn quartus_vm_pause_job(job_id: String, resume: bool) -> Result<FitStatusResult, TauError> {
    let cfg_dir = quartus_fit::resolve_default_config_dir();
    quartus_fit::pause_job(
        &SystemSshTransport,
        &cfg_dir,
        &FitStatusInput {
            job_id: Some(job_id),
            ..Default::default()
        },
        resume,
    )?;
    quartus_fit::check_status(&SystemSshTransport, &cfg_dir, &FitStatusInput::default())
}

/// Put the listed queued jobs in this order at the front of the line (drag and drop in the Queue tab).
#[tauri::command(async)]
pub fn quartus_vm_reorder_queue(job_ids: Vec<String>) -> Result<FitStatusResult, TauError> {
    let cfg_dir = quartus_fit::resolve_default_config_dir();
    quartus_fit::reorder_queue(&SystemSshTransport, &cfg_dir, None, None, None, &job_ids)
}

/// Derived events of one job (phases with durations, queue wait, end state) for the job detail.
#[tauri::command(async)]
pub fn quartus_vm_job_events(job_id: String) -> Result<Value, TauError> {
    let cfg_dir = quartus_fit::resolve_default_config_dir();
    apdt_core::quartus_events::events_tool(
        &SystemSshTransport,
        &cfg_dir,
        None,
        None,
        None,
        &job_id,
        0,
        0,
    )
}

struct KnownClient {
    id: &'static str,
    name: &'static str,
    root_key: &'static str,
    supports_http: bool,
    path: PathBuf,
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn known_clients() -> Vec<KnownClient> {
    let Some(home) = home_dir() else {
        return Vec::new();
    };
    #[cfg(target_os = "macos")]
    let app_support = home.join("Library").join("Application Support");
    #[cfg(target_os = "windows")]
    let app_support = env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData").join("Roaming"));
    #[cfg(all(unix, not(target_os = "macos")))]
    let app_support = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));

    vec![
        KnownClient {
            id: "antigravity",
            name: "Antigravity",
            root_key: "mcpServers",
            supports_http: true,
            path: home
                .join(".gemini")
                .join("antigravity")
                .join("mcp_config.json"),
        },
        KnownClient {
            id: "gemini-cli",
            name: "Gemini CLI",
            root_key: "mcpServers",
            supports_http: true,
            path: home.join(".gemini").join("settings.json"),
        },
        KnownClient {
            id: "claude-code",
            name: "Claude Code",
            root_key: "mcpServers",
            supports_http: true,
            path: home.join(".claude.json"),
        },
        KnownClient {
            id: "claude-desktop",
            name: "Claude Desktop",
            root_key: "mcpServers",
            supports_http: false,
            path: app_support
                .join("Claude")
                .join("claude_desktop_config.json"),
        },
        KnownClient {
            id: "cursor",
            name: "Cursor",
            root_key: "mcpServers",
            supports_http: true,
            path: home.join(".cursor").join("mcp.json"),
        },
        KnownClient {
            id: "windsurf",
            name: "Windsurf",
            root_key: "mcpServers",
            supports_http: true,
            path: home
                .join(".codeium")
                .join("windsurf")
                .join("mcp_config.json"),
        },
        KnownClient {
            id: "vscode",
            name: "VS Code",
            root_key: "servers",
            supports_http: true,
            path: app_support.join("Code").join("User").join("mcp.json"),
        },
    ]
}

fn inspect_client(c: &KnownClient) -> McpClientEntry {
    let exists = c.path.is_file();
    let parent_exists = c.path.parent().is_some_and(Path::exists);
    let mut status = "not_configured".to_string();
    let mut configured_url = None;

    if exists
        && let Ok(bytes) = fs::read(&c.path)
        && let Ok(val) = serde_json::from_slice::<Value>(&bytes)
        && let Some(entry) = val.get(c.root_key).and_then(|m| m.get(mcp::SERVER_NAME))
    {
        if let Some(url) = entry
            .get("url")
            .or_else(|| entry.get("serverUrl"))
            .or_else(|| entry.get("httpUrl"))
            .and_then(Value::as_str)
        {
            status = "connected_http".to_string();
            configured_url = Some(url.to_string());
        } else if entry.get("command").is_some() {
            status = "connected_stdio".to_string();
        }
    }

    McpClientEntry {
        id: c.id.to_string(),
        name: c.name.to_string(),
        config_path: c.path.to_string_lossy().into_owned(),
        exists,
        parent_exists,
        supports_http: c.supports_http,
        status,
        configured_url,
    }
}

#[tauri::command(async)]
pub fn mcp_clients_list() -> Vec<McpClientEntry> {
    known_clients().iter().map(inspect_client).collect()
}

#[tauri::command(async)]
pub fn mcp_client_configure(
    app: tauri::AppHandle,
    client_id: String,
    mode: String,
) -> Result<Vec<McpClientEntry>, TauError> {
    let clients = known_clients();
    let Some(client) = clients.iter().find(|c| c.id == client_id) else {
        return Err(err(
            ErrorCode::InvalidPathReference,
            format!("Unknown client '{client_id}'"),
        ));
    };

    let mut root: Map<String, Value> = if client.path.is_file() {
        let raw = fs::read(&client.path)?;
        let txt = String::from_utf8_lossy(&raw);
        if txt.trim().is_empty() {
            Map::new()
        } else {
            serde_json::from_str::<Value>(&txt)
                .map_err(|e| {
                    err(
                        ErrorCode::Json,
                        format!("{} is not valid JSON: {e}", client.path.display()),
                    )
                })?
                .as_object()
                .cloned()
                .ok_or_else(|| {
                    err(
                        ErrorCode::Json,
                        format!("{} top-level JSON must be an object", client.path.display()),
                    )
                })?
        }
    } else {
        Map::new()
    };

    let servers_val = root
        .entry(client.root_key.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let servers = servers_val.as_object_mut().ok_or_else(|| {
        err(
            ErrorCode::Json,
            format!(
                "'{}' in {} is not a JSON object",
                client.root_key,
                client.path.display()
            ),
        )
    })?;

    match mode.as_str() {
        "http" => {
            if !client.supports_http {
                return Err(err(
                    ErrorCode::InstallRefused,
                    format!(
                        "{} only supports stdio MCP servers in {}; use Connect (stdio).",
                        client.name,
                        client.path.display()
                    ),
                ));
            }
            let live = status_from_state(&app);
            let mut entry = Map::new();
            match client.id {
                "vscode" | "claude-code" => {
                    entry.insert("type".into(), json!("http"));
                    entry.insert("url".into(), json!(live.url));
                }
                "gemini-cli" => {
                    entry.insert("httpUrl".into(), json!(live.url));
                }
                "antigravity" | "windsurf" => {
                    entry.insert("serverUrl".into(), json!(live.url));
                }
                _ => {
                    entry.insert("url".into(), json!(live.url));
                }
            }
            if live.auth_required
                && let Some(tok) = live.auth_token.as_deref()
            {
                entry.insert(
                    "headers".into(),
                    json!({ "Authorization": format!("Bearer {tok}") }),
                );
            }
            servers.insert(mcp::SERVER_NAME.to_string(), Value::Object(entry));
        }
        "stdio" => {
            #[cfg(windows)]
            let bin_name = "apdt.exe";
            #[cfg(not(windows))]
            let bin_name = "apdt";
            let cmd = env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(|dir| dir.join(bin_name)))
                .filter(|p| p.is_file())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| "apdt".to_string());
            servers.insert(
                mcp::SERVER_NAME.to_string(),
                json!({ "command": cmd, "args": ["mcp"] }),
            );
        }
        "remove" => {
            servers.remove(mcp::SERVER_NAME);
        }
        other => {
            return Err(err(
                ErrorCode::InvalidPathReference,
                format!("Unknown configuration mode '{other}'"),
            ));
        }
    }

    if let Some(parent) = client.path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = client.path.with_extension("json.part");
    let serialized = serde_json::to_vec_pretty(&Value::Object(root))
        .map_err(|e| err(ErrorCode::Json, e.to_string()))?;
    fs::write(&tmp, serialized)?;
    #[cfg(windows)]
    let _ = fs::remove_file(&client.path);
    fs::rename(&tmp, &client.path)?;

    Ok(known_clients().iter().map(inspect_client).collect())
}
