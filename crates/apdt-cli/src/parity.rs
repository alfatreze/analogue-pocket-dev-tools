//! 1:1 parity subcommands (`tools`, `call`, `card`, `package`, `build`,
//! `verify-bitstream`, `check-card`, `submit`, `skill`) backed by
//! [`apdt_core::mcp::invoke_tool_json`].

use crate::{
    cli_mcp_callbacks, emit, flag, parse_opt_usize, positionals, run_role, value, values,
    wants_help,
};
use apdt_core::{
    mcp,
    quartus_wait::{self, RetryFailure, SystemClock, WaitEvent, WaitOptions, WaitOutcome},
};
use serde_json::{Map, Value, json};
use std::{
    fs,
    io::{self, Read as _},
    path::Path,
    sync::atomic::{AtomicBool, AtomicI32, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

mod quartus_watch;

/// Authoritative 1:1 mapping from every MCP tool name in [`mcp::list_tools`]
/// to its CLI command syntax. Enforced by integration tests so the CLI and
/// MCP server never drift apart.
pub const CLI_MCP_PARITY: &[(&str, &str)] = &[
    (
        "pocket_reverse_bitstream",
        "reverse-rbf <src.rbf> <dest.rbf_r> [--known-hash <sha256>]",
    ),
    (
        "pocket_plan_build",
        "build plan <spec.json|--rbf ...> [--known-hash <sha256>]",
    ),
    (
        "pocket_build_core",
        "build run <spec.json|--rbf ...> <out-dir>",
    ),
    (
        "pocket_builds_list",
        "build list <builds-dir> [--suggest-next <from>] [--field <name>]",
    ),
    (
        "pocket_package_scaffold",
        "scaffold <dest-dir|zip> --author <A> --shortname <S> --platform <ID>",
    ),
    (
        "pocket_package_open",
        "package open <zip|dir|card-root> [--core-id <id>] [--previews]",
    ),
    (
        "pocket_package_edit_save",
        "package edit <zip|dir|card-root> <dest.zip> --edits <patch.json|json> [--core-id <id>]",
    ),
    ("pocket_lint_package", "lint <package.zip|core-dir>"),
    ("pocket_jtag_probe", "jtag probe [--idcode <hex8>]"),
    (
        "pocket_jtag_flash",
        "jtag flash <file.sof> [--cable <name>] [--idcode <hex8>] [--no-idcode-check]",
    ),
    (
        "pocket_quartus_report",
        "quartus-report [<dir>] [--map-rpt <p>] [--fit-rpt <p>] [--sta-rpt <p>] [--summary] [--ram-warnings] [--all-ram-warnings]",
    ),
    (
        "pocket_quartus_compare",
        "quartus-compare <baseline-dir> <candidate-dir> [--entries] [--max-ram-diffs N] [--include-unchanged-rams]",
    ),
    (
        "pocket_quartus_fit_config",
        "quartus-fit config [--host <user@vm>] [--port <n>] [--identity <key>] [--remote-base <dir>] [--quartus-bin <dir>] [--test]",
    ),
    (
        "pocket_quartus_fit_start",
        "quartus-fit start [--local-src <dir>] [--remote-dir <dir>] (--project <qpf> [--revision <r>] | --top <entity> | --update-mif <local.mif> [--mif-target <glob>] | --cmd <command>) [--virtual-pins [--virtual-pins-except <port>]...] [--seed N] [--optimization-mode <mode>] [--set-global KEY=VALUE] [--qsf-append <file>]... [--verilog <f>] [--sdc <f>] [--sanitize-identifiers] [--set-param [SCOPE:]NAME=VALUE]... [--set-param-via qsf|source] [--map-only] [--if-busy queue|refuse] [--label <tag>] [--skip-sync]",
    ),
    (
        "pocket_quartus_fit_status",
        "quartus-fit status [<job-id>] [--tail N] [--brief] [--cancel] [--limit N] [--state <s>] [--label-prefix <p>] [--project <name>] [--mine]",
    ),
    ("pocket_quartus_fit_cancel", "quartus-fit cancel <job-id>"),
    (
        "pocket_quartus_fit_start_now",
        "quartus-fit start-now <job-id>",
    ),
    (
        "pocket_quartus_fit_pause",
        "quartus-fit pause|resume <job-id>",
    ),
    (
        "pocket_quartus_fit_reorder",
        "quartus-fit reorder <job-id>...",
    ),
    (
        "pocket_quartus_fit_adopt",
        "quartus-fit adopt <remote-dir> [--label <tag>] [--pid <n>] [--log <remote-file>] [--agent <name>] [--project-name <name>] [--branch <name>]",
    ),
    (
        "pocket_quartus_fit_events",
        "quartus-fit events <job-id> [--after <seq>] [--wait-secs N]",
    ),
    (
        "pocket_quartus_fit_history",
        "quartus-fit history [--label-prefix <p>] [--project <name>] [--limit N]",
    ),
    (
        "pocket_quartus_fit_pull",
        "quartus-fit pull (<job-id> | --remote-dir <dir>) <local-out-dir> [--output-subdir <dir>] [--include-rbf] [--include-sof] [--manifest [--force]] [--baseline <dir|job-id>] [--full]",
    ),
    (
        "pocket_verify_bitstream",
        "verify-bitstream <source> [<target.rbf_r> | --card <root> --core-id <id> [--bitstream <name>]]",
    ),
    (
        "pocket_convert_image",
        "convert-image <src> <dest.bin> [--slot icon|platform] [--fit contain|cover|stretch]",
    ),
    (
        "pocket_edit_image",
        "edit-image <src> <dest.png> --op <edit>...",
    ),
    ("pocket_decode_bin", "decode-bin <src.bin> <dest.png>"),
    ("pocket_list_mounted_cards", "card list"),
    (
        "pocket_check_card",
        "check-card <card-root> [--core-id <id>] [--only-issues]",
    ),
    (
        "pocket_card_install_plan",
        "card install-plan <package.zip> <card-root> [--preserve-assets] [--skip-assets]",
    ),
    (
        "pocket_card_install",
        "card install <package.zip> <card-root> --token <token> --confirm [--backup-dir <dir>] [--preserve-assets] [--skip-assets]",
    ),
    ("pocket_card_eject", "card eject <card-root> --confirm"),
    ("pocket_card_role", "role <card-root> [real|test]"),
    ("pocket_decode_screenshot_report", "report-code <image.png>"),
    (
        "pocket_decode_report_code",
        "report-code <image.png|jpg> [--native WxH] [--rows|--table] [--grep <text>] | --text <TAUD1:...> | --code <short-code>",
    ),
    (
        "pocket_read_persisted_settings",
        "settings <interact_persist.json> [--mode settings|check_summary]",
    ),
    (
        "pocket_collect_diagnostics",
        "diag <card-root> [dest-dir] [--limit N]",
    ),
    (
        "pocket_openfpga_validate_submission",
        "validate-submit <owner/repo|url> [--title <name>] [--asset-filter <regex>] [--content-path <path>]",
    ),
    (
        "pocket_openfpga_submit",
        "submit <owner/repo|url> [--title <name>] [--asset-filter <regex>] [--content-path <path>] --confirm",
    ),
    (
        "pocket_skill_list",
        "skill list [--kind all|skill|reference|kb] [--prefix <p>] [--status <s>] [--limit N]",
    ),
    ("pocket_skill_status", "skill status [--check-upstream]"),
    ("pocket_skill_sync", "skill sync [--force] [--check-only]"),
    (
        "pocket_skill_search",
        "skill search <query> [--status <s>] [--limit N]",
    ),
    ("pocket_skill_read", "skill read <target>"),
    (
        "pocket_skill_learn",
        "skill learn (--file <draft.json> | --kind <new_entry|evidence_update> --evidence <text> ...)",
    ),
    (
        "pocket_skill_queue_list",
        "skill queue [--filter all|public|local_only|submitted] [--preview]",
    ),
    (
        "pocket_skill_validate",
        "skill validate (<id> | --file <draft.json>)",
    ),
    (
        "pocket_skill_queue_remove",
        "skill queue-remove <id> --confirm",
    ),
    ("pocket_skill_submit_pr", "skill submit-pr <id> --confirm"),
];

pub fn parity_cli_for(tool_name: &str) -> Option<&'static str> {
    CLI_MCP_PARITY
        .iter()
        .find_map(|(name, cli)| if *name == tool_name { Some(*cli) } else { None })
}

fn read_json_arg(raw: &str, label: &str) -> Result<Value, String> {
    let text = if raw == "-" {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| format!("failed to read {label} JSON from stdin: {e}"))?;
        buf
    } else {
        let trimmed = raw.trim_start();
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            raw.to_string()
        } else {
            fs::read_to_string(raw)
                .map_err(|e| format!("failed to read {label} JSON file '{raw}': {e}"))?
        }
    };
    serde_json::from_str(&text).map_err(|e| format!("invalid {label} JSON: {e}"))
}

fn comma_or_repeat_values(args: &[String], key: &str) -> Vec<String> {
    values(args, key)
        .into_iter()
        .flat_map(|s| s.split(','))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn resolve_template_source(source: &str, core_id: Option<&str>) -> Value {
    if let Some(id) = core_id {
        json!({
            "kind": "card",
            "card": source,
            "id": id,
        })
    } else if Path::new(source).is_dir() {
        json!({
            "kind": "folder",
            "path": source,
        })
    } else {
        json!({
            "kind": "zip",
            "path": source,
        })
    }
}

fn invoke_with_cli_callbacks(tool_name: &str, args: &Value) -> Result<Value, String> {
    let callbacks = cli_mcp_callbacks();
    mcp::invoke_tool_json(tool_name, args, Some(&callbacks)).map_err(|e| e.to_string())
}

fn today_utc_ymd() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(0))
        .unwrap_or(0);
    // Civil date from Unix days (Howard Hinnant's Euclidean affine algorithm).
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = u64::try_from(z - era * 146_097).unwrap_or(0);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = i64::try_from(yoe).unwrap_or(0) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}")
}

fn parse_build_spec(args: &[String], spec_arg: Option<&str>) -> Result<Value, String> {
    if let Some(raw) = spec_arg {
        return read_json_arg(raw, "BuildSpec");
    }
    let rbf = value(args, "--rbf").ok_or(
        "provide either <spec.json> or --rbf <file.rbf> --template <zip|dir|card> --shortname <name> --version <ver>",
    )?;
    let tpl_raw = value(args, "--template").ok_or("missing --template <zip|dir|card>")?;
    let shortname = value(args, "--shortname").ok_or("missing --shortname <name>")?;
    let ver = value(args, "--version").ok_or("missing --version <ver>")?;
    let date_release = value(args, "--date")
        .map(str::to_string)
        .unwrap_or_else(today_utc_ymd);

    let mut spec = Map::new();
    spec.insert("rbf".into(), json!(rbf));
    spec.insert(
        "template".into(),
        resolve_template_source(tpl_raw, value(args, "--core-id")),
    );
    spec.insert("shortname".into(), json!(shortname));
    spec.insert("version".into(), json!(ver));
    spec.insert("date_release".into(), json!(date_release));
    if let Some(desc) = value(args, "--description") {
        spec.insert("description".into(), json!(desc));
    }
    if let Some(icon) = value(args, "--icon") {
        spec.insert("icon_png".into(), json!(icon));
    }
    Ok(Value::Object(spec))
}

