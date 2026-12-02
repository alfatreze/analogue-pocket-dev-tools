//! Integration tests for the `apdt mcp` stdio JSON-RPC 2.0 server and `apdt auth status`.

use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

struct ScratchDir {
    path: PathBuf,
}

impl ScratchDir {
    fn new(prefix: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()));
        fs::create_dir_all(&path).expect("create scratch dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn apdt_mcp_stdio_roundtrip_serves_json_rpc_frames_and_exits_cleanly() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn apdt mcp");

    {
        let stdin = child.stdin.as_mut().expect("child stdin");
        let requests = [
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05",
                    "clientInfo": { "name": "apdt-test-client", "version": "0.1.0" }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list"
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "pocket_openfpga_validate_submission",
                    "arguments": {
                        "repository": "https://github.com/dev/openfpga-stdio",
                        "title": "StdioCore"
                    }
                }
            }),
        ];
        for req in requests {
            writeln!(stdin, "{}", serde_json::to_string(&req).unwrap()).expect("write request");
        }
        stdin.flush().expect("flush stdin");
    }
    // Dropping stdin closes EOF so `apdt mcp` exits cleanly.
    drop(child.stdin.take());

    let output = child.wait_with_output().expect("wait for apdt mcp");
    assert!(
        output.status.success(),
        "apdt mcp exited with {:?}, stderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).expect("utf-8 stdout");
    let frames: Vec<Value> = stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).expect("valid JSON-RPC frame"))
        .collect();

    // notifications/initialized must not produce a response frame -> 3 frames total.
    assert_eq!(frames.len(), 3, "unexpected frames: {frames:?}");

    assert_eq!(frames[0]["jsonrpc"], "2.0");
    assert_eq!(frames[0]["id"], 1);
    assert_eq!(frames[0]["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(
        frames[0]["result"]["serverInfo"]["name"],
        "analogue-pocket-dev-tools"
    );

    assert_eq!(frames[1]["id"], 2);
    let tools = frames[1]["result"]["tools"]
        .as_array()
        .expect("tools array");
    assert_eq!(tools.len(), 35);
    assert!(
        tools
            .iter()
            .any(|t| t["name"] == "pocket_list_mounted_cards"),
        "expected pocket_list_mounted_cards in stdio tool list"
    );

    // Negotiated 2024-11-05 omits structuredContent (2025-03-26+ feature), keeping text payload intact
    assert_eq!(frames[2]["id"], 3);
    assert_eq!(frames[2]["result"]["isError"], false);
    assert!(frames[2]["result"].get("structuredContent").is_none());
    let payload: Value = serde_json::from_str(
        frames[2]["result"]["content"][0]["text"]
            .as_str()
            .expect("tool text json"),
    )
    .expect("parse text payload");
    assert_eq!(payload["repository"], "dev/openfpga-stdio");
    assert_eq!(payload["issue_title"], "[New Core]: StdioCore");
}

#[test]
fn apdt_mcp_stdio_supports_2025_06_18_and_jsonrpc_batches() {
    let dir = ScratchDir::new("apdt-cli-mcp-2025");
    let mut child = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .arg("mcp")
        .env("APDT_CONFIG_DIR", dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn apdt mcp");

    {
        let mut stdin = child.stdin.take().expect("stdin");
        let lines = [
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2025-06-18", "clientInfo": { "name": "test", "version": "1.0" } }
            }),
            json!([
                { "jsonrpc": "2.0", "id": 2, "method": "ping" },
                { "jsonrpc": "2.0", "method": "notifications/initialized" },
                {
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {
                        "name": "pocket_openfpga_validate_submission",
                        "arguments": { "repository": "dev/batch-core", "title": "BatchCore" }
                    }
                }
            ]),
        ];
        for msg in lines {
            writeln!(stdin, "{}", serde_json::to_string(&msg).unwrap()).unwrap();
        }
        stdin.flush().unwrap();
    }

    let out = child.wait_with_output().expect("wait apdt mcp");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let frames: Vec<Value> = stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).expect("valid JSON-RPC frame"))
        .collect();
    assert_eq!(frames.len(), 2, "unexpected stdio frames: {frames:?}");
    assert_eq!(frames[0]["result"]["protocolVersion"], "2025-06-18");
    assert!(frames[0]["result"]["capabilities"]["completions"].is_object());
    assert!(frames[0]["result"]["instructions"].is_string());

    let batch = frames[1].as_array().expect("batch array response");
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0]["id"], 2);
    assert_eq!(batch[0]["result"], json!({}));
    assert_eq!(batch[1]["id"], 3);
    assert_eq!(
        batch[1]["result"]["structuredContent"]["repository"],
        "dev/batch-core"
    );
}

#[test]
fn apdt_auth_status_uses_isolated_config_dir() {
    let dir = ScratchDir::new("apdt-cli-auth");

    // 1. Clean isolated APDT_CONFIG_DIR -> disconnected
    let out = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .args(["auth", "status", "--json"])
        .env("APDT_CONFIG_DIR", dir.path())
        .env_remove("APDT_GITHUB_OAUTH_CLIENT_ID")
        .output()
        .expect("run apdt auth status");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let status: Value = serde_json::from_slice(&out.stdout).expect("json status");
    assert_eq!(status["connected"], false);
    assert_eq!(status["login"], "");
    assert_eq!(status["method"], "none");
    assert_eq!(status["config_dir"], dir.path().display().to_string());

    // 2. Write saved OAuth config + stored auth into isolated APDT_CONFIG_DIR
    fs::write(
        dir.path().join("github_oauth_config.json"),
        serde_json::to_vec(&json!({ "client_id": "Ov23liCliTest1234" })).unwrap(),
    )
    .unwrap();
    fs::write(
        dir.path().join("github_auth.json"),
        serde_json::to_vec(&json!({
            "token": "gho_test_token",
            "method": "device_oauth",
            "login": "cli-oauth-user",
            "name": "CLI OAuth User",
            "avatar_url": ""
        }))
        .unwrap(),
    )
    .unwrap();

    let out2 = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .args(["auth", "status", "--json"])
        .env("APDT_CONFIG_DIR", dir.path())
        .env_remove("APDT_GITHUB_OAUTH_CLIENT_ID")
        .output()
        .expect("run apdt auth status with saved auth");
    assert!(out2.status.success());
    let status2: Value = serde_json::from_slice(&out2.stdout).expect("json status 2");
    assert_eq!(status2["connected"], true);
    assert_eq!(status2["login"], "cli-oauth-user");
    assert_eq!(status2["method"], "device_oauth");
    assert_eq!(status2["oauth_configured"], true);
    assert_eq!(status2["oauth_source"], "saved");
    assert_eq!(status2["oauth_client_id_hint"], "Ov23…1234");
}
