//! Integration tests for GitHub OAuth Device Flow (`github_oauth`),
//! Package Scaffolding & Partial Patching (`package_editor`), and the
//! built-in MCP JSON-RPC 2.0 server (`mcp`).

use apdt_core::{
    ErrorCode,
    github_oauth::{self, DevicePollOutcome, OAuthClientIdSource, OAuthConfig, StoredGitHubAuth},
    mcp::{self, McpCallbacks},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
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
    let init = rpc_call(
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05" }
        }),
        None,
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
            None
        )
        .is_none()
    );

    let ping = rpc_call(json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }), None);
    assert_eq!(ping["result"], json!({}));

    let tools_resp = rpc_call(
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
        None,
    );
    let tools = tools_resp["result"]["tools"]
        .as_array()
        .expect("tools array");
    assert_eq!(tools.len(), 18);
    for t in tools {
        assert!(t["name"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(t["description"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(t["inputSchema"].is_object());
    }

    // Resources list + read
    let res_list = rpc_call(
        json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/list" }),
        None,
    );
    let resources = res_list["result"]["resources"].as_array().unwrap();
    assert_eq!(resources.len(), 3);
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
            None,
        );
        let text = read["result"]["contents"][0]["text"]
            .as_str()
            .expect("resource text");
        let parsed: Value = serde_json::from_str(text).expect("resource text is valid JSON");
        assert!(parsed.is_object() || parsed.is_array());
    }

    // Prompts list + get
    let prompts_list = rpc_call(
        json!({ "jsonrpc": "2.0", "id": 6, "method": "prompts/list" }),
        None,
    );
    assert_eq!(
        prompts_list["result"]["prompts"].as_array().unwrap().len(),
        2
    );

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
        None,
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
        None,
    );
    assert!(
        p2["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap()
            .contains("dev/openfpga-mycore")
    );

    // Unknown method -> -32601, unknown resource -> -32602
    let unknown_method = rpc_call(
        json!({ "jsonrpc": "2.0", "id": 9, "method": "nope/unknown" }),
        None,
    );
    assert_eq!(unknown_method["error"]["code"], -32601);

    let unknown_res = rpc_call(
        json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "resources/read",
            "params": { "uri": "apdt://specs/missing" }
        }),
        None,
    );
    assert_eq!(unknown_res["error"]["code"], -32602);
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
