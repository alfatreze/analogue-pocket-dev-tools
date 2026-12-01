//! Pure-Rust GitHub OAuth Device Flow (RFC 8628) helpers and credential storage.
//!
//! Shares the same config directory as the Tauri app (`com.alfatreze.analogue-pocket-dev-tools`
//! unless overridden via `APDT_CONFIG_DIR`) so `apdt auth login`, `apdt mcp`, and the desktop
//! app share linked accounts and saved OAuth App Client IDs seamlessly.

use crate::{ErrorCode, TauError};
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

pub const DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
pub const ACCESS_TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
pub const REGISTER_OAUTH_APP_URL: &str = "https://github.com/settings/applications/new";
pub const DEFAULT_SCOPE: &str = "public_repo";
pub const ENV_OAUTH_CLIENT_ID: &str = "APDT_GITHUB_OAUTH_CLIENT_ID";
pub const ENV_CONFIG_DIR: &str = "APDT_CONFIG_DIR";
pub const AUTH_FILE: &str = "github_auth.json";
pub const OAUTH_CONFIG_FILE: &str = "github_oauth_config.json";
pub const APP_IDENTIFIER: &str = "com.alfatreze.analogue-pocket-dev-tools";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum OAuthClientIdSource {
    Explicit,
    Env,
    Saved,
    Builtin,
    #[default]
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ResolvedClientId {
    pub client_id: String,
    pub source: OAuthClientIdSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct OAuthConfig {
    pub client_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct StoredGitHubAuth {
    pub token: String,
    pub method: String,
    pub login: String,
    pub name: String,
    pub avatar_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DeviceCodeResponse {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "status", rename_all = "snake_case"))]
pub enum DevicePollOutcome {
    Pending {
        interval: u64,
    },
    SlowDown {
        interval: u64,
    },
    Authorized {
        access_token: String,
        scope: String,
        token_type: String,
    },
    Error {
        code: String,
        message: String,
    },
}

fn err(code: ErrorCode, msg: impl Into<String>) -> TauError {
    TauError::e(code, msg)
}

/// Validates a GitHub OAuth App Client ID (no whitespace, minimum 8 chars).
pub fn validate_client_id(raw: &str) -> Result<String, TauError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(err(
            ErrorCode::InvalidPathReference,
            "GitHub OAuth App Client ID is empty.",
        ));
    }
    if trimmed.len() < 8 || trimmed.chars().any(char::is_whitespace) {
        return Err(err(
            ErrorCode::InvalidPathReference,
            "Invalid GitHub OAuth App Client ID format (expected an ID such as Ov23li...).",
        ));
    }
    Ok(trimmed.to_string())
}

/// Resolves the effective OAuth App Client ID following strict precedence:
/// explicit argument > runtime env > saved config > compile-time builtin.
pub fn resolve_client_id(
    explicit: Option<&str>,
    env_val: Option<&str>,
    saved_val: Option<&str>,
    builtin_val: Option<&str>,
) -> Option<ResolvedClientId> {
    let candidates = [
        (OAuthClientIdSource::Explicit, explicit),
        (OAuthClientIdSource::Env, env_val),
        (OAuthClientIdSource::Saved, saved_val),
        (OAuthClientIdSource::Builtin, builtin_val),
    ];
    for (source, raw) in candidates {
        if let Some(id) = raw.map(str::trim).filter(|s| !s.is_empty()) {
            return Some(ResolvedClientId {
                client_id: id.to_string(),
                source,
            });
        }
    }
    None
}

/// Masks a Client ID for display (e.g. `Ov23…9x1a`).
pub fn mask_client_id(cid: &str) -> String {
    let s = cid.trim();
    if s.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= 8 {
        return s.to_string();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

/// Parses the response from `POST https://github.com/login/device/code`.
pub fn parse_device_code_response(v: &Value) -> Result<DeviceCodeResponse, TauError> {
    if let Some(code) = v.get("error").and_then(Value::as_str) {
        let desc = v
            .get("error_description")
            .and_then(Value::as_str)
            .unwrap_or(code);
        return Err(err(
            ErrorCode::Io,
            format!("GitHub Device Flow error ({code}): {desc}"),
        ));
    }
    let device_code = v
        .get("device_code")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err(ErrorCode::Json, "GitHub did not return device_code."))?
        .to_string();
    let user_code = v
        .get("user_code")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err(ErrorCode::Json, "GitHub did not return user_code."))?
        .to_string();
    let verification_uri = v
        .get("verification_uri")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("https://github.com/login/device")
        .to_string();
    let expires_in = v.get("expires_in").and_then(Value::as_u64).unwrap_or(900);
    let interval = v
        .get("interval")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .max(1);
    Ok(DeviceCodeResponse {
        device_code,
        user_code,
        verification_uri,
        expires_in,
        interval,
    })
}

