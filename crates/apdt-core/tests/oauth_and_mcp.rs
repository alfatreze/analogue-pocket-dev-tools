//! Integration tests for GitHub OAuth Device Flow (`github_oauth`),
//! Package Scaffolding & Partial Patching (`package_editor`), and the
//! built-in MCP JSON-RPC 2.0 server (`mcp`).

use apdt_core::{
    ErrorCode,
    github_oauth::{self, DevicePollOutcome, OAuthClientIdSource, OAuthConfig, StoredGitHubAuth},
    mcp::PROTOCOL_VERSION,
    mcp::{self, McpCallbacks},
    mcp_http::{McpHttpConfig, McpHttpServer},
    skill_kb::{self, KbEntrySummary, LearningDraft, LearningKind},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Cursor, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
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

fn make_rgba_png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        let mut raw = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let lum = if (x + y) % 2 == 0 { 255 } else { 32 };
                raw.extend_from_slice(&[lum, lum, lum, 255]);
            }
        }
        writer.write_image_data(&raw).expect("png data");
    }
    out
}

fn rpc_call(msg: Value, callbacks: Option<&McpCallbacks>) -> Value {
    mcp::handle_message(&msg, callbacks).expect("expected JSON-RPC response")
}

fn tool_call(id: u64, name: &str, arguments: Value, callbacks: Option<&McpCallbacks>) -> Value {
    let resp = rpc_call(
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments
            }
        }),
        callbacks,
    );
    resp.get("result").cloned().expect("tools/call result")
}

#[test]
fn github_oauth_client_id_validation_precedence_and_masking() {
    assert_eq!(
        github_oauth::validate_client_id("  Ov23liAbCdEf1234  ").expect("valid client id"),
        "Ov23liAbCdEf1234"
    );
    for bad in ["", "   ", "short", "Ov23li bad space", "has\nnewline"] {
        let err = github_oauth::validate_client_id(bad).expect_err("invalid client id");
        assert_eq!(err.code(), ErrorCode::InvalidPathReference);
    }

    // Strict precedence: Explicit > Env > Saved > Builtin
    let r1 = github_oauth::resolve_client_id(
        Some("  explicit_id  "),
        Some("env_id"),
        Some("saved_id"),
        Some("builtin_id"),
    )
    .expect("explicit wins");
    assert_eq!(r1.client_id, "explicit_id");
    assert_eq!(r1.source, OAuthClientIdSource::Explicit);

    let r2 = github_oauth::resolve_client_id(
        Some("   "),
        Some("env_id"),
        Some("saved_id"),
        Some("builtin_id"),
    )
    .expect("env wins");
    assert_eq!(r2.client_id, "env_id");
    assert_eq!(r2.source, OAuthClientIdSource::Env);

    let r3 =
        github_oauth::resolve_client_id(None, None, Some("saved_id"), Some("builtin_id")).unwrap();
    assert_eq!(r3.client_id, "saved_id");
    assert_eq!(r3.source, OAuthClientIdSource::Saved);

    let r4 = github_oauth::resolve_client_id(None, Some(""), None, Some("builtin_id")).unwrap();
    assert_eq!(r4.client_id, "builtin_id");
    assert_eq!(r4.source, OAuthClientIdSource::Builtin);

    assert!(github_oauth::resolve_client_id(None, Some(""), Some("  "), None).is_none());

    assert_eq!(github_oauth::mask_client_id(""), "");
    assert_eq!(github_oauth::mask_client_id("12345678"), "12345678");
    assert_eq!(
        github_oauth::mask_client_id("Ov23liAPDT12349x1a"),
        "Ov23…9x1a"
    );
}

#[test]
fn github_oauth_device_code_and_poll_parsing() {
    let start = github_oauth::parse_device_code_response(&json!({
        "device_code": "dc_123",
        "user_code": "APDT-7429",
        "verification_uri": "https://github.com/login/device",
        "expires_in": 900,
        "interval": 5
    }))
    .expect("valid device code response");
    assert_eq!(start.device_code, "dc_123");
    assert_eq!(start.user_code, "APDT-7429");
    assert_eq!(start.verification_uri, "https://github.com/login/device");
    assert_eq!(start.expires_in, 900);
    assert_eq!(start.interval, 5);

    let err_oauth = github_oauth::parse_device_code_response(&json!({
        "error": "incorrect_client_credentials",
        "error_description": "Invalid client_id"
    }))
    .expect_err("oauth error");
    assert_eq!(err_oauth.code(), ErrorCode::Io);

    let err_missing = github_oauth::parse_device_code_response(&json!({
        "device_code": "dc_123"
    }))
    .expect_err("missing user_code");
    assert_eq!(err_missing.code(), ErrorCode::Json);

    // Poll outcomes
    assert_eq!(
        github_oauth::parse_device_poll_response(&json!({ "error": "authorization_pending" }), 5),
        DevicePollOutcome::Pending { interval: 5 }
    );
    assert_eq!(
        github_oauth::parse_device_poll_response(&json!({ "error": "slow_down" }), 5),
        DevicePollOutcome::SlowDown { interval: 10 }
    );
    assert_eq!(
        github_oauth::parse_device_poll_response(
            &json!({ "error": "slow_down", "interval": 15 }),
            5
        ),
        DevicePollOutcome::SlowDown { interval: 15 }
    );
    assert_eq!(
        github_oauth::parse_device_poll_response(
            &json!({
                "access_token": "gho_secret_token",
                "scope": "public_repo",
                "token_type": "bearer"
            }),
            5
        ),
        DevicePollOutcome::Authorized {
            access_token: "gho_secret_token".into(),
            scope: "public_repo".into(),
            token_type: "bearer".into(),
        }
    );
    assert_eq!(
        github_oauth::parse_device_poll_response(
            &json!({
                "error": "expired_token",
                "error_description": "The device code has expired."
            }),
            5
        ),
        DevicePollOutcome::Error {
            code: "expired_token".into(),
            message: "The device code has expired.".into(),
        }
    );
    assert_eq!(
        github_oauth::parse_device_poll_response(&json!({ "error": "access_denied" }), 5),
        DevicePollOutcome::Error {
            code: "access_denied".into(),
            message: "access_denied".into(),
        }
    );
}

#[test]
fn github_oauth_private_config_and_auth_persistence() {
    let dir = ScratchDir::new("apdt-oauth-persist");
    assert!(github_oauth::read_oauth_config(dir.path()).is_none());
    assert!(github_oauth::read_stored_auth(dir.path()).is_none());

    let cfg = OAuthConfig {
        client_id: "Ov23liTestClientId01".into(),
    };
    github_oauth::write_oauth_config(dir.path(), Some(&cfg)).expect("write oauth config");
    assert_eq!(github_oauth::read_oauth_config(dir.path()), Some(cfg));

    let auth = StoredGitHubAuth {
        token: "gho_token_value".into(),
        method: "device_oauth".into(),
        login: "oauth-dev".into(),
        name: "OAuth Developer".into(),
        avatar_url: "https://example.test/avatar.png".into(),
    };
    github_oauth::write_stored_auth(dir.path(), &auth).expect("write stored auth");
    assert_eq!(github_oauth::read_stored_auth(dir.path()), Some(auth));

    #[cfg(unix)]
    {
        use apdt_core::github_oauth::{AUTH_FILE, OAUTH_CONFIG_FILE};
        use std::os::unix::fs::PermissionsExt;
        let cfg_mode = fs::metadata(dir.path().join(OAUTH_CONFIG_FILE))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let auth_mode = fs::metadata(dir.path().join(AUTH_FILE))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(cfg_mode, 0o600);
        assert_eq!(auth_mode, 0o600);
    }

    github_oauth::write_oauth_config(dir.path(), None).expect("clear oauth config");
    github_oauth::clear_stored_auth(dir.path()).expect("clear stored auth");
    assert!(github_oauth::read_oauth_config(dir.path()).is_none());
    assert!(github_oauth::read_stored_auth(dir.path()).is_none());
}

#[test]
fn mcp_protocol_lifecycle_resources_prompts_and_errors() {
    let dir = ScratchDir::new("apdt-mcp-proto");
    let callbacks = McpCallbacks {
        submit_openfpga_core: None,
        skill_root: Some(dir.path().to_path_buf()),
        ..McpCallbacks::default()
    };

    // Default 2025-06-18 + 2025-03-26 negotiation
    let init_default = rpc_call(
        json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "initialize",
            "params": {}
        }),
        Some(&callbacks),
    );
    assert_eq!(init_default["result"]["protocolVersion"], "2025-06-18");
    assert!(init_default["result"]["capabilities"]["completions"].is_object());
    assert!(init_default["result"]["instructions"].is_string());
    assert!(init_default["result"]["serverInfo"]["title"].is_string());

    let init_2025 = rpc_call(
        json!({
            "jsonrpc": "2.0",
            "id": 100,
            "method": "initialize",
            "params": { "protocolVersion": "2025-03-26" }
        }),
        Some(&callbacks),
    );
    assert_eq!(init_2025["result"]["protocolVersion"], "2025-03-26");

    // Backward-compatible 2024-11-05 negotiation
    let init = rpc_call(
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05" }
        }),
        Some(&callbacks),
    );
    assert_eq!(init["jsonrpc"], "2.0");
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(
        init["result"]["serverInfo"]["name"],
        "analogue-pocket-dev-tools"
    );

    // Notification without id returns None
    assert!(
        mcp::handle_message(
            &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            Some(&callbacks)
        )
        .is_none()
    );

    let ping = rpc_call(
        json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }),
        Some(&callbacks),
    );
    assert_eq!(ping["result"], json!({}));

    let tools_resp = rpc_call(
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
        Some(&callbacks),
    );
    let tools = tools_resp["result"]["tools"]
        .as_array()
        .expect("tools array");
    assert_eq!(tools.len(), 45);
    let tool_names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    for expected in [
        "pocket_list_mounted_cards",
        "pocket_quartus_report",
        "pocket_quartus_compare",
        "pocket_verify_bitstream",
        "pocket_card_install",
        "pocket_card_eject",
        "pocket_decode_report_code",
        "pocket_skill_list",
        "pocket_skill_status",
        "pocket_skill_sync",
        "pocket_skill_search",
        "pocket_skill_read",
        "pocket_skill_learn",
        "pocket_skill_queue_list",
        "pocket_skill_validate",
        "pocket_skill_queue_remove",
        "pocket_skill_submit_pr",
    ] {
        assert!(
            tool_names.contains(&expected),
            "missing expected tool {expected} in {tool_names:?}"
        );
    }
    for t in tools {
        assert!(t["name"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(t["description"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(t["inputSchema"].is_object());
        let ann = &t["annotations"];
        assert!(ann.is_object(), "missing annotations on {}", t["name"]);
        assert!(ann["title"].is_string());
        assert!(ann["readOnlyHint"].is_boolean());
        assert!(ann["destructiveHint"].is_boolean());
        assert!(ann["idempotentHint"].is_boolean());
        assert!(ann["openWorldHint"].is_boolean());
    }
    for typed_check in [
        ("pocket_plan_build", "spec"),
        ("pocket_build_core", "spec"),
        ("pocket_package_edit_save", "edits"),
    ] {
        let tool = tools
            .iter()
            .find(|t| t["name"] == typed_check.0)
            .expect("tool present");
        let props = &tool["inputSchema"]["properties"][typed_check.1]["properties"];
        assert!(
            props.is_object() && !props.as_object().unwrap().is_empty(),
            "{}.{} must expose typed properties",
            typed_check.0,
            typed_check.1
        );
    }
    for tau_tool in [
        "pocket_card_role",
        "pocket_decode_screenshot_report",
        "pocket_read_persisted_settings",
    ] {
        let tool = tools
            .iter()
            .find(|t| t["name"] == tau_tool)
            .expect("tau tool present");
        assert!(
            tool["description"]
                .as_str()
                .unwrap()
                .starts_with("[Tau-specific]"),
            "expected [Tau-specific] prefix on {tau_tool}"
        );
    }

    // Resources list + templates + read
    let res_list = rpc_call(
        json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/list" }),
        Some(&callbacks),
    );
    let resources = res_list["result"]["resources"].as_array().unwrap();
    assert_eq!(resources.len(), 5);

    let tpl_list = rpc_call(
        json!({ "jsonrpc": "2.0", "id": 40, "method": "resources/templates/list" }),
        Some(&callbacks),
    );
    let templates = tpl_list["result"]["resourceTemplates"].as_array().unwrap();
    assert_eq!(templates.len(), 2);
    assert_eq!(
        templates[0]["uriTemplate"],
        "apdt://skill/analogue-pocket-dev/{+path}"
    );

    let limits_read = rpc_call(
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "resources/read",
            "params": { "uri": "apdt://specs/pocket-limits" }
        }),
        Some(&callbacks),
    );
    let limits_json: Value = serde_json::from_str(
        limits_read["result"]["contents"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        limits_json["icon_bin"]["byte_layout"],
        "[brightness_u8, 0x00]"
    );
    assert_eq!(limits_json["icon_bin"]["rotation"], "90deg_ccw");

    for uri in [
        "apdt://specs/pocket-limits",
        "apdt://specs/library-platforms",
        "apdt://specs/openfpga-submission",
    ] {
        let read = rpc_call(
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "resources/read",
                "params": { "uri": uri }
            }),
            Some(&callbacks),
        );
        let text = read["result"]["contents"][0]["text"]
            .as_str()
            .expect("resource text");
        let parsed: Value = serde_json::from_str(text).expect("resource text is valid JSON");
        assert!(parsed.is_object() || parsed.is_array());
    }
    for uri in [
        "apdt://skill/analogue-pocket-dev/SKILL.md",
        "apdt://skill/analogue-pocket-dev/INDEX.md",
        "apdt://skill/analogue-pocket-dev/references/sd-packaging-assets.md",
        "apdt://skill/analogue-pocket-dev/kb/KB-079",
    ] {
        let read = rpc_call(
            json!({
                "jsonrpc": "2.0",
                "id": 50,
                "method": "resources/read",
                "params": { "uri": uri }
            }),
            Some(&callbacks),
        );
        assert_eq!(read["result"]["contents"][0]["mimeType"], "text/markdown");
        let text = read["result"]["contents"][0]["text"]
            .as_str()
            .expect("skill markdown resource text");
        assert!(!text.trim().is_empty(), "empty markdown for {uri}");
    }

    // Prompts list + get
    let prompts_list = rpc_call(
        json!({ "jsonrpc": "2.0", "id": 6, "method": "prompts/list" }),
        Some(&callbacks),
    );
    let prompts = prompts_list["result"]["prompts"].as_array().unwrap();
    assert_eq!(prompts.len(), 5);

    let p1 = rpc_call(
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "prompts/get",
            "params": {
                "name": "build-and-lint-core",
                "arguments": {
                    "rbf_path": "/tmp/core.rbf",
                    "template_path": "/tmp/template.zip",
                    "shortname": "MyCore",
                    "version": "1.0.0"
                }
            }
        }),
        Some(&callbacks),
    );
    assert!(
        p1["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap()
            .contains("MyCore")
    );

    let p2 = rpc_call(
        json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "prompts/get",
            "params": {
                "name": "prepare-openfpga-submission",
                "arguments": {
                    "package_path": "/tmp/core.zip",
                    "repository": "dev/openfpga-mycore"
                }
            }
        }),
        Some(&callbacks),
    );
    assert!(
        p2["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap()
            .contains("dev/openfpga-mycore")
    );

    let p3 = rpc_call(
        json!({
            "jsonrpc": "2.0",
            "id": 80,
            "method": "prompts/get",
            "params": {
                "name": "learn-pocket-finding",
                "arguments": {
                    "topic": "sdram refresh timing",
                    "hardware_result": "passed on Pocket OS 2.4"
                }
            }
        }),
        Some(&callbacks),
    );
    let p3_text = p3["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    assert!(p3_text.contains("sdram refresh timing"));
    assert!(p3_text.contains("passed on Pocket OS 2.4"));

    // Unknown method -> -32601, unknown resource -> -32602
    let unknown_method = rpc_call(
        json!({ "jsonrpc": "2.0", "id": 9, "method": "nope/unknown" }),
        Some(&callbacks),
    );
    assert_eq!(unknown_method["error"]["code"], -32601);

    let unknown_res = rpc_call(
        json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "resources/read",
            "params": { "uri": "apdt://specs/missing" }
        }),
        Some(&callbacks),
    );
    assert_eq!(unknown_res["error"]["code"], -32002);
}

