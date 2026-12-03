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
    let server_version = frames[0]["result"]["serverInfo"]["version"]
        .as_str()
        .expect("serverInfo.version");
    assert!(
        server_version.starts_with(env!("CARGO_PKG_VERSION")) && server_version.contains('+'),
        "serverInfo.version must carry the commit: {server_version}"
    );

    assert_eq!(frames[1]["id"], 2);
    let tools = frames[1]["result"]["tools"]
        .as_array()
        .expect("tools array");
    assert_eq!(tools.len(), 42);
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

fn run_apdt_json(dir: &Path, args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .args(args)
        .env("APDT_CONFIG_DIR", dir)
        .env_remove("APDT_SKILL_DIR")
        .output()
        .unwrap_or_else(|e| panic!("failed to run apdt {args:?}: {e}"));
    assert!(
        out.status.success(),
        "apdt {args:?} failed ({:?}):\nstdout: {}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "invalid JSON from apdt {args:?}: {e}\nstdout: {}",
            String::from_utf8_lossy(&out.stdout)
        )
    })
}

#[test]
fn cli_and_mcp_stay_in_strict_1_to_1_parity() {
    use std::collections::BTreeSet;

    let out = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .args(["tools", "--json"])
        .output()
        .expect("run apdt tools --json");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let cli_entries: Vec<Value> = serde_json::from_slice(&out.stdout).expect("tools JSON array");
    let mcp_tools = apdt_core::mcp::list_tools();

    let mcp_names: BTreeSet<String> = mcp_tools
        .iter()
        .map(|t| t["name"].as_str().expect("tool name").to_string())
        .collect();
    let cli_names: BTreeSet<String> = cli_entries
        .iter()
        .map(|e| {
            let cli_cmd = e["cli"].as_str().unwrap_or("").trim();
            assert!(
                !cli_cmd.is_empty(),
                "MCP tool {} is missing a mapped CLI command",
                e["tool"]
            );
            e["tool"].as_str().expect("mapped tool name").to_string()
        })
        .collect();

    assert_eq!(cli_entries.len(), mcp_tools.len());
    assert_eq!(
        mcp_names, cli_names,
        "MCP tools and CLI parity table diverged!"
    );

    let help_out = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .arg("--help")
        .output()
        .expect("run apdt --help");
    assert!(help_out.status.success());
    let help_text = String::from_utf8_lossy(&help_out.stdout);
    let mut top_cmds: BTreeSet<String> = cli_entries
        .iter()
        .filter_map(|e| {
            e["cli"]
                .as_str()
                .and_then(|s| s.split_whitespace().next())
                .map(str::to_string)
        })
        .collect();
    for base in ["tools", "call", "mcp", "auth"] {
        top_cmds.insert(base.to_string());
    }
    for cmd in top_cmds {
        assert!(
            help_text.contains(&cmd),
            "`apdt --help` must document top-level command '{cmd}'"
        );
    }
}