pub fn run_tools(json_out: bool) -> Result<(), String> {
    let entries: Vec<Value> = mcp::list_tools()
        .into_iter()
        .map(|t| {
            let name = t["name"].as_str().unwrap_or_default().to_string();
            let desc = t["description"].as_str().unwrap_or_default().to_string();
            let cli = parity_cli_for(&name).unwrap_or("");
            json!({
                "tool": name,
                "cli": cli,
                "description": desc,
            })
        })
        .collect();
    emit(json_out, &entries, || {
        entries
            .iter()
            .map(|e| {
                format!(
                    "{:<38} apdt {}",
                    e["tool"].as_str().unwrap_or_default(),
                    e["cli"].as_str().unwrap_or_default()
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

pub fn run_call(args: &[String], json_out: bool) -> Result<(), String> {
    let pos = positionals(args);
    let tool = pos.first().copied().ok_or(
        "usage: apdt call <mcp-tool-name> [<json> | --args <json> | --args-file <path> | -]",
    )?;

    let payload = if let Some(path) = value(args, "--args-file") {
        let text = fs::read_to_string(path)
            .map_err(|e| format!("failed to read --args-file '{path}': {e}"))?;
        serde_json::from_str(&text).map_err(|e| format!("invalid JSON in '{path}': {e}"))?
    } else if let Some(raw) = value(args, "--args").or_else(|| pos.get(1).copied()) {
        read_json_arg(raw, "tool arguments")?
    } else {
        json!({})
    };

    let res = invoke_with_cli_callbacks(tool, &payload)?;
    let _ = json_out;
    let out = serde_json::to_string_pretty(&res).map_err(|e| e.to_string())?;
    println!("{out}");
    Ok(())
}

pub fn run_check_card_parity(args: &[String], json_out: bool) -> Result<(), String> {
    let pos = positionals(args);
    let card = pos
        .first()
        .copied()
        .ok_or("usage: apdt check-card <card-root> [--core-id <id>] [--only-issues]")?;
    let mut payload = json!({
        "card_root": card,
        "only_issues": flag(args, "--only-issues"),
    });
    if let Some(id) = value(args, "--core-id") {
        payload["core_id"] = json!(id);
    }
    let res = invoke_with_cli_callbacks("pocket_check_card", &payload)?;
    emit(json_out, &res, || {
        let checked = res["checked_count"]
            .as_u64()
            .or_else(|| res["core_count"].as_u64())
            .unwrap_or(0);
        let issues = res["issue_count"]
            .as_u64()
            .unwrap_or_else(|| res["cores"].as_array().map_or(0, Vec::len) as u64);
        let errs: u64 = res["cores"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c.pointer("/lint/errors").and_then(Value::as_u64))
            .sum();
        let warns: u64 = res["cores"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c.pointer("/lint/warnings").and_then(Value::as_u64))
            .sum();
        format!(
            "{checked} core(s) checked on {card}: {issues} with issues, {errs} errors, {warns} warnings"
        )
    })
}

pub fn run_verify_bitstream(args: &[String], json_out: bool) -> Result<(), String> {
    let pos = positionals(args);
    let source = pos.first().copied().ok_or(
        "usage: apdt verify-bitstream <source.rbf|.rbf_r|.build.json> [<target.rbf_r> | --card <root> --core-id <id> [--bitstream <name>]]",
    )?;
    let mut payload = json!({ "source_path": source });
    if let Some(target) = pos.get(1).copied() {
        payload["target_rbf_r"] = json!(target);
    }
    if let Some(card) = value(args, "--card") {
        payload["card_root"] = json!(card);
    }
    if let Some(id) = value(args, "--core-id") {
        payload["core_id"] = json!(id);
    }
    if let Some(bf) = value(args, "--bitstream") {
        payload["bitstream_filename"] = json!(bf);
    }
    let res = invoke_with_cli_callbacks("pocket_verify_bitstream", &payload)?;
    emit(json_out, &res, || {
        format!(
            "{} · source={} · target={}",
            res["status"].as_str().unwrap_or("unknown"),
            res["source_kind"].as_str().unwrap_or(""),
            res["target_path"].as_str().unwrap_or("")
        )
    })
}

const CARD_HELP: &str = "\
apdt card — Discover mounted Pocket SD cards, lint cores, install packages, and eject volumes

Subcommands:
  list          Discover mounted Analogue Pocket SD cards / removable volumes [--json]
  check         Lint installed cores and diagnose menu-visibility symptoms:
                  <card-root> [--core-id <id>] [--only-issues] [--json]
  install-plan  Dry-run installing a core .zip and compute a zip-bound confirmation token:
                  <package.zip> <card-root> [--preserve-assets] [--skip-assets] [--json]
  install       Install a core .zip onto a card with backup and SHA-256 read-back verification:
                  <package.zip> <card-root> --token <token> --confirm [--backup-dir <dir>]
                  [--preserve-assets] [--skip-assets] [--json]
  eject         Safely eject a mounted removable SD card volume:
                  <card-root> --confirm [--json]
  role          Read or set a card's .omega-role safeguard:
                  <card-root> [real|test] [--json]

Run `apdt card <subcommand> --help` (or `apdt card help <subcommand>`) for flags and examples.";

fn card_subcommand_help(sub: &str) -> &'static str {
    match sub {
        "list" => "\
usage: apdt card list [--json]

Discover mounted Analogue Pocket SD cards or removable volumes containing
Cores/, Assets/, or Platforms/. Surfaces macOS TCC-blocked volumes fast.

Examples:
  apdt card list
  apdt card list --json",
        "check" => "\
usage: apdt card check <card-root> [--core-id <id>] [--only-issues] [--json]

Scan an Analogue Pocket SD card root, lint installed cores, and report menu symptoms.
(Alias for `apdt check-card`.)

Options:
  --core-id <id>   Inspect only the named installed core (Author.Shortname)
  --only-issues    Return only cores with lint errors/warnings or menu symptoms
  --json           Emit structured JSON output

Examples:
  apdt card check /Volumes/POCKET
  apdt card check /Volumes/POCKET --core-id alfatreze.SpectrumDeck --only-issues --json",
        "install-plan" => "\
usage: apdt card install-plan <package.zip> <card-root> [--preserve-assets] [--skip-assets] [--json]

Dry-run installing a core package .zip onto a card root and return exact counts,
skipped asset paths, and a bound `confirmation_token` for `apdt card install`.

Options:
  --preserve-assets  Keep existing Assets/... files already on the card while
                     still installing new assets from the zip
  --skip-assets      Skip all Assets/... entries from the zip (update Cores/ and
                     Platforms/ only; protects custom catalogs and artwork)
  --json             Emit structured JSON output

Examples:
  apdt card install-plan ./core.zip /Volumes/POCKET --preserve-assets --json
  apdt card install-plan ./core.zip /Volumes/POCKET --skip-assets",
        "install" => "\
usage: apdt card install <package.zip> <card-root> --token <token> --confirm [--backup-dir <dir>] [--preserve-assets] [--skip-assets] [--json]

Install a vetted core .zip onto a Pocket SD card with backup of Cores/<id>,
per-file SHA-256 read-back verification, and /System/*_cache.bin clearing.

Options:
  --token <token>    Exact confirmation_token (or id) returned by `apdt card install-plan`
                     for this zip, card_root, and asset-preservation flags
  --confirm          Required confirmation flag to execute SD card writes
  --backup-dir <dir> Backup directory outside card_root (defaults to temp apdt-card-backups)
  --preserve-assets  Keep existing Assets/... files already on the card (must match install-plan)
  --skip-assets      Skip all Assets/... entries from the zip (must match install-plan)
  --json             Emit structured JSON output

Examples:
  apdt card install ./core.zip /Volumes/POCKET --token <TOK> --confirm --preserve-assets
  apdt card install ./core.zip /Volumes/POCKET --token <TOK> --confirm --skip-assets --json",
        "eject" => "\
usage: apdt card eject <card-root> --confirm [--json]

Safely unmount/eject a mounted removable Analogue Pocket SD card volume after
acquiring the card-write lock. Refuses non-removable or system directories.

Options:
  --confirm          Required confirmation flag to execute volume ejection
  --json             Emit structured JSON output

Examples:
  apdt card eject /Volumes/POCKET --confirm
  apdt card eject /Volumes/POCKET --confirm --json",
        "role" => "\
usage: apdt card role <card-root> [real|test] [--json]

Read or set a card's .omega-role safeguard ('real' clears the marker; 'test' marks it).

Examples:
  apdt card role /Volumes/POCKET
  apdt card role /Volumes/POCKET test --json",
        _ => CARD_HELP,
    }
}

pub fn run_card(args: &[String], json_out: bool) -> Result<(), String> {
    if let Some(first) = args.first().map(String::as_str) {
        if matches!(first, "--help" | "-h") {
            println!("{CARD_HELP}");
            return Ok(());
        }
        if first == "help" {
            let target = args.get(1).map(String::as_str).unwrap_or("");
            println!("{}", card_subcommand_help(target));
            return Ok(());
        }
    }
    let sub = args.first().map(String::as_str).unwrap_or("list");
    let rest = if args.is_empty() || sub.starts_with('-') {
        args
    } else {
        &args[1..]
    };
    if wants_help(rest) {
        println!("{}", card_subcommand_help(sub));
        return Ok(());
    }
    match sub {
        "list" => {
            let res = invoke_with_cli_callbacks("pocket_list_mounted_cards", &json!({}))?;
            emit(json_out, &res, || {
                let count = res["count"].as_u64().unwrap_or(0);
                let mut lines = Vec::new();
                if let Some(cards) = res["cards"].as_array() {
                    for c in cards {
                        lines.push(format!(
                            "{} ({})",
                            c["path"].as_str().unwrap_or_default(),
                            c["name"].as_str().unwrap_or_default()
                        ));
                    }
                }
                if lines.is_empty() {
                    format!("{count} mounted Pocket SD cards found")
                } else {
                    lines.join("\n")
                }
            })
        }
        "check" => run_check_card_parity(rest, json_out),
        "install-plan" => {
            let pos = positionals(rest);
            let zip_path = pos.first().copied().ok_or(
                "usage: apdt card install-plan <package.zip> <card-root> [--preserve-assets] [--skip-assets]",
            )?;
            let card_root = pos.get(1).copied().ok_or("missing <card-root> path")?;
            let mut payload = json!({ "zip_path": zip_path, "card_root": card_root });
            if flag(rest, "--preserve-assets") {
                payload["preserve_assets"] = json!(true);
            }
            if flag(rest, "--skip-assets") {
                payload["skip_assets"] = json!(true);
            }
            let res = invoke_with_cli_callbacks("pocket_card_install_plan", &payload)?;
            emit(json_out, &res, || {
                let skipped = res["skipped_asset_files"].as_array().map_or(0, Vec::len);
                let base = format!(
                    "{} -> {} · {} files · confirmation_token={}",
                    res["core_id"].as_str().unwrap_or_default(),
                    card_root,
                    res["files"].as_u64().unwrap_or(0),
                    res["confirmation_token"].as_str().unwrap_or_default()
                );
                if skipped > 0 {
                    format!("{base} · skipping {skipped} asset(s)")
                } else {
                    base
                }
            })
        }
        "install" => {
            let pos = positionals(rest);
            let zip_path = pos.first().copied().ok_or(
                "usage: apdt card install <package.zip> <card-root> --token <token> --confirm [--backup-dir <dir>] [--preserve-assets] [--skip-assets]",
            )?;
            let card_root = pos.get(1).copied().ok_or("missing <card-root> path")?;
            let token = value(rest, "--token")
                .ok_or("missing --token <confirmation_token from card install-plan>")?;
            let mut payload = json!({
                "zip_path": zip_path,
                "card_root": card_root,
                "confirmation_token": token,
                "confirm": flag(rest, "--confirm"),
            });
            if let Some(bdir) = value(rest, "--backup-dir") {
                payload["backup_dir"] = json!(bdir);
            }
            if flag(rest, "--preserve-assets") {
                payload["preserve_assets"] = json!(true);
            }
            if flag(rest, "--skip-assets") {
                payload["skip_assets"] = json!(true);
            }
            let res = invoke_with_cli_callbacks("pocket_card_install", &payload)?;
            emit(json_out, &res, || {
                let skipped = res["skipped_assets"].as_array().map_or(0, Vec::len);
                let base = format!(
                    "installed {} onto {card_root} (verified {} files)",
                    res["core_id"].as_str().unwrap_or_default(),
                    res["verified_files"].as_u64().unwrap_or(0)
                );
                let sidecars = res["appledouble_removed"].as_u64().unwrap_or(0);
                let mut line = base;
                if skipped > 0 {
                    line.push_str(&format!(" · skipped {skipped} asset(s)"));
                }
                if sidecars > 0 {
                    line.push_str(&format!(" · removed {sidecars} macOS ._ sidecar(s)"));
                }
                line
            })
        }
        "eject" => {
            let pos = positionals(rest);
            let card_root = pos
                .first()
                .copied()
                .ok_or("usage: apdt card eject <card-root> --confirm")?;
            let res = invoke_with_cli_callbacks(
                "pocket_card_eject",
                &json!({
                    "card_root": card_root,
                    "confirm": flag(rest, "--confirm"),
                }),
            )?;
            emit(json_out, &res, || {
                format!(
                    "ejected {} via {}",
                    res["card_root"].as_str().unwrap_or(card_root),
                    res["method"].as_str().unwrap_or("system")
                )
            })
        }
        "role" => run_role(rest, json_out),
        other => Err(format!(
            "unknown card subcommand '{other}' (expected list, check, install-plan, install, eject, role)"
        )),
    }
}

pub fn run_package(args: &[String], json_out: bool) -> Result<(), String> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let rest = if args.is_empty() { args } else { &args[1..] };
    if matches!(sub, "--help" | "-h" | "help") {
        println!(
            "usage:\n  apdt package open <zip|dir|card-root> [--core-id <id>] [--previews] [--json]\n  apdt package edit <zip|dir|card-root> <dest.zip> --edits <patch.json|json|-> [--core-id <id>] [--json]"
        );
        return Ok(());
    }
    match sub {
        "open" => {
            let pos = positionals(rest);
            let src = pos.first().copied().ok_or(
                "usage: apdt package open <zip|dir|card-root> [--core-id <id>] [--previews]",
            )?;
            let source = resolve_template_source(src, value(rest, "--core-id"));
            let res = invoke_with_cli_callbacks(
                "pocket_package_open",
                &json!({
                    "source": source,
                    "include_previews": flag(rest, "--previews"),
                }),
            )?;
            emit(json_out, &res, || {
                format!(
                    "{} · platform={} · version={}",
                    res["source_core_id"].as_str().unwrap_or_default(),
                    res.pointer("/platform/id")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    res["version"].as_str().unwrap_or_default()
                )
            })
        }
        "edit" => {
            let pos = positionals(rest);
            let src = pos.first().copied().ok_or(
                "usage: apdt package edit <zip|dir|card-root> <dest.zip> --edits <patch.json|json|-> [--core-id <id>]",
            )?;
            let dest_zip = pos.get(1).copied().ok_or("missing <dest.zip> path")?;
            let edits_raw =
                value(rest, "--edits").ok_or("missing --edits <patch.json|inline-json|->")?;
            let edits = read_json_arg(edits_raw, "PackagePatch edits")?;
            let source = resolve_template_source(src, value(rest, "--core-id"));
            let res = invoke_with_cli_callbacks(
                "pocket_package_edit_save",
                &json!({
                    "source": source,
                    "edits": edits,
                    "dest_zip": dest_zip,
                }),
            )?;
            emit(json_out, &res, || {
                format!(
                    "saved {} -> {} ({} errors, {} warnings)",
                    res["core_id"].as_str().unwrap_or_default(),
                    res["zip"].as_str().unwrap_or(dest_zip),
                    res.pointer("/lint/errors")
                        .and_then(Value::as_u64)
                        .unwrap_or(0),
                    res.pointer("/lint/warnings")
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                )
            })
        }
        "" => Err("usage: apdt package <open|edit> ...".into()),
        other => Err(format!(
            "unknown package subcommand '{other}' (expected open, edit)"
        )),
    }
}

pub fn run_build(args: &[String], json_out: bool) -> Result<(), String> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let rest = if args.is_empty() { args } else { &args[1..] };
    if matches!(sub, "--help" | "-h" | "help") {
        println!(
            "usage:\n  apdt build plan <spec.json|json|-> ... [--json]\n  apdt build run <spec.json|json|-> <out-dir> ... [--json]\n  apdt build list <builds-dir> [--suggest-next <from>] [--field core_id|shortname|version|file] [--json]"
        );
        return Ok(());
    }
    match sub {
        "plan" => {
            let pos = positionals(rest);
            let spec = parse_build_spec(rest, pos.first().copied())?;
            let known = values(rest, "--known-hash");
            let mut payload = json!({ "spec": spec });
            if !known.is_empty() {
                payload["known_converted_sha256s"] = json!(known);
            }
            let res = invoke_with_cli_callbacks("pocket_plan_build", &payload)?;
            emit(json_out, &res, || {
                format!(
                    "planned {} ({} files, {} errors, {} warnings)",
                    res["core_id"].as_str().unwrap_or_default(),
                    res["files"].as_array().map_or(0, Vec::len),
                    res.pointer("/lint/errors")
                        .and_then(Value::as_u64)
                        .unwrap_or(0),
                    res.pointer("/lint/warnings")
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                )
            })
        }
        "run" => {
            let pos = positionals(rest);
            let (spec_arg, out_dir) = if value(rest, "--rbf").is_some() {
                (
                    None,
                    pos.first()
                        .copied()
                        .ok_or("usage: apdt build run <out-dir> --rbf <file.rbf> --template <src> --shortname <S> --version <V> [--date YYYY-MM-DD]")?,
                )
            } else {
                let s = pos
                    .first()
                    .copied()
                    .ok_or("usage: apdt build run <spec.json|inline-json|-> <out-dir>")?;
                let o = pos.get(1).copied().ok_or("missing <out-dir> path")?;
                (Some(s), o)
            };
            let spec = parse_build_spec(rest, spec_arg)?;
            let res = invoke_with_cli_callbacks(
                "pocket_build_core",
                &json!({
                    "spec": spec,
                    "out_dir": out_dir,
                }),
            )?;
            emit(json_out, &res, || {
                format!(
                    "built {} -> {}",
                    res.pointer("/plan/core_id")
                        .or_else(|| res.get("core_id"))
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    res["zip_path"].as_str().unwrap_or(out_dir)
                )
            })
        }
        "list" => {
            let pos = positionals(rest);
            let dir = pos
                .first()
                .copied()
                .ok_or("usage: apdt build list <builds-dir> [--suggest-next <from>] [--field core_id|shortname|version|file]")?;
            let mut payload = json!({ "builds_dir": dir });
            if let Some(next_from) = value(rest, "--suggest-next") {
                payload["suggest_next_from"] = json!(next_from);
            }
            if let Some(field) = value(rest, "--field") {
                payload["field"] = json!(field);
            }
            let res = invoke_with_cli_callbacks("pocket_builds_list", &payload)?;
            emit(json_out, &res, || {
                let count = res["entries"].as_array().map_or(0, Vec::len);
                if let Some(next) = res.pointer("/next_suggestion/next").and_then(Value::as_str) {
                    format!("{count} builds found · next suggestion: {next}")
                } else {
                    format!("{count} builds found in {dir}")
                }
            })
        }
        "" => Err("usage: apdt build <plan|run|list> ...".into()),
        other => Err(format!(
            "unknown build subcommand '{other}' (expected plan, run, list)"
        )),
    }
}

pub fn run_submit(args: &[String], json_out: bool) -> Result<(), String> {
    let pos = positionals(args);
    let repository = pos.first().copied().ok_or(
        "usage: apdt submit <owner/repo|url> [--title <name>] [--asset-filter <regex>] [--content-path <path>] --confirm",
    )?;
    let mut payload = json!({
        "repository": repository,
        "confirm": flag(args, "--confirm"),
    });
    if let Some(title) = value(args, "--title") {
        payload["title"] = json!(title);
    }
    if let Some(af) = value(args, "--asset-filter") {
        payload["asset_filter"] = json!(af);
    }
    if let Some(cp) = value(args, "--content-path") {
        payload["content_path"] = json!(cp);
    }
    let res = invoke_with_cli_callbacks("pocket_openfpga_submit", &payload)?;
    emit(json_out, &res, || {
        format!(
            "submitted {} ({})",
            res["html_url"].as_str().unwrap_or_default(),
            res["submitted_as"].as_str().unwrap_or_default()
        )
    })
}

fn build_skill_learning_payload(args: &[String], include_id: bool) -> Result<Value, String> {
    if let Some(raw) = value(args, "--file") {
        let mut val = read_json_arg(raw, "skill learning draft")?;
        if include_id && let Some(obj) = val.as_object_mut() {
            let private = comma_or_repeat_values(args, "--private-patterns");
            if !private.is_empty() {
                obj.insert("private_patterns".into(), json!(private));
            }
        }
        return Ok(val);
    }

    let pos = positionals(args);
    if include_id && let Some(id) = pos.first().copied() {
        let mut obj = Map::new();
        obj.insert("id".into(), json!(id));
        let private = comma_or_repeat_values(args, "--private-patterns");
        if !private.is_empty() {
            obj.insert("private_patterns".into(), json!(private));
        }
        return Ok(Value::Object(obj));
    }

    let kind = value(args, "--kind").unwrap_or("new_entry");
    let mut obj = Map::new();
    obj.insert("kind".into(), json!(kind));
    if let Some(v) = value(args, "--target-kb-id") {
        obj.insert("target_kb_id".into(), json!(v));
    }
    if let Some(v) = value(args, "--title-contains") {
        obj.insert("title_contains".into(), json!(v));
    }
    if let Some(v) = value(args, "--title") {
        obj.insert("title".into(), json!(v));
    }
    if let Some(v) = value(args, "--status") {
        obj.insert("status".into(), json!(v));
    }
    if let Some(v) = value(args, "--confidence") {
        obj.insert("confidence".into(), json!(v));
    }
    let tags = comma_or_repeat_values(args, "--tags");
    if !tags.is_empty() {
        obj.insert("tags".into(), json!(tags));
    }
    if let Some(v) = value(args, "--applies-to") {
        obj.insert("applies_to".into(), json!(v));
    }
    if let Some(v) = value(args, "--claim") {
        obj.insert("claim".into(), json!(v));
    }
    if let Some(v) = value(args, "--evidence") {
        obj.insert("evidence".into(), json!(v));
    } else if !include_id {
        return Err(
            "usage: apdt skill learn (--file <draft.json> | --kind <new_entry|evidence_update> --evidence <text> [--title <t>] ...)"
                .into(),
        );
    }
    if let Some(v) = value(args, "--how-to-validate") {
        obj.insert("how_to_validate".into(), json!(v));
    }
    let sources = comma_or_repeat_values(args, "--sources");
    if !sources.is_empty() {
        obj.insert("sources".into(), json!(sources));
    }
    if flag(args, "--local-only") {
        obj.insert("local_only".into(), json!(true));
    }
    if let Some(v) = value(args, "--project-note") {
        obj.insert("project_note".into(), json!(v));
    }
    let private = comma_or_repeat_values(args, "--private-patterns");
    if !private.is_empty() {
        obj.insert("private_patterns".into(), json!(private));
    }
    Ok(Value::Object(obj))
}

pub fn run_skill(args: &[String], json_out: bool) -> Result<(), String> {
    if args
        .first()
        .is_some_and(|s| matches!(s.as_str(), "--help" | "-h" | "help"))
    {
        println!(
            "usage: apdt skill <list|status|sync|search|read|learn|queue|validate|queue-remove|submit-pr> ... [--json]"
        );
        return Ok(());
    }
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = if args.is_empty() || sub.starts_with('-') {
        args
    } else {
        &args[1..]
    };
    if wants_help(rest) {
        println!("usage: apdt skill {sub} ... (run `apdt skill --help` for all subcommands)");
        return Ok(());
    }
    match sub {
        "list" => {
            let mut obj = Map::new();
            if let Some(k) = value(rest, "--kind") {
                obj.insert("kind".into(), json!(k));
            }
            if let Some(p) = value(rest, "--prefix") {
                obj.insert("prefix".into(), json!(p));
            }
            if let Some(s) = value(rest, "--status") {
                obj.insert("status".into(), json!(s));
            }
            if let Some(n) = parse_opt_usize(rest, "--limit")? {
                obj.insert("limit".into(), json!(n));
            }
            let res = invoke_with_cli_callbacks("pocket_skill_list", &Value::Object(obj))?;
            emit(json_out, &res, || {
                res["docs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|d| {
                        format!(
                            "{} · {}",
                            d["path"].as_str().unwrap_or_default(),
                            d["title"].as_str().unwrap_or_default()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        }
        "status" => {
            let res = invoke_with_cli_callbacks(
                "pocket_skill_status",
                &json!({ "check_upstream": flag(rest, "--check-upstream") }),
            )?;
            emit(json_out, &res, || {
                format!(
                    "{} docs ({} KB) · source={} · queued={}",
                    res["total_docs"].as_u64().unwrap_or(0),
                    res["kb_count"].as_u64().unwrap_or(0),
                    res.pointer("/sync/source")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown"),
                    res["queued_learnings"].as_u64().unwrap_or(0)
                )
            })
        }
        "sync" => {
            let res = invoke_with_cli_callbacks(
                "pocket_skill_sync",
                &json!({
                    "force": flag(rest, "--force"),
                    "check_only": flag(rest, "--check-only"),
                }),
            )?;
            emit(json_out, &res, || {
                format!(
                    "skill sync: {} (commit {})",
                    res["status"].as_str().unwrap_or("ok"),
                    res["remote_commit_sha"]
                        .as_str()
                        .or_else(|| res["local_commit_sha"].as_str())
                        .unwrap_or_default()
                )
            })
        }
        "search" => {
            let pos = positionals(rest);
            let query = pos
                .first()
                .copied()
                .ok_or("usage: apdt skill search <query> [--status <s>] [--limit N]")?;
            let mut obj = Map::new();
            obj.insert("query".into(), json!(query));
            if let Some(s) = value(rest, "--status") {
                obj.insert("status".into(), json!(s));
            }
            if let Some(n) = parse_opt_usize(rest, "--limit")? {
                obj.insert("limit".into(), json!(n));
            }
            let res = invoke_with_cli_callbacks("pocket_skill_search", &Value::Object(obj))?;
            emit(json_out, &res, || {
                let hits = res["hits"].as_array().map_or(0, Vec::len);
                if hits == 0 {
                    format!("No matches for '{query}'.")
                } else {
                    res["hits"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|h| {
                            format!(
                                "{} · {}",
                                h["path"].as_str().unwrap_or_default(),
                                h["title"].as_str().unwrap_or_default()
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            })
        }
        "read" => {
            let pos = positionals(rest);
            let target = pos
                .first()
                .copied()
                .ok_or("usage: apdt skill read <target>")?;
            let res = invoke_with_cli_callbacks("pocket_skill_read", &json!({ "target": target }))?;
            emit(json_out, &res, || {
                res["content"].as_str().unwrap_or_default().to_string()
            })
        }
        "learn" => {
            let payload = build_skill_learning_payload(rest, false)?;
            let res = invoke_with_cli_callbacks("pocket_skill_learn", &payload)?;
            emit(json_out, &res, || {
                format!(
                    "queued {} ({})",
                    res.pointer("/draft/id")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    if res.pointer("/draft/local_only").and_then(Value::as_bool) == Some(true) {
                        "local_only"
                    } else {
                        "public draft"
                    }
                )
            })
        }
        "queue" => {
            let mut obj = Map::new();
            if let Some(f) = value(rest, "--filter") {
                obj.insert("filter".into(), json!(f));
            }
            obj.insert("include_preview".into(), json!(flag(rest, "--preview")));
            let res = invoke_with_cli_callbacks("pocket_skill_queue_list", &Value::Object(obj))?;
            emit(json_out, &res, || {
                let items = res["items"].as_array().map_or(0, Vec::len);
                if items == 0 {
                    "No queued learning drafts.".into()
                } else {
                    res["items"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|it| {
                            format!(
                                "{} · {} · {}",
                                it.pointer("/draft/id")
                                    .or_else(|| it.get("id"))
                                    .and_then(Value::as_str)
                                    .unwrap_or_default(),
                                it.pointer("/draft/title")
                                    .or_else(|| it.get("title"))
                                    .and_then(Value::as_str)
                                    .unwrap_or_default(),
                                if it.pointer("/validation/valid").and_then(Value::as_bool)
                                    == Some(true)
                                {
                                    "valid"
                                } else {
                                    "needs attention"
                                }
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            })
        }
        "validate" => {
            let payload = build_skill_learning_payload(rest, true)?;
            if payload
                .as_object()
                .is_some_and(|o| !o.contains_key("id") && !o.contains_key("evidence"))
            {
                return Err("usage: apdt skill validate (<id> | --file <draft.json>)".into());
            }
            let res = invoke_with_cli_callbacks("pocket_skill_validate", &payload)?;
            emit(json_out, &res, || {
                if res["valid"].as_bool() == Some(true) {
                    "valid".into()
                } else {
                    format!(
                        "invalid: {}",
                        res["errors"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join("; ")
                    )
                }
            })
        }
        "queue-remove" => {
            let pos = positionals(rest);
            let id = pos
                .first()
                .copied()
                .ok_or("usage: apdt skill queue-remove <id> --confirm")?;
            let res = invoke_with_cli_callbacks(
                "pocket_skill_queue_remove",
                &json!({ "id": id, "confirm": flag(rest, "--confirm") }),
            )?;
            emit(json_out, &res, || format!("removed {id}"))
        }
        "submit-pr" => {
            let pos = positionals(rest);
            let id = pos
                .first()
                .copied()
                .ok_or("usage: apdt skill submit-pr <id> --confirm")?;
            let res = invoke_with_cli_callbacks(
                "pocket_skill_submit_pr",
                &json!({ "id": id, "confirm": flag(rest, "--confirm") }),
            )?;
            emit(json_out, &res, || {
                format!("opened PR {}", res["pr_url"].as_str().unwrap_or_default())
            })
        }
        other => Err(format!(
            "unknown skill subcommand '{other}' (expected list, status, sync, search, read, learn, queue, validate, queue-remove, submit-pr)"
        )),
    }
}

const QUARTUS_FIT_ADOPT_USAGE: &str = "usage: apdt quartus-fit adopt [--host <user@vm>] [--port <n>] [--identity <key>] <remote-dir> [--label <tag>] [--pid <n>] [--log <remote-file>] [--agent <name>] [--project-name <name>] [--branch <name>] [--json]";

const QUARTUS_FIT_HELP: &str = "\
apdt quartus-fit — Disconnect-proof SSH Quartus fit runner (shared VM queue)\n\
\n\
Subcommands:\n\
  config   [--host <user@vm>] [--port <n>] [--identity <key>] [--remote-base <dir>]\n\
           [--quartus-bin <dir>] [--lock-file <p>] [--jobs-dir <dir>] [--exclude <pat>]\n\
           [--max-concurrent <n|auto>] [--mem-per-fit <MB>] [--mem-reserve <MB>] [--cores-per-fit <n>]\n\
           [--clear] [--test]\n\
  start    [--local-src <dir>] [--remote-dir <dir>]\n\
           (--project <qpf> [--revision <r>] | --top <entity> | --update-mif <local.mif> | --cmd <command>)\n\
           [--mif-target <glob>] [--virtual-pins] [--virtual-pins-except <port>]...\n\
           [--seed N] [--optimization-mode <mode>] [--set-global KEY=VALUE]...\n\
           [--qsf-append <file>]... [--verilog <file>]... [--sdc <file>]... [--sanitize-identifiers]\n\
           [--set-param [SCOPE:]NAME=VALUE]... [--set-param-via qsf|source] [--map-only] [--if-busy queue|refuse] [--label <tag>] [--agent <name>] [--project-name <name>] [--branch <name>] [--skip-sync]\n\
  status   [<job-id>] [--tail N] [--brief] [--cancel]\n\
           [--limit N] [--state <s>] [--label-prefix <p>] [--project <name>] [--mine]   (list mode)\n\
  history  [--label-prefix <p>] [--project <name>] [--limit N]   (local registry; no VM contact)\n\
  cancel   <job-id>\n\
  start-now <job-id>   (run a queued job now, in parallel with the running ones)\n\
  pause    <job-id>    (hold a queued job out of the line, or freeze a running one; keeps its memory)\n\
  resume   <job-id>    (continue a paused job)\n\
  reorder  <job-id>... (put queued jobs in this order at the front of the line)\n\
  adopt    <remote-dir> [--label <tag>] [--pid <n>] [--log <remote-file>] [--agent <name>]\n\
           [--project-name <name>] [--branch <name>]   (register a run started outside apdt)\n\
  events   <job-id> [--after <seq>] [--wait-secs N]\n\
  watch    <job-id>... [--until <kinds>] [--stream] [--any] [--poll-secs N] [--timeout-secs N]\n\
           [--max-unreachable-secs N] [--queue-alert-mins N] [--stall-mins N]\n\
           [--pull <out-dir> [--output-subdir <dir>] [--include-rbf] [--include-sof] [--manifest [--force]] [--extra-file <glob>]... [--baseline <dir|job-id>] [--full]]\n\
  wait     <job-id> [--poll-secs N] [--timeout-secs N] [--max-unreachable-secs N] [--pull <out-dir>]\n\
           [--output-subdir <dir>] [--include-rbf] [--include-sof] [--manifest [--force]] [--extra-file <glob>]... [--baseline <dir|job-id>] [--full]\n\
  pull     (<job-id> | --remote-dir <dir>) <local-out-dir> [--output-subdir <dir>]\n\
           [--include-rbf] [--include-sof] [--manifest [--force]] [--extra-file <glob>]... [--baseline <dir|job-id>] [--full]\n\
  run      [all `start` options] [--poll-secs N] [--timeout-secs N] [--max-unreachable-secs N]\n\
           [--pull <out-dir>] [--output-subdir <dir>] [--include-rbf] [--include-sof] [--manifest [--force]] [--extra-file <glob>]... [--baseline <dir|job-id>] [--full]\n\
\n\
Queueing & disconnect safety:\n\
  `start` (and the launch phase of `run`) uploads a self-contained job script and\n\
  detaches it on the VM via `setsid` + `nohup` with `trap '' HUP` under `flock -x`.\n\
  With `--if-busy queue` (the default), queued jobs keep waiting and running on the\n\
  VM even if SSH drops or your local terminal/shell closes; reconnect and poll with\n\
  `apdt quartus-fit wait <job-id> --pull <out-dir>`.\n\
\n\
Waiting (`wait`, `run`):\n\
  Survives SSH blips: transport failures (ssh exit 255, timeouts, connection refused/reset,\n\
  rsync/scp transport errors) are retried with back-off (poll interval, doubling, capped at\n\
  300 s) until the VM has been unreachable for --max-unreachable-secs (default 1800). A\n\
  transport failure is never reported as a job outcome. --timeout-secs defaults to 86400\n\
  (24 h; 0 = no limit). Text mode prints a line only when state/phase changes.\n\
  `--pull` copies reports (*.rpt, *.summary, *.flow.rpt, *.smsg, *.done) plus the job record\n\
  and a manifest.json (sha256 of every file) into <out-dir>/_apdt_job/. A failed job with only\n\
  a log still pulls successfully (reports: 0).\n\
\n\
Events & `watch` (agents: one background command, no polling loop):\n\
  `events` prints the derived, append-only events of one job (queued, waiting_on, started,\n\
  phase_started/phase_finished, settings_confirmed/settings_mismatch, error_seen, then\n\
  succeeded|failed|canceled|lost); `--after N` returns seq > N, `--wait-secs N` (0-55) long-polls.\n\
  `watch` exits on the first event matching `--until` (default `terminal`) and prints it\n\
  (JSON with --json). Groups: terminal, error (= error_seen,failed,lost), problem (= error +\n\
  queue_long,stalled,vm_unreachable,settings_mismatch), started, phase:<map|fit|asm|sta>, any,\n\
  or any event kind. `--stream` prints every event as one compact JSON line (flushed) and exits\n\
  when all jobs are terminal (first with --any). `--pull <dir>` pulls on succeeded/failed and then\n\
  emits `pulled` and `results`. Watcher-only kinds: queue_long (--queue-alert-mins, default 60),\n\
  stalled (--stall-mins, default 20), vm_unreachable/vm_reachable, external_quartus, results,\n\
  pulled. --poll-secs defaults to 60 (minimum 10) for `watch`. `watch` is read-only on the VM.\n\
    apdt quartus-fit watch <job> --pull build/fit/<name> --json   # wake me at the end; exit code = outcome\n\
    apdt quartus-fit watch <job> --stream --until terminal         # one notification line per event\n\
    apdt quartus-fit watch <job> --until problem,terminal          # only problems or the end\n\
\n\
Exit codes of `wait` / `run` / `watch`:\n\
    0 job succeeded            10 job failed (nonzero Quartus/command exit)\n\
   11 job canceled             12 job lost (no exit code, wrapper gone)\n\
   20 timeout (job still queued/running)   30 VM unreachable > --max-unreachable-secs\n\
   40 job not found             2 usage / invalid arguments      1 any other error\n\
  With --json the result carries `exit_code` / `exit_reason`; an error object carries\n\
  `exit_code` and the apdt error `code` (e.g. \"E42\"). Other subcommands exit 0/1.\n\
\n\
Per-call SSH overrides accepted by all subcommands:\n\
  --host <user@vm>  --port <n>  --identity <key-path>  --json";

const QUARTUS_FIT_START_USAGE: &str = "\
usage: apdt quartus-fit start [--host <user@vm>] [--port <n>] [--identity <key>]\n\
         [--local-src <dir>] [--remote-dir <dir>]\n\
         (--project <qpf> [--revision <r>] | --top <entity> | --update-mif <local.mif> | --cmd <command>)\n\
         [--mif-target <glob>] [--virtual-pins] [--virtual-pins-except <port>]...\n\
         [--seed N] [--optimization-mode <mode>] [--set-global KEY=VALUE]\n\
         [--qsf-append <file>]... [--verilog <file>] [--sdc <file>] [--sanitize-identifiers]\n\
         [--set-param [SCOPE:]NAME=VALUE]... [--set-param-via qsf|source] [--map-only] [--if-busy queue|refuse] [--label <tag>] [--agent <name>] [--project-name <name>] [--branch <name>] [--skip-sync] [--json]\n\
\n\
Note: Jobs run detached on the VM (`setsid` + `nohup`, `trap '' HUP`); `--if-busy queue`\n\
survives SSH or local shell close. `--remote-dir` supports `~` / `~/`. `--virtual-pins`\n\
excludes `clk` by default unless `--virtual-pins-except <port|none>` overrides it.";

fn quartus_fit_subcommand_help(sub: &str) -> &'static str {
    match sub {
        "config" => {
            "usage: apdt quartus-fit config [--host <user@vm>] [--port <n>] [--identity <key>] [--remote-base <dir>] [--quartus-bin <dir>] [--lock-file <p>] [--jobs-dir <dir>] [--exclude <pat>] [--max-concurrent <n|auto>] [--mem-per-fit <MB>] [--mem-reserve <MB>] [--cores-per-fit <n>] [--clear] [--test] [--json]"
        }
        "start" => QUARTUS_FIT_START_USAGE,
        "status" => {
            "usage: apdt quartus-fit status [--host <user@vm>] [--port <n>] [--identity <key>] [<job-id>] [--tail N] [--brief] [--cancel] [--limit N] [--state <s>] [--label-prefix <p>] [--project <name>] [--mine] [--json]"
        }
        "history" => {
            "usage: apdt quartus-fit history [--label-prefix <p>] [--project <name>] [--limit N] [--json]   (reads the local registry quartus-fit-jobs.jsonl; no VM contact)"
        }
        "cancel" => {
            "usage: apdt quartus-fit cancel [--host <user@vm>] [--port <n>] [--identity <key>] <job-id> [--json]"
        }
        "start-now" => {
            "usage: apdt quartus-fit start-now [--host <user@vm>] [--port <n>] [--identity <key>] <job-id> [--json]   (starts a QUEUED job now, past the queue order and capacity limits; fails if the job is not queued)"
        }
        "pause" => {
            "usage: apdt quartus-fit pause [--host <user@vm>] [--port <n>] [--identity <key>] <job-id> [--json]   (holds a QUEUED job out of the line, or freezes a RUNNING one with SIGSTOP; a running job keeps its memory; resume with `quartus-fit resume`)"
        }
        "resume" => {
            "usage: apdt quartus-fit resume [--host <user@vm>] [--port <n>] [--identity <key>] <job-id> [--json]   (continues a job paused with `quartus-fit pause`)"
        }
        "reorder" => {
            "usage: apdt quartus-fit reorder [--host <user@vm>] [--port <n>] [--identity <key>] <job-id>... [--json]   (the listed QUEUED jobs go to the front of the line in this order; unlisted queued jobs follow in arrival order; nothing is started or canceled)"
        }
        "adopt" => QUARTUS_FIT_ADOPT_USAGE,
        "events" => quartus_watch::EVENTS_USAGE,
        "watch" => quartus_watch::WATCH_USAGE,
        "wait" => {
            "usage: apdt quartus-fit wait [--host <user@vm>] [--port <n>] [--identity <key>] <job-id> [--poll-secs N] [--timeout-secs N] [--max-unreachable-secs N] [--pull <out-dir>] [--output-subdir <dir>] [--include-rbf] [--include-sof] [--manifest [--force]] [--extra-file <glob>]... [--baseline <dir|job-id>] [--full] [--json]   (exit codes: see `apdt quartus-fit --help`)"
        }
        "pull" => {
            "usage: apdt quartus-fit pull [--host <user@vm>] [--port <n>] [--identity <key>] (<job-id> | --remote-dir <dir>) <local-out-dir> [--output-subdir <dir>] [--include-rbf] [--include-sof] [--manifest [--force]] [--extra-file <glob>]... [--baseline <dir|job-id>] [--full] [--json]"
        }
        "run" => {
            "usage: apdt quartus-fit run [--host <user@vm>] [--port <n>] [--identity <key>] [--local-src <dir>] (--project <qpf> [--revision <r>] | --top <entity> | --update-mif <local.mif> | --cmd <command>) [--mif-target <glob>] [--virtual-pins] [--virtual-pins-except <port>]... [--seed N] [--optimization-mode <mode>] [--set-global KEY=VALUE] [--qsf-append <file>]... [--verilog <file>] [--sdc <file>] [--sanitize-identifiers] [--set-param [SCOPE:]NAME=VALUE]... [--set-param-via qsf|source] [--map-only] [--if-busy queue|refuse] [--poll-secs N] [--timeout-secs N] [--max-unreachable-secs N] [--pull <out-dir>] [--output-subdir <dir>] [--include-rbf] [--include-sof] [--manifest [--force]] [--extra-file <glob>]... [--baseline <dir|job-id>] [--full] [--json]"
        }
        _ => QUARTUS_FIT_HELP,
    }
}

/// `Thu 14:05 CEST` for a Unix time, via the system `date` (BSD `-r` or GNU `-d @`); `None` when
/// neither works (e.g. on Windows), in which case callers show UTC only.
fn local_clock(secs: i64) -> Option<String> {
    let run = |args: &[String]| {
        std::process::Command::new("date")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let fmt = "+%a %H:%M %Z".to_string();
    run(&["-r".to_string(), secs.to_string(), fmt.clone()])
        .or_else(|| run(&["-d".to_string(), format!("@{secs}"), fmt]))
}

fn rel_duration(secs: u64) -> String {
    let (h, m) = (secs / 3600, (secs % 3600) / 60);
    match (h, m) {
        (0, 0) => "under a minute".into(),
        (0, m) => format!("{m}m"),
        (h, m) => format!("{h}h {m:02}m"),
    }
}

/// `Thu 14:05 CEST (2026-12-05T13:05:00Z)`, or just the UTC stamp when local time is unavailable.
fn clock_text(utc: &str) -> String {
    match apdt_core::quartus_registry::parse_utc_secs(utc).and_then(local_clock) {
        Some(local) => format!("{local} ({utc})"),
        None => utc.to_string(),
    }
}

/// One line for a job: state, current phase with its elapsed time, total elapsed and the ETA.
fn brief_job_line(res: &Value, job: &Value, eta: &Value) -> String {
    let id = job["job_id"].as_str().unwrap_or_default();
    let state = job["state"].as_str().unwrap_or_default();
    let mut out = format!("{id} · {state}");
    let fit = res["active_fits"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|f| f["job_id"].as_str() == Some(id));
    if let Some(f) = fit {
        let phase = f["current_phase_label"].as_str().unwrap_or("running");
        let in_phase = f["phases"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["label"].as_str() == Some(phase))
            .and_then(|p| p["elapsed"].as_str());
        match in_phase {
            Some(el) => out.push_str(&format!(" · phase {phase} {el}")),
            None => out.push_str(&format!(" · phase {phase}")),
        }
        if let Some(t) = f["total_elapsed"].as_str() {
            out.push_str(&format!(" · total {t}"));
        }
    }
    if let Some(ec) = job["exit_code"].as_i64() {
        out.push_str(&format!(" · exit {ec}"));
    }
    if let Some(finish) = eta["finish_at"].as_str() {
        out.push_str(&format!(
            " · ETA {} (in {}, est)",
            clock_text(finish),
            rel_duration(eta["remaining_secs"].as_u64().unwrap_or(0))
        ));
    }
    out
}

/// `status --brief`: the phase and ETA lines only, no log tail, resources or process lists.
fn brief_status_text(res: &Value) -> String {
    if let Some(job) = res.get("job").filter(|v| !v.is_null()) {
        return brief_job_line(res, job, &res["eta"]);
    }
    let mut lines = Vec::new();
    if let Some(line) = capacity_line(&res["capacity"]) {
        lines.push(format!("capacity: {line}"));
    }
    for job in res["recent_jobs"].as_array().into_iter().flatten() {
        let state = job["state"].as_str().unwrap_or_default();
        if state == "running" || state == "queued" {
            let id = job["job_id"].as_str().unwrap_or_default();
            lines.push(brief_job_line(res, job, &res["eta_by_job"][id]));
        }
    }
    if lines.is_empty() {
        lines.push("no queued or running fits".into());
    }
    lines.join("\n")
}

/// Queue position, estimated start and estimated finish for a `start` result.
fn start_estimate_lines(res: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(pos) = res["queue_position"].as_u64() {
        let cap = &res["capacity"];
        let slots = match (cap["running"].as_u64(), cap["max_concurrent"].as_u64()) {
            (Some(r), Some(m)) => format!(" ({r}/{m} fit slots in use)"),
            _ => String::new(),
        };
        out.push(format!("queue position: {pos}{slots}"));
    }
    if let Some(start) = res["est_start_at"].as_str() {
        out.push(format!("est. start: {}", clock_text(start)));
    }
    if let Some(finish) = res["eta"]["finish_at"].as_str() {
        out.push(format!(
            "est. finish: {} — in {} ({})",
            clock_text(finish),
            rel_duration(res["eta"]["remaining_secs"].as_u64().unwrap_or(0)),
            res["eta"]["basis"].as_str().unwrap_or("est")
        ));
    } else if res["queue_position"].as_u64().is_some() || res["job_id"].is_string() {
        out.push(
            "est. finish: unknown (no finished fit with this label family and project yet)".into(),
        );
    }
    out
}

fn format_history_summary(res: &Value) -> String {
    let jobs = res
        .get("jobs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if jobs.is_empty() {
        return format!(
            "no recorded jobs ({})",
            res.get("registry")
                .and_then(Value::as_str)
                .unwrap_or("registry")
        );
    }
    let s = |j: &Value, k: &str| j.get(k).and_then(Value::as_str).unwrap_or("-").to_string();
    jobs.iter()
        .map(|j| {
            let dur = j
                .get("duration_secs")
                .and_then(Value::as_u64)
                .map(apdt_core::quartus_fit::format_elapsed_hms)
                .unwrap_or_else(|| "-".into());
            format!(
                "{}  {:<9} {:<10} {}  {}  {}",
                s(j, "job_id"),
                s(j, "state"),
                dur,
                s(j, "label"),
                s(j, "project"),
                s(j, "finished_at")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn attach_ssh_overrides(obj: &mut Map<String, Value>, args: &[String]) -> Result<(), String> {
    if let Some(h) = value(args, "--host") {
        obj.insert("host".into(), json!(h));
    }
    if let Some(p) = value(args, "--port") {
        let port = p
            .trim()
            .parse::<u16>()
            .map_err(|_| format!("invalid --port '{p}' (expected 1..=65535)"))?;
        obj.insert("port".into(), json!(port));
    }
    if let Some(id) = value(args, "--identity") {
        obj.insert("identity_file".into(), json!(id));
    }
    Ok(())
}

fn parse_start_payload(args: &[String]) -> Result<Value, String> {
    if args.is_empty()
        || (value(args, "--project").is_none()
            && value(args, "--top").is_none()
            && value(args, "--update-mif").is_none()
            && value(args, "--cmd").is_none())
    {
        return Err(QUARTUS_FIT_START_USAGE.to_string());
    }
    let mut obj = Map::new();
    attach_ssh_overrides(&mut obj, args)?;
    if let Some(ls) = value(args, "--local-src") {
        obj.insert("local_src".into(), json!(ls));
    }
    if let Some(rd) = value(args, "--remote-dir") {
        obj.insert("remote_dir".into(), json!(rd));
    }
    if let Some(proj) = value(args, "--project") {
        obj.insert("project".into(), json!(proj));
    }
    if let Some(rev) = value(args, "--revision") {
        obj.insert("revision".into(), json!(rev));
    }
    if let Some(cmd) = value(args, "--cmd") {
        obj.insert("command".into(), json!(cmd));
    }
    if let Some(lbl) = value(args, "--label") {
        obj.insert("label".into(), json!(lbl));
    }
    if let Some(ag) = value(args, "--agent") {
        obj.insert("agent".into(), json!(ag));
    }
    if let Some(pn) = value(args, "--project-name") {
        obj.insert("project_name".into(), json!(pn));
    }
    if let Some(br) = value(args, "--branch") {
        obj.insert("git_branch".into(), json!(br));
    }
    if flag(args, "--skip-sync") {
        obj.insert("skip_sync".into(), json!(true));
    }
    if flag(args, "--map-only") {
        obj.insert("map_only".into(), json!(true));
    }
    let set_params = values(args, "--set-param");
    if !set_params.is_empty() {
        obj.insert("set_params".into(), json!(set_params));
    }
    if let Some(via) = value(args, "--set-param-via") {
        obj.insert("set_param_via".into(), json!(via));
    }
    if flag(args, "--virtual-pins") {
        obj.insert("virtual_pins".into(), json!(true));
    }
    let vpin_except = comma_or_repeat_values(args, "--virtual-pins-except");
    if !vpin_except.is_empty() {
        obj.insert("virtual_pins_except".into(), json!(vpin_except));
    }
    if let Some(mif) = value(args, "--update-mif") {
        obj.insert("update_mif".into(), json!(mif));
    }
    if let Some(tgt) = value(args, "--mif-target") {
        obj.insert("update_mif_target".into(), json!(tgt));
    }
    if let Some(top) = value(args, "--top") {
        obj.insert("top_entity".into(), json!(top));
    }
    if let Some(seed_raw) = value(args, "--seed") {
        let seed = seed_raw
            .trim()
            .parse::<u32>()
            .map_err(|_| format!("invalid --seed '{seed_raw}' (expected positive integer >= 1)"))?;
        if seed == 0 {
            return Err("invalid --seed '0' (expected positive integer >= 1)".into());
        }
        obj.insert("seed".into(), json!(seed));
    }
    if let Some(mode) = value(args, "--optimization-mode") {
        obj.insert("optimization_mode".into(), json!(mode));
    }
    let globals = values(args, "--set-global");
    if !globals.is_empty() {
        obj.insert("global_assignments".into(), json!(globals));
    }
    let qsf_append = comma_or_repeat_values(args, "--qsf-append");
    if !qsf_append.is_empty() {
        obj.insert("qsf_append_files".into(), json!(qsf_append));
    }
    let verilog = comma_or_repeat_values(args, "--verilog");
    if !verilog.is_empty() {
        obj.insert("verilog_files".into(), json!(verilog));
    }
    let sdc = comma_or_repeat_values(args, "--sdc");
    if !sdc.is_empty() {
        obj.insert("sdc_files".into(), json!(sdc));
    }
    if flag(args, "--sanitize-identifiers") {
        obj.insert("sanitize_identifiers".into(), json!(true));
    }
    if let Some(ib) = value(args, "--if-busy") {
        obj.insert("if_busy".into(), json!(ib));
    }
    let excludes = comma_or_repeat_values(args, "--exclude");
    if !excludes.is_empty() {
        obj.insert("extra_excludes".into(), json!(excludes));
    }
    Ok(Value::Object(obj))
}

fn build_pull_payload(
    args: &[String],
    job_id: Option<&str>,
    local_out_dir: &str,
) -> Result<Value, String> {
    let mut obj = Map::new();
    attach_ssh_overrides(&mut obj, args)?;
    if let Some(id) = job_id {
        obj.insert("job_id".into(), json!(id));
    }
    if let Some(rd) = value(args, "--remote-dir") {
        obj.insert("remote_dir".into(), json!(rd));
    }
    if let Some(sub) = value(args, "--output-subdir") {
        obj.insert("remote_output_subdir".into(), json!(sub));
    }
    obj.insert("local_out_dir".into(), json!(local_out_dir));
    if flag(args, "--include-rbf") {
        obj.insert("include_rbf".into(), json!(true));
    }
    if flag(args, "--include-sof") {
        obj.insert("include_sof".into(), json!(true));
    }
    let mut extra_files = comma_or_repeat_values(args, "--extra-file");
    extra_files.extend(comma_or_repeat_values(args, "--glob"));
    if !extra_files.is_empty() {
        obj.insert("extra_files".into(), json!(extra_files));
    }
    if let Some(base) = value(args, "--baseline") {
        obj.insert("baseline_dir".into(), json!(base));
    }
    if flag(args, "--manifest") {
        obj.insert("manifest".into(), json!(true));
    }
    if flag(args, "--force") {
        obj.insert("force_manifest".into(), json!(true));
    }
    if flag(args, "--full") {
        obj.insert("summary".into(), json!(false));
    }
    Ok(Value::Object(obj))
}

static EXIT_OVERRIDE: AtomicI32 = AtomicI32::new(0);
static EXIT_QUIET_JSON: AtomicBool = AtomicBool::new(false);

/// Records the process exit code `main` must use for the error returned by the
/// current command (`quiet_json`: stdout already carries the full JSON result,
/// so `main` must not print a second error object).
pub(crate) fn set_exit(code: i32, quiet_json: bool) {
    EXIT_OVERRIDE.store(code, Ordering::Relaxed);
    EXIT_QUIET_JSON.store(quiet_json, Ordering::Relaxed);
}

pub(crate) fn exit_override() -> Option<(i32, bool)> {
    match EXIT_OVERRIDE.load(Ordering::Relaxed) {
        0 => None,
        c => Some((c, EXIT_QUIET_JSON.load(Ordering::Relaxed))),
    }
}

/// Marks an argument-parsing failure (exit 2) and passes the message through.
fn usage_err(msg: impl Into<String>) -> String {
    set_exit(quartus_wait::EXIT_USAGE, false);
    msg.into()
}

struct WaitParams {
    poll_secs: u64,
    timeout_secs: u64,
    max_unreachable_secs: u64,
}

fn parse_wait_params(args: &[String]) -> Result<WaitParams, String> {
    Ok(WaitParams {
        poll_secs: parse_opt_usize(args, "--poll-secs")?.unwrap_or(10) as u64,
        timeout_secs: parse_opt_usize(args, "--timeout-secs")?
            .map_or(quartus_wait::DEFAULT_TIMEOUT_SECS, |n| n as u64),
        max_unreachable_secs: parse_opt_usize(args, "--max-unreachable-secs")?
            .map_or(quartus_wait::DEFAULT_MAX_UNREACHABLE_SECS, |n| n as u64),
    })
}

impl WaitParams {
    fn options(&self) -> WaitOptions {
        WaitOptions::from_secs(self.poll_secs, self.timeout_secs, self.max_unreachable_secs)
    }
}

/// Waits for `job_id` (`watch --until terminal` with transient-SSH retry; see
/// `apdt_core::quartus_events::watch_jobs`).
fn wait_for_fit_job(
    args: &[String],
    job_id: &str,
    params: &WaitParams,
    json_out: bool,
) -> Result<WaitOutcome, String> {
    quartus_watch::wait_via_watch(args, job_id, params, json_out)
}

/// Shared tail of `wait` and `run`: optional pull, output, documented exit code.
fn finish_fit_wait(
    args: &[String],
    job_id: &str,
    started: Option<&Value>,
    outcome: WaitOutcome,
    params: &WaitParams,
    json_out: bool,
) -> Result<(), String> {
    match outcome {
        WaitOutcome::Terminal { state, status } => {
            let mut pull_error: Option<String> = None;
            let pull_res = match value(args, "--pull") {
                Some(out_dir) if state == "succeeded" || state == "failed" => {
                    let payload = build_pull_payload(args, Some(job_id), out_dir)?;
                    let callbacks = cli_mcp_callbacks();
                    let clock = SystemClock::new();
                    let res = quartus_wait::retry_transient(
                        &clock,
                        &params.options(),
                        || {
                            mcp::invoke_tool_json(
                                "pocket_quartus_fit_pull",
                                &payload,
                                Some(&callbacks),
                            )
                        },
                        |ev: WaitEvent| {
                            if !json_out {
                                eprintln!("{}", ev.line(job_id));
                            }
                        },
                    );
                    match res {
                        Ok(v) => Some(v),
                        Err(RetryFailure::Unreachable {
                            down_secs,
                            last_error,
                        }) => {
                            set_exit(quartus_wait::EXIT_UNREACHABLE, false);
                            return Err(format!(
                                "VM unreachable for {down_secs}s while pulling results of fit job {job_id} (job state: {state}): {last_error}"
                            ));
                        }
                        Err(RetryFailure::Error(e)) if state == "succeeded" => {
                            return Err(e.to_string());
                        }
                        // A failed job's outcome (exit 10) must not be masked by a pull problem.
                        Err(RetryFailure::Error(e)) => {
                            pull_error = Some(e.to_string());
                            None
                        }
                    }
                }
                _ => None,
            };
            let code = quartus_wait::exit_code_for_state(&state);
            let mut combined = json!({
                "status": status,
                "pull": pull_res,
                "exit_code": code,
                "exit_reason": state,
            });
            if let Some(st) = started {
                combined["start"] = st.clone();
            }
            if let Some(ref pe) = pull_error {
                combined["pull_error"] = json!(pe);
            }
            emit(json_out, &combined, || {
                let mut msg = format!("{job_id}: {state}");
                if let Some(ref p) = pull_res {
                    msg.push('\n');
                    msg.push_str(&format_pull_summary(p));
                }
                if let Some(ref pe) = pull_error {
                    msg.push_str(&format!("\npull failed: {pe}"));
                }
                msg
            })?;
            if code != quartus_wait::EXIT_OK {
                set_exit(code, json_out);
                return Err(format!("fit job {job_id} ended with state '{state}'"));
            }
            Ok(())
        }
        WaitOutcome::Timeout { last_state } => {
            set_exit(quartus_wait::EXIT_TIMEOUT, false);
            Err(format!(
                "timed out after {}s waiting for fit job {job_id} (last state: {last_state}); the job keeps running on the VM",
                params.timeout_secs
            ))
        }
        WaitOutcome::Unreachable {
            down_secs,
            last_error,
            last_state,
        } => {
            set_exit(quartus_wait::EXIT_UNREACHABLE, false);
            Err(format!(
                "VM unreachable for {down_secs}s while waiting for fit job {job_id} (last known state: {last_state}; the job may still be running): {last_error}"
            ))
        }
        WaitOutcome::NotFound(e) => {
            set_exit(quartus_wait::EXIT_NOT_FOUND, false);
            Err(e.to_string())
        }
        WaitOutcome::Error(e) => Err(e.to_string()),
    }
}

fn format_pull_summary(res: &Value) -> String {
    let pulled = res["pulled_files"].as_array().map_or(0, Vec::len);
    let mut msg = format!(
        "pulled {pulled} file(s) from {} -> {}",
        res["remote_output_dir"].as_str().unwrap_or_default(),
        res["local_out_dir"].as_str().unwrap_or_default()
    );
    if let Some(r) = res.get("report").filter(|v| !v.is_null()) {
        let m10k = r.pointer("/resources/m10k_used").and_then(Value::as_u64);
        let setup = r
            .pointer("/timing/worst_setup_slack_ns")
            .and_then(Value::as_f64);
        let corner = r
            .pointer("/timing/worst_setup_corner")
            .and_then(Value::as_str);
        let rwarns = r
            .get("ram_warnings_total")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if let Some(m) = m10k {
            msg.push_str(&format!(" · M10K={m}"));
        }
        if let Some(s) = setup {
            match corner {
                Some(cn) => msg.push_str(&format!(" · setup={s:.3}ns ({cn})")),
                None => msg.push_str(&format!(" · setup={s:.3}ns")),
            }
        }
        msg.push_str(&format!(" · ram_warnings={rwarns}"));
    }
    if let Some(w) = res.get("baseline_warning").and_then(Value::as_str) {
        msg.push_str(&format!("\nWarning: {w}"));
    } else if let Some(age) = res.get("baseline_age_secs").and_then(Value::as_u64) {
        msg.push_str(&format!(
            "\nBaseline reports are {} old (newest *.rpt/*.summary file, by modification time).",
            if age >= 86400 {
                format!("{} d", age / 86400)
            } else if age >= 3600 {
                format!("{} h", age / 3600)
            } else {
                format!("{} min", age / 60)
            }
        ));
    }
    if let Some(hl) = res.pointer("/compare/highlights").and_then(Value::as_array) {
        for item in hl {
            if let Some(line) = item.as_str() {
                msg.push('\n');
                msg.push_str(line);
            }
        }
    }
    msg
}

/// One line for the `capacity` object of a status result: fits running vs allowed, free memory and
/// whether another fit would start now.
fn capacity_line(c: &Value) -> Option<String> {
    let max = c["max_concurrent"].as_u64()?;
    let mut parts = vec![format!(
        "{}/{max} fits running{}",
        c["running"].as_u64().unwrap_or(0),
        if c["max_is_configured"].as_bool().unwrap_or(false) {
            " (configured limit)"
        } else {
            " (sized from the VM)"
        }
    )];
    if let Some(avail) = c["mem_available_mb"].as_u64() {
        parts.push(format!("{:.1} GB RAM free", avail as f64 / 1024.0));
    }
    let queued = c["queued"].as_u64().unwrap_or(0);
    if queued > 0 {
        parts.push(format!("{queued} queued"));
    }
    if c["can_start"].as_bool().unwrap_or(false) {
        parts.push("room for another fit".into());
    } else if let Some(r) = c["reason"].as_str() {
        parts.push(format!("next fit waits: {r}"));
    }
    Some(parts.join(" · "))
}

pub fn run_quartus_fit(args: &[String], json_out: bool) -> Result<(), String> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let rest = if args.is_empty() { args } else { &args[1..] };
    if matches!(sub, "" | "--help" | "-h" | "help") {
        println!("{QUARTUS_FIT_HELP}");
        return Ok(());
    }
    if wants_help(rest) {
        println!("{}", quartus_fit_subcommand_help(sub));
        return Ok(());
    }
    match sub {
        "config" => {
            let mut obj = Map::new();
            attach_ssh_overrides(&mut obj, rest)?;
            if let Some(rb) = value(rest, "--remote-base") {
                obj.insert("remote_base_dir".into(), json!(rb));
            }
            if let Some(qb) = value(rest, "--quartus-bin") {
                obj.insert("quartus_bin_dir".into(), json!(qb));
            }
            if let Some(lf) = value(rest, "--lock-file") {
                obj.insert("lock_file".into(), json!(lf));
            }
            if let Some(jd) = value(rest, "--jobs-dir") {
                obj.insert("jobs_dir".into(), json!(jd));
            }
            let excludes = comma_or_repeat_values(rest, "--exclude");
            if !excludes.is_empty() {
                obj.insert("sync_excludes".into(), json!(excludes));
            }
            // `auto` (or 0) clears the fixed cap so the VM's cores and memory size it again.
            if let Some(raw) = value(rest, "--max-concurrent") {
                let n = if raw.eq_ignore_ascii_case("auto") {
                    0
                } else {
                    raw.parse::<u64>().map_err(|_| {
                        format!("--max-concurrent expects a number or `auto`, got `{raw}`")
                    })?
                };
                obj.insert("max_concurrent".into(), json!(n));
            }
            for (flag_name, key) in [
                ("--mem-per-fit", "mem_per_fit_mb"),
                ("--mem-reserve", "mem_reserve_mb"),
                ("--cores-per-fit", "cores_per_fit"),
            ] {
                if let Some(n) = parse_opt_usize(rest, flag_name)? {
                    obj.insert(key.into(), json!(n));
                }
            }
            if flag(rest, "--clear") {
                obj.insert("clear".into(), json!(true));
            }
            if flag(rest, "--test") {
                obj.insert("test".into(), json!(true));
            }
            let res = invoke_with_cli_callbacks("pocket_quartus_fit_config", &Value::Object(obj))?;
            emit(json_out, &res, || {
                let host = res
                    .pointer("/config/host")
                    .and_then(Value::as_str)
                    .unwrap_or("(not set)");
                let mut line = format!(
                    "VM host={host} · config={}",
                    res["config_path"].as_str().unwrap_or_default()
                );
                if let Some(p) = res.get("probe").filter(|v| !v.is_null()) {
                    let ok = p["reachable"].as_bool().unwrap_or(false);
                    let qsh = p["quartus_sh_path"].as_str().unwrap_or("missing");
                    let flock = p["has_flock"].as_bool().unwrap_or(false);
                    let rsync = p["has_rsync"].as_bool().unwrap_or(false);
                    line.push_str(&format!(
                        " · reachable={ok} · flock={flock} · rsync={rsync} · quartus_sh={qsh}"
                    ));
                }
                match res.pointer("/config/max_concurrent").and_then(Value::as_u64) {
                    Some(n) => line.push_str(&format!(" · max_concurrent={n}")),
                    None => line.push_str(" · max_concurrent=auto"),
                }
                line
            })
        }
        "start" => {
            let payload = parse_start_payload(rest)?;
            let res = invoke_with_cli_callbacks("pocket_quartus_fit_start", &payload)?;
            emit(json_out, &res, || {
                let job_id = res["job_id"].as_str().unwrap_or_default();
                let mut msg = format!(
                    "queued {job_id} on {} (detached on VM — survives SSH/shell close; remote_dir={}, lock={})\npoll: apdt quartus-fit wait {job_id}",
                    res["host"].as_str().unwrap_or_default(),
                    res["remote_dir"].as_str().unwrap_or_default(),
                    res["lock_file"].as_str().unwrap_or_default()
                );
                if res["vm_busy"].as_bool().unwrap_or(false) {
                    let behind: Vec<&str> = res["queued_behind"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect();
                    msg.push_str(&format!(
                        "\nVM has no free fit slot — queued behind: {}. Use --if-busy refuse to fail fast, or check apdt quartus-fit status.",
                        behind.join("; ")
                    ));
                }
                for line in start_estimate_lines(&res) {
                    msg.push_str(&format!("\n{line}"));
                }
                msg
            })
        }
        "adopt" => {
            let pos = positionals(rest);
            let dir = pos
                .first()
                .copied()
                .ok_or_else(|| usage_err(QUARTUS_FIT_ADOPT_USAGE))?;
            let mut obj = Map::new();
            attach_ssh_overrides(&mut obj, rest)?;
            obj.insert("remote_dir".into(), json!(dir));
            for (flag_name, key) in [
                ("--label", "label"),
                ("--log", "log_file"),
                ("--agent", "agent"),
                ("--project-name", "project_name"),
                ("--branch", "git_branch"),
            ] {
                if let Some(v) = value(rest, flag_name) {
                    obj.insert(key.into(), json!(v));
                }
            }
            if let Some(raw) = value(rest, "--pid") {
                let pid = raw
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|p| *p >= 2)
                    .ok_or_else(|| usage_err(format!("invalid --pid '{raw}' (expected a process id)")))?;
                obj.insert("pid".into(), json!(pid));
            }
            let res = invoke_with_cli_callbacks("pocket_quartus_fit_adopt", &Value::Object(obj))?;
            emit(json_out, &res, || {
                let job_id = res["job_id"].as_str().unwrap_or_default();
                let state = res["state"].as_str().unwrap_or_default();
                let pids: Vec<String> = res["pids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|p| p.as_u64().map(|n| n.to_string()))
                    .collect();
                let mut msg = format!(
                    "adopted {job_id} ({state}) from {}",
                    res["remote_dir"].as_str().unwrap_or_default()
                );
                if !pids.is_empty() {
                    msg.push_str(&format!("\nfollowing pid(s): {}", pids.join(", ")));
                }
                if state == "running" {
                    msg.push_str(&format!(
                        "\nA detached watcher records the final state. poll: apdt quartus-fit wait {job_id} --pull <dir>"
                    ));
                } else {
                    msg.push_str(&format!(
                        "\nThe run had already finished. pull: apdt quartus-fit pull {job_id} <dir>"
                    ));
                }
                msg
            })
        }
        "reorder" => {
            let pos = positionals(rest);
            if pos.is_empty() {
                return Err("usage: apdt quartus-fit reorder <job-id>...".into());
            }
            let mut obj = Map::new();
            attach_ssh_overrides(&mut obj, rest)?;
            obj.insert("job_ids".into(), json!(pos));
            let res = invoke_with_cli_callbacks("pocket_quartus_fit_reorder", &Value::Object(obj))?;
            emit(json_out, &res, || {
                let mut q: Vec<(u64, String)> = res["recent_jobs"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter(|j| j["state"] == "queued")
                            .map(|j| {
                                (
                                    j["queue_rank"].as_u64().unwrap_or(u64::MAX),
                                    j["job_id"].as_str().unwrap_or("?").to_string(),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                q.sort();
                let line: Vec<String> = q.into_iter().map(|(_, id)| id).collect();
                format!("queue order: {}", line.join(" > "))
            })
        }
        "pause" | "resume" => {
            let resume = sub == "resume";
            let pos = positionals(rest);
            let Some(id) = pos.first().copied() else {
                return Err(format!("usage: apdt quartus-fit {sub} <job-id>"));
            };
            let mut obj = Map::new();
            attach_ssh_overrides(&mut obj, rest)?;
            obj.insert("job_id".into(), json!(id));
            obj.insert("resume".into(), json!(resume));
            let res = invoke_with_cli_callbacks("pocket_quartus_fit_pause", &Value::Object(obj))?;
            emit(json_out, &res, || {
                let job = &res["job"];
                let paused = job["paused"].as_bool().unwrap_or(false);
                format!(
                    "{} · state={} · {}",
                    job["job_id"].as_str().unwrap_or(id),
                    job["state"].as_str().unwrap_or("unknown"),
                    if paused {
                        "paused (resume with: apdt quartus-fit resume <job-id>)"
                    } else {
                        "running or waiting again"
                    }
                )
            })
        }
        "start-now" => {
            let pos = positionals(rest);
            let Some(id) = pos.first().copied() else {
                return Err("usage: apdt quartus-fit start-now <job-id>".into());
            };
            let mut obj = Map::new();
            attach_ssh_overrides(&mut obj, rest)?;
            obj.insert("job_id".into(), json!(id));
            let res = invoke_with_cli_callbacks("pocket_quartus_fit_start_now", &Value::Object(obj))?;
            emit(json_out, &res, || {
                let job = &res["job"];
                format!(
                    "{} · state={} (started now, past the queue and capacity limits)",
                    job["job_id"].as_str().unwrap_or(id),
                    job["state"].as_str().unwrap_or("unknown")
                )
            })
        }
        "status" | "cancel" => {
            let pos = positionals(rest);
            let cancel = sub == "cancel" || flag(rest, "--cancel");
            let job_id = pos.first().copied();
            if sub == "cancel" && job_id.is_none() {
                return Err("usage: apdt quartus-fit cancel <job-id>".into());
            }
            let mut obj = Map::new();
            attach_ssh_overrides(&mut obj, rest)?;
            if let Some(id) = job_id {
                obj.insert("job_id".into(), json!(id));
            }
            let brief = flag(rest, "--brief") && sub == "status";
            if let Some(tail) = parse_opt_usize(rest, "--tail")? {
                obj.insert("tail_lines".into(), json!(tail));
            } else if brief {
                // Brief output never shows the log, so do not fetch it.
                obj.insert("tail_lines".into(), json!(0));
            }
            if cancel {
                obj.insert("cancel".into(), json!(true));
            }
            if let Some(n) = parse_opt_usize(rest, "--limit")? {
                obj.insert("limit".into(), json!(n));
            }
            if let Some(st) = value(rest, "--state") {
                obj.insert("state".into(), json!(st));
            }
            if let Some(p) = value(rest, "--label-prefix") {
                obj.insert("label_prefix".into(), json!(p));
            }
            if let Some(p) = value(rest, "--project") {
                obj.insert("project".into(), json!(p));
            }
            if flag(rest, "--mine") {
                obj.insert("mine".into(), json!(true));
            }
            let tool = if sub == "cancel" {
                obj.remove("cancel");
                "pocket_quartus_fit_cancel"
            } else {
                "pocket_quartus_fit_status"
            };
            let res = invoke_with_cli_callbacks(tool, &Value::Object(obj))?;
            emit(json_out, &res, || {
                if brief {
                    return brief_status_text(&res);
                }
                let busy = res["vm_busy"].as_bool().unwrap_or(false);
                if let Some(job) = res.get("job").filter(|v| !v.is_null()) {
                    let mut out = format!(
                        "{} · state={} · vm_busy={busy} · lock_busy={}",
                        job["job_id"].as_str().unwrap_or_default(),
                        job["state"].as_str().unwrap_or_default(),
                        res["lock_busy"].as_bool().unwrap_or(false)
                    );
                    if let Some(ec) = job["exit_code"].as_i64() {
                        out.push_str(&format!(" · exit={ec}"));
                    }
                    if let Some(procs) = res["external_quartus_procs"].as_array()
                        && !procs.is_empty()
                    {
                        out.push_str(&format!(" · quartus_procs={}", procs.len()));
                    }
                    if let Some(tail) = res["log_tail"].as_array()
                        && !tail.is_empty()
                    {
                        for l in tail {
                            if let Some(s) = l.as_str() {
                                out.push('\n');
                                out.push_str(s);
                            }
                        }
                    }
                    out
                } else {
                    let count = res["recent_jobs"].as_array().map_or(0, Vec::len);
                    let mut out = format!(
                        "host={} · vm_busy={busy} · lock_busy={} · recent_jobs={count}",
                        res["host"].as_str().unwrap_or_default(),
                        res["lock_busy"].as_bool().unwrap_or(false),
                    );
                    if let Some(h) = res["lock_holder"].as_str() {
                        out.push_str(&format!(" · holder={h}"));
                    }
                    if let Some(line) = capacity_line(&res["capacity"]) {
                        out.push_str(&format!("\n  capacity: {line}"));
                    }
                    if let Some(r) = res.get("resources").filter(|v| v.is_object()) {
                        let mut parts = Vec::new();
                        if let Some(l1) = r["load_1m"].as_f64() {
                            if let Some(cores) = r["cpu_cores"].as_u64() {
                                parts.push(format!("cpu=load {l1:.2}/{cores}c"));
                            } else {
                                parts.push(format!("cpu=load {l1:.2}"));
                            }
                        }
                        if let (Some(used), Some(tot)) =
                            (r["mem_used_mb"].as_u64(), r["mem_total_mb"].as_u64())
                        {
                            parts.push(format!("ram={used}/{tot}MB"));
                        }
                        if let (Some(used_kb), Some(tot_kb)) =
                            (r["disk_used_kb"].as_u64(), r["disk_total_kb"].as_u64())
                        {
                            let pct = r["disk_used_percent"].as_u64().unwrap_or(0);
                            parts.push(format!(
                                "disk={:.1}/{:.1}GB ({pct}%)",
                                used_kb as f64 / (1024.0 * 1024.0),
                                tot_kb as f64 / (1024.0 * 1024.0)
                            ));
                        }
                        if !parts.is_empty() {
                            out.push_str(&format!("\n  resources: {}", parts.join(" · ")));
                        }
                    }
                    if let Some(afits) = res["active_fits"].as_array().filter(|a| !a.is_empty()) {
                        for f in afits {
                            let tag = match (
                                f["source"].as_str(),
                                f["label"].as_str(),
                                f["job_id"].as_str(),
                            ) {
                                (Some("apdt"), Some(lb), _) => format!("apdt:{lb}"),
                                (Some("apdt"), None, Some(jid)) => format!("apdt:{jid}"),
                                _ => format!("external:{}", f["owner"].as_str().unwrap_or("?")),
                            };
                            let cur = f["current_phase_label"].as_str().unwrap_or("running");
                            let tot = f["total_elapsed"].as_str().unwrap_or("—");
                            let mut phase_bits = Vec::new();
                            if let Some(phases) = f["phases"].as_array() {
                                for ph in phases {
                                    let pl = ph["label"].as_str().unwrap_or("?");
                                    let ps = ph["state"].as_str().unwrap_or("?");
                                    let el = ph["elapsed"].as_str().unwrap_or("—");
                                    phase_bits.push(format!("{pl}={ps}({el})"));
                                }
                            }
                            out.push_str(&format!(
                                "\n  fit [{tag}] phase={cur} total={tot} cpu={:.1}% mem={:.1}%",
                                f["total_cpu_percent"].as_f64().unwrap_or(0.0),
                                f["total_mem_percent"].as_f64().unwrap_or(0.0),
                            ));
                            if !phase_bits.is_empty() {
                                out.push_str(&format!(" · {}", phase_bits.join(", ")));
                            }
                        }
                    } else if let Some(aprocs) =
                        res["active_processes"].as_array().filter(|a| !a.is_empty())
                    {
                        for p in aprocs {
                            let user = p["user"].as_str().unwrap_or("?");
                            let src = p["source"].as_str().unwrap_or("external");
                            let tag = match (src, p["job_id"].as_str()) {
                                ("apdt", Some(jid)) => format!("apdt:{jid}"),
                                _ => src.to_string(),
                            };
                            let pid = p["pid"].as_u64().unwrap_or(0);
                            let cpu = p["cpu_percent"].as_f64().unwrap_or(0.0);
                            let mem = p["mem_percent"].as_f64().unwrap_or(0.0);
                            let cmd = p["command"].as_str().unwrap_or_default();
                            out.push_str(&format!(
                                "\n  proc [{tag}] {user} pid={pid} cpu={cpu:.1}% mem={mem:.1}%: {cmd}"
                            ));
                        }
                    } else if let Some(procs) = res["external_quartus_procs"].as_array() {
                        for p in procs {
                            if let Some(line) = p.as_str() {
                                out.push_str(&format!("\n  proc: {line}"));
                            }
                        }
                    }
                    if let Some(jobs) = res["recent_jobs"].as_array() {
                        for j in jobs {
                            out.push_str(&format!(
                                "\n  {} · {}",
                                j["job_id"].as_str().unwrap_or_default(),
                                j["state"].as_str().unwrap_or_default(),
                            ));
                        }
                    }
                    out
                }
            })
        }
        "pull" => {
            let pos = positionals(rest);
            let (job_id, local_out_dir) = if value(rest, "--remote-dir").is_some() && pos.len() == 1
            {
                (None, pos[0])
            } else {
                let first = pos.first().copied().ok_or(
                    "usage: apdt quartus-fit pull (<job-id> | --remote-dir <dir>) <local-out-dir> [--output-subdir <dir>] [--include-rbf] [--include-sof] [--manifest [--force]] [--baseline <dir|job-id>] [--full]",
                )?;
                let second = pos.get(1).copied().ok_or("missing <local-out-dir> path")?;
                (Some(first), second)
            };
            let payload = build_pull_payload(rest, job_id, local_out_dir)?;
            let res = invoke_with_cli_callbacks("pocket_quartus_fit_pull", &payload)?;
            emit(json_out, &res, || format_pull_summary(&res))
        }
        "events" => quartus_watch::run_events(rest, json_out),
        "watch" => quartus_watch::run_watch(rest, json_out),
        "history" => {
            let mut obj = Map::new();
            if let Some(p) = value(rest, "--label-prefix") {
                obj.insert("label_prefix".into(), json!(p));
            }
            if let Some(p) = value(rest, "--project") {
                obj.insert("project".into(), json!(p));
            }
            if let Some(l) = value(rest, "--limit") {
                let n = l
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| usage_err(format!("invalid --limit '{l}' (expected 1..=500)")))?;
                obj.insert("limit".into(), json!(n));
            }
            let res = invoke_with_cli_callbacks("pocket_quartus_fit_history", &Value::Object(obj))?;
            emit(json_out, &res, || format_history_summary(&res))
        }
        "wait" => {
            let pos = positionals(rest);
            let job_id = pos.first().copied().ok_or_else(|| {
                usage_err(
                    "usage: apdt quartus-fit wait <job-id> [--poll-secs N] [--timeout-secs N] [--max-unreachable-secs N] [--pull <out-dir>] [--output-subdir <dir>] [--include-rbf] [--include-sof] [--manifest [--force]] [--baseline <dir|job-id>] [--full]",
                )
            })?;
            let params = parse_wait_params(rest).map_err(usage_err)?;
            let outcome = wait_for_fit_job(rest, job_id, &params, json_out)?;
            finish_fit_wait(rest, job_id, None, outcome, &params, json_out)
        }
        "run" => {
            let start_payload = parse_start_payload(rest).map_err(usage_err)?;
            let params = parse_wait_params(rest).map_err(usage_err)?;
            let started = invoke_with_cli_callbacks("pocket_quartus_fit_start", &start_payload)?;
            let job_id = started["job_id"]
                .as_str()
                .ok_or("missing job_id from start")?
                .to_string();
            if !json_out {
                eprintln!(
                    "started {job_id} on {}",
                    started["host"].as_str().unwrap_or_default()
                );
                if started["vm_busy"].as_bool().unwrap_or(false) {
                    let behind: Vec<&str> = started["queued_behind"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect();
                    eprintln!(
                        "VM has no free fit slot — queued behind: {}. Use --if-busy refuse to fail fast, or check apdt quartus-fit status.",
                        behind.join("; ")
                    );
                }
                for line in start_estimate_lines(&started) {
                    eprintln!("{line}");
                }
            }
            let outcome = wait_for_fit_job(rest, &job_id, &params, json_out)?;
            finish_fit_wait(rest, &job_id, Some(&started), outcome, &params, json_out)
        }
        "" => Err("usage: apdt quartus-fit <config|start|status|history|cancel|start-now|pause|resume|reorder|adopt|events|watch|wait|pull|run> ...".into()),
        other => Err(format!(
            "unknown quartus-fit subcommand '{other}' (expected config, start, status, history, cancel, start-now, pause, resume, reorder, adopt, events, watch, wait, pull, run)"
        )),
    }
}

const JTAG_USAGE: &str = "usage: apdt jtag <probe|flash> ...\n  probe [--host <user@vm>] [--port <n>] [--identity <key>] [--idcode <hex8>] [--json]\n  flash [--host <user@vm>] [--port <n>] [--identity <key>] <file.sof> [--cable <name>] [--idcode <hex8>] [--no-idcode-check] [--json]\nUses the Quartus VM from `apdt quartus-fit config`; the USB Blaster must be attached to that VM. The default IDCODE is the Pocket's Cyclone V (02B050DD).";

pub fn run_jtag(args: &[String], json_out: bool) -> Result<(), String> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let rest = if args.is_empty() { args } else { &args[1..] };
    if matches!(sub, "" | "--help" | "-h" | "help") || wants_help(rest) {
        println!("{JTAG_USAGE}");
        return Ok(());
    }
    let mut obj = Map::new();
    attach_ssh_overrides(&mut obj, rest)?;
    if let Some(id) = value(rest, "--idcode") {
        obj.insert("idcode".into(), json!(id));
    }
    match sub {
        "probe" => {
            let res = invoke_with_cli_callbacks("pocket_jtag_probe", &Value::Object(obj))?;
            emit(json_out, &res, || {
                let mut msg = format!(
                    "{}: {}",
                    res["host"].as_str().unwrap_or_default(),
                    res["message"].as_str().unwrap_or_default()
                );
                for c in res["cables"].as_array().into_iter().flatten() {
                    msg.push_str(&format!("\n  {}", c["name"].as_str().unwrap_or_default()));
                    for d in c["devices"].as_array().into_iter().flatten() {
                        msg.push_str(&format!(
                            "\n    {}  {}",
                            d["idcode"].as_str().unwrap_or_default(),
                            d["name"].as_str().unwrap_or_default()
                        ));
                    }
                }
                msg
            })?;
            if res["device_found"].as_bool() == Some(true) {
                Ok(())
            } else {
                Err(res["message"]
                    .as_str()
                    .unwrap_or("device not found")
                    .to_string())
            }
        }
        "flash" => {
            let pos = positionals(rest);
            let sof = pos.first().copied().ok_or_else(|| usage_err(JTAG_USAGE))?;
            obj.insert("sof".into(), json!(sof));
            if let Some(c) = value(rest, "--cable") {
                obj.insert("cable".into(), json!(c));
            }
            if flag(rest, "--no-idcode-check") {
                obj.insert("skip_idcode_check".into(), json!(true));
            }
            let res = invoke_with_cli_callbacks("pocket_jtag_flash", &Value::Object(obj))?;
            emit(json_out, &res, || {
                let mut msg = format!(
                    "{} {} on {} (exit {})",
                    if res["success"].as_bool() == Some(true) {
                        "programmed"
                    } else {
                        "programming FAILED:"
                    },
                    res["sof"].as_str().unwrap_or_default(),
                    res["cable"].as_str().unwrap_or_default(),
                    res["exit_code"]
                );
                for l in res["output_tail"].as_array().into_iter().flatten() {
                    msg.push_str(&format!("\n  {}", l.as_str().unwrap_or_default()));
                }
                msg
            })?;
            if res["success"].as_bool() == Some(true) {
                Ok(())
            } else {
                Err("the JTAG programmer failed".to_string())
            }
        }
        other => Err(format!(
            "unknown jtag subcommand '{other}' (expected probe or flash)"
        )),
    }
}

#[cfg(test)]
mod brief_tests {
    use super::*;

    #[test]
    fn brief_job_line_shows_phase_total_and_eta() {
        let res = json!({
            "job": {"job_id": "fit-1-x", "state": "running"},
            "active_fits": [{
                "job_id": "fit-1-x",
                "current_phase_label": "fit",
                "total_elapsed": "00:41:10",
                "phases": [
                    {"label": "map", "state": "done", "elapsed": "00:16:41"},
                    {"label": "fit", "state": "running", "elapsed": "00:24:29"}
                ]
            }],
            "eta": {"finish_at": "2026-12-05T18:00:00Z", "remaining_secs": 4500, "label": "est"}
        });
        let line = brief_status_text(&res);
        assert!(!line.contains('\n'), "{line}");
        assert!(line.starts_with("fit-1-x · running · phase fit 00:24:29 · total 00:41:10"));
        assert!(
            line.contains("ETA ") && line.contains("in 1h 15m, est)"),
            "{line}"
        );
    }

    #[test]
    fn brief_status_without_eta_or_phase_stays_one_line() {
        let res = json!({"job": {"job_id": "fit-2-y", "state": "succeeded", "exit_code": 0}});
        assert_eq!(brief_status_text(&res), "fit-2-y · succeeded · exit 0");
    }

    #[test]
    fn brief_list_mode_lists_only_queued_and_running_fits() {
        let res = json!({
            "recent_jobs": [
                {"job_id": "a", "state": "running"},
                {"job_id": "b", "state": "queued"},
                {"job_id": "c", "state": "succeeded"}
            ],
            "eta_by_job": {"a": {"finish_at": "2026-12-05T18:00:00Z", "remaining_secs": 60}}
        });
        let text = brief_status_text(&res);
        assert_eq!(text.lines().count(), 2, "{text}");
        assert!(text.contains("a · running") && text.contains("b · queued"));
        assert!(!text.contains("c · succeeded"));
        assert_eq!(
            brief_status_text(&json!({"recent_jobs": []})),
            "no queued or running fits"
        );
    }
}