#[test]
fn mcp_end_to_end_core_authoring_and_submission_pipeline() {
    let dir = ScratchDir::new("apdt-mcp-e2e");
    let raw_rbf = dir.path().join("core.rbf");
    let rev_rbf = dir.path().join("bitstream.rbf_r");
    let rev_rbf_again = dir.path().join("double.rbf_r");
    fs::write(&raw_rbf, [0x01u8, 0xA0, 0x55, 0x12]).unwrap();

    // 1. Reverse bitstream + refuse double-reversal of .rbf_r
    let rev_res = tool_call(
        1,
        "pocket_reverse_bitstream",
        json!({
            "src_rbf": raw_rbf,
            "dest_rbf_r": rev_rbf
        }),
        None,
    );
    assert_eq!(rev_res["isError"], false);
    assert_eq!(fs::read(&rev_rbf).unwrap(), vec![0x80u8, 0x05, 0xAA, 0x48]);

    let double_rev = tool_call(
        2,
        "pocket_reverse_bitstream",
        json!({
            "src_rbf": rev_rbf,
            "dest_rbf_r": rev_rbf_again
        }),
        None,
    );
    assert_eq!(double_rev["isError"], true);
    assert!(
        double_rev["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains(".rbf_r")
    );

    // 2. Scaffold new package zip from scratch
    let scaffold_zip = dir.path().join("dev.ScaffoldCore_0.1.0.zip");
    let scaffold_res = tool_call(
        3,
        "pocket_package_scaffold",
        json!({
            "spec": {
                "author": "dev",
                "shortname": "ScaffoldCore",
                "version": "0.1.0",
                "date_release": "2026-12-01",
                "description": "Initial description",
                "url": "https://github.com/dev/openfpga-scaffold",
                "platform_id": "testplat",
                "platform_name": "Test Platform",
                "platform_category": "Console",
                "platform_manufacturer": "TestLabs",
                "platform_year": 1995,
                "rbf_path": raw_rbf
            },
            "dest": scaffold_zip
        }),
        None,
    );
    assert_eq!(scaffold_res["isError"], false);
    assert_eq!(
        scaffold_res["structuredContent"]["core_id"],
        "dev.ScaffoldCore"
    );
    assert_eq!(scaffold_res["structuredContent"]["lint"]["errors"], 0);

    // 3. Open scaffolded package
    let opened = tool_call(
        4,
        "pocket_package_open",
        json!({
            "source": { "kind": "zip", "path": scaffold_zip },
            "include_previews": false
        }),
        None,
    );
    assert_eq!(opened["isError"], false);
    let doc = &opened["structuredContent"];
    assert_eq!(doc["author"], "dev");
    assert_eq!(doc["shortname"], "ScaffoldCore");
    assert!(doc["icon_preview_data_url"].is_null());

    // 4. Partial patch via pocket_package_edit_save (untouched fields must remain intact)
    let edited_zip = dir.path().join("dev.ScaffoldCore_0.2.0.zip");
    let saved = tool_call(
        5,
        "pocket_package_edit_save",
        json!({
            "source": { "kind": "zip", "path": scaffold_zip },
            "edits": {
                "version": "0.2.0",
                "description": "Updated via MCP patch",
                "dock_supported": true,
                "info_txt": "Place ROMs in Assets/testplat/common/"
            },
            "dest_zip": edited_zip
        }),
        None,
    );
    assert_eq!(saved["isError"], false);
    assert_eq!(saved["structuredContent"]["lint"]["errors"], 0);

    let reopened = tool_call(
        6,
        "pocket_package_open",
        json!({
            "source": { "kind": "zip", "path": edited_zip }
        }),
        None,
    );
    let redoc = &reopened["structuredContent"];
    assert_eq!(redoc["author"], "dev");
    assert_eq!(redoc["shortname"], "ScaffoldCore");
    assert_eq!(redoc["platform"]["name"], "Test Platform");
    assert_eq!(redoc["platform"]["year"], 1995);
    assert_eq!(redoc["version"], "0.2.0");
    assert_eq!(redoc["description"], "Updated via MCP patch");
    assert_eq!(redoc["framework"]["dock_supported"], true);
    assert_eq!(redoc["info_txt"], "Place ROMs in Assets/testplat/common/");

    // 5. Lint edited package
    let lint_res = tool_call(
        7,
        "pocket_lint_package",
        json!({ "path": edited_zip }),
        None,
    );
    assert_eq!(lint_res["isError"], false);
    assert_eq!(lint_res["structuredContent"]["errors"], 0);

    // 6. Convert image -> icon.bin and decode back to PNG
    let src_png = dir.path().join("icon_src.png");
    let icon_bin = dir.path().join("icon.bin");
    let roundtrip_png = dir.path().join("icon_out.png");
    fs::write(&src_png, make_rgba_png(64, 48)).unwrap();

    let conv = tool_call(
        8,
        "pocket_convert_image",
        json!({
            "src": src_png,
            "dest": icon_bin,
            "slot": "icon",
            "fit": "cover"
        }),
        None,
    );
    assert_eq!(conv["isError"], false);
    assert_eq!(conv["structuredContent"]["bin_bytes"], 2_592);

    let dec = tool_call(
        9,
        "pocket_decode_bin",
        json!({
            "src_bin": icon_bin,
            "dest_png": roundtrip_png
        }),
        None,
    );
    assert_eq!(dec["isError"], false);
    assert_eq!(dec["structuredContent"]["width"], 36);
    assert_eq!(dec["structuredContent"]["height"], 36);
    let out_bytes = fs::read(&roundtrip_png).unwrap();
    let reader = png::Decoder::new(Cursor::new(&out_bytes))
        .read_info()
        .expect("decoded png");
    assert_eq!((reader.info().width, reader.info().height), (36, 36));

    // 7. Validate & submit openFPGA Library issue with confirmation gate
    let val = tool_call(
        10,
        "pocket_openfpga_validate_submission",
        json!({
            "repository": "https://github.com/dev/openfpga-scaffold",
            "title": "ScaffoldCore"
        }),
        None,
    );
    assert_eq!(val["isError"], false);
    assert_eq!(
        val["structuredContent"]["issue_title"],
        "[New Core]: ScaffoldCore"
    );

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_ref = Arc::clone(&calls);
    let callbacks = McpCallbacks {
        submit_openfpga_core: Some(Box::new(move |draft| {
            calls_ref.fetch_add(1, Ordering::SeqCst);
            Ok(json!({
                "issue_number": 777,
                "html_url": "https://github.com/openfpga-library/analogue-pocket/issues/777",
                "title": format!("[New Core]: {}", draft.title),
                "submitted_as": "oauth-dev"
            }))
        })),
        ..McpCallbacks::default()
    };

    let refused = tool_call(
        11,
        "pocket_openfpga_submit",
        json!({
            "repository": "dev/openfpga-scaffold",
            "title": "ScaffoldCore",
            "confirm": false
        }),
        Some(&callbacks),
    );
    assert_eq!(refused["isError"], true);
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let submitted = tool_call(
        12,
        "pocket_openfpga_submit",
        json!({
            "repository": "dev/openfpga-scaffold",
            "title": "ScaffoldCore",
            "confirm": true
        }),
        Some(&callbacks),
    );
    assert_eq!(submitted["isError"], false);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(submitted["structuredContent"]["issue_number"], 777);
    assert_eq!(submitted["structuredContent"]["submitted_as"], "oauth-dev");
}

#[test]
fn mcp_package_open_and_edit_save_roundtrip_ecosystem_and_variants() {
    let dir = ScratchDir::new("apdt-mcp-eco");
    let raw_rbf = dir.path().join("core.rbf");
    fs::write(&raw_rbf, [0x01u8, 0xA0, 0x55, 0x12]).unwrap();

    let scaffold_zip = dir.path().join("dev.EcoCore_0.1.0.zip");
    let scaffold_res = tool_call(
        1,
        "pocket_package_scaffold",
        json!({
            "spec": {
                "author": "dev",
                "shortname": "EcoCore",
                "version": "0.1.0",
                "date_release": "2026-12-01",
                "description": "Ecosystem test core",
                "url": "https://github.com/dev/openfpga-ecocore",
                "platform_id": "testplat",
                "platform_name": "Test Platform",
                "platform_category": "Console",
                "platform_manufacturer": "TestLabs",
                "platform_year": 1995,
                "rbf_path": raw_rbf
            },
            "dest": scaffold_zip
        }),
        None,
    );
    assert_eq!(scaffold_res["isError"], false);

    // Initial open: variants_json present, updaters empty, instance_packager_json null, signals false
    let initial = tool_call(
        2,
        "pocket_package_open",
        json!({
            "source": { "kind": "zip", "path": scaffold_zip },
            "include_previews": false
        }),
        None,
    );
    assert_eq!(initial["isError"], false);
    let init_doc = &initial["structuredContent"];
    assert!(
        init_doc["variants_json"]
            .as_str()
            .is_some_and(|s| s.contains("APF_VER_1"))
    );
    assert_eq!(init_doc["updaters"]["license_filename"], "");
    assert_eq!(init_doc["updaters"]["previous"], json!([]));
    assert_eq!(init_doc["updaters"]["plugins"], json!([]));
    assert_eq!(init_doc["updaters"]["declare_ai"], json!([]));
    assert!(init_doc["instance_packager_json"].is_null());
    assert_eq!(
        init_doc["ecosystem"],
        json!({
            "has_updaters_json": false,
            "has_instance_packager": false,
            "has_data_slot_md5": false,
            "has_alternate_filenames": false,
            "has_jotego_analogizer": false,
            "has_standard_analogizer": false,
            "has_display_modes": false,
            "has_alternatives_folder": false,
            "has_tau_compat": false
        })
    );

    // Patch variants_json, updaters, instance_packager_json, and ecosystem-signaling data/video JSONs
    let edited_zip = dir.path().join("dev.EcoCore_0.2.0.zip");
    let variants_str = serde_json::to_string_pretty(&json!({
        "variants": {
            "magic": "APF_VER_1",
            "variant_list": [{ "name": "Revision A", "id": 1 }]
        }
    }))
    .unwrap();
    let packager_str = serde_json::to_string_pretty(&json!({
        "output": "Assets/testplat/dev.EcoCore",
        "platform_id": "testplat",
        "data_slots": [{ "id": 0, "filename": "*.bin", "sort": "single", "required": true }]
    }))
    .unwrap();
    let data_str = serde_json::to_string_pretty(&json!({
        "data": {
            "magic": "APF_VER_1",
            "data_slots": [
                {
                    "name": "Main ROM",
                    "id": 0,
                    "filename": "rom.bin",
                    "md5": "0123456789abcdef0123456789abcdef",
                    "alternate_filenames": ["rom_alt.bin"],
                    "extensions": ["bin"],
                    "required": false
                },
                {
                    "name": "Jotego Analogizer",
                    "id": 1,
                    "filename": "crtcfg.bin",
                    "extensions": ["bin"],
                    "required": false
                },
                {
                    "name": "Analogizer",
                    "id": 2,
                    "filename": "analogizer.bin",
                    "extensions": ["bin"],
                    "required": false
                }
            ]
        }
    }))
    .unwrap();
    let video_str = serde_json::to_string_pretty(&json!({
        "video": {
            "magic": "APF_VER_1",
            "scaler_modes": [{ "width": 160, "height": 144, "aspect_w": 10, "aspect_h": 9, "rotation": 0, "mirror": 0 }],
            "display_modes": [{ "id": 1, "name": "CRT Mask" }]
        }
    }))
    .unwrap();

    let saved = tool_call(
        3,
        "pocket_package_edit_save",
        json!({
            "source": { "kind": "zip", "path": scaffold_zip },
            "edits": {
                "version": "0.2.0",
                "variants_json": variants_str,
                "updaters": {
                    "license_filename": "coinop.key",
                    "previous": [
                        { "author": "olddev", "shortname": "OldEco", "platform_id": "testplat" }
                    ],
                    "plugins": ["jotego-analogizer-config"],
                    "declare_ai": ["Claude"]
                },
                "instance_packager_json": packager_str,
                "data_json": data_str,
                "video_json": video_str
            },
            "dest_zip": edited_zip
        }),
        None,
    );
    assert_eq!(saved["isError"], false);
    assert_eq!(saved["structuredContent"]["lint"]["errors"], 0);

    // Reopen edited zip via MCP and verify round-trip of all new fields + signals
    let reopened = tool_call(
        4,
        "pocket_package_open",
        json!({
            "source": { "kind": "zip", "path": edited_zip },
            "include_previews": false
        }),
        None,
    );
    assert_eq!(reopened["isError"], false);
    let redoc = &reopened["structuredContent"];
    let parsed_variants: Value =
        serde_json::from_str(redoc["variants_json"].as_str().unwrap()).unwrap();
    assert_eq!(
        parsed_variants["variants"]["variant_list"][0]["name"],
        "Revision A"
    );
    assert_eq!(redoc["updaters"]["license_filename"], "coinop.key");
    assert_eq!(
        redoc["updaters"]["previous"],
        json!([{ "author": "olddev", "shortname": "OldEco", "platform_id": "testplat" }])
    );
    assert_eq!(
        redoc["updaters"]["plugins"],
        json!(["jotego-analogizer-config"])
    );
    assert_eq!(redoc["updaters"]["declare_ai"], json!(["Claude"]));
    let parsed_packager: Value =
        serde_json::from_str(redoc["instance_packager_json"].as_str().unwrap()).unwrap();
    assert_eq!(parsed_packager["output"], "Assets/testplat/dev.EcoCore");
    assert_eq!(
        redoc["ecosystem"],
        json!({
            "has_updaters_json": true,
            "has_instance_packager": true,
            "has_data_slot_md5": true,
            "has_alternate_filenames": true,
            "has_jotego_analogizer": true,
            "has_standard_analogizer": true,
            "has_display_modes": true,
            "has_alternatives_folder": false,
            "has_tau_compat": false
        })
    );

    // Verify _alternatives/ and tau-compat.json are also surfaced via MCP pocket_package_open
    let augmented_zip = dir.path().join("dev.EcoCore_0.2.0_aug.zip");
    {
        use std::io::{Read, Write};
        let mut src_zip = zip::ZipArchive::new(fs::File::open(&edited_zip).unwrap()).unwrap();
        let mut dst_zip = zip::ZipWriter::new(fs::File::create(&augmented_zip).unwrap());
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for i in 0..src_zip.len() {
            let mut e = src_zip.by_index(i).unwrap();
            let mut buf = Vec::new();
            e.read_to_end(&mut buf).unwrap();
            dst_zip.start_file(e.name(), opts).unwrap();
            dst_zip.write_all(&buf).unwrap();
        }
        dst_zip
            .start_file("Assets/testplat/_alternatives/Set/rom.bin", opts)
            .unwrap();
        dst_zip.write_all(&[0x01, 0x02]).unwrap();
        dst_zip
            .start_file("Cores/dev.EcoCore/tau-compat.json", opts)
            .unwrap();
        dst_zip.write_all(br#"{"schema":1}"#).unwrap();
        dst_zip.finish().unwrap();
    }
    let aug_opened = tool_call(
        5,
        "pocket_package_open",
        json!({
            "source": { "kind": "zip", "path": augmented_zip },
            "include_previews": false
        }),
        None,
    );
    assert_eq!(aug_opened["isError"], false);
    assert_eq!(
        aug_opened["structuredContent"]["ecosystem"]["has_alternatives_folder"],
        true
    );
    assert_eq!(
        aug_opened["structuredContent"]["ecosystem"]["has_tau_compat"],
        true
    );

    // Clear updaters & instance_packager_json via MCP patch (empty string clears instance-packager.json)
    let cleared_zip = dir.path().join("dev.EcoCore_0.3.0.zip");
    let cleared_save = tool_call(
        6,
        "pocket_package_edit_save",
        json!({
            "source": { "kind": "zip", "path": augmented_zip },
            "edits": {
                "version": "0.3.0",
                "updaters": {
                    "license_filename": "",
                    "previous": [],
                    "plugins": [],
                    "declare_ai": []
                },
                "instance_packager_json": ""
            },
            "dest_zip": cleared_zip
        }),
        None,
    );
    assert_eq!(cleared_save["isError"], false);

    let cleared_open = tool_call(
        7,
        "pocket_package_open",
        json!({
            "source": { "kind": "zip", "path": cleared_zip },
            "include_previews": false
        }),
        None,
    );
    assert_eq!(cleared_open["isError"], false);
    let cdoc = &cleared_open["structuredContent"];
    assert!(cdoc["instance_packager_json"].is_null());
    assert_eq!(cdoc["updaters"]["license_filename"], "");
    assert_eq!(cdoc["updaters"]["previous"], json!([]));
    assert_eq!(cdoc["updaters"]["plugins"], json!([]));
    assert_eq!(cdoc["updaters"]["declare_ai"], json!([]));
    assert_eq!(cdoc["ecosystem"]["has_updaters_json"], false);
    assert_eq!(cdoc["ecosystem"]["has_instance_packager"], false);
    assert!(
        cdoc["variants_json"]
            .as_str()
            .is_some_and(|s| s.contains("Revision A"))
    );
}

#[test]
fn skill_kb_seeding_overview_search_read_frontmatter_and_index() {
    let dir = ScratchDir::new("apdt-skill-kb");
    let root = dir.path();

    // 1. Seed into clean temp dir + idempotency
    let meta1 = skill_kb::ensure_seeded(root).expect("ensure_seeded");
    assert_eq!(meta1.source, "seed");
    assert_eq!(meta1.commit_sha, "bundled-seed");
    assert!(root.join("SKILL.md").is_file());
    assert!(root.join(".apdt-sync.json").is_file());
    let meta2 = skill_kb::ensure_seeded(root).expect("ensure_seeded idempotent");
    assert_eq!(meta2.commit_sha, "bundled-seed");

    // 2. Overview
    let ov = skill_kb::overview(root).expect("skill overview");
    assert!(
        ov.total_docs > 5,
        "expected seeded docs, got {}",
        ov.total_docs
    );
    assert!(
        ov.kb_count > 5,
        "expected seeded KB entries, got {}",
        ov.kb_count
    );
    assert!(!ov.status_counts.is_empty());
    assert_eq!(ov.docs[0].path, "SKILL.md");
    assert_eq!(ov.docs[0].kind, "skill");

    // 3. read_file for SKILL.md, INDEX.md, KB-079 + path traversal rejection
    let (skill_rel, skill_md) = skill_kb::read_file(root, "SKILL.md").expect("read SKILL.md");
    assert_eq!(skill_rel, "SKILL.md");
    assert!(!skill_md.trim().is_empty());

    let (index_rel, index_md) = skill_kb::read_file(root, "INDEX.md").expect("read INDEX.md");
    assert_eq!(index_rel, "references/knowledge-base/INDEX.md");
    assert!(index_md.contains("KB-"));

    let (kb79_rel, kb79_md) = skill_kb::read_file(root, "KB-079").expect("read KB-079");
    assert!(kb79_rel.starts_with("references/knowledge-base/entries/KB-079-"));
    assert!(kb79_md.contains("id: KB-079"));

    for bad in [
        "",
        "../etc/passwd",
        "/etc/passwd",
        ".apdt-sync.json",
        "KB-99999",
    ] {
        let err = skill_kb::read_file(root, bad).expect_err("unsafe or missing target must fail");
        assert_eq!(err.code(), ErrorCode::InvalidPathReference);
    }

    // 4. search with query and status filters
    let all_hits = skill_kb::search(root, "KB-079", Some("all"), 10).expect("search KB-079");
    assert!(
        all_hits.iter().any(|h| h.id.as_deref() == Some("KB-079")),
        "expected KB-079 in search hits: {all_hits:?}"
    );
    let hw_hits = skill_kb::search(root, "interact", Some("hardware-validated"), 10)
        .expect("filtered search");
    assert!(!hw_hits.is_empty());
    assert!(
        hw_hits
            .iter()
            .all(|h| h.status.as_deref() == Some("hardware-validated"))
    );

    // 5. parse_frontmatter (inline list, YAML bullet list, and invalid cases)
    let fm_inline = skill_kb::parse_frontmatter(
        "---\nid: \"KB-500\"\ntitle: 'Inline Tags Test'\nstatus: source-verified\nconfidence: high\nfirst_seen: 2026-10-01\nlast_verified: 2026-11-01\ntags: [sdram, \"bridge\"]\napplies_to: Pocket OS 2.x\n---\n\n## Claim\nBody\n",
        "references/knowledge-base/entries/KB-500-inline.md",
    )
    .expect("parse inline frontmatter");
    assert_eq!(fm_inline.id, "KB-500");
    assert_eq!(fm_inline.title, "Inline Tags Test");
    assert_eq!(fm_inline.status, "source-verified");
    assert_eq!(fm_inline.confidence, "high");
    assert_eq!(fm_inline.tags, vec!["sdram", "bridge"]);
    assert_eq!(fm_inline.applies_to, "Pocket OS 2.x");

    let fm_bullets = skill_kb::parse_frontmatter(
        "---\nid: KB-501\ntitle: Bullet Tags\ntags:\n  - audio\n  - flac\n---\n",
        "references/knowledge-base/entries/KB-501-bullets.md",
    )
    .expect("parse bullet frontmatter");
    assert_eq!(fm_bullets.tags, vec!["audio", "flac"]);

    assert!(skill_kb::parse_frontmatter("# No frontmatter", "foo.md").is_none());
    assert!(skill_kb::parse_frontmatter("---\nstatus: docs-verified\n---\n", "foo.md").is_none());

    // 6. regenerate_index_markdown trust ordering & pipe escaping
    let regenerated = skill_kb::regenerate_index_markdown(&[
        KbEntrySummary {
            id: "KB-020".into(),
            path: "references/knowledge-base/entries/KB-020-community.md".into(),
            title: "Community | note".into(),
            status: "community-reported".into(),
            confidence: "low".into(),
            last_verified: "2026-11-01".into(),
            tags: vec!["misc".into()],
            ..Default::default()
        },
        KbEntrySummary {
            id: "KB-010".into(),
            path: "references/knowledge-base/entries/KB-010-hw.md".into(),
            title: "Hardware ten".into(),
            status: "hardware-validated".into(),
            confidence: "high".into(),
            last_verified: "2026-11-02".into(),
            tags: vec!["hw".into()],
            ..Default::default()
        },
        KbEntrySummary {
            id: "KB-002".into(),
            path: "references/knowledge-base/entries/KB-002-hw.md".into(),
            title: "Hardware two".into(),
            status: "hardware-validated".into(),
            confidence: "high".into(),
            last_verified: "2026-11-03".into(),
            tags: vec!["hw".into()],
            ..Default::default()
        },
        KbEntrySummary {
            id: "KB-030".into(),
            path: "references/knowledge-base/entries/KB-030-refuted.md".into(),
            title: "Refuted claim".into(),
            status: "refuted".into(),
            confidence: "high".into(),
            last_verified: "2026-11-04".into(),
            tags: vec!["old".into()],
            ..Default::default()
        },
    ]);
    let pos_kb002 = regenerated.find("KB-002").unwrap();
    let pos_kb010 = regenerated.find("KB-010").unwrap();
    let pos_kb020 = regenerated.find("KB-020").unwrap();
    let pos_kb030 = regenerated.find("KB-030").unwrap();
    assert!(pos_kb002 < pos_kb010, "numeric ID ordering failed");
    assert!(pos_kb010 < pos_kb020, "trust ordering failed");
    assert!(pos_kb020 < pos_kb030, "refuted should sort last");
    assert!(regenerated.contains("Community \\| note"));
}

#[test]
fn skill_kb_learnings_preview_render_evidence_append_and_mcp_tools() {
    let dir = ScratchDir::new("apdt-skill-learn");
    let root = dir.path();
    skill_kb::ensure_seeded(root).expect("seed");

    // Validation errors on save_learning
    assert_eq!(
        skill_kb::save_learning(
            root,
            LearningDraft {
                kind: LearningKind::NewEntry,
                title: "Missing evidence".into(),
                claim: "Some claim".into(),
                evidence: "   ".into(),
                ..Default::default()
            }
        )
        .expect_err("empty evidence must fail")
        .code(),
        ErrorCode::InvalidPathReference
    );
    assert_eq!(
        skill_kb::save_learning(
            root,
            LearningDraft {
                kind: LearningKind::NewEntry,
                title: "".into(),
                claim: "Claim".into(),
                evidence: "Observed".into(),
                ..Default::default()
            }
        )
        .expect_err("empty title must fail")
        .code(),
        ErrorCode::InvalidPathReference
    );
    assert_eq!(
        skill_kb::save_learning(
            root,
            LearningDraft {
                kind: LearningKind::EvidenceUpdate,
                target_kb_id: None,
                evidence: "Observed".into(),
                ..Default::default()
            }
        )
        .expect_err("missing target_kb_id must fail")
        .code(),
        ErrorCode::InvalidPathReference
    );

    // render_evidence_append preserves original ## Claim verbatim
    let original_md = "\
---
id: KB-123
title: Test claim
status: community-reported
confidence: low
first_seen: 2026-01-01
last_verified: 2026-01-01
tags: [bridge]
applies_to: Pocket OS 2.x
sources:
  - initial report
---

## Claim

Original claim line must remain completely untouched.

## Evidence

Initial community observation.

## How to validate on hardware

Run test on Pocket.
";
    let appended = skill_kb::render_evidence_append(
        original_md,
        &LearningDraft {
            kind: LearningKind::EvidenceUpdate,
            target_kb_id: Some("KB-123".into()),
            status: "hardware-validated".into(),
            confidence: "high".into(),
            evidence: "Confirmed with hardware logic analyzer trace.".into(),
            sources: vec!["first-hand hardware capture (2026-12-01)".into()],
            ..Default::default()
        },
        "2026-12-01",
    )
    .expect("render_evidence_append");
    assert!(appended.contains("## Claim\n\nOriginal claim line must remain completely untouched."));
    assert!(appended.contains("last_verified: 2026-12-01"));
    assert!(appended.contains("status: hardware-validated"));
    assert!(appended.contains("confidence: high"));
    assert!(appended.contains("  - \"first-hand hardware capture (2026-12-01)\""));
    let update_pos = appended.find("### Update (2026-12-01)").unwrap();
    let validate_pos = appended.find("## How to validate on hardware").unwrap();
    assert!(update_pos < validate_pos);
    assert!(appended.contains("Confirmed with hardware logic analyzer trace."));

    assert_eq!(
        skill_kb::render_evidence_append("No frontmatter", &LearningDraft::default(), "2026-12-01")
            .expect_err("missing frontmatter fails")
            .code(),
        ErrorCode::InvalidPathReference
    );

    // Save + list + load + preview + delete
    let saved_new = skill_kb::save_learning(
        root,
        LearningDraft {
            kind: LearningKind::NewEntry,
            title: "Save flush waits for APF idle".into(),
            status: "docs-verified".into(),
            confidence: "medium".into(),
            tags: vec!["saves".into(), "bridge".into()],
            applies_to: "Analogue Pocket 2.x".into(),
            claim: "Cores must flush SRAM before Bridge closes the save slot.".into(),
            evidence: "Documented in APF data slot lifecycle.".into(),
            how_to_validate: "Save in-game and immediately open Pocket menu.".into(),
            sources: vec!["APF docs".into()],
            ..Default::default()
        },
    )
    .expect("save new learning");
    let listed = skill_kb::list_learnings(root).expect("list_learnings");
    assert_eq!(listed.len(), 1);
    let loaded = skill_kb::load_learning(root, &saved_new.id).expect("load_learning");
    assert_eq!(loaded.title, "Save flush waits for APF idle");

    let (preview_rel, preview_md) =
        skill_kb::preview_learning_markdown(root, &loaded).expect("preview new entry");
    assert!(preview_rel.starts_with("references/knowledge-base/entries/KB-"));
    assert!(
        preview_md
            .contains("## Claim\n\nCores must flush SRAM before Bridge closes the save slot.")
    );
    assert!(preview_md.contains("## Evidence\n\nDocumented in APF data slot lifecycle."));

    skill_kb::delete_learning(root, &saved_new.id).expect("delete_learning");
    assert!(skill_kb::list_learnings(root).unwrap().is_empty());

    // End-to-end pocket_skill_list / status / sync / search / read / learn / queue / validate / remove / submit_pr
    let sync_calls = Arc::new(AtomicUsize::new(0));
    let sync_calls_ref = Arc::clone(&sync_calls);
    let pr_calls = Arc::new(AtomicUsize::new(0));
    let pr_calls_ref = Arc::clone(&pr_calls);
    let callbacks = McpCallbacks {
        submit_openfpga_core: None,
        sync_skill: Some(Box::new(move |force, check_only| {
            sync_calls_ref.fetch_add(1, Ordering::SeqCst);
            Ok(json!({
                "updated": !check_only,
                "check_only": check_only,
                "force": force,
                "up_to_date": false,
                "local_commit_sha": "bundled-seed",
                "upstream_commit_sha": "abcdef1234567890",
            }))
        })),
        submit_skill_pr: Some(Box::new(move |id| {
            pr_calls_ref.fetch_add(1, Ordering::SeqCst);
            Ok(json!({
                "pr_number": 99,
                "html_url": "https://github.com/alfatreze/analogue-pocket-dev-skill/pull/99",
                "branch": format!("learn/{id}"),
                "kb_id": "KB-999",
            }))
        })),
        skill_root: Some(root.to_path_buf()),
    };

    // pocket_skill_list & pocket_skill_status
    let list_res = tool_call(
        10,
        "pocket_skill_list",
        json!({ "kind": "kb", "limit": 5 }),
        Some(&callbacks),
    );
    assert_eq!(list_res["isError"], false);
    assert!(list_res["structuredContent"]["kb_count"].as_u64().unwrap() > 5);
    assert!(list_res["structuredContent"]["returned"].as_u64().unwrap() <= 5);

    let status_res = tool_call(
        11,
        "pocket_skill_status",
        json!({ "check_upstream": true }),
        Some(&callbacks),
    );
    assert_eq!(status_res["isError"], false);
    assert_eq!(
        status_res["structuredContent"]["sync"]["commit_sha"],
        "bundled-seed"
    );
    assert_eq!(
        status_res["structuredContent"]["upstream_check"]["upstream_commit_sha"],
        "abcdef1234567890"
    );
    assert_eq!(sync_calls.load(Ordering::SeqCst), 1);

    let sync_res = tool_call(
        12,
        "pocket_skill_sync",
        json!({ "force": true, "check_only": false }),
        Some(&callbacks),
    );
    assert_eq!(sync_res["isError"], false);
    assert_eq!(sync_res["structuredContent"]["updated"], true);
    assert_eq!(sync_calls.load(Ordering::SeqCst), 2);

    let search_res = tool_call(
        1,
        "pocket_skill_search",
        json!({ "query": "KB-079", "status": "all", "limit": 5 }),
        Some(&callbacks),
    );
    assert_eq!(search_res["isError"], false);
    assert!(
        search_res["structuredContent"]["hits"]
            .as_array()
            .is_some_and(|xs| xs.iter().any(|x| x["id"] == "KB-079"))
    );
    assert!(
        search_res["structuredContent"]["count"]
            .as_u64()
            .unwrap_or(0)
            >= 1
    );

    let read_res = tool_call(
        2,
        "pocket_skill_read",
        json!({ "target": "KB-079" }),
        Some(&callbacks),
    );
    assert_eq!(read_res["isError"], false);
    let kb79_content = read_res["structuredContent"]["content"]
        .as_str()
        .expect("KB-079 content");
    assert!(kb79_content.contains("id: KB-079"));
    let kb79_meta = skill_kb::parse_frontmatter(kb79_content, "KB-079.md").expect("KB-079 meta");
    let kb79_guard = kb79_meta
        .title
        .split_whitespace()
        .next()
        .unwrap_or("Analogue")
        .to_string();

    // Leak guard rejects public draft containing local path or private-patterns.txt match
    fs::write(root.join(".apdt-private-patterns.txt"), "SecretCoreName\n").unwrap();
    let leak_err = tool_call(
        30,
        "pocket_skill_learn",
        json!({
            "kind": "new_entry",
            "title": "Public note leak check",
            "claim": "Seen in /Users/alice/projects/SecretCoreName during bench test.",
            "evidence": "Observed once."
        }),
        Some(&callbacks),
    );
    assert_eq!(leak_err["isError"], true);
    assert!(
        leak_err["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Leak guard")
    );

    // local_only draft bypasses public leak guard and stores project_note safely
    let local_note = tool_call(
        31,
        "pocket_skill_learn",
        json!({
            "kind": "new_entry",
            "title": "Local bench reminder",
            "claim": "SecretCoreName SDRAM bank interleaving setup.",
            "evidence": "Run from /Users/alice/bench.",
            "local_only": true,
            "project_note": "Keep in workspace only."
        }),
        Some(&callbacks),
    );
    assert_eq!(local_note["isError"], false);
    let local_id = local_note["structuredContent"]["draft"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(local_note["structuredContent"]["draft"]["local_only"], true);

    // evidence_update requires matching title_contains
    let missing_guard = tool_call(
        32,
        "pocket_skill_learn",
        json!({
            "kind": "evidence_update",
            "target_kb_id": "KB-079",
            "evidence": "Missing title_contains must fail."
        }),
        Some(&callbacks),
    );
    assert_eq!(missing_guard["isError"], true);

    let wrong_guard = tool_call(
        33,
        "pocket_skill_learn",
        json!({
            "kind": "evidence_update",
            "target_kb_id": "KB-079",
            "title_contains": "CompletelyWrongTitleXYZ",
            "evidence": "Wrong guard must fail."
        }),
        Some(&callbacks),
    );
    assert_eq!(wrong_guard["isError"], true);

    let learn_new = tool_call(
        3,
        "pocket_skill_learn",
        json!({
            "kind": "new_entry",
            "title": "MCP captured timing rule",
            "status": "hardware-validated",
            "confidence": "high",
            "tags": ["sdram", "mcp"],
            "applies_to": "Cyclone V Pocket",
            "claim": "PLL phase shift -2.5ns aligns SDRAM clock cleanly.",
            "evidence": "All 12 Quick Check passes on hardware.",
            "how_to_validate": "Run Quick Check profile.",
            "sources": ["hardware test 2026-12-01"]
        }),
        Some(&callbacks),
    );
    assert_eq!(learn_new["isError"], false);
    let new_id = learn_new["structuredContent"]["draft"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        learn_new["structuredContent"]["draft"]["created_by"],
        "mcp-agent"
    );
    assert!(
        learn_new["structuredContent"]["target_path"]
            .as_str()
            .is_some_and(|p| p.starts_with("references/knowledge-base/entries/KB-"))
    );
    assert!(
        learn_new["structuredContent"]["markdown_preview"]
            .as_str()
            .is_some_and(|m| m.contains("PLL phase shift -2.5ns"))
    );

    let learn_upd = tool_call(
        4,
        "pocket_skill_learn",
        json!({
            "kind": "evidence_update",
            "target_kb_id": "KB-079",
            "title_contains": kb79_guard,
            "status": "hardware-validated",
            "confidence": "high",
            "evidence": "Re-verified on Pocket OS 2.4.",
            "sources": ["Pocket OS 2.4 test"]
        }),
        Some(&callbacks),
    );
    assert_eq!(learn_upd["isError"], false);
    let upd_md = learn_upd["structuredContent"]["markdown_preview"]
        .as_str()
        .expect("updated markdown preview");
    assert!(upd_md.contains("## Claim"));
    assert!(upd_md.contains("Re-verified on Pocket OS 2.4."));
    assert_eq!(skill_kb::list_learnings(root).unwrap().len(), 3);

    // Queue list & validate (with claim immutability warning on inline evidence_update)
    let q_list = tool_call(
        34,
        "pocket_skill_queue_list",
        json!({ "filter": "all", "include_preview": true }),
        Some(&callbacks),
    );
    assert_eq!(q_list["isError"], false);
    assert_eq!(q_list["structuredContent"]["count"], 3);

    let val_inline = tool_call(
        35,
        "pocket_skill_validate",
        json!({
            "kind": "evidence_update",
            "target_kb_id": "KB-079",
            "title_contains": kb79_guard,
            "claim": "Attempted overwrite of immutable claim",
            "evidence": "Confirmed on hardware."
        }),
        Some(&callbacks),
    );
    assert_eq!(val_inline["isError"], false);
    assert_eq!(val_inline["structuredContent"]["valid"], true);
    assert!(
        val_inline["structuredContent"]["warnings"]
            .as_array()
            .is_some_and(|ws| ws
                .iter()
                .any(|w| w.as_str().unwrap_or("").contains("immutable")))
    );

    // submit_pr refuses local_only, refuses confirm=false, succeeds on valid public draft
    let pr_local_refused = tool_call(
        36,
        "pocket_skill_submit_pr",
        json!({ "id": local_id, "confirm": true }),
        Some(&callbacks),
    );
    assert_eq!(pr_local_refused["isError"], true);

    let pr_confirm_refused = tool_call(
        37,
        "pocket_skill_submit_pr",
        json!({ "id": new_id, "confirm": false }),
        Some(&callbacks),
    );
    assert_eq!(pr_confirm_refused["isError"], true);
    assert_eq!(pr_calls.load(Ordering::SeqCst), 0);

    let pr_ok = tool_call(
        38,
        "pocket_skill_submit_pr",
        json!({ "id": new_id, "confirm": true }),
        Some(&callbacks),
    );
    assert_eq!(pr_ok["isError"], false);
    assert_eq!(pr_ok["structuredContent"]["pr_number"], 99);
    assert_eq!(pr_calls.load(Ordering::SeqCst), 1);

    // queue_remove requires confirm=true
    let rm_refused = tool_call(
        39,
        "pocket_skill_queue_remove",
        json!({ "id": local_id, "confirm": false }),
        Some(&callbacks),
    );
    assert_eq!(rm_refused["isError"], true);

    let rm_ok = tool_call(
        40,
        "pocket_skill_queue_remove",
        json!({ "id": local_id, "confirm": true }),
        Some(&callbacks),
    );
    assert_eq!(rm_ok["isError"], false);
    assert_eq!(rm_ok["structuredContent"]["removed"], true);
    assert_eq!(skill_kb::list_learnings(root).unwrap().len(), 2);
}

#[test]
fn mcp_quartus_report_verify_bitstream_and_card_install_tools() {
    let dir = ScratchDir::new("apdt-mcp-core-loop");
    let q_dir = dir.path().join("quartus");
    let out_files = q_dir.join("output_files");
    fs::create_dir_all(&out_files).unwrap();

    fs::write(
        out_files.join("tau.fit.rpt"),
        "\
; Device ; 5CEBA4F23C8 ;\n\
; Logic utilization (in ALMs) ; 15,800 / 18,480 ( 86 % ) ;\n\
; Total registers ; 19420 ;\n\
; Total block memory bits ; 1,240,000 / 1,802,240 ( 69 % ) ;\n\
; Total RAM Blocks ; 152 / 176 ( 86 % ) ;\n\
; Total MLAB memory bits ; 12,400 ;\n\
; Total DSP Blocks ; 12 / 66 ( 18 % ) ;\n\
; Total PLLs ; 2 / 4 ( 50 % ) ;\n\
; Total pins ; 96 / 224 ( 43 % ) ;\n\
Warning (332174): Ignored filter at tau.sdc(14): *missing_net* could not be matched with a port\n\
Critical Warning (332012): Synopsys Design Constraints File file not found: 'extra.sdc'\n",
    )
    .unwrap();

    fs::write(
        out_files.join("tau.sta.rpt"),
        "\
; Slow 1100mV 85C Model Setup Summary ;\n\
; Clock ; Slack ; End Point TNS ;\n\
; clk_sys ; -0.412 ; -3.200 ;\n\
\n\
; Slow 1100mV 85C Model Hold Summary ;\n\
; Clock ; Slack ; End Point TNS ;\n\
; clk_sys ; 0.215 ; 0.000 ;\n\
\n\
; Slow 1100mV 85C Model Fmax Summary ;\n\
; Fmax ; Restricted Fmax ; Clock Name ;\n\
; 74.20 MHz ; 74.20 MHz ; clk_sys ;\n\
\n\
; Slow 1100mV 0C Model Setup Summary ;\n\
; Clock ; Slack ; End Point TNS ;\n\
; clk_sys ; 0.120 ; 0.000 ;\n\
\n\
; Fast 1100mV 85C Model Setup Summary ;\n\
; Clock ; Slack ; End Point TNS ;\n\
; clk_sys ; 0.910 ; 0.000 ;\n\
\n\
; Fast 1100mV 0C Model Setup Summary ;\n\
; Clock ; Slack ; End Point TNS ;\n\
; clk_sys ; 1.150 ; 0.000 ;\n",
    )
    .unwrap();

    let qr = tool_call(1, "pocket_quartus_report", json!({ "dir": q_dir }), None);
    assert_eq!(qr["isError"], false);
    let qsc = &qr["structuredContent"];
    assert_eq!(qsc["resources"]["pocket_device_match"], true);
    assert_eq!(qsc["resources"]["alms_used"], 15_800);
    assert_eq!(qsc["resources"]["m10k_used"], 152);
    assert_eq!(qsc["resources"]["mlab_bits_used"], 12_400);
    assert_eq!(qsc["timing"]["corners_found"], 4);
    assert_eq!(qsc["timing"]["timing_met"], false);
    assert!((qsc["timing"]["worst_setup_slack_ns"].as_f64().unwrap() + 0.412).abs() < 1e-6);
    assert!(!qsc["budget_warnings"].as_array().unwrap().is_empty());
    assert!(!qsc["sdc_warnings"].as_array().unwrap().is_empty());
    assert!(!qsc["critical_warnings"].as_array().unwrap().is_empty());

    // Build a package, install it onto a card with SHA-256 verification + cache clear, then verify bitstream
    let raw_rbf = dir.path().join("core.rbf");
    fs::write(&raw_rbf, [0x12u8, 0x34, 0x56, 0x78, 0x9A]).unwrap();
    let pkg_zip = dir.path().join("dev.CoreLoop_1.0.0.zip");
    let scaf = tool_call(
        2,
        "pocket_package_scaffold",
        json!({
            "spec": {
                "author": "dev",
                "shortname": "CoreLoop",
                "platform_id": "loopplat",
                "version": "1.0.0",
                "date_release": "2026-12-01",
                "rbf_path": raw_rbf
            },
            "dest": pkg_zip
        }),
        None,
    );
    assert_eq!(scaf["isError"], false);

    let card_root = dir.path().join("PocketCard");
    let backup_outside = dir.path().join("Backups");
    fs::create_dir_all(card_root.join("System")).unwrap();
    fs::write(card_root.join("System/cores_cache.bin"), b"stale-cache").unwrap();

    let _card_guard = CARD_TEST_MUTEX.lock().unwrap_or_else(|e| e.into_inner());

    // Plan first to obtain confirmation_token
    let plan_res = tool_call(
        29,
        "pocket_card_install_plan",
        json!({
            "zip_path": pkg_zip,
            "card_root": card_root,
        }),
        None,
    );
    assert_eq!(plan_res["isError"], false);
    let plan_id = plan_res["structuredContent"]["id"]
        .as_str()
        .expect("plan.id")
        .to_string();
    let plan_token = plan_res["structuredContent"]["confirmation_token"]
        .as_str()
        .expect("plan.confirmation_token")
        .to_string();
    assert!(!plan_token.is_empty());
    assert_eq!(plan_token, plan_id);

    // Refuse install without confirm=true
    let inst_refused = tool_call(
        3,
        "pocket_card_install",
        json!({
            "zip_path": pkg_zip,
            "card_root": card_root,
            "confirmation_token": plan_token,
            "confirm": false
        }),
        None,
    );
    assert_eq!(inst_refused["isError"], true);

    // Refuse install when confirmation_token is missing
    let inst_missing_tok = tool_call(
        30,
        "pocket_card_install",
        json!({
            "zip_path": pkg_zip,
            "card_root": card_root,
            "confirm": true
        }),
        None,
    );
    assert_eq!(inst_missing_tok["isError"], true);

    // Refuse install when backup_dir is inside card_root
    let inst_bad_backup = tool_call(
        4,
        "pocket_card_install",
        json!({
            "zip_path": pkg_zip,
            "card_root": card_root,
            "backup_dir": card_root.join("Backups"),
            "confirmation_token": plan_id,
            "confirm": true
        }),
        None,
    );
    assert_eq!(inst_bad_backup["isError"], true);

    // Execute install cleanly with matching confirmation_token
    let inst_ok = tool_call(
        5,
        "pocket_card_install",
        json!({
            "zip_path": pkg_zip,
            "card_root": card_root,
            "backup_dir": backup_outside,
            "confirmation_token": plan_id,
            "confirm": true
        }),
        None,
    );
    assert_eq!(inst_ok["isError"], false);
    assert!(
        inst_ok["structuredContent"]["verified_files"]
            .as_u64()
            .unwrap()
            >= 8
    );
    assert!(!card_root.join("System/cores_cache.bin").exists());
    assert!(
        inst_ok["structuredContent"]["bitstream_sha256s"]["Cores/dev.CoreLoop/bitstream.rbf_r"]
            .is_string()
    );

    // Verify bitstream matches expected bit-reversed SHA-256 of raw .rbf
    let ver_ok = tool_call(
        6,
        "pocket_verify_bitstream",
        json!({
            "source_path": raw_rbf,
            "card_root": card_root,
            "core_id": "dev.CoreLoop"
        }),
        None,
    );
    assert_eq!(ver_ok["isError"], false);
    assert_eq!(ver_ok["structuredContent"]["status"], "match");
    assert_eq!(ver_ok["structuredContent"]["matches"], true);

    // Overwrite target with unreversed raw .rbf -> detect unreversed_raw_on_target
    fs::copy(
        &raw_rbf,
        card_root.join("Cores/dev.CoreLoop/bitstream.rbf_r"),
    )
    .unwrap();
    let ver_unrev = tool_call(
        7,
        "pocket_verify_bitstream",
        json!({
            "source_path": raw_rbf,
            "card_root": card_root,
            "core_id": "dev.CoreLoop"
        }),
        None,
    );
    assert_eq!(
        ver_unrev["structuredContent"]["status"],
        "unreversed_raw_on_target"
    );
    assert_eq!(ver_unrev["structuredContent"]["matches"], false);
}

fn send_http_with_headers(
    port: u16,
    method: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: Option<&str>,
) -> (u16, String, Vec<u8>) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to McpHttpServer");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set read timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .expect("set write timeout");

    let payload = body.unwrap_or("");
    let has_host = extra_headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("host"));
    let mut raw_req = format!("{method} {path} HTTP/1.1\r\n");
    if !has_host {
        raw_req.push_str(&format!("Host: 127.0.0.1:{port}\r\n"));
    }
    raw_req.push_str("Connection: close\r\n");
    for (k, v) in extra_headers {
        raw_req.push_str(&format!("{k}: {v}\r\n"));
    }
    let has_accept = extra_headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("accept"));
    if body.is_some() {
        raw_req.push_str("Content-Type: application/json\r\n");
        if !has_accept {
            raw_req.push_str("Accept: application/json, text/event-stream\r\n");
        }
        raw_req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    raw_req.push_str("\r\n");
    raw_req.push_str(payload);

    stream.write_all(raw_req.as_bytes()).expect("write request");
    stream.flush().expect("flush request");

    let mut resp_bytes = Vec::new();
    stream.read_to_end(&mut resp_bytes).expect("read response");

    let split_pos = resp_bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP header/body separator");
    let head = String::from_utf8_lossy(&resp_bytes[..split_pos]).into_owned();
    let resp_body = resp_bytes[split_pos + 4..].to_vec();
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .expect("HTTP status code");
    (status, head, resp_body)
}

fn send_http(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String, Vec<u8>) {
    send_http_with_headers(port, method, path, &[], body)
}

fn extract_header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|line| {
        let (k, v) = line.split_once(':')?;
        if k.trim().eq_ignore_ascii_case(name) {
            Some(v.trim())
        } else {
            None
        }
    })
}