#[test]
fn apdt_cli_parity_commands_roundtrip() {
    let dir = ScratchDir::new("apdt-cli-parity");
    let cfg_dir = dir.path().join("cfg");
    fs::create_dir_all(&cfg_dir).unwrap();

    // 1. Generic `apdt call` invoking an MCP tool directly
    let call_val = run_apdt_json(
        &cfg_dir,
        &[
            "call",
            "pocket_openfpga_validate_submission",
            r#"{"repository":"dev/core","title":"Test"}"#,
        ],
    );
    assert_eq!(call_val["issue_title"], "[New Core]: Test");

    // 2. Scaffold -> package open -> package edit -> build list -> card install -> verify -> check
    let raw_rbf = dir.path().join("core.rbf");
    let raw_bytes: Vec<u8> = (0..512u32).map(|i| ((i * 37 + 13) & 0xff) as u8).collect();
    fs::write(&raw_rbf, &raw_bytes).unwrap();

    let pkg_zip = dir.path().join("dev.CliCore.zip");
    let edited_zip = dir.path().join("dev.CliCore.edited.zip");
    let card_dir = dir.path().join("FakeCard");
    fs::create_dir_all(card_dir.join("Cores")).unwrap();
    fs::create_dir_all(card_dir.join("Platforms")).unwrap();

    let scaffolded = run_apdt_json(
        &cfg_dir,
        &[
            "scaffold",
            pkg_zip.to_str().unwrap(),
            "--author",
            "dev",
            "--shortname",
            "CliCore",
            "--platform",
            "cliplat",
            "--version",
            "0.1.0",
            "--rbf",
            raw_rbf.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(scaffolded["core_id"], "dev.CliCore");

    let opened = run_apdt_json(
        &cfg_dir,
        &["package", "open", pkg_zip.to_str().unwrap(), "--json"],
    );
    assert_eq!(opened["source_core_id"], "dev.CliCore");

    let edited = run_apdt_json(
        &cfg_dir,
        &[
            "package",
            "edit",
            pkg_zip.to_str().unwrap(),
            edited_zip.to_str().unwrap(),
            "--edits",
            r#"{"description":"Edited via CLI"}"#,
            "--json",
        ],
    );
    assert_eq!(edited["lint"]["errors"], 0);

    let opened_edited = run_apdt_json(
        &cfg_dir,
        &["package", "open", edited_zip.to_str().unwrap(), "--json"],
    );
    assert_eq!(opened_edited["description"], "Edited via CLI");

    let plan = run_apdt_json(
        &cfg_dir,
        &[
            "card",
            "install-plan",
            edited_zip.to_str().unwrap(),
            card_dir.to_str().unwrap(),
            "--json",
        ],
    );
    let token = plan["confirmation_token"]
        .as_str()
        .expect("confirmation_token")
        .to_string();

    let installed = run_apdt_json(
        &cfg_dir,
        &[
            "card",
            "install",
            edited_zip.to_str().unwrap(),
            card_dir.to_str().unwrap(),
            "--token",
            &token,
            "--confirm",
            "--json",
        ],
    );
    assert_eq!(installed["core_id"], "dev.CliCore");

    let verified = run_apdt_json(
        &cfg_dir,
        &[
            "verify-bitstream",
            raw_rbf.to_str().unwrap(),
            "--card",
            card_dir.to_str().unwrap(),
            "--core-id",
            "dev.CliCore",
            "--json",
        ],
    );
    assert_eq!(verified["matches"], true);

    let checked = run_apdt_json(
        &cfg_dir,
        &[
            "check-card",
            card_dir.to_str().unwrap(),
            "--core-id",
            "dev.CliCore",
            "--json",
        ],
    );
    assert_eq!(checked["checked_count"], 1);
    assert_eq!(checked["core_count"], 1);
    assert_eq!(checked["cores"][0]["id"], "dev.CliCore");
    assert_eq!(checked["cores"][0]["lint"]["errors"], 0);

    // Filtered card check with --only-issues reports checked core count cleanly in text & JSON
    fs::write(card_dir.join("Cores/dev.CliCore/icon.bin"), vec![0u8; 2592]).unwrap();
    let checked_only_txt = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .args([
            "card",
            "check",
            card_dir.to_str().unwrap(),
            "--core-id",
            "dev.CliCore",
            "--only-issues",
        ])
        .output()
        .unwrap();
    assert!(checked_only_txt.status.success());
    let only_txt = String::from_utf8_lossy(&checked_only_txt.stdout);
    assert!(only_txt.contains("1 core(s) checked"), "{only_txt}");
    assert!(only_txt.contains("0 with issues"), "{only_txt}");

    // 3. Refusal safety guards: eject non-removable / without confirm, submit without confirm
    let eject_tmp = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .args(["card", "eject", "/tmp", "--confirm"])
        .output()
        .unwrap();
    assert!(!eject_tmp.status.success());

    let eject_unconfirmed = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .args(["card", "eject", "/Volumes/Fake"])
        .output()
        .unwrap();
    assert!(!eject_unconfirmed.status.success());

    let submit_unconfirmed = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .args(["submit", "dev/core"])
        .output()
        .unwrap();
    assert!(!submit_unconfirmed.status.success());

    // 4. Skill KB + /learn lifecycle
    let skill_status = run_apdt_json(&cfg_dir, &["skill", "status", "--json"]);
    assert!(skill_status["total_docs"].as_u64().unwrap_or(0) > 0);

    let skill_list = run_apdt_json(&cfg_dir, &["skill", "list", "--limit", "5", "--json"]);
    assert_eq!(skill_list["docs"].as_array().map_or(0, Vec::len), 5);

    let skill_search = run_apdt_json(&cfg_dir, &["skill", "search", "cyclone", "--json"]);
    assert!(skill_search["count"].as_u64().unwrap_or(0) > 0);

    let skill_read = run_apdt_json(&cfg_dir, &["skill", "read", "SKILL.md", "--json"]);
    assert!(
        !skill_read["content"]
            .as_str()
            .unwrap_or("")
            .trim()
            .is_empty()
    );

    let learned = run_apdt_json(
        &cfg_dir,
        &[
            "skill",
            "learn",
            "--kind",
            "new_entry",
            "--title",
            "CLI Parity Test",
            "--applies-to",
            "all",
            "--claim",
            "CLI parity claim",
            "--evidence",
            "Verified via apdt skill learn",
            "--local-only",
            "--json",
        ],
    );
    let draft_id = learned["draft"]["id"]
        .as_str()
        .expect("draft id")
        .to_string();

    let queue = run_apdt_json(&cfg_dir, &["skill", "queue", "--json"]);
    assert_eq!(queue["count"], 1);

    let validated = run_apdt_json(&cfg_dir, &["skill", "validate", &draft_id, "--json"]);
    assert_eq!(validated["valid"], true);

    let removed = run_apdt_json(
        &cfg_dir,
        &["skill", "queue-remove", &draft_id, "--confirm", "--json"],
    );
    assert_eq!(removed["removed"], true);
}

#[test]
fn apdt_version_and_compact_quartus_summary_work_cleanly() {
    for flag_arg in ["--version", "-V"] {
        let out = Command::new(env!("CARGO_BIN_EXE_apdt"))
            .arg(flag_arg)
            .output()
            .expect("run apdt version flag");
        assert!(out.status.success());
        let txt = String::from_utf8_lossy(&out.stdout);
        assert!(txt.contains(env!("CARGO_PKG_VERSION")), "{txt}");
        assert!(txt.contains("built "), "{txt}");
    }

    let ver_json = run_apdt_json(Path::new("."), &["version", "--json"]);
    assert_eq!(ver_json["name"], "apdt");
    assert_eq!(ver_json["version"], env!("CARGO_PKG_VERSION"));
    assert!(!ver_json["git_sha"].as_str().unwrap_or("").is_empty());
    assert!(
        ver_json["build_time"].as_str().unwrap_or("").ends_with('Z'),
        "{ver_json}"
    );

    // Subcommand help must exit 0 with clear flags and detached-queueing note
    for help_args in [
        vec!["quartus-fit", "--help"],
        vec!["quartus-fit", "start", "--help"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_apdt"))
            .args(&help_args)
            .output()
            .expect("run subcommand help");
        assert!(out.status.success(), "{help_args:?}");
        let txt = String::from_utf8_lossy(&out.stdout);
        assert!(txt.contains("--virtual-pins"), "{txt}");
        assert!(txt.contains("--seed"), "{txt}");
        assert!(txt.contains("--sanitize-identifiers"), "{txt}");
        assert!(txt.contains("--if-busy"), "{txt}");
        assert!(txt.contains("setsid"), "{txt}");
    }

    // `quartus-fit start` with no args must fail with usage text (not missing host config)
    let isolated_cfg = ScratchDir::new("apdt-cli-fit-start-noargs");
    let noargs = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .args(["quartus-fit", "start"])
        .env("APDT_CONFIG_DIR", isolated_cfg.path())
        .output()
        .expect("run quartus-fit start noargs");
    assert!(!noargs.status.success());
    let noargs_err = String::from_utf8_lossy(&noargs.stderr);
    assert!(
        noargs_err.contains("usage: apdt quartus-fit start"),
        "{noargs_err}"
    );
    assert!(!noargs_err.contains("No Quartus VM host"), "{noargs_err}");

    let dir = ScratchDir::new("apdt-cli-qsum");
    let out_dir = dir.path().join("output_files");
    fs::create_dir_all(&out_dir).unwrap();
    fs::write(
        out_dir.join("core.map.rpt"),
        "Info (276014): Found 1 instances of uninferred RAM logic\n",
    )
    .unwrap();
    fs::write(
        out_dir.join("core.fit.rpt"),
        "\
+---------------------------------+-----------------------+
; Device                          ; 5CEBA4F23C8           ;
; Logic utilization (in ALMs)     ; 500 / 18,480 ( 3 % )  ;
; M10K blocks                     ; 4 / 176 ( 2 % )       ;
+---------------------------------+-----------------------+
+-------------------------------------------------------------------+
; Fitter RAM Summary                                                ;
+----------------------+------+------------------+------+-----------+
; Name                 ; Type ; Mode             ; M10K ; Size      ;
+----------------------+------+------------------+------+-----------+
; |top|u_ram|mem_0     ; M10K ; Simple Dual Port ; 4    ; 16384     ;
+----------------------+------+------------------+------+-----------+
",
    )
    .unwrap();
    fs::write(
        out_dir.join("core.sta.rpt"),
        "\
+---------------------------------------------------------+
; Slow 1100mV 85C Model Setup Summary                     ;
+---------------+---------+---------------+
; Clock         ; Slack   ; End Point TNS ;
+---------------+---------+---------------+
; clk_sys       ; 1.250   ; 0.000         ;
+---------------+---------+---------------+
",
    )
    .unwrap();

    let summary_json = run_apdt_json(
        dir.path(),
        &[
            "quartus-report",
            dir.path().to_str().unwrap(),
            "--json",
            "--summary",
            "--ram-warnings",
        ],
    );
    assert_eq!(summary_json["ram_blocks"].as_array().unwrap().len(), 0);
    assert_eq!(summary_json["ram_blocks_total"], 1);
    assert_eq!(summary_json["ram_warnings_total"], 1);
    assert_eq!(summary_json["ram_warnings"].as_array().unwrap().len(), 1);
    assert_eq!(
        summary_json["timing"]["worst_setup_corner"],
        "Slow 1100mV 85C Model"
    );

    // `apdt quartus-fit config` stores VM SSH parameters in APDT_CONFIG_DIR and validates host
    let cfg_dir = ScratchDir::new("apdt-cli-qfit");
    let vm_cfg = run_apdt_json(
        cfg_dir.path(),
        &[
            "quartus-fit",
            "config",
            "--host",
            "abel@utm-linux",
            "--port",
            "2222",
            "--remote-base",
            "/home/abel/builds",
            "--json",
        ],
    );
    assert_eq!(vm_cfg["config"]["host"], "abel@utm-linux");
    assert_eq!(vm_cfg["config"]["port"], 2222);
    assert_eq!(vm_cfg["config"]["remote_base_dir"], "/home/abel/builds");

    let bad_host = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .args(["quartus-fit", "config", "--host", "-oProxyCommand=bad"])
        .env("APDT_CONFIG_DIR", cfg_dir.path())
        .output()
        .unwrap();
    assert!(!bad_host.status.success());

    let bad_host_json = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .args([
            "quartus-fit",
            "config",
            "--host",
            "-oProxyCommand=bad",
            "--json",
        ])
        .env("APDT_CONFIG_DIR", cfg_dir.path())
        .output()
        .unwrap();
    assert!(!bad_host_json.status.success());
    let err_payload: Value = serde_json::from_slice(&bad_host_json.stdout).expect("json error");
    assert_eq!(err_payload["ok"], false);
    assert!(
        err_payload["error"]
            .as_str()
            .is_some_and(|s| s.contains("invalid SSH host")),
        "{err_payload}"
    );

    // Verify grouped `--ram-warnings` text output & `--all-ram-warnings --json`
    fs::write(
        out_dir.join("core.map.rpt"),
        "\
Info (276014): Found 1 instances of uninferred RAM logic
    Info (276009): RAM logic \"gpu|RAM_0\" is uninferred due to unsupported read-during-write behavior
Warning (14320): Synthesized away node \"gpu|u_ram_unused_0\"
",
    )
    .unwrap();
    let grouped_txt = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .args([
            "quartus-report",
            dir.path().to_str().unwrap(),
            "--ram-warnings",
        ])
        .output()
        .unwrap();
    assert!(grouped_txt.status.success());
    let stdout_txt = String::from_utf8_lossy(&grouped_txt.stdout);
    assert!(stdout_txt.contains("Info (276014) (x1)"), "{stdout_txt}");
    assert!(stdout_txt.contains("Info (276009) (x1)"), "{stdout_txt}");
    assert!(stdout_txt.contains("synthesized away"), "{stdout_txt}");

    let all_json = run_apdt_json(
        dir.path(),
        &[
            "quartus-report",
            dir.path().to_str().unwrap(),
            "--json",
            "--summary",
            "--all-ram-warnings",
        ],
    );
    assert_eq!(all_json["ram_noise_suppressed"], 0);
    assert_eq!(all_json["ram_warnings_total"], 3);

    // Verify `quartus-compare --entries` prints Registers/MLAB headlines + per-RAM entries table
    let cmp_cand = ScratchDir::new("apdt-cli-qcmp-cand");
    let cand_out = cmp_cand.path().join("output_files");
    fs::create_dir_all(&cand_out).unwrap();
    fs::write(
        out_dir.join("core.fit.rpt"),
        "\
+---------------------------------+-----------------------+
; Device                          ; 5CEBA4F23C8           ;
; Logic utilization (in ALMs)     ; 500 / 18,480 ( 3 % )  ;
; Total registers                 ; 1500                  ;
; M10K blocks                     ; 4 / 176 ( 2 % )       ;
+---------------------------------+-----------------------+
+-------------------------------------------------------------------+
; Fitter RAM Summary                                                ;
+----------------------+------+------------------+------+-----------+
; Name                 ; Type ; Mode             ; M10K ; Size      ;
+----------------------+------+------------------+------+-----------+
; |top|u_ram|mem_0     ; M10K ; Simple Dual Port ; 4    ; 16384     ;
+----------------------+------+------------------+------+-----------+
",
    )
    .unwrap();
    fs::write(
        cand_out.join("core.fit.rpt"),
        "\
+---------------------------------+-----------------------+
; Device                          ; 5CEBA4F23C8           ;
; Logic utilization (in ALMs)     ; 490 / 18,480 ( 3 % )  ;
; Total registers                 ; 1200                  ;
; M10K blocks                     ; 0 / 176 ( 0 % )       ;
; Total MLAB memory bits          ; 936                   ;
+---------------------------------+-----------------------+
+-------------------------------------------------------------------+
; Fitter RAM Summary                                                ;
+----------------------+------+------------------+------+-----------+
; Name                 ; Type ; Mode             ; M10K ; Size      ;
+----------------------+------+------------------+------+-----------+
; |top|u_ram|mem_0     ; MLAB ; Simple Dual Port ; 0    ; 936       ;
+----------------------+------+------------------+------+-----------+
",
    )
    .unwrap();
    let cmp_entries = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .args([
            "quartus-compare",
            dir.path().to_str().unwrap(),
            cmp_cand.path().to_str().unwrap(),
            "--entries",
        ])
        .output()
        .unwrap();
    assert!(cmp_entries.status.success());
    let cmp_txt = String::from_utf8_lossy(&cmp_entries.stdout);
    assert!(cmp_txt.contains("Registers: -300"), "{cmp_txt}");
    assert!(cmp_txt.contains("MLAB bits: +936"), "{cmp_txt}");
    assert!(cmp_txt.contains("RAM entries (1/1):"), "{cmp_txt}");
    assert!(cmp_txt.contains("[changed] |top|u_ram|mem_0"), "{cmp_txt}");
    assert!(cmp_txt.contains("M10K -> MLAB"), "{cmp_txt}");
}

#[test]
fn card_subcommand_help_prints_flags_and_examples() {
    for (args, expected_snippets) in [
        (
            vec!["card", "install-plan", "--help"],
            vec![
                "--preserve-assets",
                "--skip-assets",
                "--json",
                "Examples:",
                "apdt card install-plan",
            ],
        ),
        (
            vec!["card", "install", "--help"],
            vec![
                "--token",
                "--confirm",
                "--backup-dir",
                "--preserve-assets",
                "--skip-assets",
                "Examples:",
                "apdt card install",
            ],
        ),
        (
            vec!["card", "eject", "--help"],
            vec!["--confirm", "--json", "Examples:", "apdt card eject"],
        ),
        (
            vec!["card", "help", "install"],
            vec!["--token", "--preserve-assets", "--skip-assets", "Examples:"],
        ),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_apdt"))
            .args(&args)
            .output()
            .expect("run apdt card help");
        assert!(
            out.status.success(),
            "args={args:?} failed: stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            !stdout.contains("(run `apdt card --help` for all subcommands)"),
            "stub help printed for {args:?}: {stdout}"
        );
        for snippet in expected_snippets {
            assert!(
                stdout.contains(snippet),
                "missing '{snippet}' in {args:?} help:\n{stdout}"
            );
        }
    }

    let qfit_start_help = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .args(["quartus-fit", "start", "--help"])
        .output()
        .expect("run apdt quartus-fit start --help");
    assert!(qfit_start_help.status.success());
    let qfit_txt = String::from_utf8_lossy(&qfit_start_help.stdout);
    assert!(qfit_txt.contains("--qsf-append"), "{qfit_txt}");
    assert!(qfit_txt.contains("--virtual-pins-except"), "{qfit_txt}");
    assert!(qfit_txt.contains("--update-mif"), "{qfit_txt}");
}

#[test]
fn apdt_mcp_help_prints_usage_and_exits_without_starting_a_server() {
    for flag in ["--help", "-h"] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_apdt"))
            .args(["mcp", flag])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn apdt mcp --help");
        // stdin stays open: a server that wrongly started would wait on it forever.
        let started = std::time::Instant::now();
        let status = loop {
            if let Some(s) = child.try_wait().expect("poll child") {
                break s;
            }
            if started.elapsed() > std::time::Duration::from_secs(10) {
                let _ = child.kill();
                panic!("`apdt mcp {flag}` did not exit (it started the stdio server)");
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        };
        assert!(status.success(), "`apdt mcp {flag}` exits 0");
        let mut out = String::new();
        std::io::Read::read_to_string(&mut child.stdout.take().unwrap(), &mut out).unwrap();
        assert!(out.contains("Usage: apdt mcp"), "{out}");
        assert!(
            out.contains("--http") && out.contains("--lan") && out.contains("--help"),
            "{out}"
        );
    }
}

/// Every "<N> tools" / "<N> MCP tools" / "(<N> Tools)" claim in the docs and `apdt --help` must match
/// the live tool list, so a new MCP tool cannot leave a stale count behind.
#[test]
fn documented_tool_counts_match_the_live_tool_list() {
    let live = apdt_core::mcp::list_tools().len();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let help = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .arg("--help")
        .output()
        .expect("run apdt --help");
    let help = String::from_utf8_lossy(&help.stdout).into_owned();
    let docs = [
        (
            "README.md",
            fs::read_to_string(root.join("README.md")).unwrap(),
        ),
        (
            "docs/CLI_AND_MCP.md",
            fs::read_to_string(root.join("docs/CLI_AND_MCP.md")).unwrap(),
        ),
        ("apdt --help", help),
    ];
    let mut seen = 0;
    for (name, text) in &docs {
        let words: Vec<&str> = text
            .split(|c: char| c.is_whitespace() || matches!(c, '*' | '(' | ')' | '`' | ',' | '.'))
            .filter(|w| !w.is_empty())
            .collect();
        for pair in words.windows(3) {
            let (n, a, b) = (
                pair[0],
                pair[1].to_ascii_lowercase(),
                pair[2].to_ascii_lowercase(),
            );
            let Ok(n) = n.parse::<usize>() else { continue };
            let claim = a == "tools" || (a == "mcp" && b == "tools");
            // Small numbers are ordinary prose ("these 3 tools"), not the server's tool count.
            if claim && n >= 30 {
                seen += 1;
                assert_eq!(
                    n, live,
                    "{name} says {n} tools but the server exposes {live}"
                );
            }
        }
    }
    assert!(
        seen >= 4,
        "expected several tool-count mentions, found {seen}"
    );
}