/// Parses the response from `POST https://github.com/login/oauth/access_token`.
pub fn parse_device_poll_response(v: &Value, current_interval: u64) -> DevicePollOutcome {
    let base_interval = current_interval.max(1);
    if let Some(err_code) = v.get("error").and_then(Value::as_str) {
        return match err_code {
            "authorization_pending" => DevicePollOutcome::Pending {
                interval: v
                    .get("interval")
                    .and_then(Value::as_u64)
                    .unwrap_or(base_interval)
                    .max(base_interval),
            },
            "slow_down" => {
                let server_interval = v.get("interval").and_then(Value::as_u64).unwrap_or(0);
                DevicePollOutcome::SlowDown {
                    interval: server_interval.max(base_interval + 5),
                }
            }
            other => {
                let message = v
                    .get("error_description")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(other)
                    .to_string();
                DevicePollOutcome::Error {
                    code: other.to_string(),
                    message,
                }
            }
        };
    }

    if let Some(token) = v
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return DevicePollOutcome::Authorized {
            access_token: token.to_string(),
            scope: v
                .get("scope")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_SCOPE)
                .to_string(),
            token_type: v
                .get("token_type")
                .and_then(Value::as_str)
                .unwrap_or("bearer")
                .to_string(),
        };
    }

    DevicePollOutcome::Pending {
        interval: base_interval,
    }
}

/// Resolves the shared config directory (`APDT_CONFIG_DIR` or platform standard path).
pub fn default_config_dir() -> PathBuf {
    if let Ok(over) = env::var(ENV_CONFIG_DIR)
        && !over.trim().is_empty()
    {
        return PathBuf::from(over.trim());
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join(APP_IDENTIFIER);
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = env::var("APPDATA") {
            return PathBuf::from(appdata).join(APP_IDENTIFIER);
        }
        if let Ok(profile) = env::var("USERPROFILE") {
            return PathBuf::from(profile)
                .join("AppData")
                .join("Roaming")
                .join(APP_IDENTIFIER);
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg) = env::var("XDG_CONFIG_HOME")
            && !xdg.trim().is_empty()
        {
            return PathBuf::from(xdg).join(APP_IDENTIFIER);
        }
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home).join(".config").join(APP_IDENTIFIER);
        }
    }
    PathBuf::from(".").join(".apdt")
}

fn write_private_json(path: &Path, bytes: &[u8]) -> Result<(), TauError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn read_oauth_config(dir: &Path) -> Option<OAuthConfig> {
    let bytes = fs::read(dir.join(OAUTH_CONFIG_FILE)).ok()?;
    let cfg = serde_json::from_slice::<OAuthConfig>(&bytes).ok()?;
    if cfg.client_id.trim().is_empty() {
        None
    } else {
        Some(cfg)
    }
}

pub fn write_oauth_config(dir: &Path, cfg: Option<&OAuthConfig>) -> Result<(), TauError> {
    let path = dir.join(OAUTH_CONFIG_FILE);
    match cfg {
        Some(c) => {
            let clean = OAuthConfig {
                client_id: validate_client_id(&c.client_id)?,
            };
            let data = serde_json::to_vec_pretty(&clean)
                .map_err(|e| err(ErrorCode::Json, e.to_string()))?;
            write_private_json(&path, &data)
        }
        None => {
            if path.exists() {
                fs::remove_file(path)?;
            }
            Ok(())
        }
    }
}

pub fn read_stored_auth(dir: &Path) -> Option<StoredGitHubAuth> {
    let bytes = fs::read(dir.join(AUTH_FILE)).ok()?;
    let auth = serde_json::from_slice::<StoredGitHubAuth>(&bytes).ok()?;
    if auth.token.trim().is_empty() {
        None
    } else {
        Some(auth)
    }
}

pub fn write_stored_auth(dir: &Path, auth: &StoredGitHubAuth) -> Result<(), TauError> {
    let data = serde_json::to_vec_pretty(auth).map_err(|e| err(ErrorCode::Json, e.to_string()))?;
    write_private_json(&dir.join(AUTH_FILE), &data)
}

pub fn clear_stored_auth(dir: &Path) -> Result<(), TauError> {
    let path = dir.join(AUTH_FILE);
    if path.exists() {
        fs::remove_file(path)?;
    }
    Ok(())
}