#[test]
fn mcp_http_server_endpoints_json_rpc_and_lifecycle() {
    let dir = ScratchDir::new("apdt-mcp-http");
    let callbacks = Arc::new(McpCallbacks {
        submit_openfpga_core: None,
        skill_root: Some(dir.path().to_path_buf()),
        ..McpCallbacks::default()
    });
    let server = McpHttpServer::start(
        McpHttpConfig {
            host: "127.0.0.1".into(),
            port: 0,
            auth_token: None,
        },
        Some(callbacks),
    )
    .expect("start McpHttpServer on 127.0.0.1:0");

    let init_snap = server.snapshot();
    assert!(init_snap.running);
    assert!(!init_snap.auth_required);
    assert!(init_snap.auth_token.is_none());
    assert!(init_snap.port > 0);
    assert_eq!(init_snap.request_count, 0);
    assert_eq!(
        init_snap.url,
        format!("http://127.0.0.1:{}/mcp", init_snap.port)
    );
    let port = init_snap.port;

    // 1. Origin & Host security checks
    for bad_origin in [
        "https://evil.example",
        "http://localhost.evil.com",
        "null",
        "http://user@localhost",
    ] {
        let (st_opt, head_opt, _) =
            send_http_with_headers(port, "OPTIONS", "/mcp", &[("Origin", bad_origin)], None);
        assert_eq!(st_opt, 403, "expected 403 on OPTIONS for {bad_origin}");
        assert!(extract_header(&head_opt, "Access-Control-Allow-Origin").is_none());

        let (st_post, head_post, _) = send_http_with_headers(
            port,
            "POST",
            "/mcp",
            &[("Origin", bad_origin)],
            Some(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
        );
        assert_eq!(st_post, 403, "expected 403 on POST for {bad_origin}");
        assert!(extract_header(&head_post, "Access-Control-Allow-Origin").is_none());
    }

    let (st_host, _, _) = send_http_with_headers(
        port,
        "GET",
        "/health",
        &[("Host", "evil.example:41737")],
        None,
    );
    assert_eq!(st_host, 403);

    // Localhost Origin is allowed and reflected (never `*`)
    let (status, head, body) = send_http_with_headers(
        port,
        "OPTIONS",
        "/mcp",
        &[("Origin", "http://localhost:5173")],
        None,
    );
    assert_eq!(status, 204);
    assert!(body.is_empty());
    assert_eq!(
        extract_header(&head, "Access-Control-Allow-Origin"),
        Some("http://localhost:5173")
    );

    // Missing Origin (local CLI/agent SDK) is allowed without ACAO header
    let (status, head, _) = send_http(port, "OPTIONS", "/mcp", None);
    assert_eq!(status, 204);
    assert!(extract_header(&head, "Access-Control-Allow-Origin").is_none());

    // 2. GET /health
    let (status, _, body) = send_http(port, "GET", "/health", None);
    assert_eq!(status, 200);
    let health: Value = serde_json::from_slice(&body).expect("health json");
    assert_eq!(health["status"], "ok");
    assert_eq!(health["protocolVersion"], PROTOCOL_VERSION);
    assert_eq!(health["originPolicy"], "localhost-only");
    assert_eq!(health["authRequired"], false);
    assert_eq!(health["tools"], 45);
    assert_eq!(health["resources"], 5);
    assert_eq!(health["resourceTemplates"], 2);
    assert_eq!(health["prompts"], 5);
    assert_eq!(health["url"], init_snap.url);

    // 3. GET /skill/SKILL.md
    let (status, head, body) = send_http(port, "GET", "/skill/SKILL.md", None);
    assert_eq!(status, 200);
    assert!(head.contains("text/markdown"));
    assert!(!String::from_utf8_lossy(&body).trim().is_empty());

    // 4. GET /skill/index
    let (status, _, body) = send_http(port, "GET", "/skill/index", None);
    assert_eq!(status, 200);
    let idx: Value = serde_json::from_slice(&body).expect("skill index json");
    assert!(idx["overview"]["kb_count"].as_u64().unwrap_or(0) > 5);

    // 5. GET /skill/files/KB-079
    let (status, head, body) = send_http(port, "GET", "/skill/files/KB-079", None);
    assert_eq!(status, 200);
    assert!(head.contains("text/markdown"));
    assert!(String::from_utf8_lossy(&body).contains("id: KB-079"));

    // 6. POST /mcp initialize (2025-03-26) -> unique Mcp-Session-Id per session
    let init_req = serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": { "protocolVersion": "2025-03-26" }
    }))
    .unwrap();
    let (status, head1, body1) = send_http(port, "POST", "/mcp", Some(&init_req));
    assert_eq!(status, 200);
    let sid1 = extract_header(&head1, "Mcp-Session-Id")
        .expect("Mcp-Session-Id header")
        .to_string();
    assert!(sid1.starts_with("apdt-") && sid1 != "apdt-local");
    assert_eq!(
        extract_header(&head1, "MCP-Protocol-Version"),
        Some("2025-03-26")
    );
    let init_resp1: Value = serde_json::from_slice(&body1).expect("initialize json");
    assert_eq!(init_resp1["result"]["protocolVersion"], "2025-03-26");

    let (status, head2, _) = send_http(port, "POST", "/mcp", Some(&init_req));
    assert_eq!(status, 200);
    let sid2 = extract_header(&head2, "Mcp-Session-Id")
        .expect("second Mcp-Session-Id")
        .to_string();
    assert_ne!(sid1, sid2, "each initialize must mint a unique session id");

    // DELETE /mcp terminates sid2
    let (del_status, _, _) =
        send_http_with_headers(port, "DELETE", "/mcp", &[("Mcp-Session-Id", &sid2)], None);
    assert_eq!(del_status, 204);
    let (after_del, _, _) = send_http_with_headers(
        port,
        "POST",
        "/mcp",
        &[("Mcp-Session-Id", &sid2)],
        Some(r#"{"jsonrpc":"2.0","id":9,"method":"ping"}"#),
    );
    assert_eq!(after_del, 404);

    // 7. POST /mcp tools/list using sid1
    let list_req = serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list"
    }))
    .unwrap();
    let (status, head_list, body) = send_http_with_headers(
        port,
        "POST",
        "/mcp",
        &[("Mcp-Session-Id", &sid1)],
        Some(&list_req),
    );
    assert_eq!(status, 200);
    assert_eq!(
        extract_header(&head_list, "Mcp-Session-Id"),
        Some(sid1.as_str())
    );
    let list_resp: Value = serde_json::from_slice(&body).expect("tools/list json");
    assert_eq!(list_resp["result"]["tools"].as_array().unwrap().len(), 45);

    // 8. POST /mcp tools/call pocket_skill_search
    let call_req = serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "pocket_skill_search",
            "arguments": { "query": "KB-079", "status": "all", "limit": 5 }
        }
    }))
    .unwrap();
    let (status, _, body) = send_http(port, "POST", "/mcp", Some(&call_req));
    assert_eq!(status, 200);
    let call_resp: Value = serde_json::from_slice(&body).expect("tools/call json");
    assert_eq!(call_resp["result"]["isError"], false);
    assert!(
        call_resp["result"]["structuredContent"]["hits"]
            .as_array()
            .is_some_and(|xs| xs.iter().any(|x| x["id"] == "KB-079"))
    );

    // 9. POST /mcp notification -> 202 Accepted
    let notif_req = serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    }))
    .unwrap();
    let (status, _, body) = send_http(port, "POST", "/mcp", Some(&notif_req));
    assert_eq!(status, 202);
    assert!(body.is_empty());

    // 10. Verify snapshot request_count and recent_requests
    let snap = server.snapshot();
    assert!(snap.running);
    assert_eq!(snap.request_count, 5);
    assert_eq!(snap.recent_requests.len(), 5);
    assert_eq!(snap.recent_requests[0].method, "notifications/initialized");
    assert_eq!(snap.recent_requests[0].detail, "notification");
    assert!(snap.recent_requests[0].ok);
    assert_eq!(snap.recent_requests[1].method, "tools/call");
    assert_eq!(
        snap.recent_requests[1].tool_name.as_deref(),
        Some("pocket_skill_search")
    );
    assert!(snap.recent_requests[1].ok);
    assert_eq!(snap.recent_requests[2].method, "tools/list");
    assert_eq!(snap.recent_requests[3].method, "initialize");

    // 11. Clean shutdown
    server.stop();
    assert!(
        TcpStream::connect(("127.0.0.1", port)).is_err(),
        "stopped server should not accept new connections"
    );
}

fn assert_no_disallowed_schema_constructs(val: &Value, path: &str) {
    match val {
        Value::Object(map) => {
            assert!(
                !map.contains_key("oneOf"),
                "disallowed 'oneOf' keyword in schema at {path}"
            );
            assert!(
                !map.contains_key("const"),
                "disallowed 'const' keyword in schema at {path}"
            );
            if let Some(ty) = map.get("type") {
                assert!(
                    !ty.is_array(),
                    "disallowed array JSON-Schema type {ty} at {path}"
                );
            }
            for (k, v) in map {
                assert_no_disallowed_schema_constructs(v, &format!("{path}.{k}"));
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                assert_no_disallowed_schema_constructs(item, &format!("{path}[{i}]"));
            }
        }
        _ => {}
    }
}

#[test]
fn mcp_tool_schemas_are_flat_and_typed_for_all_sdk_clients() {
    let tools = mcp::list_tools();
    assert_eq!(tools.len(), 45);
    for tool in &tools {
        let name = tool["name"].as_str().unwrap_or("<unnamed>");
        assert_no_disallowed_schema_constructs(&tool["inputSchema"], name);
    }
    let edit_tool = tools
        .iter()
        .find(|t| t["name"] == "pocket_package_edit_save")
        .expect("pocket_package_edit_save present");
    let edits_props = &edit_tool["inputSchema"]["properties"]["edits"]["properties"];
    assert_eq!(edits_props["platform_year"]["type"], "integer");
    assert_eq!(edits_props["clear_platform_year"]["type"], "boolean");

    let card_inst = tools
        .iter()
        .find(|t| t["name"] == "pocket_card_install")
        .expect("pocket_card_install present");
    let req = card_inst["inputSchema"]["required"].as_array().unwrap();
    assert!(req.iter().any(|v| v == "confirmation_token"));
    assert!(req.iter().any(|v| v == "confirm"));
}

#[test]
fn mcp_protocol_2024_omits_structured_content_and_enforces_rpc_errors() {
    let dir = ScratchDir::new("apdt-mcp-proto-errors");
    let callbacks = McpCallbacks {
        skill_root: Some(dir.path().to_path_buf()),
        ..McpCallbacks::default()
    };

    // Response frame (no method, has result/error) must be silently ignored
    assert!(
        mcp::handle_message_with_protocol(
            &json!({ "jsonrpc": "2.0", "id": 1, "result": {} }),
            Some(&callbacks),
            Some("2025-06-18"),
        )
        .is_none()
    );

    // Malformed request without jsonrpc:"2.0" -> -32600
    let bad_req = mcp::handle_message_with_protocol(
        &json!({ "id": 2, "method": "ping" }),
        Some(&callbacks),
        None,
    )
    .expect("error frame");
    assert_eq!(bad_req["error"]["code"], -32600);

    // Unknown tool -> JSON-RPC -32602
    let bad_tool = mcp::handle_message_with_protocol(
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "pocket_nonexistent_tool", "arguments": {} }
        }),
        Some(&callbacks),
        Some("2025-06-18"),
    )
    .expect("error frame");
    assert_eq!(bad_tool["error"]["code"], -32602);

    // Missing resource -> JSON-RPC -32002
    let bad_res = mcp::handle_message_with_protocol(
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "resources/read",
            "params": { "uri": "apdt://specs/does-not-exist" }
        }),
        Some(&callbacks),
        Some("2025-06-18"),
    )
    .expect("error frame");
    assert_eq!(bad_res["error"]["code"], -32002);

    // 2025-06-18 includes object structuredContent; 2024-11-05 omits structuredContent
    let call_msg = json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/call",
        "params": {
            "name": "pocket_skill_search",
            "arguments": { "query": "KB-079", "limit": 3 }
        }
    });
    let r2025 =
        mcp::handle_message_with_protocol(&call_msg, Some(&callbacks), Some("2025-06-18")).unwrap();
    assert!(r2025["result"]["structuredContent"].is_object());
    let r2024 =
        mcp::handle_message_with_protocol(&call_msg, Some(&callbacks), Some("2024-11-05")).unwrap();
    assert!(r2024["result"].get("structuredContent").is_none());

    // completion/complete suggests skill files & KB IDs
    let comp = mcp::handle_message_with_protocol(
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "completion/complete",
            "params": {
                "ref": { "type": "ref/resource", "uri": "apdt://skill/analogue-pocket-dev/{+path}" },
                "argument": { "name": "path", "value": "references/" }
            }
        }),
        Some(&callbacks),
        Some("2025-06-18"),
    )
    .unwrap();
    let vals = comp["result"]["completion"]["values"].as_array().unwrap();
    assert!(!vals.is_empty());
    assert!(
        vals.iter()
            .all(|v| v.as_str().unwrap_or_default().starts_with("references/"))
    );
}

