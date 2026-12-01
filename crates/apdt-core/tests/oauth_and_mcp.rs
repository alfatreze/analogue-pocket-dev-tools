//! Integration tests for GitHub OAuth Device Flow (`github_oauth`),
//! Package Scaffolding & Partial Patching (`package_editor`), and the
//! built-in MCP JSON-RPC 2.0 server (`mcp`).

use apdt_core::{
    ErrorCode,
    github_oauth::{self, DevicePollOutcome, OAuthClientIdSource, OAuthConfig, StoredGitHubAuth},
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
    };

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
    assert_eq!(tools.len(), 21);
    let tool_names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    for expected in [
        "pocket_skill_search",
        "pocket_skill_read",
        "pocket_skill_learn",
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
    }

    // Resources list + read
    let res_list = rpc_call(
        json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/list" }),
        Some(&callbacks),
    );
    let resources = res_list["result"]["resources"].as_array().unwrap();
    assert_eq!(resources.len(), 5);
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
    assert_eq!(
        prompts_list["result"]["prompts"].as_array().unwrap().len(),
        3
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
        skill_root: None,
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
    assert!(appended.contains("  - first-hand hardware capture (2026-12-01)"));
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

    // End-to-end pocket_skill_search / pocket_skill_read / pocket_skill_learn via MCP JSON-RPC
    let callbacks = McpCallbacks {
        submit_openfpga_core: None,
        skill_root: Some(root.to_path_buf()),
    };
    let search_res = tool_call(
        1,
        "pocket_skill_search",
        json!({ "query": "KB-079", "status": "all", "limit": 5 }),
        Some(&callbacks),
    );
    assert_eq!(search_res["isError"], false);
    assert!(
        search_res["structuredContent"]
            .as_array()
            .is_some_and(|xs| xs.iter().any(|x| x["id"] == "KB-079"))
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
    assert_eq!(skill_kb::list_learnings(root).unwrap().len(), 2);
}

fn send_http(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String, Vec<u8>) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to McpHttpServer");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set read timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .expect("set write timeout");

    let payload = body.unwrap_or("");
    let mut raw_req =
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    if body.is_some() {
        raw_req.push_str("Content-Type: application/json\r\n");
        raw_req.push_str("Accept: application/json, text/event-stream\r\n");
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

#[test]
fn mcp_http_server_endpoints_json_rpc_and_lifecycle() {
    let dir = ScratchDir::new("apdt-mcp-http");
    let callbacks = Arc::new(McpCallbacks {
        submit_openfpga_core: None,
        skill_root: Some(dir.path().to_path_buf()),
    });
    let server = McpHttpServer::start(
        McpHttpConfig {
            host: "127.0.0.1".into(),
            port: 0,
        },
        Some(callbacks),
    )
    .expect("start McpHttpServer on 127.0.0.1:0");

    let init_snap = server.snapshot();
    assert!(init_snap.running);
    assert!(init_snap.port > 0);
    assert_eq!(init_snap.request_count, 0);
    assert_eq!(
        init_snap.url,
        format!("http://127.0.0.1:{}/mcp", init_snap.port)
    );
    let port = init_snap.port;

    // 1. OPTIONS CORS preflight
    let (status, head, body) = send_http(port, "OPTIONS", "/mcp", None);
    assert_eq!(status, 204);
    assert!(body.is_empty());
    assert!(head.contains("Access-Control-Allow-Origin: *"));

    // 2. GET /health
    let (status, _, body) = send_http(port, "GET", "/health", None);
    assert_eq!(status, 200);
    let health: Value = serde_json::from_slice(&body).expect("health json");
    assert_eq!(health["status"], "ok");
    assert_eq!(health["tools"], 21);
    assert_eq!(health["resources"], 5);
    assert_eq!(health["prompts"], 3);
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

    // 6. POST /mcp initialize
    let init_req = serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": { "protocolVersion": "2024-11-05" }
    }))
    .unwrap();
    let (status, head, body) = send_http(port, "POST", "/mcp", Some(&init_req));
    assert_eq!(status, 200);
    assert!(head.contains("Mcp-Session-Id: apdt-local"));
    let init_resp: Value = serde_json::from_slice(&body).expect("initialize json");
    assert_eq!(init_resp["result"]["protocolVersion"], "2024-11-05");

    // 7. POST /mcp tools/list
    let list_req = serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list"
    }))
    .unwrap();
    let (status, _, body) = send_http(port, "POST", "/mcp", Some(&list_req));
    assert_eq!(status, 200);
    let list_resp: Value = serde_json::from_slice(&body).expect("tools/list json");
    assert_eq!(list_resp["result"]["tools"].as_array().unwrap().len(), 21);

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
        call_resp["result"]["structuredContent"]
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
    assert_eq!(snap.request_count, 4);
    assert_eq!(snap.recent_requests.len(), 4);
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