static CARD_TEST_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn mcp_card_filters_mounted_cards_and_bitstream_traversal_guard() {
    let _card_guard = CARD_TEST_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
    let mounted = tool_call(1, "pocket_list_mounted_cards", json!({}), None);
    assert_eq!(mounted["isError"], false);
    assert!(mounted["structuredContent"]["cards"].is_array());

    // Traversal rejection on pocket_verify_bitstream
    let dir = ScratchDir::new("apdt-mcp-ver-trav");
    let raw = dir.path().join("core.rbf");
    fs::write(&raw, [0x11u8, 0x22]).unwrap();
    let bad = tool_call(
        2,
        "pocket_verify_bitstream",
        json!({
            "source_path": raw,
            "card_root": dir.path(),
            "core_id": "dev.Core",
            "bitstream_filename": "../escape.rbf_r"
        }),
        None,
    );
    assert_eq!(bad["isError"], true);

    // pocket_check_card filters (core_id, only_issues) + card_role
    let card = dir.path().join("Card");
    let c_good = card.join("Cores/dev.Good");
    let c_bad = card.join("Cores/dev.Broken");
    fs::create_dir_all(&c_good).unwrap();
    fs::create_dir_all(&c_bad).unwrap();
    fs::create_dir_all(card.join("Platforms")).unwrap();
    apdt_core::card_role::set_test(&card, "Card", 1).unwrap();
    let pkg_zip = dir.path().join("dev.Good_1.0.0.zip");
    let sc = tool_call(
        3,
        "pocket_package_scaffold",
        json!({
            "spec": {
                "author": "dev",
                "shortname": "Good",
                "platform_id": "goodplat",
                "version": "1.0.0",
                "date_release": "2026-12-01",
                "rbf_path": raw
            },
            "dest": pkg_zip
        }),
        None,
    );
    assert_eq!(sc["isError"], false);
    let plan = tool_call(
        4,
        "pocket_card_install_plan",
        json!({ "zip_path": pkg_zip, "card_root": card }),
        None,
    );
    let tok = plan["structuredContent"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let inst = tool_call(
        5,
        "pocket_card_install",
        json!({
            "zip_path": pkg_zip,
            "card_root": card,
            "backup_dir": dir.path().join("Baks"),
            "confirmation_token": tok,
            "confirm": true
        }),
        None,
    );
    assert_eq!(inst["isError"], false);
    fs::write(
        c_bad.join("core.json"),
        serde_json::to_vec(&json!({
            "core": {
                "magic": "APF_VER_1",
                "metadata": {
                    "platform_ids": ["missingplat"],
                    "shortname": "Broken",
                    "author": "dev",
                    "version": "0.1.0",
                    "date_release": "2026-12-01"
                },
                "framework": { "target_product": "Analogue Pocket", "version_required": "1.1" },
                "cores": [{ "name": "Broken", "id": 0, "filename": "missing.rbf_r" }]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let only_issues = tool_call(
        6,
        "pocket_check_card",
        json!({ "card_root": card, "only_issues": true }),
        None,
    );
    assert_eq!(only_issues["isError"], false);
    assert_eq!(only_issues["structuredContent"]["card_role"], "Test");
    let listed = only_issues["structuredContent"]["cores"]
        .as_array()
        .unwrap();
    assert!(
        listed
            .iter()
            .any(|c| c["id"] == "dev.Broken" && c["lint"]["errors"].as_u64().unwrap_or(0) > 0),
        "expected dev.Broken with lint errors in {listed:?}"
    );

    let by_id = tool_call(
        7,
        "pocket_check_card",
        json!({ "card_root": card, "core_id": "dev.Good" }),
        None,
    );
    assert_eq!(by_id["structuredContent"]["core_count"], 1);
    assert_eq!(by_id["structuredContent"]["cores"][0]["id"], "dev.Good");
}

#[test]
fn quartus_report_enforces_recovery_removal_slack_and_latest_mtime() {
    let dir = ScratchDir::new("apdt-quartus-rec-rem");
    let out = dir.path().join("output_files");
    fs::create_dir_all(&out).unwrap();

    fs::write(
        out.join("old.sta.rpt"),
        "+-----------------------------------------------+\n\
         ; Setup Summary                                 ;\n\
         +---------+-------+---------------+\n\
         ; Clock   ; Slack ; End Point TNS ;\n\
         +---------+-------+---------------+\n\
         ; clk_sys ; 2.000 ; 0.000 ;\n",
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(20));
    let newest = out.join("latest.sta.rpt");
    fs::write(
        &newest,
        "+-----------------------------------------------+\n\
         ; Setup Summary                                 ;\n\
         +---------+-------+---------------+\n\
         ; Clock   ; Slack ; End Point TNS ;\n\
         +---------+-------+---------------+\n\
         ; clk_sys ; 1.250 ; 0.000 ;\n\
         \n\
         ; Slow 1100mV 85C Model Recovery Summary        ;\n\
         +---------+--------+---------------+\n\
         ; Clock   ; Slack  ; End Point TNS ;\n\
         +---------+--------+---------------+\n\
         ; clk_sys ; -0.250 ; -1.000 ;\n\
         \n\
         ; Slow 1100mV 85C Model Removal Summary         ;\n\
         +---------+-------+---------------+\n\
         ; Clock   ; Slack ; End Point TNS ;\n\
         +---------+-------+---------------+\n\
         ; clk_sys ; 0.300 ; 0.000 ;\n",
    )
    .unwrap();

    let fit_latin1 = out.join("latin1.fit.rpt");
    fs::write(
        &fit_latin1,
        b"; Fitter Resource Usage Summary ;\n\
          ; Device                        ; 5CEBA4F23C8 ;\n\
          ; Logic utilization (in ALMs)   ; 4,321 / 18,480 ( 23 % ) ;\n\
          ; Total block memory bits       ; 128,000 / 1,802,240 ( 7 % ) ;\n\
          ; M10K blocks                   ; 18 / 176 ( 10 % ) ;\n\
          ; Low Junction Temperature      ; 0 \xb0C ;\n",
    )
    .unwrap();

    let summary =
        apdt_core::quartus_report::analyze(&apdt_core::quartus_report::QuartusReportInput {
            dir: Some(dir.path().to_string_lossy().into_owned()),
            map_rpt: None,
            fit_rpt: None,
            sta_rpt: None,
            ..Default::default()
        })
        .expect("quartus analyze");
    assert_eq!(summary.resources.alms_used, Some(4_321));
    assert_eq!(summary.resources.m10k_used, Some(18));
    assert!(
        summary
            .files_parsed
            .iter()
            .any(|p| p == newest.to_string_lossy().as_ref())
    );
    assert!(!summary.timing.timing_met);
    assert!((summary.timing.worst_recovery_slack_ns.unwrap() + 0.250).abs() < 1e-6);
    assert!((summary.timing.worst_removal_slack_ns.unwrap() - 0.300).abs() < 1e-6);
}

#[test]
fn skill_kb_search_punctuation_trust_ranking_and_yaml_quoting() {
    let dir = ScratchDir::new("apdt-kb-rank");
    let root = dir.path();
    let entries = root.join("references/knowledge-base/entries");
    fs::create_dir_all(&entries).unwrap();
    fs::write(root.join("SKILL.md"), "# Skill").unwrap();
    fs::write(root.join("references/knowledge-base/INDEX.md"), "# Index").unwrap();

    fs::write(
        entries.join("KB-001-low.md"),
        "---\nid: KB-001\ntitle: interact.json community tip\nstatus: community-reported\nconfidence: low\n---\n\ninteract.json note\n",
    )
    .unwrap();
    fs::write(
        entries.join("KB-002-hw.md"),
        "---\nid: KB-002\ntitle: interact.json verified limit\nstatus: hardware-validated\nconfidence: high\n---\n\ninteract.json note\n",
    )
    .unwrap();

    let hits = skill_kb::search(root, "interact.json", None, 10).expect("search");
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].id.as_deref(), Some("KB-002"));

    let draft = LearningDraft {
        id: "draft-yaml-quote".into(),
        kind: LearningKind::NewEntry,
        target_kb_id: None,
        title: "Colon: test & \"quote\"".into(),
        status: "docs-verified".into(),
        confidence: "medium".into(),
        tags: vec!["sdram:clk".into()],
        applies_to: "Pocket: 1.1+".into(),
        claim: "Clean public architectural claim.".into(),
        evidence: "Verified in official doc.".into(),
        how_to_validate: String::new(),
        sources: vec![],
        created_at: 1,
        created_by: "test".into(),
        pr_url: None,
        pr_number: None,
        assigned_kb_id: None,
        local_only: false,
        project_note: None,
        title_contains: None,
        private_patterns: vec!["InternalCodename".into()],
    };
    let rendered = skill_kb::render_new_entry_markdown(&draft, "KB-999", "2026-12-01");
    assert!(rendered.contains("title: \"Colon: test & \\\"quote\\\"\""));
    let parsed = skill_kb::parse_frontmatter(&rendered, "KB-999.md").expect("parse quoted");
    assert_eq!(parsed.title, "Colon: test & \"quote\"");

    // Case-insensitive leak guard catches lowercase secret token prefix
    let mut leaky = draft.clone();
    leaky.evidence = "Found token sk-abcdefghijklmnopqrstuvwxyz1234 in log".into();
    let v = skill_kb::validate_learning(root, &leaky, &[]).unwrap();
    assert!(!v.valid);
}

#[test]
fn mcp_http_hardening_sessions_headers_and_lan_bearer_auth() {
    let dir = ScratchDir::new("apdt-mcp-http-auth");
    let callbacks = Arc::new(McpCallbacks {
        skill_root: Some(dir.path().to_path_buf()),
        ..McpCallbacks::default()
    });
    let server = McpHttpServer::start(
        McpHttpConfig {
            host: "127.0.0.1".into(),
            port: 0,
            auth_token: Some("test-secret-token-42".into()),
        },
        Some(callbacks),
    )
    .expect("start authenticated McpHttpServer");
    let snap = server.snapshot();
    assert!(snap.auth_required);
    assert_eq!(snap.auth_token.as_deref(), Some("test-secret-token-42"));
    let port = snap.port;

    // 1. /health remains accessible without Bearer auth and reports authRequired: true
    let (hst, _, hbody) = send_http(port, "GET", "/health", None);
    assert_eq!(hst, 200);
    let hj: Value = serde_json::from_slice(&hbody).unwrap();
    assert_eq!(hj["authRequired"], true);

    // 2. Protected routes reject unauthenticated or wrong Bearer token with 401
    let (unauth_st, unauth_hdr, _) = send_http(
        port,
        "POST",
        "/mcp",
        Some(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    );
    assert_eq!(unauth_st, 401);
    assert_eq!(
        extract_header(&unauth_hdr, "WWW-Authenticate"),
        Some("Bearer")
    );

    let (wrong_st, _, _) = send_http_with_headers(
        port,
        "GET",
        "/skill/SKILL.md",
        &[("Authorization", "Bearer wrong-token")],
        None,
    );
    assert_eq!(wrong_st, 401);

    // 3. Valid Bearer token works across skill + percent-encoded path + MCP lifecycle
    let auth = ("Authorization", "Bearer test-secret-token-42");
    let (pct_st, _, _) =
        send_http_with_headers(port, "GET", "/skill/files/SKILL%2Emd", &[auth], None);
    assert_eq!(pct_st, 200);

    // SSE-only Accept header -> 406
    let (sse_st, _, _) = send_http_with_headers(
        port,
        "POST",
        "/mcp",
        &[auth, ("Accept", "text/event-stream")],
        Some(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    );
    assert_eq!(sse_st, 406);

    // Empty batch -> 400
    let (empty_batch_st, _, _) = send_http_with_headers(port, "POST", "/mcp", &[auth], Some("[]"));
    assert_eq!(empty_batch_st, 400);

    // Unknown Mcp-Session-Id -> 404
    let (bad_sid_st, _, _) = send_http_with_headers(
        port,
        "POST",
        "/mcp",
        &[auth, ("Mcp-Session-Id", "apdt-doesnotexist")],
        Some(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    );
    assert_eq!(bad_sid_st, 404);

    // Unsupported MCP-Protocol-Version header -> 400
    let (bad_ver_st, _, _) = send_http_with_headers(
        port,
        "POST",
        "/mcp",
        &[auth, ("MCP-Protocol-Version", "1999-01-01")],
        Some(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    );
    assert_eq!(bad_ver_st, 400);

    // Duplicate Content-Length header -> 400
    let raw_dup = "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer test-secret-token-42\r\nContent-Length: 2\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string();
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(raw_dup.as_bytes()).unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).unwrap();
    let txt = String::from_utf8_lossy(&out);
    assert!(
        txt.starts_with("HTTP/1.1 400 "),
        "unexpected dup CL reply: {txt}"
    );

    server.stop();
}

#[test]
fn app_update_semver_assets_checksums_and_url_allowlist() {
    use apdt_core::app_update::{
        ReleaseAsset, StreamHasher, find_checksum_asset, is_newer, parse_github_release,
        parse_github_releases_history, parse_semver, parse_sha256_for_asset, select_asset,
        sha256_file, validate_download_url, verify_sha256,
    };

    assert!(parse_semver("v0.2.0").is_some());
    assert!(is_newer("v0.2.0", "0.1.0"));
    assert!(is_newer("0.1.1", "0.1.0"));
    assert!(is_newer("0.2.0", "0.2.0-rc.1"));
    assert!(!is_newer("0.1.0", "0.1.0"));
    assert!(!is_newer("0.1.0-alpha.1", "0.1.0"));
    assert!(!is_newer("0.0.9", "0.1.0"));

    let release = parse_github_release(&json!({
        "tag_name": "v0.2.0",
        "name": "Analogue Pocket Dev Tools v0.2.0",
        "body": "Bug fixes and auto-updater",
        "html_url": "https://github.com/alfatreze/analogue-pocket-dev-tools/releases/tag/v0.2.0",
        "published_at": "2026-12-02T00:00:00Z",
        "draft": false,
        "assets": [
            { "name": "Analogue.Pocket.Dev.Tools_0.2.0_aarch64.dmg", "browser_download_url": "https://github.com/alfatreze/analogue-pocket-dev-tools/releases/download/v0.2.0/Analogue.Pocket.Dev.Tools_0.2.0_aarch64.dmg", "size": 1000 },
            { "name": "Analogue.Pocket.Dev.Tools_0.2.0_x64.dmg", "browser_download_url": "https://github.com/alfatreze/analogue-pocket-dev-tools/releases/download/v0.2.0/Analogue.Pocket.Dev.Tools_0.2.0_x64.dmg", "size": 1000 },
            { "name": "Analogue.Pocket.Dev.Tools_0.2.0_x64-setup.exe", "browser_download_url": "https://github.com/alfatreze/analogue-pocket-dev-tools/releases/download/v0.2.0/Analogue.Pocket.Dev.Tools_0.2.0_x64-setup.exe", "size": 1000 },
            { "name": "Analogue.Pocket.Dev.Tools_0.2.0_amd64.AppImage", "browser_download_url": "https://github.com/alfatreze/analogue-pocket-dev-tools/releases/download/v0.2.0/Analogue.Pocket.Dev.Tools_0.2.0_amd64.AppImage", "size": 1000 },
            { "name": "SHA256SUMS.txt", "browser_download_url": "https://github.com/alfatreze/analogue-pocket-dev-tools/releases/download/v0.2.0/SHA256SUMS.txt", "size": 512 }
        ]
    }))
    .expect("parse release");
    assert_eq!(release.version, "0.2.0");
    assert_eq!(
        select_asset(&release.assets, "macos", "aarch64").map(|a| a.name.as_str()),
        Some("Analogue.Pocket.Dev.Tools_0.2.0_aarch64.dmg")
    );
    assert_eq!(
        select_asset(&release.assets, "macos", "x86_64").map(|a| a.name.as_str()),
        Some("Analogue.Pocket.Dev.Tools_0.2.0_x64.dmg")
    );
    assert_eq!(
        select_asset(&release.assets, "windows", "x86_64").map(|a| a.name.as_str()),
        Some("Analogue.Pocket.Dev.Tools_0.2.0_x64-setup.exe")
    );
    assert_eq!(
        select_asset(&release.assets, "linux", "x86_64").map(|a| a.name.as_str()),
        Some("Analogue.Pocket.Dev.Tools_0.2.0_amd64.AppImage")
    );
    assert!(find_checksum_asset(&release.assets).is_some());

    // SHA256SUMS.txt uses space-separated original filename while GitHub normalizes spaces to dots
    let sample_hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let sums = format!(
        "{sample_hash}  Analogue Pocket Dev Tools_0.2.0_aarch64.dmg\n\
         ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff *other.zip\n"
    );
    let parsed_hash = parse_sha256_for_asset(&sums, "Analogue.Pocket.Dev.Tools_0.2.0_aarch64.dmg")
        .expect("normalized match");
    assert_eq!(parsed_hash, sample_hash);
    assert!(verify_sha256(
        &parsed_hash.to_ascii_uppercase(),
        sample_hash
    ));
    assert!(!verify_sha256(
        "1123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        sample_hash
    ));

    assert!(
        validate_download_url(
            &ReleaseAsset {
                name: "a".into(),
                download_url: "https://objects.githubusercontent.com/some/path".into(),
                size: 1,
            }
            .download_url
        )
        .is_ok()
    );
    assert!(validate_download_url("http://github.com/not-https").is_err());
    assert!(validate_download_url("https://evil.example/payload.dmg").is_err());

    let dir = ScratchDir::new("apdt-hasher");
    let f = dir.path().join("blob.bin");
    fs::write(&f, b"hello-apdt-update").unwrap();
    let mut h = StreamHasher::new();
    h.update(b"hello-");
    h.update(b"apdt-update");
    assert_eq!(h.finalize_hex(), sha256_file(&f).unwrap());

    // Release history parser skips drafts, flags newer/current/prerelease, and obeys limit
    let history = parse_github_releases_history(
        &json!([
            {
                "tag_name": "v0.2.3",
                "name": "Draft Release",
                "body": "Should be skipped",
                "draft": true
            },
            {
                "tag_name": "v0.2.2",
                "name": "Analogue Pocket Dev Tools v0.2.2",
                "body": "### Highlights\n- In-app changelog",
                "html_url": "https://github.com/alfatreze/analogue-pocket-dev-tools/releases/tag/v0.2.2",
                "published_at": "2026-12-02T09:00:00Z",
                "draft": false,
                "prerelease": false
            },
            {
                "tag_name": "v0.2.1",
                "name": "Analogue Pocket Dev Tools v0.2.1",
                "body": "Quartus Latin-1 fix",
                "html_url": "https://github.com/alfatreze/analogue-pocket-dev-tools/releases/tag/v0.2.1",
                "published_at": "2026-12-02T04:00:00Z",
                "draft": false,
                "prerelease": false
            },
            {
                "tag_name": "v0.2.0-rc.1",
                "name": "Preview RC",
                "body": "Pre-release test",
                "html_url": "https://github.com/alfatreze/analogue-pocket-dev-tools/releases/tag/v0.2.0-rc.1",
                "published_at": "2026-12-01T12:00:00Z",
                "draft": false,
                "prerelease": true
            }
        ]),
        "0.2.1",
        3,
    )
    .expect("parse release history");
    assert_eq!(history.len(), 3);
    assert_eq!(history[0].version, "0.2.2");
    assert!(history[0].is_newer);
    assert!(!history[0].is_current);
    assert_eq!(history[1].version, "0.2.1");
    assert!(history[1].is_current);
    assert!(!history[1].is_newer);
    assert!(history[2].prerelease);
    assert!(!history[2].is_newer);
}

// TCC is macOS-only and these fixtures use Unix-style absolute paths, which Windows does not
// treat as absolute (no drive letter).
#[cfg(unix)]
#[test]
fn tcc_guard_classifies_paths_and_fails_fast_on_stalled_or_denied_roots() {
    use apdt_core::tcc_guard::{
        DEFAULT_TCC_PROBE_TIMEOUT, REMOVABLE_VOLUME_PROBE_TIMEOUT, TccRoot,
        collect_candidate_paths, format_tcc_error, probe_path_with, tcc_protected_root,
    };

    let home = Path::new("/Users/alice");

    let dl = tcc_protected_root(Path::new("~/Downloads/sub/core.zip"), Some(home))
        .expect("Downloads protected");
    assert_eq!(dl.label, "~/Downloads");
    assert_eq!(dl.setting_pane, "Files & Folders");
    assert_eq!(dl.root, Path::new("/Users/alice/Downloads"));

    let abs_dl = tcc_protected_root(Path::new("/Users/alice/Downloads/a.rbf"), Some(home))
        .expect("abs Downloads protected");
    assert_eq!(abs_dl, dl);

    let desk = tcc_protected_root(Path::new("/Users/alice/Desktop/foo"), Some(home))
        .expect("Desktop protected");
    assert_eq!(desk.label, "~/Desktop");

    let docs = tcc_protected_root(Path::new("/Users/alice/Documents/notes.md"), Some(home))
        .expect("Documents protected");
    assert_eq!(docs.label, "~/Documents");

    let vol = tcc_protected_root(Path::new("/Volumes/POCKET/Cores/dev.Core"), Some(home))
        .expect("Volumes protected");
    assert_eq!(vol.label, "/Volumes/POCKET");
    assert_eq!(vol.setting_pane, "Removable Volumes");
    assert_eq!(vol.root, Path::new("/Volumes/POCKET"));

    assert!(tcc_protected_root(Path::new("/tmp/core.zip"), Some(home)).is_none());
    assert!(tcc_protected_root(Path::new("/Users/alice/Projects/core.zip"), Some(home)).is_none());
    assert!(tcc_protected_root(Path::new("/Volumes"), Some(home)).is_none());

    // Traversal out of Downloads must not misclassify as Downloads
    assert!(
        tcc_protected_root(
            Path::new("/Users/alice/Downloads/../Projects/core.zip"),
            Some(home)
        )
        .is_none()
    );

    // Argument walker only collects path-like strings (not plain names or URLs)
    let mut cands = Vec::new();
    collect_candidate_paths(
        &json!({
            "zip_path": "~/Downloads/a.zip",
            "nested": ["/tmp/x", "https://example.com/Downloads/b.zip", "SpectrumDeck"]
        }),
        &mut cands,
    );
    assert_eq!(cands.len(), 2);

    let err_denied = format_tcc_error(&dl, false);
    assert_eq!(err_denied.code(), ErrorCode::Io);
    assert!(
        err_denied
            .message
            .contains("macOS blocked access to ~/Downloads")
    );
    assert!(
        err_denied
            .message
            .contains("System Settings > Privacy & Security > Files & Folders")
    );

    assert_eq!(dl.default_timeout(), DEFAULT_TCC_PROBE_TIMEOUT);
    assert_eq!(vol.default_timeout(), REMOVABLE_VOLUME_PROBE_TIMEOUT);
    assert!(REMOVABLE_VOLUME_PROBE_TIMEOUT > DEFAULT_TCC_PROBE_TIMEOUT);
    let vol_timeout = format_tcc_error(&vol, true);
    assert!(vol_timeout.message.contains("Removable Volumes"));
    assert!(vol_timeout.message.contains("slow SD card/USB wake"));

    let pid = std::process::id();
    let ok_root = TccRoot {
        label: "~/Downloads".into(),
        setting_pane: "Files & Folders",
        root: PathBuf::from(format!("/Volumes/__apdt_tcc_ok_{pid}")),
    };
    assert!(probe_path_with(&ok_root, Duration::from_millis(50), |_| Ok(())).is_ok());

    let denied_root = TccRoot {
        label: "~/Downloads".into(),
        setting_pane: "Files & Folders",
        root: PathBuf::from(format!("/Volumes/__apdt_tcc_denied_{pid}")),
    };
    let denied = probe_path_with(&denied_root, Duration::from_millis(50), |_| {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Operation not permitted",
        ))
    })
    .expect_err("PermissionDenied triggers TCC error");
    assert!(
        denied
            .message
            .contains("macOS blocked access to ~/Downloads")
    );

    // Simulated TCC hang fails fast under timeout, short-circuits while still stalled,
    // and auto-recovers once the probe finishes.
    let stall_root = TccRoot {
        label: "~/Downloads".into(),
        setting_pane: "Files & Folders",
        root: PathBuf::from(format!("/Volumes/__apdt_tcc_stall_{pid}")),
    };
    let start = std::time::Instant::now();
    let err_timeout = probe_path_with(&stall_root, Duration::from_millis(25), |_| {
        std::thread::sleep(Duration::from_millis(90));
        Ok(())
    })
    .expect_err("stalled probe must time out quickly");
    assert!(
        start.elapsed() < Duration::from_millis(200),
        "timed out probe took too long: {:?}",
        start.elapsed()
    );
    assert!(
        err_timeout
            .message
            .contains("timed out waiting for macOS folder permission prompt")
    );

    let cached_start = std::time::Instant::now();
    let err_cached = probe_path_with(&stall_root, Duration::from_millis(25), |_| Ok(()))
        .expect_err("cached stalled root must fail immediately");
    assert!(cached_start.elapsed() < Duration::from_millis(20));
    assert!(
        err_cached
            .message
            .contains("macOS blocked access to ~/Downloads")
    );

    std::thread::sleep(Duration::from_millis(100));
    assert!(
        probe_path_with(&stall_root, Duration::from_millis(50), |_| Ok(())).is_ok(),
        "stalled root must clear once probe completes"
    );
}

#[test]
fn quartus_unconstrained_paths_stops_at_table_borders_and_never_bleeds() {
    let dir = ScratchDir::new("apdt-sta-borders");
    let sta_path = dir.path().join("core_top.sta.rpt");
    fs::write(
        &sta_path,
        "\
+-------------------------------------------------------------------+
; Slow 1100mV 85C Model Setup Summary                               ;
+---------------+---------+---------------+
; Clock         ; Slack   ; End Point TNS ;
+---------------+---------+---------------+
; clk_sys       ; 1.250   ; 0.000         ;
+---------------+---------+---------------+

+---------------------------------------------------+
; Unconstrained Paths Summary                       ;
+----------------------------------+-------+--------+
; Property                         ; Setup ; Hold   ;
+----------------------------------+-------+--------+
; Illegal Clocks                   ; 0     ; 0      ;
; Unconstrained Input Ports        ; 1     ; 1      ;
+----------------------------------+-------+--------+

+-----------------------------------------------------------------------+
; Clock Status Summary                                                  ;
+---------------+---------------+------+--------------------------------+
; Target        ; Clock         ; Type ; Status                         ;
+---------------+---------------+------+--------------------------------+
; bridge_spiclk ; bridge_spiclk ; Base ; Constrained                    ;
; clk_74a       ; clk_74a       ; Base ; Constrained                    ;
+---------------+---------------+------+--------------------------------+

+-----------------------------------------------------------------------+
; Unconstrained Input Ports                                             ;
+--------------------+--------------------------------------------------+
; Input Port         ; Comment                                          ;
+--------------------+--------------------------------------------------+
; dram_dq[0]         ; No input delay, min/max delays, false-path found ;
+--------------------+--------------------------------------------------+

+-----------------------------------------------------------------------+
; Unconstrained Output Ports                                            ;
+--------------------+--------------------------------------------------+
; Output Port        ; Comment                                          ;
+--------------------+--------------------------------------------------+
; video_rgb[0]       ; No output delay, min/max delays                  ;
+--------------------+--------------------------------------------------+

+-----------------------------------------------------------------------+
; Slow 1100mV 85C Model Hold Summary                                    ;
+---------------+---------+---------------+
; Clock         ; Slack   ; End Point TNS ;
+---------------+---------+---------------+
; clk_sys       ; 0.420   ; 0.000         ;
+---------------+---------+---------------+
",
    )
    .unwrap();

    let qr = tool_call(
        1,
        "pocket_quartus_report",
        json!({ "sta_rpt": sta_path }),
        None,
    );
    assert_eq!(qr["isError"], false);
    let paths: Vec<String> = qr["structuredContent"]["timing"]["unconstrained_paths"]
        .as_array()
        .expect("unconstrained_paths array")
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();

    assert!(
        paths.iter().any(|p| p == "Illegal Clocks | 0 | 0"),
        "{paths:?}"
    );
    assert!(
        paths
            .iter()
            .any(|p| p == "dram_dq[0] | No input delay, min/max delays, false-path found"),
        "{paths:?}"
    );
    assert!(
        paths
            .iter()
            .any(|p| p == "video_rgb[0] | No output delay, min/max delays"),
        "{paths:?}"
    );

    for bad in [
        "Clock Status Summary",
        "Target | Clock | Type | Status",
        "Input Port | Comment",
        "Output Port | Comment",
        "bridge_spiclk",
        "Constrained",
    ] {
        assert!(
            !paths.iter().any(|p| p.contains(bad)),
            "unexpected bleed '{bad}' inside unconstrained_paths: {paths:?}"
        );
    }
    assert_eq!(qr["structuredContent"]["timing"]["timing_met"], true);
}

#[test]
fn lint_installed_sd_card_core_checks_sibling_platforms_and_skips_false_l07() {
    let dir = ScratchDir::new("apdt-sd-lint-l07");
    let raw_rbf = dir.path().join("raw.rbf");
    fs::write(&raw_rbf, [0x11u8, 0x22, 0x33, 0x44]).unwrap();

    // First scaffold an unpacked package directory so all 7 JSONs, icon.bin, and Platforms/sdplat.json exist cleanly.
    let pkg_dir = dir.path().join("pkg");
    let scaf = tool_call(
        1,
        "pocket_package_scaffold",
        json!({
            "spec": {
                "author": "dev",
                "shortname": "SdCore",
                "platform_id": "sdplat",
                "version": "1.0.0",
                "date_release": "2026-12-02",
                "rbf_path": raw_rbf
            },
            "dest": pkg_dir
        }),
        None,
    );
    assert_eq!(scaf["isError"], false);

    // Move just the core folder alongside a separate Platforms/ folder on a synthetic SD card root
    let card_root = dir.path().join("PocketCard");
    let installed_core = card_root.join("Cores/dev.SdCore");
    fs::create_dir_all(card_root.join("Platforms")).unwrap();
    fs::create_dir_all(&installed_core).unwrap();
    for entry in fs::read_dir(pkg_dir.join("Cores/dev.SdCore")).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), installed_core.join(entry.file_name())).unwrap();
    }
    fs::copy(
        pkg_dir.join("Platforms/sdplat.json"),
        card_root.join("Platforms/sdplat.json"),
    )
    .unwrap();

    // Linting /PocketCard/Cores/dev.SdCore must see sibling /PocketCard/Platforms/sdplat.json and NOT emit L07
    let lint_ok = tool_call(
        2,
        "pocket_lint_package",
        json!({ "path": installed_core }),
        None,
    );
    assert_eq!(lint_ok["isError"], false);
    let findings = lint_ok["structuredContent"]["findings"]
        .as_array()
        .expect("findings");
    assert!(
        !findings.iter().any(|f| f["id"] == "L07"),
        "false-positive L07 when sibling Platforms/sdplat.json exists: {findings:?}"
    );

    // Removing Platforms/sdplat.json must report L07 as expected
    fs::remove_file(card_root.join("Platforms/sdplat.json")).unwrap();
    let lint_missing = tool_call(
        3,
        "pocket_lint_package",
        json!({ "path": installed_core }),
        None,
    );
    assert_eq!(lint_missing["isError"], false);
    let findings_missing = lint_missing["structuredContent"]["findings"]
        .as_array()
        .expect("findings");
    assert!(
        findings_missing.iter().any(|f| f["id"] == "L07"),
        "expected L07 when Platforms/sdplat.json is missing: {findings_missing:?}"
    );
}

#[test]
fn pocket_card_eject_enforces_confirmation_and_removable_volume_safety() {
    use apdt_core::device::validate_eject_path_shape;

    // Eject takes the process-wide card-write lock, so serialise with the install tests.
    let _card_guard = CARD_TEST_MUTEX.lock().unwrap_or_else(|e| e.into_inner());

    // MCP refusal without confirm=true
    let dir = ScratchDir::new("apdt-eject-safe");
    let refused_no_confirm = tool_call(
        1,
        "pocket_card_eject",
        json!({
            "card_root": dir.path(),
            "confirm": false
        }),
        None,
    );
    assert_eq!(refused_no_confirm["isError"], true);

    // MCP refusal with confirm=true on root, $HOME, and non-removable temp dir
    for unsafe_path in [
        PathBuf::from("/"),
        dir.path().to_path_buf(),
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp")),
    ] {
        let res = tool_call(
            2,
            "pocket_card_eject",
            json!({
                "card_root": unsafe_path,
                "confirm": true
            }),
            None,
        );
        assert_eq!(
            res["isError"],
            true,
            "must refuse ejecting non-removable path {}",
            unsafe_path.display()
        );
    }

    // Pure path-shape safety checks
    let home = Path::new("/Users/alice");
    assert!(validate_eject_path_shape(Path::new("/"), Some(home)).is_err());
    assert!(validate_eject_path_shape(Path::new("/tmp/PocketCard"), Some(home)).is_err());
    assert!(validate_eject_path_shape(Path::new("/Users/alice/Downloads"), Some(home)).is_err());
    assert!(validate_eject_path_shape(Path::new("/Volumes"), Some(home)).is_err());
    assert!(validate_eject_path_shape(Path::new("/Volumes/POCKET/Cores"), Some(home)).is_err());

    #[cfg(target_os = "macos")]
    assert!(validate_eject_path_shape(Path::new("/Volumes/POCKET"), Some(home)).is_ok());

    #[cfg(target_os = "linux")]
    assert!(validate_eject_path_shape(Path::new("/media/alice/POCKET"), Some(home)).is_ok());

    #[cfg(target_os = "windows")]
    assert!(validate_eject_path_shape(Path::new(r"E:\"), Some(home)).is_ok());
}

fn write_tpg2_l_png(path: &Path, w: usize, h: usize, payload: &[u8], with_trailer: bool) {
    let side = apdt_core::tpg::ladder_l(w, h)
        .into_iter()
        .find(|&s| s * s * 2 >= apdt_core::tpg::HDR + payload.len())
        .expect("payload fits");
    let crc = crc32fast::hash(payload);
    let mut stream = Vec::with_capacity(apdt_core::tpg::HDR + payload.len());
    stream.extend_from_slice(b"TPG2");
    stream.push(apdt_core::tpg::MODE_L);
    stream.extend_from_slice(&[0, 0, 0]);
    stream.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    stream.extend_from_slice(&crc.to_be_bytes());
    stream.extend_from_slice(payload);

    let mut rgb = vec![0u8; w * h * 3];
    let (x0, y0) = ((w - side) / 2, (h - side) / 2);
    for (idx, chunk) in stream.chunks(2).enumerate() {
        let hi = chunk[0];
        let lo = *chunk.get(1).unwrap_or(&0);
        let val = ((hi as u16) << 8) | (lo as u16);
        let r5 = ((val >> 11) & 0x1F) as u8;
        let g6 = ((val >> 5) & 0x3F) as u8;
        let b5 = (val & 0x1F) as u8;
        let x = x0 + (idx % side);
        let y = y0 + (idx / side);
        let off = (y * w + x) * 3;
        rgb[off] = (r5 << 3) | (r5 >> 2);
        rgb[off + 1] = (g6 << 2) | (g6 >> 4);
        rgb[off + 2] = (b5 << 3) | (b5 >> 2);
    }

    let mut bytes = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut bytes, w as u32, h as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&rgb).unwrap();
    }

    if with_trailer {
        let png_len = bytes.len() as u32;
        bytes.extend_from_slice(b" IPA");
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend(vec![0xFFu8; 16]);
        let off_b = png_len + 24;
        bytes.extend_from_slice(b" IPA");
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend(vec![0x88u8; 16]);
        let mut foot = vec![0u8; 600];
        foot[0..4].copy_from_slice(b"\x01RPA");
        foot[4..8].copy_from_slice(&png_len.to_le_bytes());
        foot[8..12].copy_from_slice(&off_b.to_le_bytes());
        foot[12..16].copy_from_slice(&24u32.to_le_bytes());
        foot[72..81].copy_from_slice(b"alfatreze");
        foot[104..116].copy_from_slice(b"SpectrumDeck");
        foot[136..144].copy_from_slice(b"0.3.0-m2");
        bytes.extend_from_slice(&foot);
    }
    fs::write(path, bytes).unwrap();
}

#[test]
fn mcp_decode_report_code_handles_tpg2_image_taud_text_and_short_code() {
    use base64::Engine as _;

    let dir = ScratchDir::new("apdt-mcp-report-code");

    // 1. General pocket-testkit TPG2 240x160 image carrying non-Tau JSON + Pocket trailer
    let gba_img = dir.path().join("gba_report.png");
    write_tpg2_l_png(
        &gba_img,
        240,
        160,
        br#"{"core":"SpectrumDeck","checks":12}"#,
        true,
    );
    let img_res = tool_call(
        1,
        "pocket_decode_report_code",
        json!({ "image_path": gba_img }),
        None,
    );
    assert_eq!(img_res["isError"], false);
    assert_eq!(img_res["structuredContent"]["kind"], "image_report_code");
    assert_eq!(img_res["structuredContent"]["tier"], "L");
    assert_eq!(img_res["structuredContent"]["width"], 240);
    assert_eq!(img_res["structuredContent"]["height"], 160);
    assert_eq!(
        img_res["structuredContent"]["payload_json"]["core"],
        "SpectrumDeck"
    );
    assert_eq!(
        img_res["structuredContent"]["pocket_meta"]["consistent"],
        true
    );
    assert_eq!(
        img_res["structuredContent"]["pocket_meta"]["author"],
        "alfatreze"
    );

    // 2. Tau TAUD1 binary record inside 320x240 TPG2 image decodes via both tools
    let mut rec = vec![b'T', b'D', 1, 2, 3, 6, 0, 0];
    rec.extend_from_slice(&7u32.to_le_bytes());
    let crc = crc32fast::hash(&rec);
    rec.extend_from_slice(&crc.to_le_bytes());
    let tau_img = dir.path().join("tau_320x240.png");
    write_tpg2_l_png(&tau_img, 320, 240, &rec, false);

    let tau_res = tool_call(
        2,
        "pocket_decode_screenshot_report",
        json!({ "png_path": tau_img }),
        None,
    );
    assert_eq!(tau_res["isError"], false);
    assert_eq!(tau_res["structuredContent"]["profile"], "QUICK");
    assert_eq!(tau_res["structuredContent"]["verdict"], "all checks passed");

    // 3. Direct TAUD1 text string
    let text_payload = format!(
        "TAUD1:{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&rec)
    );
    let txt_res = tool_call(
        3,
        "pocket_decode_report_code",
        json!({ "text": text_payload }),
        None,
    );
    assert_eq!(txt_res["isError"], false);
    assert_eq!(txt_res["structuredContent"]["kind"], "taud_text");
    assert_eq!(
        txt_res["structuredContent"]["taud_report"]["profile"],
        "QUICK"
    );

    // 4. Direct 36-char Tau Alpha short code
    let words = [1 | (2 << 4) | (3 << 7) | (1 << 15), 1 << 0, 10, 20];
    let code = apdt_core::taud::encode_short_code(words, 0xCAFE_BABE);
    let sc_res = tool_call(
        4,
        "pocket_decode_report_code",
        json!({ "short_code": code }),
        None,
    );
    assert_eq!(sc_res["isError"], false);
    assert_eq!(sc_res["structuredContent"]["kind"], "tau_short_code");
    assert_eq!(sc_res["structuredContent"]["bitstream"], "CAFEBABE");
    assert_eq!(sc_res["structuredContent"]["check"]["profile"], "QUICK");

    // 5. Validation errors: empty args and half-specified native dimensions
    let empty_err = tool_call(5, "pocket_decode_report_code", json!({}), None);
    assert_eq!(empty_err["isError"], true);

    let partial_native = tool_call(
        6,
        "pocket_decode_report_code",
        json!({ "image_path": gba_img, "native_width": 240 }),
        None,
    );
    assert_eq!(partial_native["isError"], true);
}

#[test]
fn quartus_report_summary_caps_and_ram_summary() {
    let dir = ScratchDir::new("apdt-q-sum");
    let out = dir.path().join("output_files");
    fs::create_dir_all(&out).unwrap();

    fs::write(
        out.join("core.fit.rpt"),
        "\
+---------------------------------------------------------+
; Fitter Summary                                          ;
+---------------------------------+-----------------------+
; Device                          ; 5CEBA4F23C8           ;
; Logic utilization (in ALMs)     ; 9,100 / 18,480 ( 49 % ) ;
; Total registers                 ; 12450                 ;
; Total block memory bits         ; 950,000 / 1,802,240 ( 53 % ) ;
; M10K blocks                     ; 112 / 176 ( 64 % )    ;
; Total DSP Blocks                ; 8 / 66 ( 12 % )       ;
; Total PLLs                      ; 2 / 4 ( 50 % )        ;
+---------------------------------+-----------------------+

+-------------------------------------------------------------------------------------------------------------------------------+
; Fitter RAM Summary                                                                                                            ;
+-------------------------------------------+--------+------------------+--------------+--------------+-------+-------+-----------+
; Name                                      ; Type   ; Mode             ; Port A Depth ; Port A Width ; M10Ks ; MLABs ; Size      ;
+-------------------------------------------+--------+------------------+--------------+--------------+-------+-------+-----------+
; |top|u_cpu|u_icache|altsyncram_component  ; M10K   ; Simple Dual Port ; 2048         ; 32           ; 8     ; --    ; 65536     ;
; |top|u_vid|linebuf|altsyncram_component   ; M10K   ; Dual Port        ; 512          ; 16           ; 2     ; --    ; 8192      ;
; |top|u_tiny|fifo|altdpram_component       ; MLAB   ; Dual Port        ; 64           ; 8            ; --    ; 3     ; 512       ;
+-------------------------------------------+--------+------------------+--------------+--------------+-------+-------+-----------+
",
    )
    .unwrap();

    let mut sta = String::from(
        "\
+-------------------------------------------------------------------+
; Slow 1100mV 85C Model Setup Summary                               ;
+---------------+---------+---------------+
; Clock         ; Slack   ; End Point TNS ;
+---------------+---------+---------------+
; clk_sys       ; 1.250   ; 0.000         ;
+---------------+---------+---------------+

+-----------------------------------------------------------------------+
; Unconstrained Output Ports                                            ;
+--------------------+--------------------------------------------------+
; Output Port        ; Comment                                          ;
+--------------------+--------------------------------------------------+
",
    );
    for i in 0..32 {
        sta.push_str(&format!(
            "; vpin_dbg[{i:02}]       ; No output delay, min/max delays                  ;\n"
        ));
    }
    sta.push_str("+--------------------+--------------------------------------------------+\n");
    fs::write(out.join("core.sta.rpt"), sta).unwrap();

    // Default mode caps unconstrained_paths at 20 while preserving total=32 and truncated=true
    let def = tool_call(
        10,
        "pocket_quartus_report",
        json!({ "dir": dir.path() }),
        None,
    );
    assert_eq!(def["isError"], false);
    let dt = &def["structuredContent"]["timing"];
    assert_eq!(dt["unconstrained_paths_total"], 32);
    assert_eq!(dt["unconstrained_paths_truncated"], true);
    assert_eq!(dt["unconstrained_paths"].as_array().unwrap().len(), 20);
    assert_eq!(
        dt["corners"][0]["setup_clocks"].as_array().unwrap().len(),
        1
    );

    let rams = def["structuredContent"]["ram_blocks"].as_array().unwrap();
    assert_eq!(rams.len(), 3);
    assert_eq!(def["structuredContent"]["ram_blocks_total"], 3);
    assert_eq!(rams[0]["name"], "|top|u_cpu|u_icache|altsyncram_component");
    assert_eq!(rams[0]["m10k_blocks"], 8);
    assert_eq!(rams[0]["port_a"], "2048x32");
    assert_eq!(rams[2]["mlab_cells"], 3);

    // summary: true clears verbose arrays & per-clock lists while retaining totals and top RAMs
    let sum = tool_call(
        11,
        "pocket_quartus_report",
        json!({ "dir": dir.path(), "summary": true, "max_ram_blocks": 2 }),
        None,
    );
    assert_eq!(sum["isError"], false);
    let st = &sum["structuredContent"]["timing"];
    assert_eq!(st["unconstrained_paths_total"], 32);
    assert_eq!(st["unconstrained_paths_truncated"], true);
    assert_eq!(st["unconstrained_paths"].as_array().unwrap().len(), 0);
    assert_eq!(
        st["corners"][0]["setup_clocks"].as_array().unwrap().len(),
        0
    );
    assert!((st["worst_setup_slack_ns"].as_f64().unwrap() - 1.250).abs() < 1e-6);
    assert_eq!(sum["structuredContent"]["ram_blocks_total"], 3);
    assert_eq!(
        sum["structuredContent"]["ram_blocks"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn mcp_quartus_compare_diffs_resources_corners_and_ram_blocks() {
    let base_dir = ScratchDir::new("apdt-q-cmp-base");
    let cand_dir = ScratchDir::new("apdt-q-cmp-cand");
    fs::create_dir_all(base_dir.path().join("output_files")).unwrap();
    fs::create_dir_all(cand_dir.path().join("output_files")).unwrap();

    fs::write(
        base_dir.path().join("output_files/core.fit.rpt"),
        "\
+---------------------------------------------------------+
; Fitter Summary                                          ;
+---------------------------------+-----------------------+
; Device                          ; 5CEBA4F23C8           ;
; Logic utilization (in ALMs)     ; 9,100 / 18,480 ( 49 % ) ;
; M10K blocks                     ; 112 / 176 ( 64 % )    ;
; Total block memory bits         ; 950,000 / 1,802,240 ( 53 % ) ;
; Total DSP Blocks                ; 8 / 66 ( 12 % )       ;
+---------------------------------+-----------------------+
Critical Warning (17658): Existing warning
Warning (332060): Ignored filter: base_only*

+-------------------------------------------------------------------------------------------------------------+
; Fitter RAM Summary                                                                                          ;
+-------------------------------------------+------+------------------+------+-------+-----------------------+
; Name                                      ; Type ; Mode             ; M10K ; MLABs ; Implementation Bits   ;
+-------------------------------------------+------+------------------+------+-------+-----------------------+
; |top|u_cpu|icache                         ; M10K ; Simple Dual Port ; 8    ; 0     ; 65536                 ;
; |top|u_vid|linebuf                        ; M10K ; Dual Port        ; 2    ; 0     ; 16384                 ;
+-------------------------------------------+------+------------------+------+-------+-----------------------+
",
    )
    .unwrap();

    fs::write(
        base_dir.path().join("output_files/core.sta.rpt"),
        "\
+---------------------------------------------------------+
; Slow 1100mV 85C Model Setup Summary                     ;
+---------------+---------+---------------+
; Clock         ; Slack   ; End Point TNS ;
+---------------+---------+---------------+
; clk_sys       ; 0.420   ; 0.000         ;
+---------------+---------+---------------+
",
    )
    .unwrap();

    fs::write(
        cand_dir.path().join("output_files/core.fit.rpt"),
        "\
+---------------------------------------------------------+
; Fitter Summary                                          ;
+---------------------------------+-----------------------+
; Device                          ; 5CEBA4F23C8           ;
; Logic utilization (in ALMs)     ; 9,242 / 18,480 ( 50 % ) ;
; M10K blocks                     ; 118 / 176 ( 67 % )    ;
; Total block memory bits         ; 999,152 / 1,802,240 ( 55 % ) ;
; Total DSP Blocks                ; 8 / 66 ( 12 % )       ;
+---------------------------------+-----------------------+
Critical Warning (17658): Existing warning
Critical Warning (332012): New candidate warning
Warning (332060): Ignored filter: cand_only*

+-------------------------------------------------------------------------------------------------------------+
; Fitter RAM Summary                                                                                          ;
+-------------------------------------------+------+------------------+------+-------+-----------------------+
; Name                                      ; Type ; Mode             ; M10K ; MLABs ; Implementation Bits   ;
+-------------------------------------------+------+------------------+------+-------+-----------------------+
; |top|u_cpu|icache                         ; M10K ; Simple Dual Port ; 8    ; 0     ; 65536                 ;
; |top|u_vid|linebuf                        ; M10K ; Dual Port        ; 8    ; 0     ; 65536                 ;
+-------------------------------------------+------+------------------+------+-------+-----------------------+
",
    )
    .unwrap();

    fs::write(
        cand_dir.path().join("output_files/core.sta.rpt"),
        "\
+---------------------------------------------------------+
; Slow 1100mV 85C Model Setup Summary                     ;
+---------------+---------+---------------+
; Clock         ; Slack   ; End Point TNS ;
+---------------+---------+---------------+
; clk_sys       ; 0.236   ; 0.000         ;
+---------------+---------+---------------+
",
    )
    .unwrap();

    // 1. Directory shorthand parameters
    let res = tool_call(
        1,
        "pocket_quartus_compare",
        json!({
            "baseline_dir": base_dir.path(),
            "candidate_dir": cand_dir.path(),
        }),
        None,
    );
    assert_eq!(res["isError"], false);
    let sc = &res["structuredContent"];
    assert_eq!(sc["resources"]["m10k"]["delta"], 6);
    assert_eq!(sc["resources"]["alms"]["delta"], 142);
    assert_eq!(sc["resources"]["dsp"]["delta"], 0);
    assert!((sc["timing"]["worst_setup"]["delta_ns"].as_f64().unwrap() + 0.184).abs() < 1e-6);
    assert_eq!(sc["timing"]["worst_setup"]["regressed"], true);
    assert_eq!(sc["ram_diffs"]["changed_count"], 1);
    assert_eq!(sc["ram_diffs"]["unchanged_count"], 1);
    assert_eq!(sc["ram_diffs"]["net_m10k_delta"], 6);
    let entries = sc["ram_diffs"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["name"], "|top|u_vid|linebuf");
    assert_eq!(entries[0]["status"], "changed");
    assert_eq!(entries[0]["delta_m10k"], 6);
    assert_eq!(sc["warnings"]["critical_delta"], 1);
    assert_eq!(
        sc["warnings"]["new_critical_warnings"].as_array().unwrap(),
        &[json!("Critical Warning (332012): New candidate warning")]
    );
    let highlights = sc["highlights"].as_array().unwrap();
    assert!(
        highlights
            .iter()
            .any(|h| h.as_str().unwrap_or("").contains("M10K: +6")),
        "{highlights:?}"
    );

    // 2. Explicit object form with include_unchanged_rams
    let obj_res = tool_call(
        2,
        "pocket_quartus_compare",
        json!({
            "baseline": { "fit_rpt": base_dir.path().join("output_files/core.fit.rpt") },
            "candidate": { "fit_rpt": cand_dir.path().join("output_files/core.fit.rpt") },
            "include_unchanged_rams": true
        }),
        None,
    );
    assert_eq!(obj_res["isError"], false);
    assert_eq!(
        obj_res["structuredContent"]["ram_diffs"]["entries"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn mcp_skill_read_accepts_path_alias() {
    let skill_dir = ScratchDir::new("apdt-skill-read");
    fs::write(skill_dir.path().join("SKILL.md"), "# Test Skill\n").unwrap();
    fs::create_dir_all(skill_dir.path().join("references/knowledge-base/entries")).unwrap();
    fs::write(
        skill_dir
            .path()
            .join("references/knowledge-base/entries/KB-079-example.md"),
        "# KB-079\nExample note.\n",
    )
    .unwrap();
    let callbacks = McpCallbacks {
        skill_root: Some(skill_dir.path().to_path_buf()),
        ..Default::default()
    };

    let by_target = tool_call(
        1,
        "pocket_skill_read",
        json!({ "target": "KB-079" }),
        Some(&callbacks),
    );
    assert_eq!(by_target["isError"], false);
    assert_eq!(
        by_target["structuredContent"]["path"],
        "references/knowledge-base/entries/KB-079-example.md"
    );

    let by_path = tool_call(
        2,
        "pocket_skill_read",
        json!({ "path": "KB-079" }),
        Some(&callbacks),
    );
    assert_eq!(by_path["isError"], false);
    assert_eq!(by_path["structuredContent"], by_target["structuredContent"]);

    let missing = tool_call(3, "pocket_skill_read", json!({}), Some(&callbacks));
    assert_eq!(missing["isError"], true);
}

#[test]
fn quartus_normalizes_hashed_ram_names_reports_worst_corner_and_ram_warnings() {
    use apdt_core::quartus_report::normalize_ram_name;

    assert_eq!(
        normalize_ram_name(
            "|top|u_gpu|altsyncram:d1_1_RAM_rtl_0|altsyncram_8f31:auto_generated|ALTSYNCRAM"
        ),
        "|top|u_gpu|altsyncram:d1_1_RAM_rtl_0|altsyncram:auto_generated|ALTSYNCRAM"
    );
    assert_eq!(
        normalize_ram_name(
            "|top|u_gpu|altsyncram:d1_1_RAM_rtl_0|altsyncram_a912:auto_generated|ALTSYNCRAM"
        ),
        "|top|u_gpu|altsyncram:d1_1_RAM_rtl_0|altsyncram:auto_generated|ALTSYNCRAM"
    );
    assert_eq!(
        normalize_ram_name("|top|u_gpu|d1_1_RAM_rtl_0~1"),
        "|top|u_gpu|d1_1_RAM_rtl_0"
    );

    let base = ScratchDir::new("apdt-q-hash-base");
    let cand = ScratchDir::new("apdt-q-hash-cand");
    fs::create_dir_all(base.path().join("output_files")).unwrap();
    fs::create_dir_all(cand.path().join("output_files")).unwrap();

    fs::write(
        base.path().join("output_files/core.map.rpt"),
        "\
Info (276014): Found 1 instances of uninferred RAM logic
    Info (276007): RAM logic \"u_gpu:u_line\" is uninferred due to asynchronous read logic
",
    )
    .unwrap();
    fs::write(
        base.path().join("output_files/core.fit.rpt"),
        "\
+---------------------------------------------------------+
; Fitter Summary                                          ;
+---------------------------------+-----------------------+
; Device                          ; 5CEBA4F23C8           ;
; Logic utilization (in ALMs)     ; 9,100 / 18,480 ( 49 % ) ;
; M10K blocks                     ; 8 / 176 ( 5 % )       ;
+---------------------------------+-----------------------+

+-----------------------------------------------------------------------------------------------------------------------------+
; Fitter RAM Summary                                                                                                          ;
+--------------------------------------------------------------------------+------+------------------+------+-------+-----------+
; Name                                                                     ; Type ; Mode             ; M10K ; MLABs ; Size      ;
+--------------------------------------------------------------------------+------+------------------+------+-------+-----------+
; |top|u_gpu|altsyncram:d1_1_RAM_rtl_0|altsyncram_8f31:auto_generated|ALTSYNCRAM ; M10K ; Simple Dual Port ; 4    ; 0     ; 32768     ;
; |top|u_gpu|altsyncram:vram_rtl_0|altsyncram_11ab:auto_generated|ALTSYNCRAM     ; M10K ; Dual Port        ; 4    ; 0     ; 32768     ;
+--------------------------------------------------------------------------+------+------------------+------+-------+-----------+
",
    )
    .unwrap();
    fs::write(
        base.path().join("output_files/core.sta.rpt"),
        "\
+---------------------------------------------------------+
; Slow 1100mV 85C Model Setup Summary                     ;
+---------------+---------+---------------+
; Clock         ; Slack   ; End Point TNS ;
+---------------+---------+---------------+
; clk_sys       ; -0.420  ; -1.200        ;
+---------------+---------+---------------+

+---------------------------------------------------------+
; Fast 1100mV 0C Model Setup Summary                      ;
+---------------+---------+---------------+
; Clock         ; Slack   ; End Point TNS ;
+---------------+---------+---------------+
; clk_sys       ; 1.100   ; 0.000         ;
+---------------+---------+---------------+
",
    )
    .unwrap();

    // Candidate changes hashes cleanly without renaming instances; vram grows from 4 to 10 M10Ks
    fs::write(
        cand.path().join("output_files/core.map.rpt"),
        "\
Info (276014): Found 1 instances of uninferred RAM logic
    Info (276007): RAM logic \"u_gpu:u_line\" is uninferred due to asynchronous read logic
Warning (276020): Inferred RAM node \"u_gpu:lut\" uses MLAB instead of M10K
",
    )
    .unwrap();
    fs::write(
        cand.path().join("output_files/core.fit.rpt"),
        "\
+---------------------------------------------------------+
; Fitter Summary                                          ;
+---------------------------------+-----------------------+
; Device                          ; 5CEBA4F23C8           ;
; Logic utilization (in ALMs)     ; 9,150 / 18,480 ( 50 % ) ;
; M10K blocks                     ; 14 / 176 ( 8 % )      ;
+---------------------------------+-----------------------+

+-----------------------------------------------------------------------------------------------------------------------------+
; Fitter RAM Summary                                                                                                          ;
+--------------------------------------------------------------------------+------+------------------+------+-------+-----------+
; Name                                                                     ; Type ; Mode             ; M10K ; MLABs ; Size      ;
+--------------------------------------------------------------------------+------+------------------+------+-------+-----------+
; |top|u_gpu|altsyncram:d1_1_RAM_rtl_0|altsyncram_a912:auto_generated|ALTSYNCRAM ; M10K ; Simple Dual Port ; 4    ; 0     ; 32768     ;
; |top|u_gpu|altsyncram:vram_rtl_0|altsyncram_f409:auto_generated|ALTSYNCRAM     ; M10K ; Dual Port        ; 10   ; 0     ; 65536     ;
+--------------------------------------------------------------------------+------+------------------+------+-------+-----------+
",
    )
    .unwrap();
    fs::write(
        cand.path().join("output_files/core.sta.rpt"),
        "\
+---------------------------------------------------------+
; Slow 1100mV 85C Model Setup Summary                     ;
+---------------+---------+---------------+
; Clock         ; Slack   ; End Point TNS ;
+---------------+---------+---------------+
; clk_sys       ; 0.250   ; 0.000         ;
+---------------+---------+---------------+

+---------------------------------------------------------+
; Fast 1100mV 0C Model Setup Summary                      ;
+---------------+---------+---------------+
; Clock         ; Slack   ; End Point TNS ;
+---------------+---------+---------------+
; clk_sys       ; 0.120   ; 0.000         ;
+---------------+---------+---------------+
",
    )
    .unwrap();

    // 1. Default summary=true omits ram_blocks unless include_ram_warnings=true requests RAM warnings
    let sum_compact = tool_call(
        1,
        "pocket_quartus_report",
        json!({ "dir": cand.path(), "summary": true }),
        None,
    );
    assert_eq!(sum_compact["isError"], false);
    let sc = &sum_compact["structuredContent"];
    assert_eq!(sc["ram_blocks"].as_array().unwrap().len(), 0);
    assert_eq!(sc["ram_blocks_total"], 2);
    assert_eq!(sc["ram_warnings"].as_array().unwrap().len(), 0);
    assert_eq!(sc["ram_warnings_total"], 3);
    assert_eq!(sc["timing"]["worst_setup_corner"], "Fast 1100mV 0C Model");
    assert_eq!(sc["timing"]["worst_setup_clock"], "clk_sys");

    let sum_with_warns = tool_call(
        2,
        "pocket_quartus_report",
        json!({ "dir": cand.path(), "summary": true, "include_ram_warnings": true }),
        None,
    );
    assert_eq!(sum_with_warns["isError"], false);
    let sw = &sum_with_warns["structuredContent"];
    assert_eq!(sw["ram_blocks"].as_array().unwrap().len(), 0);
    assert_eq!(sw["ram_warnings"].as_array().unwrap().len(), 3);

    // 2. Hash-normalized RAM comparison matches d1_1_RAM_rtl_0 cleanly and avoids +2/-2 noise
    let cmp = tool_call(
        3,
        "pocket_quartus_compare",
        json!({
            "baseline_dir": base.path(),
            "candidate_dir": cand.path(),
        }),
        None,
    );
    assert_eq!(cmp["isError"], false);
    let cc = &cmp["structuredContent"];
    assert_eq!(cc["ram_diffs"]["added_count"], 0);
    assert_eq!(cc["ram_diffs"]["removed_count"], 0);
    assert_eq!(cc["ram_diffs"]["changed_count"], 1);
    assert_eq!(cc["ram_diffs"]["unchanged_count"], 1);
    assert_eq!(cc["ram_diffs"]["net_m10k_delta"], 6);
    assert_eq!(
        cc["ram_diffs"]["entries"][0]["name"],
        "|top|u_gpu|altsyncram:vram_rtl_0|altsyncram:auto_generated|ALTSYNCRAM"
    );
    assert_eq!(
        cc["timing"]["candidate_worst_setup_corner"],
        "Fast 1100mV 0C Model"
    );
    assert_eq!(cc["warnings"]["ram_warnings_baseline"], 2);
    assert_eq!(cc["warnings"]["ram_warnings_candidate"], 3);
    assert_eq!(cc["warnings"]["ram_warnings_delta"], 1);
}

#[test]
fn quartus_fit_config_validation_escaping_and_mock_ssh_pipeline() {
    use apdt_core::{
        TauError,
        quartus_fit::{
            CmdOut, FitStatusInput, PullFitInput, SshConn, SshTransport, StartFitInput,
            VmConfigInput, check_status, configure_vm, pull_fit, read_vm_config, shell_quote,
            start_fit, validate_job_id, validate_ssh_host,
        },
    };
    use std::cell::RefCell;

    assert_eq!(shell_quote("a'b c"), "'a'\\''b c'");
    assert!(validate_ssh_host("abel@utm-quartus").is_ok());
    assert!(validate_ssh_host("-oProxyCommand=evil").is_err());
    assert!(validate_ssh_host("host;rm -rf /").is_err());
    assert!(validate_job_id("fit-123-core").is_ok());
    assert!(validate_job_id("../escape").is_err());

    let cfg_dir = ScratchDir::new("apdt-qfit-cfg");
    let local_proj = ScratchDir::new("apdt-qfit-proj");
    let pulled_out = ScratchDir::new("apdt-qfit-out");

    struct MockTransport {
        scripts: RefCell<Vec<String>>,
        uploads: RefCell<Vec<(String, Vec<String>)>>,
        pull_calls: RefCell<Vec<(String, bool, Vec<String>)>>,
        next_ssh_stdout: RefCell<String>,
        write_pulled_rpts: RefCell<bool>,
    }

    impl SshTransport for MockTransport {
        fn run_ssh(&self, _conn: &SshConn, remote_script: &str) -> Result<CmdOut, TauError> {
            self.scripts.borrow_mut().push(remote_script.to_string());
            let out = self.next_ssh_stdout.borrow().clone();
            Ok(CmdOut {
                status: 0,
                stdout: out,
                stderr: String::new(),
            })
        }

        fn rsync_upload(
            &self,
            _conn: &SshConn,
            _local_dir: &Path,
            remote_dir: &str,
            excludes: &[String],
        ) -> Result<(), TauError> {
            self.uploads
                .borrow_mut()
                .push((remote_dir.to_string(), excludes.to_vec()));
            Ok(())
        }

        fn pull_outputs(
            &self,
            _conn: &SshConn,
            remote_output_dir: &str,
            local_out_dir: &Path,
            include_rbf: bool,
            extra_files: &[String],
        ) -> Result<Vec<String>, TauError> {
            self.pull_calls.borrow_mut().push((
                remote_output_dir.to_string(),
                include_rbf,
                extra_files.to_vec(),
            ));
            fs::create_dir_all(local_out_dir).unwrap();
            let mut pulled = Vec::new();
            if *self.write_pulled_rpts.borrow() {
                let map_p = local_out_dir.join("core.map.rpt");
                let fit_p = local_out_dir.join("core.fit.rpt");
                let sta_p = local_out_dir.join("core.sta.rpt");
                fs::write(
                    &map_p,
                    "Info (276014): Found 1 instances of uninferred RAM logic\n",
                )
                .unwrap();
                fs::write(
                    &fit_p,
                    "\
+---------------------------------+-----------------------+
; Device                          ; 5CEBA4F23C8           ;
; Logic utilization (in ALMs)     ; 1200 / 18,480 ( 6 % ) ;
; M10K blocks                     ; 16 / 176 ( 9 % )      ;
+---------------------------------+-----------------------+
",
                )
                .unwrap();
                fs::write(
                    &sta_p,
                    "\
+---------------------------------------------------------+
; Slow 1100mV 85C Model Setup Summary                     ;
+---------------+---------+---------------+
; Clock         ; Slack   ; End Point TNS ;
+---------------+---------+---------------+
; clk_sys       ; 0.850   ; 0.000         ;
+---------------+---------+---------------+
",
                )
                .unwrap();
                pulled.push(fit_p.to_string_lossy().into_owned());
                pulled.push(map_p.to_string_lossy().into_owned());
                pulled.push(sta_p.to_string_lossy().into_owned());
            }
            Ok(pulled)
        }
    }

    let transport = MockTransport {
        scripts: RefCell::new(Vec::new()),
        uploads: RefCell::new(Vec::new()),
        pull_calls: RefCell::new(Vec::new()),
        next_ssh_stdout: RefCell::new(
            "UNAME=Linux aarch64\nFLOCK=1\nRSYNC=1\nQSH=/opt/intelFPGA/quartus/bin/quartus_sh\nQVER=22.1std\n"
                .into(),
        ),
        write_pulled_rpts: RefCell::new(true),
    };

    // 1. Configure + probe VM
    let cfg_res = configure_vm(
        &transport,
        cfg_dir.path(),
        &VmConfigInput {
            host: Some("abel@utm-linux".into()),
            port: Some(2222),
            remote_base_dir: Some("/home/abel/fpga".into()),
            test: true,
            ..Default::default()
        },
    )
    .expect("configure vm");
    assert_eq!(cfg_res.config.host.as_deref(), Some("abel@utm-linux"));
    assert_eq!(cfg_res.config.port, Some(2222));
    assert!(cfg_res.probe.as_ref().unwrap().has_flock);
    assert!(cfg_res.probe.as_ref().unwrap().has_rsync);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(cfg_dir.path().join("quartus_vm.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
    assert_eq!(read_vm_config(cfg_dir.path()).unwrap().port, Some(2222));

    // 2. Start detached flock-queued fit
    let started = start_fit(
        &transport,
        cfg_dir.path(),
        &StartFitInput {
            local_src: Some(local_proj.path().to_string_lossy().into_owned()),
            project: Some("core.qpf".into()),
            revision: Some("pocket".into()),
            label: Some("int5m".into()),
            ..Default::default()
        },
    )
    .expect("start fit");
    assert_eq!(started.state, "queued");
    assert_eq!(transport.uploads.borrow().len(), 1);
    let last_script = transport.scripts.borrow().last().unwrap().clone();
    assert!(last_script.contains("flock -x -n 9"));
    assert!(last_script.contains("admit_wait"));
    assert!(last_script.contains("nohup sh"));
    assert!(last_script.contains("quartus_sh --flow compile 'core.qpf' -c 'pocket'"));

    // map_only runs Analysis & Synthesis alone, by project name, and rejects `command`.
    start_fit(
        &transport,
        cfg_dir.path(),
        &StartFitInput {
            local_src: Some(local_proj.path().to_string_lossy().into_owned()),
            project: Some("core.qpf".into()),
            revision: Some("pocket".into()),
            label: Some("int5m_map".into()),
            map_only: true,
            ..Default::default()
        },
    )
    .expect("start map-only fit");
    let map_script = transport.scripts.borrow().last().unwrap().clone();
    assert!(map_script.contains("quartus_map 'core' -c 'pocket'"));
    assert!(!map_script.contains("--flow compile"));
    // set_params: validated before anything runs, then wired into the job script.
    for bad in [
        StartFitInput {
            project: Some("core.qpf".into()),
            set_params: vec!["NOEQUALS".into()],
            ..Default::default()
        },
        StartFitInput {
            project: Some("core.qpf".into()),
            set_params: vec!["A=1".into()],
            set_param_via: Some("magic".into()),
            ..Default::default()
        },
    ] {
        assert!(start_fit(&transport, cfg_dir.path(), &bad).is_err());
    }
    start_fit(
        &transport,
        cfg_dir.path(),
        &StartFitInput {
            local_src: Some(local_proj.path().to_string_lossy().into_owned()),
            project: Some("core.qpf".into()),
            label: Some("int5m_param".into()),
            set_params: vec!["POLY_SEQ=3".into()],
            ..Default::default()
        },
    )
    .expect("start fit with a parameter override");
    let param_script = transport.scripts.borrow().last().unwrap().clone();
    assert!(param_script.contains("set_parameter -name POLY_SEQ 3"));
    assert!(param_script.contains("apdt_param_check"));
    assert!(param_script.contains("\"set_param\":[\"POLY_SEQ=3\"]"));
    start_fit(
        &transport,
        cfg_dir.path(),
        &StartFitInput {
            local_src: Some(local_proj.path().to_string_lossy().into_owned()),
            project: Some("core.qpf".into()),
            label: Some("int5m_src".into()),
            set_params: vec!["leaf:POLY_SEQ=3".into()],
            set_param_via: Some("source".into()),
            ..Default::default()
        },
    )
    .expect("start fit with a source parameter override");
    let src_script = transport.scripts.borrow().last().unwrap().clone();
    assert!(src_script.contains("python3 -") && src_script.contains("leaf\tPOLY_SEQ\t3"));
    assert!(!src_script.contains("apdt_param_check"));
    let err = start_fit(
        &transport,
        cfg_dir.path(),
        &StartFitInput {
            command: Some("true".into()),
            map_only: true,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(err.message.contains("map_only"));

    // 3. Dead PID without exit_code must classify as "lost" instead of hanging forever
    *transport.next_ssh_stdout.borrow_mut() = format!(
        "---APDT_LOCK_START---\nLOCK_BUSY=0\n---APDT_LOCK_END---\n\
         ---APDT_META_START---\nJOB_ID={}\nSTATE=running\nLABEL=int5m\nREMOTE_DIR={}\nQUEUED_AT=2026-12-02T14:50:00Z\nWRAPPER_PID=99999\n---APDT_META_END---\n\
         ---APDT_STATUS_START---\nCANCELED=0\nALIVE=0\n---APDT_STATUS_END---\n\
         ---APDT_LOG_START---\nOOM killed\n---APDT_LOG_END---\n",
        started.job_id, started.remote_dir
    );
    let lost_st = check_status(
        &transport,
        cfg_dir.path(),
        &FitStatusInput {
            job_id: Some(started.job_id.clone()),
            ..Default::default()
        },
    )
    .expect("check lost status");
    assert_eq!(lost_st.job.as_ref().unwrap().state, "lost");
    assert_eq!(lost_st.log_tail, vec!["OOM killed"]);

    // 4. Succeeded status + cancel script check
    *transport.next_ssh_stdout.borrow_mut() = format!(
        "---APDT_LOCK_START---\nLOCK_BUSY=0\n---APDT_LOCK_END---\n\
         ---APDT_META_START---\nJOB_ID={}\nSTATE=succeeded\nREMOTE_DIR={}\n---APDT_META_END---\n\
         ---APDT_STATUS_START---\nEXIT_CODE=0\nCANCELED=0\nALIVE=0\n---APDT_STATUS_END---\n\
         ---APDT_LOG_START---\nDone\n---APDT_LOG_END---\n",
        started.job_id, started.remote_dir
    );
    let ok_st = check_status(
        &transport,
        cfg_dir.path(),
        &FitStatusInput {
            job_id: Some(started.job_id.clone()),
            ..Default::default()
        },
    )
    .expect("check ok status");
    assert_eq!(ok_st.job.as_ref().unwrap().state, "succeeded");

    // 5. Pull outputs resolves remote_dir via meta.env, pulls reports, and auto-analyzes
    *transport.next_ssh_stdout.borrow_mut() = format!("{}\n", started.remote_dir);
    let pulled = pull_fit(
        &transport,
        cfg_dir.path(),
        &PullFitInput {
            job_id: Some(started.job_id),
            local_out_dir: pulled_out.path().to_string_lossy().into_owned(),
            include_rbf: true,
            ..Default::default()
        },
    )
    .expect("pull fit");
    assert_eq!(pulled.pulled_files.len(), 3);
    assert_eq!(
        transport.pull_calls.borrow()[0].0,
        format!("{}/output_files", started.remote_dir)
    );
    assert!(transport.pull_calls.borrow()[0].1);
    let rep = pulled.report.expect("auto parsed report");
    assert_eq!(rep.resources.m10k_used, Some(16));
    assert_eq!(rep.ram_warnings_total, 1);
    assert_eq!(
        rep.timing.worst_setup_corner.as_deref(),
        Some("Slow 1100mV 85C Model")
    );

    // 6. if_busy="refuse" rejects when the VM has no capacity left (here: the only fit slot is taken
    // by an external Quartus process); queue mode waits; virtual_pins + top_entity inject QSF assignments
    *transport.next_ssh_stdout.borrow_mut() =
        "---APDT_LOCK_START---\nLOCK_BUSY=1\nCAP_MAX=1\nCAP_RUNNING=1\nCAP_EXT=1\nCAP_CAN_START=0\nCAP_REASON=all 1 fit slots in use\n---APDT_LOCK_END---\n\
         ---APDT_PROCS_START---\n1234 quartus_fit gpu_int5\n---APDT_PROCS_END---\n"
            .into();
    let refused = start_fit(
        &transport,
        cfg_dir.path(),
        &StartFitInput {
            project: Some("core.qpf".into()),
            if_busy: Some("refuse".into()),
            ..Default::default()
        },
    )
    .expect_err("external quartus_fit must cause if_busy=refuse to reject");
    assert_eq!(refused.code(), ErrorCode::InstallRefused);
    assert!(refused.message.contains("quartus_fit"));

    let st_busy = check_status(&transport, cfg_dir.path(), &FitStatusInput::default())
        .expect("check vm_busy status");
    assert!(st_busy.vm_busy);
    assert_eq!(
        st_busy.external_quartus_procs,
        vec!["1234 quartus_fit gpu_int5"]
    );

    let started_vpin = start_fit(
        &transport,
        cfg_dir.path(),
        &StartFitInput {
            remote_dir: Some("/home/abel/fpga/gpu_int5".into()),
            top_entity: Some("gpu_int5".into()),
            virtual_pins: true,
            seed: Some(7),
            optimization_mode: Some("HIGH PERFORMANCE EFFORT".into()),
            global_assignments: vec!["NUM_PARALLEL_PROCESSORS=ALL".into()],
            verilog_files: vec!["rtl/top.v".into()],
            sdc_files: vec!["rtl/timing.sdc".into()],
            sanitize_identifiers: true,
            ..Default::default()
        },
    )
    .expect("start fit with top_entity, virtual_pins, seed, and sanitizer");
    assert!(started_vpin.detached);
    assert_eq!(
        started_vpin.command,
        "quartus_sh --flow compile 'gpu_int5.qpf'"
    );
    let vpin_script = transport.scripts.borrow().last().unwrap().clone();
    assert!(vpin_script.contains("trap '' HUP"));
    assert!(vpin_script.contains("setsid"));
    assert!(vpin_script.contains("TOP_LEVEL_ENTITY gpu_int5"));
    assert!(vpin_script.contains("VIRTUAL_PIN ON -to *"));
    assert!(vpin_script.contains("VIRTUAL_PIN OFF -to clk"));
    assert!(vpin_script.contains("SEED 7"));
    assert!(vpin_script.contains("OPTIMIZATION_MODE \"HIGH PERFORMANCE EFFORT\""));
    assert!(vpin_script.contains("NUM_PARALLEL_PROCESSORS ALL"));
    assert!(vpin_script.contains("VERILOG_FILE \"rtl/top.v\""));
    assert!(vpin_script.contains("SDC_FILE \"rtl/timing.sdc\""));
    assert!(vpin_script.contains("__APDT_SAN_PY__"));
    assert!(vpin_script.contains("admit_wait") && vpin_script.contains("cap_measure"));

    // Validate seed / global / relative path guards reject bad inputs before SSH
    assert!(
        start_fit(
            &transport,
            cfg_dir.path(),
            &StartFitInput {
                project: Some("core.qpf".into()),
                seed: Some(0),
                ..Default::default()
            }
        )
        .is_err()
    );
    assert!(
        start_fit(
            &transport,
            cfg_dir.path(),
            &StartFitInput {
                project: Some("core.qpf".into()),
                global_assignments: vec!["BAD=val;evil".into()],
                ..Default::default()
            }
        )
        .is_err()
    );
    assert!(
        start_fit(
            &transport,
            cfg_dir.path(),
            &StartFitInput {
                project: Some("core.qpf".into()),
                verilog_files: vec!["../escape.v".into()],
                ..Default::default()
            }
        )
        .is_err()
    );

    // Execute generated Clash identifier sanitizer against a real Verilog file on Unix
    #[cfg(unix)]
    {
        use apdt_core::quartus_fit::build_sanitize_identifiers_snippet;
        use std::process::Command;
        let san_dir = ScratchDir::new("apdt-clash-san");
        let sample_v = "\
// Keep \\comment.escaped.id untouched
module \\GPU.Top.gpu_int5 (input \\$c$app , input \\7seg , input \\module , output wire out);\n\
  localparam MSG = \"Keep \\quoted.escaped.id \\\"ok\\\"\";\n\
  assign out = \\$c$app & \\7seg & \\module ;\n\
endmodule\n";
        fs::write(san_dir.path().join("gpu.v"), sample_v).unwrap();
        let snip = build_sanitize_identifiers_snippet(&[]);
        let out = Command::new("sh")
            .arg("-c")
            .arg(&snip)
            .current_dir(san_dir.path())
            .output()
            .expect("run sanitizer snippet");
        assert!(
            out.status.success(),
            "sanitizer stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let rewritten = fs::read_to_string(san_dir.path().join("gpu.v")).unwrap();
        assert!(
            rewritten.contains("module GPU_Top_gpu_int5 ("),
            "{rewritten}"
        );
        assert!(rewritten.contains("input _c_app ,"), "{rewritten}");
        assert!(rewritten.contains("input cl_7seg ,"), "{rewritten}");
        assert!(rewritten.contains("input cl_module ,"), "{rewritten}");
        assert!(
            rewritten.contains("// Keep \\comment.escaped.id untouched"),
            "{rewritten}"
        );
        assert!(
            rewritten.contains("localparam MSG = \"Keep \\quoted.escaped.id \\\"ok\\\"\";"),
            "{rewritten}"
        );
    }
}

#[test]
fn quartus_groups_ram_warnings_suppresses_synthesized_away_and_normalizes_alpha_hashes() {
    use apdt_core::quartus_report::normalize_ram_name;

    // Letter-only & embedded altsyncram_xxxx hashes must normalize cleanly
    assert_eq!(
        normalize_ram_name("|top|u_gpu|altsyncram_ukbm:auto_generated|ALTSYNCRAM"),
        "|top|u_gpu|altsyncram:auto_generated|ALTSYNCRAM"
    );
    assert_eq!(
        normalize_ram_name("|top|u_gpu|d1_1_RAM_rtl_0_altsyncram_ukbm|ram_block"),
        "|top|u_gpu|d1_1_RAM_rtl_0_altsyncram|ram_block"
    );
    assert_eq!(
        normalize_ram_name(
            "|top|u_gpu|d1_1_RAM_rtl_0:altsyncram_abcd|altsyncram_wxyz:auto_generated"
        ),
        "|top|u_gpu|d1_1_RAM_rtl_0:altsyncram|altsyncram:auto_generated"
    );
    // Preserve literal `_component` megafunction wrapper names
    assert_eq!(
        normalize_ram_name("|top|u_cpu|altsyncram_component|ram_block"),
        "|top|u_cpu|altsyncram_component|ram_block"
    );
    // Strip sequential inferred suffixes like altsyncram1 and primitive index ram_block3a0
    assert_eq!(
        normalize_ram_name("|top|u_gpu|altsyncram1:auto_generated|ram_block3a0"),
        "|top|u_gpu|altsyncram:auto_generated|ram_block"
    );

    let base = ScratchDir::new("apdt-q-noise-base");
    let cand = ScratchDir::new("apdt-q-noise-cand");
    fs::create_dir_all(base.path().join("output_files")).unwrap();
    fs::create_dir_all(cand.path().join("output_files")).unwrap();

    fs::write(
        base.path().join("output_files/core.map.rpt"),
        "\
Info (276014): Found 2 instances of uninferred RAM logic
    Info (276009): RAM logic \"gpu|RAM\" is uninferred due to unsupported read-during-write behavior
    Info (276009): RAM logic \"gpu|RAM_0\" is uninferred due to unsupported read-during-write behavior
Info (276029): Inferred altsyncram megafunction from the following design logic: \"gpu|tile_ram\"
Info (276031): Inferred altdpram megafunction from the following design logic: \"gpu|line_buf\"
Warning (14284): Synthesized away the following node(s):
    Warning (14320): Synthesized away node \"gpu|u_ram_unused_0\"
    Warning (14320): Synthesized away node \"gpu|u_ram_unused_1\"
    Warning (14320): Synthesized away node \"gpu|u_ram_unused_2\"
",
    )
    .unwrap();
    fs::write(
        base.path().join("output_files/core.fit.rpt"),
        "\
+---------------------------------+-----------------------+
; Device                          ; 5CEBA4F23C8           ;
; M10K blocks                     ; 20 / 176 ( 11 % )     ;
+---------------------------------+-----------------------+
+---------------------------------------------------------------------------------------------------+
; Fitter RAM Summary                                                                                ;
+------------------------------------------------------+------+------------------+------+-----------+
; Name                                                 ; Type ; Mode             ; M10K ; Size      ;
+------------------------------------------------------+------+------------------+------+-----------+
; |top|gpu|d1_1_RAM_rtl_0|altsyncram_ukbm:auto_generated ; M10K ; Simple Dual Port ; 8    ; 65536     ;
; |top|gpu|shared_ram|altsyncram_aa11:auto_generated   ; M10K ; Simple Dual Port ; 4    ; 32768     ;
; |top|gpu|shared_ram|altsyncram_bb22:auto_generated   ; M10K ; Dual Port        ; 8    ; 65536     ;
+------------------------------------------------------+------+------------------+------+-----------+
",
    )
    .unwrap();
    fs::write(
        cand.path().join("output_files/core.fit.rpt"),
        "\
+---------------------------------+-----------------------+
; Device                          ; 5CEBA4F23C8           ;
; M10K blocks                     ; 20 / 176 ( 11 % )     ;
+---------------------------------+-----------------------+
+---------------------------------------------------------------------------------------------------+
; Fitter RAM Summary                                                                                ;
+------------------------------------------------------+------+------------------+------+-----------+
; Name                                                 ; Type ; Mode             ; M10K ; Size      ;
+------------------------------------------------------+------+------------------+------+-----------+
; |top|gpu|d1_1_RAM_rtl_0|altsyncram_qrst:auto_generated ; M10K ; Simple Dual Port ; 8    ; 65536     ;
; |top|gpu|shared_ram|altsyncram_cc33:auto_generated   ; M10K ; Simple Dual Port ; 4    ; 32768     ;
; |top|gpu|shared_ram|altsyncram_dd44:auto_generated   ; M10K ; Dual Port        ; 8    ; 65536     ;
+------------------------------------------------------+------+------------------+------+-----------+
",
    )
    .unwrap();

    // Default `--ram-warnings` suppresses both benign 276029/276031 Inferred Info AND 14284/14320 synthesized-away noise
    let filtered = tool_call(
        1,
        "pocket_quartus_report",
        json!({ "dir": base.path(), "summary": true, "include_ram_warnings": true }),
        None,
    );
    assert_eq!(filtered["isError"], false);
    let sc = &filtered["structuredContent"];
    assert_eq!(sc["ram_noise_suppressed"], 6);
    assert_eq!(sc["ram_warnings_total"], 3);
    let groups = sc["ram_warning_groups"].as_array().unwrap();
    assert_eq!(groups[0]["message_id"], "Info (276014)");
    assert_eq!(groups[1]["message_id"], "Info (276009)");
    assert_eq!(groups[1]["count"], 2);
    assert!(sc["ram_warnings"].as_array().unwrap().iter().all(|v| {
        let s = v.as_str().unwrap_or("");
        !s.contains("Synthesized away") && !s.contains("Inferred altsyncram")
    }));

    // `include_all_ram_warnings: true` includes benign Inferred Info + synthesized-away warnings, keeping 276014/276009 first
    let expanded = tool_call(
        2,
        "pocket_quartus_report",
        json!({ "dir": base.path(), "summary": true, "include_all_ram_warnings": true }),
        None,
    );
    let ec = &expanded["structuredContent"];
    assert_eq!(ec["ram_noise_suppressed"], 0);
    assert_eq!(ec["ram_warnings_total"], 9);
    let exp_groups = ec["ram_warning_groups"].as_array().unwrap();
    assert_eq!(exp_groups[0]["message_id"], "Info (276014)");
    assert_eq!(exp_groups[1]["message_id"], "Info (276009)");
    assert!(
        exp_groups
            .iter()
            .any(|g| g["message_id"] == "Warning (14320)" && g["count"] == 3)
    );
    assert!(
        exp_groups
            .iter()
            .any(|g| g["message_id"] == "Info (276029)" && g["count"] == 1)
    );

    // Both 1:1 hashed entries and multi-entry shared normalized buckets match with 0 added / 0 removed
    let cmp = tool_call(
        3,
        "pocket_quartus_compare",
        json!({ "baseline_dir": base.path(), "candidate_dir": cand.path() }),
        None,
    );
    assert_eq!(cmp["isError"], false);
    assert_eq!(cmp["structuredContent"]["ram_diffs"]["added_count"], 0);
    assert_eq!(cmp["structuredContent"]["ram_diffs"]["removed_count"], 0);
    assert_eq!(cmp["structuredContent"]["ram_diffs"]["unchanged_count"], 3);

    // Tier 2 / Tier 3 matching across renamed module prefixes (gpu_int4 vs gpu_int5n)
    // AND listing all <= 6 new RAM inference messages directly in highlights
    let base_top = ScratchDir::new("apdt-q-tier-base");
    let cand_top = ScratchDir::new("apdt-q-tier-cand");
    fs::create_dir_all(base_top.path().join("output_files")).unwrap();
    fs::create_dir_all(cand_top.path().join("output_files")).unwrap();
    fs::write(
        base_top.path().join("output_files/core.fit.rpt"),
        "\
+---------------------------------+-----------------------+
; Device                          ; 5CEBA4F23C8           ;
; M10K blocks                     ; 24 / 176 ( 14 % )     ;
+---------------------------------+-----------------------+
+----------------------------------------------------------------------------------------------------------------------+
; Fitter RAM Summary                                                                                                   ;
+-------------------------------------------------------------------------+------+------------------+------+-----------+
; Name                                                                    ; Type ; Mode             ; M10K ; Size      ;
+-------------------------------------------------------------------------+------+------------------+------+-----------+
; |gpu_int4:top|u_gpu|d1_1_RAM_rtl_0|altsyncram_ukbm:auto_generated|ALTSYNCRAM ; M10K ; Simple Dual Port ; 8    ; 65536     ;
; |gpu_int4|u_gpu|d2_RAM_rtl_0|altsyncram_abcd:auto_generated|ram_block   ; M10K ; Simple Dual Port ; 8    ; 65536     ;
; |gpu_int4|u_gpu|removed_ram|altsyncram_ef01:auto_generated|ram_block    ; M10K ; Single Port      ; 8    ; 32768     ;
+-------------------------------------------------------------------------+------+------------------+------+-----------+
",
    )
    .unwrap();
    fs::write(
        cand_top.path().join("output_files/core.map.rpt"),
        "\
Info (276014): Found 3 instances of uninferred RAM logic
    Info (276009): RAM logic \"gpu|RAM\" is uninferred due to unsupported read-during-write behavior
    Info (276009): RAM logic \"gpu|RAM_0\" is uninferred due to unsupported read-during-write behavior
    Info (276009): RAM logic \"gpu|RAM_1\" is uninferred due to unsupported read-during-write behavior
",
    )
    .unwrap();
    fs::write(
        cand_top.path().join("output_files/core.fit.rpt"),
        "\
+---------------------------------+-----------------------+
; Device                          ; 5CEBA4F23C8           ;
; M10K blocks                     ; 16 / 176 ( 9 % )      ;
+---------------------------------+-----------------------+
+-----------------------------------------------------------------------------------------------------------------------+
; Fitter RAM Summary                                                                                                    ;
+--------------------------------------------------------------------------+------+------------------+------+-----------+
; Name                                                                     ; Type ; Mode             ; M10K ; Size      ;
+--------------------------------------------------------------------------+------+------------------+------+-----------+
; |gpu_int5n:top|u_gpu|d1_1_RAM_rtl_0|altsyncram_qrst:auto_generated|ALTSYNCRAM ; M10K ; Simple Dual Port ; 8    ; 65536     ;
; |gpu_int5n|u_gpu|d2_RAM_rtl_0|altsyncram_wxyz:auto_generated|ram_block   ; M10K ; Simple Dual Port ; 8    ; 65536     ;
+--------------------------------------------------------------------------+------+------------------+------+-----------+
",
    )
    .unwrap();

    let tier_cmp = tool_call(
        4,
        "pocket_quartus_compare",
        json!({ "baseline_dir": base_top.path(), "candidate_dir": cand_top.path() }),
        None,
    );
    assert_eq!(tier_cmp["isError"], false);
    let tsc = &tier_cmp["structuredContent"];
    assert_eq!(tsc["ram_diffs"]["added_count"], 0);
    assert_eq!(tsc["ram_diffs"]["removed_count"], 1);
    assert_eq!(tsc["ram_diffs"]["unchanged_count"], 2);
    let hl_joined = tsc["highlights"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(hl_joined.contains("gpu|RAM"), "{hl_joined}");
    assert!(hl_joined.contains("gpu|RAM_0"), "{hl_joined}");
    assert!(hl_joined.contains("gpu|RAM_1"), "{hl_joined}");

    // Tier 4 structural stem matching: p3d_4x_fx3|map_14|result_93_RAM_rtl_0 vs p3d_4x_fx5|map_15|result_95_RAM_rtl_0
    // pairs cleanly while genuine new small RAM `t_2` shows as +1 added, plus Registers & MLAB highlights.
    let base_stem = ScratchDir::new("apdt-q-stem-base");
    let cand_stem = ScratchDir::new("apdt-q-stem-cand");
    fs::create_dir_all(base_stem.path().join("output_files")).unwrap();
    fs::create_dir_all(cand_stem.path().join("output_files")).unwrap();
    fs::write(
        base_stem.path().join("output_files/core.fit.rpt"),
        "\
+---------------------------------+-----------------------+
; Device                          ; 5CEBA4F23C8           ;
; Logic utilization (in ALMs)     ; 9,100 / 18,480 ( 49 % ) ;
; Total registers                 ; 12906                 ;
; M10K blocks                     ; 16 / 176 ( 9 % )      ;
+---------------------------------+-----------------------+
+----------------------------------------------------------------------------------------------------------------------+
; Fitter RAM Summary                                                                                                   ;
+-------------------------------------------------------------------------+------+------------------+------+-----------+
; Name                                                                    ; Type ; Mode             ; M10K ; Size      ;
+-------------------------------------------------------------------------+------+------------------+------+-----------+
; |gpu_int4|p3d_4x_fx3|map_14|result_93_RAM_rtl_0|altsyncram_ab12         ; M10K ; Simple Dual Port ; 8    ; 65536     ;
; |gpu_int4|p3d_4x_fx3|map_14|result_93_RAM_rtl_1|altsyncram_cd34         ; M10K ; Simple Dual Port ; 8    ; 65536     ;
+-------------------------------------------------------------------------+------+------------------+------+-----------+
",
    )
    .unwrap();
    fs::write(
        cand_stem.path().join("output_files/core.fit.rpt"),
        "\
+---------------------------------+-----------------------+
; Device                          ; 5CEBA4F23C8           ;
; Logic utilization (in ALMs)     ; 9,000 / 18,480 ( 49 % ) ;
; Total registers                 ; 12000                 ;
; M10K blocks                     ; 18 / 176 ( 10 % )     ;
; Total MLAB memory bits          ; 936                   ;
+---------------------------------+-----------------------+
+----------------------------------------------------------------------------------------------------------------------+
; Fitter RAM Summary                                                                                                   ;
+-------------------------------------------------------------------------+------+------------------+------+-----------+
; Name                                                                    ; Type ; Mode             ; M10K ; Size      ;
+-------------------------------------------------------------------------+------+------------------+------+-----------+
; |gpu_int5n|p3d_4x_fx5|map_15|result_95_RAM_rtl_0|altsyncram_ef56        ; M10K ; Simple Dual Port ; 8    ; 65536     ;
; |gpu_int5n|p3d_4x_fx5|map_15|result_95_RAM_rtl_1|altsyncram_gh78        ; M10K ; Simple Dual Port ; 8    ; 65536     ;
; |gpu_int5n|p3d_4x_fx5|t_2|altsyncram_ij90:auto_generated|ram_block      ; M10K ; Single Port      ; 2    ; 4096      ;
+-------------------------------------------------------------------------+------+------------------+------+-----------+
",
    )
    .unwrap();

    let stem_cmp = tool_call(
        5,
        "pocket_quartus_compare",
        json!({ "baseline_dir": base_stem.path(), "candidate_dir": cand_stem.path() }),
        None,
    );
    assert_eq!(stem_cmp["isError"], false);
    let ssc = &stem_cmp["structuredContent"];
    assert_eq!(ssc["ram_diffs"]["added_count"], 1, "{ssc}");
    assert_eq!(ssc["ram_diffs"]["removed_count"], 0, "{ssc}");
    assert_eq!(ssc["ram_diffs"]["unchanged_count"], 2, "{ssc}");
    let shl = ssc["highlights"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(shl.contains("Registers: -906 (12906 -> 12000)"), "{shl}");
    assert!(shl.contains("MLAB bits: +936 (936 bits)"), "{shl}");
}

#[test]
fn quartus_fit_run_script_is_valid_posix_sh_with_and_without_prep_flags() {
    use apdt_core::quartus_fit::{
        build_qsf_prep_snippet, build_sanitize_identifiers_snippet, render_run_script,
    };

    let bare_script = render_run_script(
        "fit-1796220000-core",
        "/var/tmp/apdt-quartus-jobs/fit-1796220000-core",
        "/home/taualpha/builds/core",
        None,
        "/tmp/apdt-quartus-fit.lock",
        "/tmp/apdt-quartus-fit.lock.holder",
        "core",
        None,
        "",
        "",
        "quartus_sh --flow compile 'core.qpf'",
    );
    assert!(
        !bare_script.contains("(\n\n)"),
        "empty subshell causes POSIX sh syntax error:\n{bare_script}"
    );
    assert!(bare_script.contains("MY_SLOT=''"));

    let full_san = build_sanitize_identifiers_snippet(&["rtl/top.v".into()]);
    let full_prep = build_qsf_prep_snippet(
        Some("core.qpf"),
        None,
        Some("gpu_int5"),
        true,
        Some(7),
        Some("HIGH PERFORMANCE EFFORT"),
        &[("SMART_RECOMPILE".into(), "ON".into())],
        &["rtl/top.v".into()],
        &["rtl/timing.sdc".into()],
    );
    let full_script = render_run_script(
        "fit-1796220001-gpu",
        "/var/tmp/apdt-quartus-jobs/fit-1796220001-gpu",
        "/home/taualpha/builds/gpu",
        Some("src/fpga"),
        "/tmp/apdt-quartus-fit.lock",
        "/tmp/apdt-quartus-fit.lock.holder",
        "gpu",
        Some("/opt/intelFPGA/22.1/quartus/bin"),
        &full_san,
        &full_prep,
        "quartus_sh --flow compile 'gpu_int5.qpf'",
    );
    assert!(full_script.contains("TOP_LEVEL_ENTITY gpu_int5"));
    assert!(full_script.contains("PROJECT_SUBDIR='src/fpga'"));

    #[cfg(unix)]
    {
        use std::process::Command;
        let dir = ScratchDir::new("apdt-run-sh-syntax");
        for (name, script) in [("bare.sh", &bare_script), ("full.sh", &full_script)] {
            let path = dir.path().join(name);
            fs::write(&path, script).unwrap();
            // `sh` is dash on Debian/Ubuntu VMs, so check with it too where it is installed.
            for shell in ["/bin/sh", "/bin/dash"] {
                if !std::path::Path::new(shell).exists() {
                    continue;
                }
                let out = Command::new(shell)
                    .arg("-n")
                    .arg(&path)
                    .output()
                    .unwrap_or_else(|e| panic!("run {shell} -n: {e}"));
                assert!(
                    out.status.success(),
                    "{name} failed POSIX {shell} syntax check:\nstderr: {}\nscript:\n{script}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
        }
    }
}

#[test]
fn quartus_active_fits_parses_phases_flow_rpt_agent_and_branch() {
    use apdt_core::{
        mcp::{normalize_agent_name, with_caller_agent},
        quartus_fit::{
            detect_caller_agent, detect_git_project_and_branch, parse_active_fits,
            parse_elapsed_secs,
        },
    };

    assert_eq!(parse_elapsed_secs("01:46"), Some(106));
    assert_eq!(parse_elapsed_secs("01:03:30"), Some(3810));
    assert_eq!(parse_elapsed_secs("1-02:03:04"), Some(93784));

    assert_eq!(normalize_agent_name("Claude Code"), "claude-code");
    assert_eq!(normalize_agent_name("OpenAI Codex CLI"), "codex");
    assert_eq!(normalize_agent_name("Antigravity 2.0"), "antigravity");
    assert_eq!(normalize_agent_name("gemini-cli"), "gemini-cli");

    with_caller_agent(Some("Antigravity"), || {
        assert_eq!(detect_caller_agent(None), "antigravity");
        assert_eq!(detect_caller_agent(Some("claude")), "claude-code");
    });

    let repo_dir = ScratchDir::new("apdt-git-repo");
    fs::create_dir_all(repo_dir.path().join(".git")).unwrap();
    fs::write(
        repo_dir.path().join(".git/HEAD"),
        "ref: refs/heads/feat/quartus-phases\n",
    )
    .unwrap();
    let nested = repo_dir.path().join("src/fpga");
    fs::create_dir_all(&nested).unwrap();
    let (proj, branch) = detect_git_project_and_branch(Some(&nested.to_string_lossy()));
    assert_eq!(
        proj.as_deref(),
        repo_dir.path().file_name().and_then(|n| n.to_str())
    );
    assert_eq!(branch.as_deref(), Some("feat/quartus-phases"));

    let sample = "\
---APDT_JOBS_START---
fit-1796300000-probe_area90|running|probe_area90|/home/taualpha/tau-local/probe_area90|2026-12-03T11:34:00Z||2026-12-03T11:34:02Z||claude-code|dethrace-clash|feat/gpu-int5
---APDT_JOBS_END---
---APDT_JOB_PIDS_START---
fit-1796300000-probe_area90\tprobe_area90\t205400\t205422
---APDT_JOB_PIDS_END---
---APDT_PROC_DETAIL_START---
205422 205400 taualpha 0.1 1.8 01:03:30 quartus_sh --flow compile probe.qpf -c probe
258692 205422 taualpha 152.0 13.0 01:46 quartus_sta --ipc_flow=15 --ipc_mode --smart probe -c probe
---APDT_PROC_DETAIL_END---
---APDT_FIT_TELEMETRY_START---
FIT_JOB\tfit-1796300000-probe_area90\tprobe_area90\t2026-12-03T11:34:02Z\t/home/taualpha/tau-local/probe_area90\t\tclaude-code\tdethrace-clash\tfeat/gpu-int5
RPT\t; Flow Elapsed Time ;;;
RPT\t; Analysis & Synthesis ; 00:03:18 ; 3.4 ; 5180 MB ;
RPT\t; Fitter ; 00:57:54 ; 2.9 ; 7420 MB ;
RPT\t; Assembler ; 00:00:22 ; 1.0 ; 4910 MB ;
RPT\t; Total ; 01:01:34 ; -- ; -- ;
MIL\tInfo: Quartus Prime Fitter was successful. 0 errors, 3 warnings
MIL\tInfo: Fitter placement operations ending: elapsed time is 00:11:42
MIL\tInfo: Running Quartus Prime Timing Analyzer
TAIL\tInfo (332104): Reading SDC File: probe.sdc
FIT_END
---APDT_FIT_TELEMETRY_END---
";

    let fits = parse_active_fits(sample);
    assert_eq!(fits.len(), 1);
    let fit = &fits[0];
    assert_eq!(fit.source, "apdt");
    assert_eq!(fit.agent.as_deref(), Some("claude-code"));
    assert_eq!(fit.project_name.as_deref(), Some("dethrace-clash"));
    assert_eq!(fit.git_branch.as_deref(), Some("feat/gpu-int5"));
    assert_eq!(fit.project.as_deref(), Some("probe.qpf"));
    assert_eq!(fit.revision.as_deref(), Some("probe"));
    assert_eq!(fit.current_phase.as_deref(), Some("sta"));
    assert_eq!(fit.current_phase_label.as_deref(), Some("Timing Analyzer"));
    assert_eq!(fit.total_elapsed.as_deref(), Some("01:03:30"));
    assert_eq!(fit.phases.len(), 4);
    assert_eq!(fit.phases[0].state, "done");
    assert_eq!(fit.phases[0].elapsed.as_deref(), Some("03:18"));
    assert_eq!(fit.phases[1].state, "done");
    assert_eq!(fit.phases[1].peak_memory.as_deref(), Some("7420 MB"));
    assert_eq!(fit.phases[2].state, "done");
    assert_eq!(fit.phases[3].state, "running");
    assert_eq!(fit.phases[3].elapsed.as_deref(), Some("01:46"));
    assert_eq!(fit.log_tail.len(), 1);
}

#[test]
fn quartus_fit_status_telemetry_parses_resources_folders_and_owners() {
    use apdt_core::quartus_fit::{
        CmdOut, FitStatusInput, QuartusVmConfig, SshConn, SshTransport, check_status,
        parse_status_telemetry, write_vm_config,
    };
    use std::cell::RefCell;

    let sample_stdout = "\
---APDT_JOB_PIDS_START---
fit-1796220100-gpu_int5n\tgpu_int5n\t4120\t4135
---APDT_JOB_PIDS_END---
---APDT_PROC_DETAIL_START---
 4135  4120 taualpha 196.4 38.2 04:18 quartus_sh --flow compile gpu_int5n.qpf
 4148  4135 taualpha 240.1 41.0 03:50 quartus_fit --64bit gpu_int5n
 5012     1 otherdev  98.1 14.5 18:02 quartus_map spectrumdeck-m0-map
---APDT_PROC_DETAIL_END---
---APDT_SYS_START---
CPU_CORES=4
LOAD_1M=3.12
LOAD_5M=2.65
LOAD_15M=1.98
MEM_TOTAL_MB=16384
MEM_USED_MB=10840
MEM_AVAIL_MB=5544
SWAP_TOTAL_MB=2048
SWAP_USED_MB=192
DISK_PATH=/home/taualpha/fpga-builds
DISK_TOTAL_KB=67108864
DISK_USED_KB=50987008
DISK_AVAIL_KB=16121856
DISK_PCT=76
DISK_MOUNT=/
---APDT_SYS_END---
---APDT_FOLDERS_START---
1840000\t/home/taualpha/fpga-builds/gpu_int4
4403200\t/home/taualpha/fpga-builds/gpu_int5n
148000\t/var/tmp/apdt-quartus-jobs
---APDT_FOLDERS_END---
";

    let (procs, res_opt) = parse_status_telemetry(sample_stdout);
    assert_eq!(procs.len(), 3);
    assert_eq!(procs[0].source, "apdt");
    assert_eq!(procs[0].job_id.as_deref(), Some("fit-1796220100-gpu_int5n"));
    assert_eq!(procs[0].job_label.as_deref(), Some("gpu_int5n"));
    assert_eq!(procs[1].source, "apdt");
    assert_eq!(procs[1].user, "taualpha");
    assert_eq!(procs[2].source, "external");
    assert_eq!(procs[2].user, "otherdev");
    assert!(procs[2].job_id.is_none());

    let res = res_opt.expect("parsed VmResources");
    assert_eq!(res.cpu_cores, Some(4));
    assert_eq!(res.load_1m, Some(3.12));
    assert_eq!(res.mem_total_mb, Some(16384));
    assert_eq!(res.mem_used_mb, Some(10840));
    assert_eq!(res.swap_used_mb, Some(192));
    assert_eq!(res.disk_used_percent, Some(76));
    assert_eq!(res.folders.len(), 3);
    // Folders must be sorted largest-first regardless of input order
    assert_eq!(res.folders[0].name, "gpu_int5n");
    assert_eq!(res.folders[0].size_kb, 4403200);
    assert_eq!(res.folders[2].name, "apdt-quartus-jobs");

    // Partial mid-line log termination must never leak `---APDT_LOG_END---` into log_tail
    struct PartialLogTransport(RefCell<String>);
    impl SshTransport for PartialLogTransport {
        fn run_ssh(&self, _conn: &SshConn, _script: &str) -> Result<CmdOut, apdt_core::TauError> {
            Ok(CmdOut {
                status: 0,
                stdout: self.0.borrow().clone(),
                stderr: String::new(),
            })
        }
        fn rsync_upload(
            &self,
            _conn: &SshConn,
            _local_dir: &Path,
            _remote_dir: &str,
            _excludes: &[String],
        ) -> Result<(), apdt_core::TauError> {
            Ok(())
        }
        fn pull_outputs(
            &self,
            _conn: &SshConn,
            _remote_output_dir: &str,
            _local_out_dir: &Path,
            _include_rbf: bool,
            _extra_files: &[String],
        ) -> Result<Vec<String>, apdt_core::TauError> {
            Ok(Vec::new())
        }
    }

    let cfg_dir = ScratchDir::new("apdt-log-sentinel");
    write_vm_config(
        cfg_dir.path(),
        &QuartusVmConfig {
            host: Some("taualpha@127.0.0.1".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let tr = PartialLogTransport(RefCell::new(
        "---APDT_LOCK_START---\nLOCK_BUSY=1\n---APDT_LOCK_END---\n\
         ---APDT_PROCS_START---\n---APDT_PROCS_END---\n\
         ---APDT_META_START---\nJOB_ID=fit-1-core\nSTATE=running\n---APDT_META_END---\n\
         ---APDT_STATUS_START---\nCANCELED=0\nALIVE=1\n---APDT_STATUS_END---\n\
         ---APDT_LOG_START---\nInfo (10001): compiling\nInfo (---APDT_LOG_END---\n"
            .into(),
    ));
    let st = check_status(
        &tr,
        cfg_dir.path(),
        &FitStatusInput {
            job_id: Some("fit-1-core".into()),
            ..Default::default()
        },
    )
    .expect("check partial log tail");
    assert_eq!(st.log_tail, vec!["Info (10001): compiling", "Info ("]);
}

#[test]
fn quartus_compare_detects_clash_chain_shift_and_dimension_renames() {
    let base_chain = ScratchDir::new("apdt-q-chain-base");
    let cand_chain = ScratchDir::new("apdt-q-chain-cand");
    fs::create_dir_all(base_chain.path().join("output_files")).unwrap();
    fs::create_dir_all(cand_chain.path().join("output_files")).unwrap();

    fs::write(
        base_chain.path().join("output_files/core.fit.rpt"),
        "\
+-------------------------------------------------------------------------------------------------------------------------------------------+
; Fitter RAM Summary                                                                                                                        ;
+-------------------------------------------------------------------+------+------------------+------+-------+--------------+---------------+
; Name                                                              ; Type ; Mode             ; M10K ; Size  ; Port A Depth ; Port A Width  ;
+-------------------------------------------------------------------+------+------------------+------+-------+--------------+---------------+
; |gpu_int4|d1_1_RAM_rtl_0|altsyncram_ab12:auto_generated|ram_block ; M10K ; Simple Dual Port ; 2    ; 16384 ; 512          ; 32            ;
; |gpu_int4|d1_3_RAM_rtl_0|altsyncram_cd34:auto_generated|ram_block ; M10K ; Simple Dual Port ; 1    ; 8192  ; 256          ; 32            ;
+-------------------------------------------------------------------+------+------------------+------+-------+--------------+---------------+
",
    )
    .unwrap();
    fs::write(
        cand_chain.path().join("output_files/core.fit.rpt"),
        "\
+--------------------------------------------------------------------------------------------------------------------------------------------+
; Fitter RAM Summary                                                                                                                         ;
+--------------------------------------------------------------------+------+------------------+------+-------+--------------+---------------+
; Name                                                               ; Type ; Mode             ; M10K ; Size  ; Port A Depth ; Port A Width  ;
+--------------------------------------------------------------------+------+------------------+------+-------+--------------+---------------+
; |gpu_int5n|d1_3_RAM_rtl_0|altsyncram_ef56:auto_generated|ram_block ; M10K ; Simple Dual Port ; 2    ; 16384 ; 512          ; 32            ;
; |gpu_int5n|d1_6_RAM_rtl_0|altsyncram_gh78:auto_generated|ram_block ; M10K ; Simple Dual Port ; 1    ; 8192  ; 256          ; 32            ;
+--------------------------------------------------------------------+------+------------------+------+-------+--------------+---------------+
",
    )
    .unwrap();

    let chain_res = tool_call(
        6,
        "pocket_quartus_compare",
        json!({ "baseline_dir": base_chain.path(), "candidate_dir": cand_chain.path() }),
        None,
    );
    assert_eq!(chain_res["isError"], false);
    let csc = &chain_res["structuredContent"];
    assert_eq!(csc["ram_diffs"]["added_count"], 0, "{csc}");
    assert_eq!(csc["ram_diffs"]["removed_count"], 0, "{csc}");
    assert_eq!(csc["ram_diffs"]["changed_count"], 0, "{csc}");
    assert_eq!(csc["ram_diffs"]["renamed_count"], 2, "{csc}");
    let entries = csc["ram_diffs"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "{csc}");
    assert!(entries.iter().all(|e| e["status"] == "renamed"), "{csc}");

    // 2-way exact-dimension rename alongside a genuine +1 M10K added block
    let base_two = ScratchDir::new("apdt-q-ren2-base");
    let cand_two = ScratchDir::new("apdt-q-ren2-cand");
    fs::create_dir_all(base_two.path().join("output_files")).unwrap();
    fs::create_dir_all(cand_two.path().join("output_files")).unwrap();

    fs::write(
        base_two.path().join("output_files/core.fit.rpt"),
        "\
+-------------------------------------------------------------------------------------------------------------------------------------------+
; Fitter RAM Summary                                                                                                                        ;
+-------------------------------------------------------------------+------+------------------+------+-------+--------------+---------------+
; Name                                                              ; Type ; Mode             ; M10K ; Size  ; Port A Depth ; Port A Width  ;
+-------------------------------------------------------------------+------+------------------+------+-------+--------------+---------------+
; |gpu_int4|old_fifo|d1_2_RAM_rtl_0|altsyncram_aa11                 ; M10K ; Simple Dual Port ; 2    ; 16384 ; 512          ; 32            ;
+-------------------------------------------------------------------+------+------------------+------+-------+--------------+---------------+
",
    )
    .unwrap();
    fs::write(
        cand_two.path().join("output_files/core.fit.rpt"),
        "\
+-------------------------------------------------------------------------------------------------------------------------------------------+
; Fitter RAM Summary                                                                                                                        ;
+-------------------------------------------------------------------+------+------------------+------+-------+--------------+---------------+
; Name                                                              ; Type ; Mode             ; M10K ; Size  ; Port A Depth ; Port A Width  ;
+-------------------------------------------------------------------+------+------------------+------+-------+--------------+---------------+
; |gpu_int5n|new_fifo|d1_9_RAM_rtl_0|altsyncram_bb22                ; M10K ; Simple Dual Port ; 2    ; 16384 ; 512          ; 32            ;
; |gpu_int5n|t_2_RAM_rtl_0|altsyncram_cc33                          ; M10K ; Single Port      ; 1    ; 4096  ; 128          ; 32            ;
+-------------------------------------------------------------------+------+------------------+------+-------+--------------+---------------+
",
    )
    .unwrap();

    let two_res = tool_call(
        7,
        "pocket_quartus_compare",
        json!({ "baseline_dir": base_two.path(), "candidate_dir": cand_two.path() }),
        None,
    );
    assert_eq!(two_res["isError"], false);
    let tsc = &two_res["structuredContent"];
    assert_eq!(tsc["ram_diffs"]["added_count"], 1, "{tsc}");
    assert_eq!(tsc["ram_diffs"]["removed_count"], 0, "{tsc}");
    assert_eq!(tsc["ram_diffs"]["changed_count"], 0, "{tsc}");
    assert_eq!(tsc["ram_diffs"]["renamed_count"], 1, "{tsc}");
    assert_eq!(tsc["ram_diffs"]["added_m10k_delta"], 1, "{tsc}");
    assert_eq!(tsc["ram_diffs"]["renamed_m10k_delta"], 0, "{tsc}");
    let hl = tsc["highlights"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        hl.contains("+1 added (+1 M10K), 0 removed, 0 changed, 1 renamed (0 M10K)"),
        "{hl}"
    );
    assert!(
        hl.contains("top: |gpu_int5n|t_2_RAM_rtl_0|altsyncram_cc33 +1 M10K"),
        "{hl}"
    );
}

#[test]
fn quartus_fit_isolates_remote_dir_handles_relative_project_and_extra_pull_files() {
    use apdt_core::quartus_fit::{
        CmdOut, PullFitInput, QuartusVmConfig, SshConn, SshTransport, StartFitInput, pull_fit,
        start_fit, validate_pull_glob, write_vm_config,
    };
    use std::cell::RefCell;

    struct IsolationMock {
        scripts: RefCell<Vec<String>>,
        uploads: RefCell<Vec<String>>,
        pulls: RefCell<Vec<(String, Vec<String>)>>,
        meta_reply: RefCell<String>,
    }

    impl SshTransport for IsolationMock {
        fn run_ssh(
            &self,
            _conn: &SshConn,
            remote_script: &str,
        ) -> Result<CmdOut, apdt_core::TauError> {
            self.scripts.borrow_mut().push(remote_script.to_string());
            Ok(CmdOut {
                status: 0,
                stdout: self.meta_reply.borrow().clone(),
                stderr: String::new(),
            })
        }

        fn rsync_upload(
            &self,
            _conn: &SshConn,
            _local_dir: &Path,
            remote_dir: &str,
            _excludes: &[String],
        ) -> Result<(), apdt_core::TauError> {
            self.uploads.borrow_mut().push(remote_dir.to_string());
            Ok(())
        }

        fn pull_outputs(
            &self,
            _conn: &SshConn,
            remote_output_dir: &str,
            local_out_dir: &Path,
            _include_rbf: bool,
            extra_files: &[String],
        ) -> Result<Vec<String>, apdt_core::TauError> {
            self.pulls
                .borrow_mut()
                .push((remote_output_dir.to_string(), extra_files.to_vec()));
            fs::create_dir_all(local_out_dir).unwrap();
            let log_p = local_out_dir.join("post_map_sta.log");
            fs::write(&log_p, "STA ok\n").unwrap();
            Ok(vec![log_p.to_string_lossy().into_owned()])
        }
    }

    let cfg_dir = ScratchDir::new("apdt-qfit-iso-cfg");
    let local_proj = ScratchDir::new("apdt-qfit-iso-proj");
    let out_dir = ScratchDir::new("apdt-qfit-iso-out");
    write_vm_config(
        cfg_dir.path(),
        &QuartusVmConfig {
            host: Some("taualpha@127.0.0.1".into()),
            remote_base_dir: Some("/home/taualpha/builds".into()),
            ..Default::default()
        },
    )
    .unwrap();

    let tr = IsolationMock {
        scripts: RefCell::new(Vec::new()),
        uploads: RefCell::new(Vec::new()),
        pulls: RefCell::new(Vec::new()),
        meta_reply: RefCell::new(String::new()),
    };

    // 1. Two consecutive jobs from the same local_src get isolated per-job remote_dir values
    let a = start_fit(
        &tr,
        cfg_dir.path(),
        &StartFitInput {
            local_src: Some(local_proj.path().to_string_lossy().into_owned()),
            project: Some("src/fpga/ap_core.qpf".into()),
            ..Default::default()
        },
    )
    .expect("start fit A");
    let b = start_fit(
        &tr,
        cfg_dir.path(),
        &StartFitInput {
            local_src: Some(local_proj.path().to_string_lossy().into_owned()),
            project: Some("src/fpga/ap_core.qpf".into()),
            ..Default::default()
        },
    )
    .expect("start fit B");
    assert_ne!(a.job_id, b.job_id);
    assert_ne!(a.remote_dir, b.remote_dir);
    assert!(a.remote_dir.ends_with(&a.job_id), "{}", a.remote_dir);
    assert!(b.remote_dir.ends_with(&b.job_id), "{}", b.remote_dir);
    assert_eq!(a.command, "quartus_sh --flow compile 'ap_core.qpf'");
    let script_a = tr
        .scripts
        .borrow()
        .iter()
        .find(|s| s.contains("__APDT_RUN_SH__"))
        .unwrap()
        .clone();
    assert!(script_a.contains("PROJECT_SUBDIR='src/fpga'"), "{script_a}");
    assert!(
        script_a.contains("cd \"$PROJECT_SUBDIR\" || exit 1"),
        "{script_a}"
    );

    // 2. pull_fit resolves PROJECT_SUBDIR from meta.env and forwards validated extra_files globs
    *tr.meta_reply.borrow_mut() = format!(
        "JOB_ID={}\nREMOTE_DIR={}\nPROJECT_SUBDIR=src/fpga\n",
        a.job_id, a.remote_dir
    );
    let pulled = pull_fit(
        &tr,
        cfg_dir.path(),
        &PullFitInput {
            job_id: Some(a.job_id.clone()),
            local_out_dir: out_dir.path().to_string_lossy().into_owned(),
            extra_files: vec!["post_map_sta.log".into(), "*.log".into()],
            ..Default::default()
        },
    )
    .expect("pull extra files");
    assert_eq!(
        pulled.remote_output_dir,
        format!("{}/src/fpga/output_files", a.remote_dir)
    );
    assert_eq!(
        tr.pulls.borrow()[0].1,
        vec!["post_map_sta.log".to_string(), "*.log".to_string()]
    );

    assert!(validate_pull_glob("../secret.log").is_err());
    assert!(validate_pull_glob("/etc/passwd").is_err());
    assert!(validate_pull_glob("foo;rm").is_err());
    assert!(validate_pull_glob("sub/post_map_sta.log").is_ok());
}

#[test]
fn quartus_compare_normalizes_file_paths_in_ram_and_sdc_warnings() {
    let base = ScratchDir::new("apdt-q-pathnorm-base");
    let cand = ScratchDir::new("apdt-q-pathnorm-cand");
    fs::create_dir_all(base.path().join("output_files")).unwrap();
    fs::create_dir_all(cand.path().join("output_files")).unwrap();

    fs::write(
        base.path().join("output_files/core.map.rpt"),
        "\
Info (276014): Found 1 instances of uninferred RAM logic File: /tmp/apdt-quartus-builds/fit-100/src/fpga/gpu.v Line: 42
Warning (332060): Node \"clk\" was determined to be a clock but was found without an associated clock assignment. File: /tmp/apdt-quartus-builds/fit-100/src/fpga/core.sdc Line: 7
",
    )
    .unwrap();
    fs::write(
        cand.path().join("output_files/core.map.rpt"),
        "\
Info (276014): Found 1 instances of uninferred RAM logic File: /tmp/apdt-quartus-builds/fit-200/src/fpga/gpu.v Line: 42
Warning (332060): Node \"clk\" was determined to be a clock but was found without an associated clock assignment. File: /tmp/apdt-quartus-builds/fit-200/src/fpga/core.sdc Line: 7
",
    )
    .unwrap();

    let cmp = tool_call(
        8,
        "pocket_quartus_compare",
        json!({ "baseline_dir": base.path(), "candidate_dir": cand.path() }),
        None,
    );
    assert_eq!(cmp["isError"], false);
    let sc = &cmp["structuredContent"];
    assert_eq!(sc["warnings"]["new_ram_warnings"], json!([]), "{sc}");
    assert_eq!(sc["warnings"]["resolved_ram_warnings_count"], 0, "{sc}");
    assert_eq!(sc["warnings"]["new_sdc_warnings"], json!([]), "{sc}");
    assert_eq!(sc["warnings"]["resolved_sdc_warnings_count"], 0, "{sc}");
}

#[test]
fn pocket_card_install_preserves_and_skips_assets() {
    let dir = ScratchDir::new("apdt-card-preserve-assets");
    let raw = dir.path().join("core.rbf");
    fs::write(&raw, vec![0xA5u8; 512]).unwrap();

    // First build a baseline scaffold zip, then repackage with custom Assets entries.
    let base_zip = dir.path().join("base.zip");
    let pkg_zip = dir.path().join("alfatreze.SpectrumDeck.zip");
    let sc = tool_call(
        1,
        "pocket_package_scaffold",
        json!({
            "spec": {
                "author": "alfatreze",
                "shortname": "SpectrumDeck",
                "platform_id": "spectrumdeck",
                "version": "1.2.0",
                "date_release": "2026-12-02",
                "rbf_path": raw
            },
            "dest": base_zip
        }),
        None,
    );
    assert_eq!(sc["isError"], false);

    {
        let src_file = fs::File::open(&base_zip).unwrap();
        let mut src = zip::ZipArchive::new(src_file).unwrap();
        let dst_file = fs::File::create(&pkg_zip).unwrap();
        let mut dst = zip::ZipWriter::new(dst_file);
        let opts = zip::write::SimpleFileOptions::default();
        for i in 0..src.len() {
            let mut e = src.by_index(i).unwrap();
            if e.is_dir() {
                continue;
            }
            let mut buf = Vec::new();
            e.read_to_end(&mut buf).unwrap();
            dst.start_file(e.name(), opts).unwrap();
            dst.write_all(&buf).unwrap();
        }
        for (rel, bytes) in [
            (
                "Assets/spectrumdeck/alfatreze.SpectrumDeck/index.bin",
                b"synthetic-index".as_slice(),
            ),
            (
                "Assets/spectrumdeck/alfatreze.SpectrumDeck/artwork.bin",
                b"synthetic-artwork".as_slice(),
            ),
            (
                "Assets/spectrumdeck/alfatreze.SpectrumDeck/new_asset.bin",
                b"brand-new-asset".as_slice(),
            ),
        ] {
            dst.start_file(rel, opts).unwrap();
            dst.write_all(bytes).unwrap();
        }
        dst.finish().unwrap();
    }

    let card = dir.path().join("Card");
    let asset_dir = card.join("Assets/spectrumdeck/alfatreze.SpectrumDeck");
    fs::create_dir_all(card.join("Cores")).unwrap();
    fs::create_dir_all(card.join("Platforms")).unwrap();
    fs::create_dir_all(&asset_dir).unwrap();
    fs::write(asset_dir.join("index.bin"), b"custom-real-index").unwrap();
    fs::write(asset_dir.join("artwork.bin"), b"custom-real-artwork").unwrap();

    let _card_guard = CARD_TEST_MUTEX.lock().unwrap_or_else(|e| e.into_inner());

    // 1. preserve_assets: keeps existing index.bin + artwork.bin, installs new_asset.bin & Cores/
    let plan_preserve = tool_call(
        2,
        "pocket_card_install_plan",
        json!({
            "zip_path": pkg_zip,
            "card_root": card,
            "preserve_assets": true,
        }),
        None,
    );
    assert_eq!(plan_preserve["isError"], false);
    let ps = &plan_preserve["structuredContent"];
    assert_eq!(ps["preserve_assets"], true);
    assert_eq!(ps["skip_assets"], false);
    assert_eq!(
        ps["skipped_asset_files"],
        json!([
            "Assets/spectrumdeck/alfatreze.SpectrumDeck/artwork.bin",
            "Assets/spectrumdeck/alfatreze.SpectrumDeck/index.bin",
        ])
    );
    let tok_preserve = ps["confirmation_token"].as_str().unwrap().to_string();

    // Omitting preserve_assets on install must refuse with ConfirmationMismatch.
    let mismatch = tool_call(
        3,
        "pocket_card_install",
        json!({
            "zip_path": pkg_zip,
            "card_root": card,
            "backup_dir": dir.path().join("BakMismatch"),
            "confirmation_token": tok_preserve,
            "confirm": true,
        }),
        None,
    );
    assert_eq!(mismatch["isError"], true);

    let inst_preserve = tool_call(
        4,
        "pocket_card_install",
        json!({
            "zip_path": pkg_zip,
            "card_root": card,
            "backup_dir": dir.path().join("BakPreserve"),
            "confirmation_token": tok_preserve,
            "confirm": true,
            "preserve_assets": true,
        }),
        None,
    );
    assert_eq!(inst_preserve["isError"], false, "{inst_preserve}");
    assert_eq!(
        fs::read(asset_dir.join("index.bin")).unwrap(),
        b"custom-real-index"
    );
    assert_eq!(
        fs::read(asset_dir.join("artwork.bin")).unwrap(),
        b"custom-real-artwork"
    );
    assert_eq!(
        fs::read(asset_dir.join("new_asset.bin")).unwrap(),
        b"brand-new-asset"
    );
    assert!(
        card.join("Cores/alfatreze.SpectrumDeck/core.json")
            .is_file()
    );
    assert_eq!(
        inst_preserve["structuredContent"]["skipped_assets"],
        json!([
            "Assets/spectrumdeck/alfatreze.SpectrumDeck/artwork.bin",
            "Assets/spectrumdeck/alfatreze.SpectrumDeck/index.bin",
        ])
    );

    // 2. skip_assets: skips ALL Assets/... entries unconditionally (even new_asset.bin after removal).
    fs::remove_file(asset_dir.join("new_asset.bin")).unwrap();
    let plan_skip = tool_call(
        5,
        "pocket_card_install_plan",
        json!({
            "zip_path": pkg_zip,
            "card_root": card,
            "skip_assets": true,
        }),
        None,
    );
    assert_eq!(plan_skip["isError"], false);
    assert_eq!(
        plan_skip["structuredContent"]["skipped_asset_files"],
        json!([
            "Assets/spectrumdeck/alfatreze.SpectrumDeck/artwork.bin",
            "Assets/spectrumdeck/alfatreze.SpectrumDeck/index.bin",
            "Assets/spectrumdeck/alfatreze.SpectrumDeck/new_asset.bin",
        ])
    );
    let tok_skip = plan_skip["structuredContent"]["confirmation_token"]
        .as_str()
        .unwrap()
        .to_string();

    let inst_skip = tool_call(
        6,
        "pocket_card_install",
        json!({
            "zip_path": pkg_zip,
            "card_root": card,
            "backup_dir": dir.path().join("BakSkip"),
            "confirmation_token": tok_skip,
            "confirm": true,
            "skip_assets": true,
        }),
        None,
    );
    assert_eq!(inst_skip["isError"], false, "{inst_skip}");
    assert_eq!(
        fs::read(asset_dir.join("index.bin")).unwrap(),
        b"custom-real-index"
    );
    assert!(!asset_dir.join("new_asset.bin").exists());
}

#[test]
fn pocket_check_card_skips_common_assets_and_filters_single_core() {
    let dir = ScratchDir::new("apdt-card-fast-scan");
    let raw = dir.path().join("core.rbf");
    fs::write(&raw, vec![0x5Au8; 512]).unwrap();
    let pkg_zip = dir.path().join("dev.FastCore.zip");

    let sc = tool_call(
        1,
        "pocket_package_scaffold",
        json!({
            "spec": {
                "author": "dev",
                "shortname": "FastCore",
                "platform_id": "fastplat",
                "version": "1.0.0",
                "date_release": "2026-12-02",
                "rbf_path": raw
            },
            "dest": pkg_zip
        }),
        None,
    );
    assert_eq!(sc["isError"], false);

    let card = dir.path().join("Card");
    fs::create_dir_all(card.join("Cores")).unwrap();
    fs::create_dir_all(card.join("Platforms")).unwrap();

    let _card_guard = CARD_TEST_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
    let plan = tool_call(
        2,
        "pocket_card_install_plan",
        json!({ "zip_path": pkg_zip, "card_root": card }),
        None,
    );
    let tok = plan["structuredContent"]["confirmation_token"]
        .as_str()
        .unwrap()
        .to_string();
    let inst = tool_call(
        3,
        "pocket_card_install",
        json!({
            "zip_path": pkg_zip,
            "card_root": card,
            "backup_dir": dir.path().join("Bak"),
            "confirmation_token": tok,
            "confirm": true,
        }),
        None,
    );
    assert_eq!(inst["isError"], false);

    // Populate heavy/illegal-name user content inside common/ directories and a second broken core.
    let nested_common = card.join("Assets/fastplat/dev.FastCore/common/sub/deep");
    fs::create_dir_all(&nested_common).unwrap();
    fs::write(nested_common.join("._junk_in_common"), b"junk").unwrap();
    fs::write(nested_common.join("user_rom.bin"), b"rom").unwrap();
    let plat_common = card.join("Assets/fastplat/common");
    fs::create_dir_all(&plat_common).unwrap();
    fs::write(plat_common.join("big_catalog.bin"), b"catalog").unwrap();

    // Also place a broken second core folder that should be untouched when filtering core_id.
    let other_core = card.join("Cores/dev.OtherBroken");
    fs::create_dir_all(&other_core).unwrap();
    fs::write(other_core.join("core.json"), b"{invalid-json").unwrap();

    // Add a valid 36x36 icon.bin so dev.FastCore has zero errors, warnings, and symptoms.
    fs::write(card.join("Cores/dev.FastCore/icon.bin"), vec![0u8; 2592]).unwrap();

    let lint = apdt_core::core_lint::lint_card_core(&card, "dev.FastCore").unwrap();
    assert_eq!(lint.errors, 0, "{:?}", lint.findings);
    assert_eq!(lint.warnings, 0, "{:?}", lint.findings);
    assert!(
        !lint.has("L14") && !lint.has("L16"),
        "expected common/ junk to be skipped: {:?}",
        lint.findings
    );

    let checked = tool_call(
        4,
        "pocket_check_card",
        json!({ "card_root": card, "core_id": "dev.FastCore" }),
        None,
    );
    assert_eq!(checked["isError"], false, "{checked}");
    assert_eq!(checked["structuredContent"]["checked_count"], 1);
    assert_eq!(checked["structuredContent"]["issue_count"], 0);
    assert_eq!(checked["structuredContent"]["core_count"], 1);
    assert_eq!(
        checked["structuredContent"]["cores"][0]["id"],
        "dev.FastCore"
    );
    assert_eq!(
        checked["structuredContent"]["cores"][0]["lint"]["errors"],
        0
    );

    let filtered_clean = tool_call(
        5,
        "pocket_check_card",
        json!({ "card_root": card, "core_id": "dev.FastCore", "only_issues": true }),
        None,
    );
    assert_eq!(filtered_clean["isError"], false, "{filtered_clean}");
    assert_eq!(filtered_clean["structuredContent"]["checked_count"], 1);
    assert_eq!(filtered_clean["structuredContent"]["issue_count"], 0);
    assert_eq!(filtered_clean["structuredContent"]["core_count"], 0);

    let missing_core = tool_call(
        6,
        "pocket_check_card",
        json!({ "card_root": card, "core_id": "dev.Missing", "only_issues": true }),
        None,
    );
    assert_eq!(missing_core["isError"], true, "{missing_core}");
}

#[test]
fn quartus_fit_upload_guard_vpin_except_update_mif_and_pull_fallback() {
    use apdt_core::quartus_fit::{
        CmdOut, PullFitInput, QuartusVmConfig, SshConn, SshTransport, StartFitInput,
        build_qsf_append_snippet, build_qsf_prep_snippet_with_except, build_update_mif_snippet,
        pull_fit, start_fit, write_vm_config,
    };
    use std::cell::RefCell;

    struct BacklogMock {
        scripts: RefCell<Vec<String>>,
        uploaded_files: RefCell<Vec<(PathBuf, String)>>,
        pull_dirs: RefCell<Vec<String>>,
        meta_reply: RefCell<String>,
        discover_reply: RefCell<String>,
        fallback_root_files: RefCell<bool>,
        busy: RefCell<bool>,
    }

    impl SshTransport for BacklogMock {
        fn run_ssh(
            &self,
            _conn: &SshConn,
            remote_script: &str,
        ) -> Result<CmdOut, apdt_core::TauError> {
            self.scripts.borrow_mut().push(remote_script.to_string());
            let stdout = if remote_script.contains("APDT_HOME") {
                "---APDT_HOME_START---\n/home/taualpha\n---APDT_HOME_END---\n".to_string()
            } else if remote_script.contains("APDT_DISCOVER") {
                self.discover_reply.borrow().clone()
            } else if remote_script.contains("APDT_LOCK_START") && *self.busy.borrow() {
                "---APDT_LOCK_START---\n\
                 LOCK_BUSY=1\n\
                 HOLDER=fit-99 gpu_int5_l1n_s2 2026-12-03T07:00:00Z 4242\n\
                 ---APDT_LOCK_END---\n\
                 ---APDT_PROCS_START---\n\
                 4243 quartus_fit gpu_int5_l1n_s2\n\
                 ---APDT_PROCS_END---\n"
                    .to_string()
            } else {
                self.meta_reply.borrow().clone()
            };
            Ok(CmdOut {
                status: 0,
                stdout,
                stderr: String::new(),
            })
        }

        fn rsync_upload(
            &self,
            _conn: &SshConn,
            _local_dir: &Path,
            _remote_dir: &str,
            _excludes: &[String],
        ) -> Result<(), apdt_core::TauError> {
            Ok(())
        }

        fn upload_file(
            &self,
            _conn: &SshConn,
            local_file: &Path,
            remote_path: &str,
        ) -> Result<(), apdt_core::TauError> {
            self.uploaded_files
                .borrow_mut()
                .push((local_file.to_path_buf(), remote_path.to_string()));
            Ok(())
        }

        fn pull_outputs(
            &self,
            _conn: &SshConn,
            remote_output_dir: &str,
            local_out_dir: &Path,
            _include_rbf: bool,
            _extra_files: &[String],
        ) -> Result<Vec<String>, apdt_core::TauError> {
            self.pull_dirs
                .borrow_mut()
                .push(remote_output_dir.to_string());
            let should_emit = remote_output_dir
                == "/home/taualpha/builds/fit-2/src/fpga/output_files"
                || (*self.fallback_root_files.borrow()
                    && !remote_output_dir.ends_with("output_files"));
            if should_emit {
                fs::create_dir_all(local_out_dir).unwrap();
                let fit_p = local_out_dir.join("ap_core.fit.rpt");
                fs::write(
                    &fit_p,
                    "+---------------------------------+-----------------------+\n\
                     ; Device                          ; 5CEBA4F23C8           ;\n\
                     ; Logic utilization (in ALMs)     ; 900 / 18,480 ( 5 % )  ;\n\
                     +---------------------------------+-----------------------+\n",
                )
                .unwrap();
                return Ok(vec![fit_p.to_string_lossy().into_owned()]);
            }
            Ok(Vec::new())
        }
    }

    let dir = ScratchDir::new("apdt-qfit-backlog");
    let cfg_dir = dir.path().join("cfg");
    let local_src = dir.path().join("src_proj");
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::create_dir_all(&local_src).unwrap();
    write_vm_config(
        &cfg_dir,
        &QuartusVmConfig {
            host: Some("taualpha@127.0.0.1".into()),
            remote_base_dir: Some("/home/taualpha/builds".into()),
            ..Default::default()
        },
    )
    .unwrap();

    let tr = BacklogMock {
        scripts: RefCell::new(Vec::new()),
        uploaded_files: RefCell::new(Vec::new()),
        pull_dirs: RefCell::new(Vec::new()),
        meta_reply: RefCell::new(String::new()),
        discover_reply: RefCell::new(String::new()),
        fallback_root_files: RefCell::new(false),
        busy: RefCell::new(false),
    };

    // 1. --verilog / --sdc upload guard refuses missing --local-src / --remote-dir, and missing local file.
    let err_no_upload = start_fit(
        &tr,
        &cfg_dir,
        &StartFitInput {
            top_entity: Some("gpu".into()),
            verilog_files: vec!["rtl/gpu.v".into()],
            ..Default::default()
        },
    )
    .expect_err("must refuse --verilog without --local-src or --remote-dir");
    assert_eq!(err_no_upload.code(), ErrorCode::InvalidPathReference);

    let err_missing_file = start_fit(
        &tr,
        &cfg_dir,
        &StartFitInput {
            local_src: Some(local_src.to_string_lossy().into_owned()),
            top_entity: Some("gpu".into()),
            verilog_files: vec!["rtl/does_not_exist.v".into()],
            ..Default::default()
        },
    )
    .expect_err("must refuse missing local --verilog file before sync");
    assert_eq!(err_missing_file.code(), ErrorCode::NotFound);

    // 2. --virtual-pins defaults to excluding clk; custom --virtual-pins-except overrides; "none" disables exclusion.
    let prep_default = build_qsf_prep_snippet_with_except(
        Some("core.qpf"),
        None,
        None,
        true,
        &[],
        None,
        None,
        &[],
        &[],
        &[],
    );
    assert!(prep_default.contains("VIRTUAL_PIN ON -to *"));
    assert!(prep_default.contains("VIRTUAL_PIN OFF -to clk"));

    let prep_custom = build_qsf_prep_snippet_with_except(
        Some("core.qpf"),
        None,
        None,
        true,
        &["clk_74a".into(), "rst_n".into()],
        None,
        None,
        &[],
        &[],
        &[],
    );
    assert!(prep_custom.contains("VIRTUAL_PIN OFF -to clk_74a"));
    assert!(prep_custom.contains("VIRTUAL_PIN OFF -to rst_n"));
    assert!(!prep_custom.contains("VIRTUAL_PIN OFF -to clk\n"));

    let prep_none = build_qsf_prep_snippet_with_except(
        Some("core.qpf"),
        None,
        None,
        true,
        &["none".into()],
        None,
        None,
        &[],
        &[],
        &[],
    );
    assert!(prep_none.contains("VIRTUAL_PIN ON -to *"));
    assert!(!prep_none.contains("VIRTUAL_PIN OFF"));

    // 3. --update-mif uploads .mif, auto-discovers db/*.ram0_sprom_*.hdl.mif, and runs quartus_cdb + quartus_asm.
    let mif_file = dir.path().join("firmware.mif");
    fs::write(&mif_file, "DEPTH = 16;\nWIDTH = 8;\nCONTENT BEGIN\nEND;\n").unwrap();

    let err_mif_no_remote = start_fit(
        &tr,
        &cfg_dir,
        &StartFitInput {
            update_mif: Some(mif_file.to_string_lossy().into_owned()),
            ..Default::default()
        },
    )
    .expect_err("must require existing --remote-dir or --local-src for --update-mif");
    assert_eq!(err_mif_no_remote.code(), ErrorCode::InvalidPathReference);

    let mif_job = start_fit(
        &tr,
        &cfg_dir,
        &StartFitInput {
            remote_dir: Some("/home/taualpha/builds/fit-prev".into()),
            project: Some("src/fpga/ap_core.qpf".into()),
            update_mif: Some(mif_file.to_string_lossy().into_owned()),
            ..Default::default()
        },
    )
    .expect("start --update-mif fit");
    assert_eq!(
        mif_job.command,
        "quartus_cdb 'ap_core' --update_mif && quartus_asm 'ap_core'"
    );
    assert_eq!(tr.uploaded_files.borrow().len(), 1);
    assert!(
        tr.uploaded_files.borrow()[0].1.ends_with("/update.mif"),
        "{:?}",
        tr.uploaded_files.borrow()
    );
    let mif_script = tr.scripts.borrow().last().unwrap().clone();
    assert!(
        mif_script.contains("db/*.ram0_sprom_*.hdl.mif"),
        "{mif_script}"
    );
    assert!(
        mif_script.contains("PROJECT_SUBDIR='src/fpga'"),
        "{mif_script}"
    );

    #[cfg_attr(not(unix), allow(unused_variables))]
    let snippet_check = build_update_mif_snippet(
        "/tmp/jobs/1/update.mif",
        "db/*.ram0_sprom_*.hdl.mif",
        "fw.mif",
    );
    #[cfg(unix)]
    {
        let sh_path = dir.path().join("mif.sh");
        fs::write(&sh_path, &snippet_check).unwrap();
        let out = std::process::Command::new("/bin/sh")
            .args(["-n", sh_path.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "invalid sh: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 4. pull_fit falls back to project root when output_files/ has 0 files, and errors if both are empty.
    *tr.meta_reply.borrow_mut() =
        "JOB_ID=fit-1\nREMOTE_DIR=/home/taualpha/builds/fit-1\nPROJECT_SUBDIR=src/fpga\n".into();
    let out_empty = dir.path().join("out_empty");
    let err_zero = pull_fit(
        &tr,
        &cfg_dir,
        &PullFitInput {
            job_id: Some("fit-1".into()),
            local_out_dir: out_empty.to_string_lossy().into_owned(),
            ..Default::default()
        },
    )
    .expect_err("must fail explicitly when 0 files are pulled");
    assert_eq!(err_zero.code(), ErrorCode::NotFound);
    assert_eq!(
        tr.pull_dirs.borrow().as_slice(),
        [
            "/home/taualpha/builds/fit-1/src/fpga/output_files",
            "/home/taualpha/builds/fit-1/src/fpga",
        ]
    );

    tr.pull_dirs.borrow_mut().clear();
    *tr.fallback_root_files.borrow_mut() = true;
    let out_ok = dir.path().join("out_ok");
    let pulled = pull_fit(
        &tr,
        &cfg_dir,
        &PullFitInput {
            job_id: Some("fit-1".into()),
            local_out_dir: out_ok.to_string_lossy().into_owned(),
            ..Default::default()
        },
    )
    .expect("must succeed via project-root fallback");
    assert_eq!(
        pulled.remote_output_dir,
        "/home/taualpha/builds/fit-1/src/fpga"
    );
    assert_eq!(pulled.pulled_files.len(), 1);
    assert_eq!(
        pulled.report.as_ref().and_then(|r| r.resources.alms_used),
        Some(900)
    );

    // 5. pull_fit recursively discovers nested output_files (e.g. --cmd compiling in src/fpga/)
    //    and rejects discovered paths outside base remote_dir.
    *tr.fallback_root_files.borrow_mut() = false;
    *tr.meta_reply.borrow_mut() = "JOB_ID=fit-2\nREMOTE_DIR=/home/taualpha/builds/fit-2\n".into();
    *tr.discover_reply.borrow_mut() =
        "---APDT_DISCOVER_START---\n/etc/x.fit.rpt\n---APDT_DISCOVER_END---\n".into();
    tr.pull_dirs.borrow_mut().clear();
    let err_outside = pull_fit(
        &tr,
        &cfg_dir,
        &PullFitInput {
            job_id: Some("fit-2".into()),
            local_out_dir: dir
                .path()
                .join("out_outside")
                .to_string_lossy()
                .into_owned(),
            ..Default::default()
        },
    )
    .expect_err("discovered path outside remote_dir must be ignored");
    assert_eq!(err_outside.code(), ErrorCode::NotFound);
    assert_eq!(
        tr.pull_dirs.borrow().as_slice(),
        [
            "/home/taualpha/builds/fit-2/output_files",
            "/home/taualpha/builds/fit-2",
        ]
    );

    *tr.discover_reply.borrow_mut() =
        "---APDT_DISCOVER_START---\n/home/taualpha/builds/fit-2/src/fpga/output_files/ap_core.fit.rpt\n---APDT_DISCOVER_END---\n"
            .into();
    tr.pull_dirs.borrow_mut().clear();
    let pulled_disc = pull_fit(
        &tr,
        &cfg_dir,
        &PullFitInput {
            job_id: Some("fit-2".into()),
            local_out_dir: dir.path().join("out_disc").to_string_lossy().into_owned(),
            ..Default::default()
        },
    )
    .expect("must succeed via recursive nested output_files discovery");
    assert!(
        pulled_disc
            .remote_output_dir
            .ends_with("src/fpga/output_files"),
        "{}",
        pulled_disc.remote_output_dir
    );
    assert_eq!(pulled_disc.pulled_files.len(), 1);

    // 6. Tilde expansion (`~` / `~/`) on --remote-dir for start_fit & pull_fit; `~other/x` rejected.
    let tilde_started = start_fit(
        &tr,
        &cfg_dir,
        &StartFitInput {
            remote_dir: Some("~/tau-local/proj".into()),
            project: Some("ap_core.qpf".into()),
            ..Default::default()
        },
    )
    .expect("start_fit expands ~/");
    assert_eq!(tilde_started.remote_dir, "/home/taualpha/tau-local/proj");
    let tilde_script = tr.scripts.borrow().last().unwrap().clone();
    assert!(
        tilde_script.contains("REMOTE_DIR='/home/taualpha/tau-local/proj'"),
        "{tilde_script}"
    );
    let err_tilde_user = start_fit(
        &tr,
        &cfg_dir,
        &StartFitInput {
            remote_dir: Some("~other/x".into()),
            project: Some("ap_core.qpf".into()),
            ..Default::default()
        },
    )
    .expect_err("~other/x must be rejected");
    assert_eq!(err_tilde_user.code(), ErrorCode::InvalidPathReference);

    tr.pull_dirs.borrow_mut().clear();
    let _ = pull_fit(
        &tr,
        &cfg_dir,
        &PullFitInput {
            remote_dir: Some("~/tau-local/proj".into()),
            local_out_dir: dir.path().join("out_tilde").to_string_lossy().into_owned(),
            ..Default::default()
        },
    );
    assert_eq!(
        tr.pull_dirs.borrow().first().map(String::as_str),
        Some("/home/taualpha/tau-local/proj/output_files")
    );

    // 7. Busy VM detection announces queued_behind in queue mode and errors in refuse mode.
    *tr.busy.borrow_mut() = true;
    let queued_res = start_fit(
        &tr,
        &cfg_dir,
        &StartFitInput {
            remote_dir: Some("/home/taualpha/builds/fit-busy".into()),
            project: Some("ap_core.qpf".into()),
            ..Default::default()
        },
    )
    .expect("queue mode succeeds while reporting vm_busy");
    assert!(queued_res.vm_busy);
    assert!(
        queued_res
            .queued_behind
            .iter()
            .any(|s| s.contains("gpu_int5_l1n_s2")),
        "{:?}",
        queued_res.queued_behind
    );

    let refused_res = start_fit(
        &tr,
        &cfg_dir,
        &StartFitInput {
            remote_dir: Some("/home/taualpha/builds/fit-busy".into()),
            project: Some("ap_core.qpf".into()),
            if_busy: Some("refuse".into()),
            ..Default::default()
        },
    )
    .expect_err("refuse mode must fail when busy");
    assert_eq!(refused_res.code(), ErrorCode::InstallRefused);
    *tr.busy.borrow_mut() = false;

    // 8. --qsf-append validates locally before SSH, uploads to qsf_append_0.txt, and emits block before overrides.
    let err_missing_append = start_fit(
        &tr,
        &cfg_dir,
        &StartFitInput {
            project: Some("ap_core.qpf".into()),
            qsf_append_files: vec![
                dir.path()
                    .join("missing_append.txt")
                    .to_string_lossy()
                    .into_owned(),
            ],
            ..Default::default()
        },
    )
    .expect_err("missing local --qsf-append file must fail before SSH");
    assert_eq!(err_missing_append.code(), ErrorCode::NotFound);

    let qsf_frag = dir.path().join("release_075_qsf_append.txt");
    fs::write(
        &qsf_frag,
        "set_global_assignment -name VERILOG_MACRO \"FOO=1\"\n",
    )
    .unwrap();
    tr.uploaded_files.borrow_mut().clear();
    let app_res = start_fit(
        &tr,
        &cfg_dir,
        &StartFitInput {
            remote_dir: Some("/home/taualpha/builds/fit-app".into()),
            project: Some("src/fpga/ap_core.qpf".into()),
            seed: Some(3),
            qsf_append_files: vec![qsf_frag.to_string_lossy().into_owned()],
            ..Default::default()
        },
    )
    .expect("start_fit with qsf_append_files");
    assert_eq!(tr.uploaded_files.borrow().len(), 1, "{app_res:?}");
    assert!(
        tr.uploaded_files.borrow()[0]
            .1
            .ends_with("/qsf_append_0.txt"),
        "{:?}",
        tr.uploaded_files.borrow()
    );
    let app_script = tr.scripts.borrow().last().unwrap().clone();
    assert!(
        app_script.contains("# apdt:qsf_append:begin"),
        "{app_script}"
    );
    assert!(app_script.contains("SEED 3"), "{app_script}");

    #[cfg_attr(not(unix), allow(unused_variables))]
    let app_snippet =
        build_qsf_append_snippet(Some("ap_core.qsf"), &["/tmp/j/qsf_append_0.txt".into()]);
    #[cfg(unix)]
    {
        let app_sh = dir.path().join("append.sh");
        fs::write(&app_sh, &app_snippet).unwrap();
        let out = std::process::Command::new("/bin/sh")
            .args(["-n", app_sh.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "invalid sh for qsf_append: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// An early rejection (declared body over the limit) is answered while the client is still sending.
/// The server must close gracefully so the client reads the 400 instead of "Connection reset".
#[test]
fn oversized_body_is_answered_not_reset_while_client_still_sends() {
    let server = McpHttpServer::start(
        McpHttpConfig {
            host: "127.0.0.1".into(),
            port: 0,
            auth_token: None,
        },
        None,
    )
    .expect("start McpHttpServer");
    let port = server.snapshot().port;
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let declared = 17 << 20; // above the 16 MiB limit
    let head = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {declared}\r\nConnection: close\r\n\r\n"
    );
    s.write_all(head.as_bytes()).unwrap();
    // Keep sending body bytes after the server has already decided to reject (ignore a late EPIPE).
    let chunk = vec![b'x'; 64 * 1024];
    for _ in 0..32 {
        if s.write_all(&chunk).is_err() {
            break;
        }
    }
    let mut out = Vec::new();
    s.read_to_end(&mut out)
        .expect("response must be readable, not a connection reset");
    let txt = String::from_utf8_lossy(&out);
    assert!(txt.starts_with("HTTP/1.1 400 "), "unexpected reply: {txt}");
}
