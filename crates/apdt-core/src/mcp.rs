//! Built-in Model Context Protocol (MCP) JSON-RPC 2.0 server over stdio.
//!
//! Exposes Analogue Pocket openFPGA core authoring, `.rbf` -> `.rbf_r` bitstream
//! reversal, package scaffolding & editing, linting, `.bin` image conversion,
//! card checks, diagnostics decoding, and openFPGA Library submission tools so AI
//! assistants and toolchains can build/edit Pocket cores without custom Python.

use crate::{
    ErrorCode, TauError, build_series, builder, builds, card_role, core_install, core_lint,
    core_package::Limits,
    device, diag, diagnostics,
    icon::Fit,
    image_convert::{self, ImageSlot},
    inspect_card, inspect_card_core, menu_symptoms, openfpga_submit,
    package_editor::{self, PackagePatch, ScaffoldSpec},
    quartus_events,
    quartus_fit::{
        self, FitStatusInput, PullFitInput, StartFitInput, SystemSshTransport, VmConfigInput,
    },
    quartus_registry,
    quartus_report::{self, QuartusCompareInput, QuartusReportInput},
    skill_kb::{self, LearningDraft, LearningKind},
    taud, tpg,
};
use serde_json::{Map, Value, json};
use std::{
    env, fs,
    io::{self, BufRead, Read as _, Write},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const PROTOCOL_VERSION: &str = "2025-06-18";
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
pub const SERVER_NAME: &str = "analogue-pocket-dev-tools";
/// `<crate version>+<git commit>` (semver build metadata) so clients can prove which build answered.
pub const SERVER_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "+", env!("APDT_CORE_GIT_SHA"));

std::thread_local! {
    static CALLER_AGENT_CTX: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

pub fn normalize_agent_name(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return String::new();
    }
    if lower.contains("claude") || lower.contains("anthropic") {
        return "claude-code".to_string();
    }
    if lower.contains("codex") || lower.contains("openai") || lower.contains("chatgpt") {
        return "codex".to_string();
    }
    if lower.contains("antigravity") || lower == "agy" || lower.starts_with("agy-") {
        return "antigravity".to_string();
    }
    if lower.contains("gemini") {
        return "gemini-cli".to_string();
    }
    if lower.contains("cursor") {
        return "cursor".to_string();
    }
    if lower.contains("windsurf") || lower.contains("codeium") {
        return "windsurf".to_string();
    }
    if lower.contains("copilot") || lower.contains("vscode") || lower.contains("visual studio code")
    {
        return "vscode".to_string();
    }
    let clean: String = lower
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    clean.trim_matches('-').to_string()
}

pub fn current_caller_agent() -> Option<String> {
    CALLER_AGENT_CTX.with(|c| c.borrow().clone())
}

struct CallerAgentReset(Option<String>);
impl Drop for CallerAgentReset {
    fn drop(&mut self) {
        let prev = self.0.take();
        CALLER_AGENT_CTX.with(|c| *c.borrow_mut() = prev);
    }
}

pub fn with_caller_agent<R>(agent: Option<&str>, f: impl FnOnce() -> R) -> R {
    let normalized = agent.map(normalize_agent_name).filter(|s| !s.is_empty());
    let prev = CALLER_AGENT_CTX.with(|c| c.borrow_mut().replace(normalized.unwrap_or_default()));
    if CALLER_AGENT_CTX.with(|c| c.borrow().as_deref() == Some("")) {
        CALLER_AGENT_CTX.with(|c| *c.borrow_mut() = prev.clone());
        return f();
    }
    let _guard = CallerAgentReset(prev);
    f()
}

const LIBRARY_PLATFORMS_JSON: &str = include_str!("../data/library_platforms.json");

type SubmitCallback =
    Box<dyn Fn(&openfpga_submit::SubmissionDraft) -> Result<Value, TauError> + Send + Sync>;
type SyncSkillCallback = Box<dyn Fn(bool, bool) -> Result<Value, TauError> + Send + Sync>;
type SubmitSkillPrCallback = Box<dyn Fn(&str) -> Result<Value, TauError> + Send + Sync>;

/// Host callbacks and environment configuration injected by CLI/app binaries.
#[derive(Default)]
pub struct McpCallbacks {
    pub submit_openfpga_core: Option<SubmitCallback>,
    pub sync_skill: Option<SyncSkillCallback>,
    pub submit_skill_pr: Option<SubmitSkillPrCallback>,
    pub skill_root: Option<PathBuf>,
}

fn resolve_skill_root(callbacks: Option<&McpCallbacks>) -> PathBuf {
    callbacks
        .and_then(|c| c.skill_root.clone())
        .unwrap_or_else(skill_kb::default_skill_root)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn parse_slot(raw: &str) -> Result<ImageSlot, TauError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "icon" | "icon.bin" => Ok(ImageSlot::Icon),
        "platform" | "banner" | "platform.bin" => Ok(ImageSlot::PlatformBanner),
        other => Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("unknown image slot '{other}' (expected 'icon' or 'platform')"),
        )),
    }
}

fn parse_fit(raw: Option<&str>) -> Result<Fit, TauError> {
    match raw
        .unwrap_or("contain")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "contain" => Ok(Fit::Contain),
        "cover" => Ok(Fit::Cover),
        "stretch" => Ok(Fit::Stretch),
        other => Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("unknown fit mode '{other}' (expected contain, cover, or stretch)"),
        )),
    }
}

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, TauError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            TauError::e(
                ErrorCode::InvalidPathReference,
                format!("missing required string '{key}'"),
            )
        })
}

fn opt_bool(args: &Value, key: &str) -> Option<bool> {
    args.get(key).and_then(Value::as_bool)
}

fn opt_u32(args: &Value, key: &str) -> Result<Option<u32>, TauError> {
    Ok(match opt_usize(args, key)? {
        Some(n) => Some(u32::try_from(n).map_err(|_| {
            TauError::e(
                ErrorCode::InvalidPathReference,
                format!("`{key}` is too large."),
            )
        })?),
        None => None,
    })
}

fn opt_usize(args: &Value, key: &str) -> Result<Option<usize>, TauError> {
    let Some(val) = args.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let n = val.as_u64().ok_or_else(|| {
        TauError::e(
            ErrorCode::InvalidPathReference,
            format!("'{key}' must be a non-negative integer"),
        )
    })?;
    Ok(Some(n as usize))
}

fn parse_quartus_report_input(args: &Value) -> Result<QuartusReportInput, TauError> {
    if let Some(dir) = args.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(QuartusReportInput {
            dir: Some(dir.to_string()),
            ..Default::default()
        });
    }
    Ok(QuartusReportInput {
        dir: opt_str(args, "dir").map(str::to_string),
        map_rpt: opt_str(args, "map_rpt").map(str::to_string),
        fit_rpt: opt_str(args, "fit_rpt").map(str::to_string),
        sta_rpt: opt_str(args, "sta_rpt").map(str::to_string),
        summary: opt_bool(args, "summary").unwrap_or(false),
        max_unconstrained: opt_usize(args, "max_unconstrained")?,
        max_warnings: opt_usize(args, "max_warnings")?,
        max_ram_blocks: opt_usize(args, "max_ram_blocks")?,
        include_clocks: opt_bool(args, "include_clocks"),
        include_ram_warnings: opt_bool(args, "include_ram_warnings"),
        include_all_ram_warnings: opt_bool(args, "include_all_ram_warnings"),
    })
}

fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn json_tool_ok<T: serde::Serialize>(data: &T) -> Result<Value, TauError> {
    let text =
        serde_json::to_string(data).map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?;
    let val =
        serde_json::to_value(data).map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?;
    let structured = match val {
        Value::Object(_) => val,
        other => json!({ "value": other }),
    };
    Ok(json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": structured,
        "isError": false
    }))
}

fn json_tool_err(msg: impl Into<String>) -> Value {
    json!({
        "content": [{ "type": "text", "text": msg.into() }],
        "isError": true
    })
}

struct ToolHints {
    title: &'static str,
    read_only: bool,
    destructive: bool,
    idempotent: bool,
    open_world: bool,
}

impl ToolHints {
    const fn read_only(title: &'static str) -> Self {
        Self {
            title,
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
        }
    }

    const fn write(title: &'static str, idempotent: bool) -> Self {
        Self {
            title,
            read_only: false,
            destructive: false,
            idempotent,
            open_world: false,
        }
    }

    const fn destructive(title: &'static str, idempotent: bool, open_world: bool) -> Self {
        Self {
            title,
            read_only: false,
            destructive: true,
            idempotent,
            open_world,
        }
    }
}

fn tool_def(name: &str, description: &str, input_schema: Value, hints: ToolHints) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
        "annotations": {
            "title": hints.title,
            "readOnlyHint": hints.read_only,
            "destructiveHint": hints.destructive,
            "idempotentHint": hints.idempotent,
            "openWorldHint": hints.open_world
        }
    })
}

fn extra_file_schema() -> Value {
    json!({
        "type": "object",
        "required": ["src", "dest"],
        "properties": {
            "src": { "type": "string", "description": "Source host file path." },
            "dest": { "type": "string", "description": "Package-relative target path (Cores/<id>/..., Assets/..., or Platforms/...). Supports {id}." }
        }
    })
}

fn build_spec_schema() -> Value {
    json!({
        "type": "object",
        "required": ["rbf", "template", "shortname", "version", "date_release"],
        "properties": {
            "rbf": { "type": "string", "description": "Path to raw Quartus .rbf bitstream (never .sof or already-reversed .rbf_r)." },
            "template": template_source_schema(),
            "shortname": { "type": "string", "description": "Core shortname (metadata.shortname)." },
            "version": { "type": "string", "description": "Core version string (e.g. 0.2.0)." },
            "date_release": { "type": "string", "description": "Release date formatted as YYYY-MM-DD." },
            "description": { "type": "string", "description": "Optional core description override." },
            "icon_png": { "type": "string", "description": "Optional PNG/JPEG path to encode as Cores/<id>/icon.bin." },
            "extra": {
                "type": "array",
                "description": "Extra files to bundle (defaults to []).",
                "items": extra_file_schema()
            },
            "edits": {
                "type": "object",
                "description": "Optional template metadata, capability flags, platform JSON, and banner overrides.",
                "properties": {
                    "icon_fit": { "type": "string", "enum": ["contain", "cover", "stretch"] },
                    "author": { "type": "string" },
                    "url": { "type": "string" },
                    "firmware_required": { "type": "string" },
                    "dock_supported": { "type": "boolean" },
                    "link_port": { "type": "boolean" },
                    "sleep_supported": { "type": "boolean" },
                    "platform_ids": { "type": "array", "items": { "type": "string" } },
                    "platform": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "string" },
                            "name": { "type": "string" },
                            "category": { "type": "string" },
                            "manufacturer": { "type": "string" },
                            "year": { "type": "integer" }
                        }
                    },
                    "banner": {
                        "type": "object",
                        "required": ["path"],
                        "properties": {
                            "path": { "type": "string" },
                            "fit": { "type": "string", "enum": ["contain", "cover", "stretch"] }
                        }
                    }
                }
            }
        }
    })
}

fn package_patch_schema() -> Value {
    let mut props = Map::new();
    for k in [
        "author",
        "shortname",
        "description",
        "url",
        "version",
        "target_product",
        "version_required",
        "platform_id",
        "platform_name",
        "platform_category",
        "platform_manufacturer",
        "info_txt",
    ] {
        props.insert(k.into(), json!({ "type": "string" }));
    }
    props.insert(
        "date_release".into(),
        json!({ "type": "string", "description": "YYYY-MM-DD." }),
    );
    props.insert(
        "platform_ids".into(),
        json!({ "type": "array", "items": { "type": "string" } }),
    );
    for k in [
        "sleep_supported",
        "dock_supported",
        "dock_analog_output",
        "link_port",
    ] {
        props.insert(k.into(), json!({ "type": "boolean" }));
    }
    props.insert("cartridge_adapter".into(), json!({ "type": "integer" }));
    props.insert(
        "cores".into(),
        json!({
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "id": { "type": "integer" },
                    "filename": { "type": "string" }
                }
            }
        }),
    );
    props.insert(
        "platform_year".into(),
        json!({ "type": "integer", "description": "Platform release year (set clear_platform_year=true to clear)." }),
    );
    props.insert(
        "clear_platform_year".into(),
        json!({ "type": "boolean", "description": "Clear platform.year to null." }),
    );
    props.insert(
        "new_icon_path".into(),
        json!({ "type": "string", "description": "Host PNG/JPEG path to encode as icon.bin." }),
    );
    props.insert(
        "new_icon_fit".into(),
        json!({ "type": "string", "enum": ["contain", "cover", "stretch"] }),
    );
    props.insert(
        "new_banner_path".into(),
        json!({ "type": "string", "description": "Host PNG/JPEG path to encode as Platforms/_images/<id>.bin." }),
    );
    props.insert(
        "new_banner_fit".into(),
        json!({ "type": "string", "enum": ["contain", "cover", "stretch"] }),
    );
    for k in [
        "data_json",
        "interact_json",
        "video_json",
        "audio_json",
        "input_json",
        "variants_json",
    ] {
        let fname = k.replace('_', ".");
        props.insert(
            k.into(),
            json!({ "type": "string", "description": format!("Full JSON text for {fname}.") }),
        );
    }
    props.insert(
        "updaters".into(),
        json!({
            "type": "object",
            "properties": {
                "license_filename": { "type": "string" },
                "previous": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "author": { "type": "string" },
                            "shortname": { "type": "string" },
                            "platform_id": { "type": "string" }
                        }
                    }
                },
                "plugins": { "type": "array", "items": { "type": "string" } },
                "declare_ai": { "type": "array", "items": { "type": "string" } }
            }
        }),
    );
    props.insert(
        "instance_packager_json".into(),
        json!({ "type": "string", "description": "Full JSON text for instance-packager.json (empty clears)." }),
    );
    props.insert(
        "new_rbf_path".into(),
        json!({ "type": "string", "description": "Raw Quartus .rbf path to bit-reverse as the replacement core bitstream (empty clears)." }),
    );
    props.insert(
        "extra_files".into(),
        json!({ "type": "array", "items": extra_file_schema() }),
    );

    json!({
        "type": "object",
        "description": "Partial PackagePatch fields to override; omitted fields remain untouched.",
        "properties": Value::Object(props)
    })
}

fn template_source_schema() -> Value {
    json!({
        "type": "object",
        "description": "Source openFPGA package: Zip, Folder, or Card.",
        "required": ["kind"],
        "properties": {
            "kind": {
                "type": "string",
                "enum": ["zip", "folder", "card"],
                "description": "Source kind: 'zip' or 'folder' (uses path), or 'card' (uses card and id)."
            },
            "path": {
                "type": "string",
                "description": "Path to .zip package or unpacked folder (when kind is 'zip' or 'folder')."
            },
            "card": {
                "type": "string",
                "description": "SD card root path (when kind is 'card')."
            },
            "id": {
                "type": "string",
                "description": "Installed core ID Author.Shortname (when kind is 'card')."
            }
        }
    })
}

pub fn list_tools() -> Vec<Value> {
    vec![
        tool_def(
            "pocket_reverse_bitstream",
            "Validate a raw Quartus .rbf bitstream (rejecting already-reversed .rbf_r or known converted hashes) and write bit-reversed .rbf_r.",
            json!({
                "type": "object",
                "required": ["src_rbf", "dest_rbf_r"],
                "properties": {
                    "src_rbf": { "type": "string" },
                    "dest_rbf_r": { "type": "string" },
                    "known_converted_sha256s": { "type": "array", "items": { "type": "string" } }
                }
            }),
            ToolHints::write("Reverse Quartus Bitstream", true),
        ),
        tool_def(
            "pocket_plan_build",
            "Dry-run an Analogue Pocket core package build from a raw .rbf and template core, returning file manifest, hashes, and core_lint findings.",
            json!({
                "type": "object",
                "required": ["spec"],
                "properties": {
                    "spec": build_spec_schema(),
                    "known_converted_sha256s": { "type": "array", "items": { "type": "string" } }
                }
            }),
            ToolHints::read_only("Plan Core Build"),
        ),
        tool_def(
            "pocket_build_core",
            "Build a complete installable core .zip + .build.json record from a raw .rbf and template core; refuses if core_lint reports errors.",
            json!({
                "type": "object",
                "required": ["spec", "out_dir"],
                "properties": {
                    "spec": build_spec_schema(),
                    "out_dir": { "type": "string", "description": "Output directory where <core_id>.zip and .zip.build.json are written." }
                }
            }),
            ToolHints::write("Build Core Package", false),
        ),
        tool_def(
            "pocket_package_scaffold",
            "Create a brand-new, lint-ready openFPGA package folder or .zip (all 7 required JSONs, Platforms/<id>.json, optional bit-reversed .rbf, icon.bin, and platform banner) without custom Python scripts.",
            json!({
                "type": "object",
                "required": ["spec", "dest"],
                "properties": {
                    "spec": {
                        "type": "object",
                        "required": ["author", "shortname", "platform_id"],
                        "properties": {
                            "author": { "type": "string" },
                            "shortname": { "type": "string" },
                            "platform_id": { "type": "string" },
                            "version": { "type": "string" },
                            "date_release": { "type": "string" },
                            "description": { "type": "string" },
                            "url": { "type": "string" },
                            "platform_name": { "type": "string" },
                            "platform_category": { "type": "string" },
                            "platform_manufacturer": { "type": "string" },
                            "platform_year": { "type": "integer" },
                            "rbf_path": { "type": "string" },
                            "icon_path": { "type": "string" },
                            "banner_path": { "type": "string" },
                            "dock_supported": { "type": "boolean" },
                            "link_port": { "type": "boolean" },
                            "sleep_supported": { "type": "boolean" }
                        }
                    },
                    "dest": { "type": "string", "description": "Destination directory or .zip path." }
                }
            }),
            ToolHints::write("Scaffold openFPGA Package", false),
        ),
        tool_def(
            "pocket_package_open",
            "Open an openFPGA package zip, unpacked directory, or installed SD-card core and inspect metadata, framework flags, platform info, data slots, official JSONs (including variants.json), updater metadata (updaters.json / instance-packager.json), and detected ecosystem signals.",
            json!({
                "type": "object",
                "required": ["source"],
                "properties": {
                    "source": template_source_schema(),
                    "include_previews": { "type": "boolean", "description": "Include base64 PNG previews of icon.bin/platform banner (default false)." }
                }
            }),
            ToolHints::read_only("Inspect openFPGA Package"),
        ),
        tool_def(
            "pocket_package_edit_save",
            "Apply partial edits (metadata, framework flags, platform JSON, info.txt, artwork paths, data/interact/video/audio/input/variants JSON, updaters.json, instance-packager.json) onto an existing package and write a linted .zip.",
            json!({
                "type": "object",
                "required": ["source", "edits", "dest_zip"],
                "properties": {
                    "source": template_source_schema(),
                    "edits": package_patch_schema(),
                    "dest_zip": { "type": "string" }
                }
            }),
            ToolHints::write("Edit & Save Package Zip", true),
        ),
        tool_def(
            "pocket_lint_package",
            "Run official Pocket pre-flight lint checks (JSON validity, limits, interact <=16 entries, bitstreams, FAT32 path safety) on a .zip or folder.",
            json!({
                "type": "object",
                "required": ["path"],
                "properties": { "path": { "type": "string" } }
            }),
            ToolHints::read_only("Lint openFPGA Package"),
        ),
        tool_def(
            "pocket_quartus_report",
            "Parse Quartus Prime .map.rpt / .fit.rpt / .sta.rpt reports for Cyclone V 5CEBA4F23C8 (ALMs, M10K, MLAB, DSP, PLLs, per-instance Fitter RAM Summary, 4-corner setup/hold/recovery/removal/Fmax timing with worst corner labels, capped unconstrained paths, and SDC/RAM-inference warnings). Set `summary: true` for compact output without verbose warning/unconstrained/per-clock/RAM lists.",
            json!({
                "type": "object",
                "properties": {
                    "dir": { "type": "string", "description": "Quartus build directory or project root (auto-searches dir and dir/output_files)." },
                    "map_rpt": { "type": "string", "description": "Explicit .map.rpt path." },
                    "fit_rpt": { "type": "string", "description": "Explicit .fit.rpt path." },
                    "sta_rpt": { "type": "string", "description": "Explicit .sta.rpt path." },
                    "summary": { "type": "boolean", "description": "Compact mode (defaults to false). When true, sets max_unconstrained=0, max_warnings=0, max_ram_blocks=0, include_clocks=false while still returning exact total counts and worst corner labels." },
                    "max_unconstrained": { "type": "integer", "minimum": 0, "description": "Cap on returned unconstrained_paths (defaults to 20, or 0 in summary mode). unconstrained_paths_total still reports full count." },
                    "max_warnings": { "type": "integer", "minimum": 0, "description": "Cap on returned sdc_warnings, critical_warnings, and ram_warnings (defaults to 25, or 0 in summary mode)." },
                    "max_ram_blocks": { "type": "integer", "minimum": 0, "description": "Cap on returned ram_blocks sorted by M10K/bits (defaults to 40, or 0 in summary mode)." },
                    "include_clocks": { "type": "boolean", "description": "Include per-clock setup/hold/Fmax arrays inside each corner (defaults to true, or false in summary mode)." },
                    "include_ram_warnings": { "type": "boolean", "description": "Include grouped actionable RAM/MLAB inference warnings from .map.rpt/.fit.rpt even when summary=true (suppressing 'synthesized away' noise)." },
                    "include_all_ram_warnings": { "type": "boolean", "description": "Include all RAM/MLAB warnings including suppressed 'synthesized away' node noise without truncation." }
                }
            }),
            ToolHints::read_only("Analyze Quartus Reports"),
        ),
        tool_def(
            "pocket_quartus_compare",
            "Compare two Quartus Prime report sets (baseline vs candidate) and diff Cyclone V resource usage (ALMs, M10K, DSP, PLLs, registers), 4-corner timing slacks, critical/SDC warnings, and per-instance Fitter RAM Summary blocks.",
            json!({
                "type": "object",
                "properties": {
                    "baseline_dir": { "type": "string", "description": "Shorthand path to baseline Quartus directory (or dir/output_files)." },
                    "candidate_dir": { "type": "string", "description": "Shorthand path to candidate Quartus directory (or dir/output_files)." },
                    "baseline": {
                        "description": "Baseline explicit report selector { dir, map_rpt, fit_rpt, sta_rpt } (or use baseline_dir for a directory path).",
                        "type": "object",
                        "properties": {
                            "dir": { "type": "string" },
                            "map_rpt": { "type": "string" },
                            "fit_rpt": { "type": "string" },
                            "sta_rpt": { "type": "string" }
                        }
                    },
                    "candidate": {
                        "description": "Candidate explicit report selector { dir, map_rpt, fit_rpt, sta_rpt } (or use candidate_dir for a directory path).",
                        "type": "object",
                        "properties": {
                            "dir": { "type": "string" },
                            "map_rpt": { "type": "string" },
                            "fit_rpt": { "type": "string" },
                            "sta_rpt": { "type": "string" }
                        }
                    },
                    "max_ram_diffs": { "type": "integer", "minimum": 0, "description": "Cap on returned RAM diff entries sorted by |delta_m10k| (default 50)." },
                    "include_unchanged_rams": { "type": "boolean", "description": "Include unchanged RAM instances in ram_diffs.entries (default false)." }
                }
            }),
            ToolHints::read_only("Compare Two Quartus Fits"),
        ),
        tool_def(
            "pocket_quartus_fit_config",
            "Read, update, or probe the saved SSH Linux VM (e.g. UTM) configuration used for remote Quartus fits (host, port, identity_file, remote_base_dir, quartus_bin_dir, lock_file, jobs_dir) and its concurrency limits (max_concurrent, mem_per_fit_mb, mem_reserve_mb, cores_per_fit). Fits run in parallel up to the limit, which is sized from the VM's cores and memory unless fixed.",
            json!({
                "type": "object",
                "properties": {
                    "host": { "type": "string", "description": "SSH destination such as user@utm-linux or SSH config host alias." },
                    "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "identity_file": { "type": "string", "description": "Optional SSH private key path." },
                    "remote_base_dir": { "type": "string", "description": "Remote parent directory on the VM where project directories are synced." },
                    "quartus_bin_dir": { "type": "string", "description": "Optional Quartus bin directory on the VM (auto-discovered if omitted)." },
                    "lock_file": { "type": "string", "description": "Shared VM flock lock path (default /tmp/apdt-quartus-fit.lock)." },
                    "jobs_dir": { "type": "string", "description": "Remote detached job state directory (default /var/tmp/apdt-quartus-jobs)." },
                    "sync_excludes": { "type": "array", "items": { "type": "string" } },
                    "max_concurrent": { "type": "integer", "minimum": 0, "maximum": 16, "description": "Fixed cap on fits running at once on the VM. 0 clears it so the limit is sized from the VM's cores and memory (default)." },
                    "mem_per_fit_mb": { "type": "integer", "minimum": 0, "description": "Estimated peak memory of one fit in MB (default 6144); a new fit starts only if this much plus the reserve is still free after the running fits reach their share. 0 restores the default." },
                    "mem_reserve_mb": { "type": "integer", "minimum": 0, "description": "Memory kept free for the system in MB (default: the larger of 1 GB and 10% of RAM). 0 restores the default." },
                    "cores_per_fit": { "type": "integer", "minimum": 0, "description": "Cores one fit is assumed to use when sizing the automatic limit (default 2). 0 restores the default." },
                    "clear": { "type": "boolean", "description": "Delete saved VM configuration." },
                    "test": { "type": "boolean", "description": "Run a fast non-blocking SSH probe to verify flock, rsync, and quartus_sh availability." }
                }
            }),
            ToolHints::write("Configure SSH Quartus VM", true),
        ),
        tool_def(
            "pocket_quartus_fit_start",
            "Sync project sources over rsync (if local_src is given) and start a disconnect-proof (setsid/nohup + SIGHUP-immune), flock-queued Quartus compile job on the configured SSH Linux VM. Expands leading ~/ in remote paths, uploads optional qsf_append_files, returns vm_busy/queued_behind/queue_position/est_start_at if queuing behind another job, adds an `eta` (est) from similar past fits, and returns immediately with job_id.",
            json!({
                "type": "object",
                "properties": {
                    "host": { "type": "string", "description": "Optional SSH host override." },
                    "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "identity_file": { "type": "string" },
                    "local_src": { "type": "string", "description": "Local project directory to rsync up before queuing the fit." },
                    "remote_dir": { "type": "string", "description": "Target project directory on the VM (supports ~ / ~/, defaults to <remote_base_dir>/<job_id>)." },
                    "project": { "type": "string", "description": "Quartus .qpf project name/path relative to remote_dir (runs quartus_sh --flow compile)." },
                    "revision": { "type": "string", "description": "Optional Quartus revision (-c <revision>)." },
                    "command": { "type": "string", "description": "Custom shell command to execute inside remote_dir under the flock lock (instead of quartus_sh --flow compile)." },
                    "label": { "type": "string", "description": "Optional tag embedded in job_id and lock holder metadata." },
                    "set_params": { "type": "array", "items": { "type": "string" }, "description": "Module parameter overrides, [SCOPE:]NAME=VALUE (e.g. 'POLY_SEQ=3' or 'top:u_gpu|raster:u1:POLY_SEQ=3'). SCOPE is an instance path for set_param_via=qsf and a module name for set_param_via=source. Recorded in the job, history and requested settings." },
                    "set_param_via": { "type": "string", "enum": ["qsf", "source"], "description": "How set_params are applied: 'qsf' (default) adds set_parameter lines to the QSF and checks the map report afterwards; 'source' rewrites the one matching `parameter` declaration in the VM copy of the sources (fails unless exactly one matches)." },
                    "map_only": { "type": "boolean", "description": "Run only Analysis & Synthesis (quartus_map) for project/top_entity instead of the full compile flow. Pulls and summarizes the .map.rpt; cannot combine with command or update_mif. Gets its own duration estimate." },
                    "skip_sync": { "type": "boolean", "description": "Skip rsync upload even if local_src is provided." },
                    "extra_excludes": { "type": "array", "items": { "type": "string" } },
                    "if_busy": { "type": "string", "enum": ["queue", "refuse"], "description": "Behavior when VM flock lock or an external quartus_* process is running: 'queue' (default, waits in flock + external process loop) or 'refuse' (fails fast before syncing)." },
                    "virtual_pins": { "type": "boolean", "description": "Inject VIRTUAL_PIN ON -to * into the target .qsf before running Quartus (default false; excludes 'clk' unless virtual_pins_except is set)." },
                    "virtual_pins_except": { "type": "array", "items": { "type": "string" }, "description": "Port patterns to keep non-virtual (VIRTUAL_PIN OFF -to <port>) when virtual_pins is true (defaults to ['clk']; pass ['none'] for all-virtual)." },
                    "top_entity": { "type": "string", "description": "Set TOP_LEVEL_ENTITY (and bootstrap Cyclone V 5CEBA4F23C8 .qpf/.qsf if missing, auto-discovering .sv/.v/.sdc unless verilog_files/sdc_files are given) before compiling." },
                    "seed": { "type": "integer", "minimum": 1, "description": "Set QSF global assignment SEED (>= 1) for deterministic seed sweeps before compiling." },
                    "optimization_mode": { "type": "string", "description": "Set QSF global assignment OPTIMIZATION_MODE (e.g. 'HIGH PERFORMANCE EFFORT', 'AGGRESSIVE PERFORMANCE', 'BALANCED')." },
                    "global_assignments": { "type": "array", "items": { "type": "string" }, "description": "Additional QSF global assignments in KEY=VALUE form (e.g. 'NUM_PARALLEL_PROCESSORS=ALL')." },
                    "verilog_files": { "type": "array", "items": { "type": "string" }, "description": "Explicit relative .v/.sv paths inside remote_dir to register in the target .qsf (instead of *.v/*.sv auto-discovery when bootstrapping)." },
                    "sdc_files": { "type": "array", "items": { "type": "string" }, "description": "Explicit relative .sdc constraint paths inside remote_dir to register in the target .qsf." },
                    "sanitize_identifiers": { "type": "boolean", "description": "Rewrite Clash IEEE-1364 escaped identifiers (\\foo.bar ) inside VM copies of .v/.sv files before compiling while preserving strings and comments (default false)." },
                    "update_mif": { "type": "string", "description": "Local .mif file to upload and swap into db/ before running quartus_cdb --update_mif && quartus_asm (requires existing remote_dir or local_src)." },
                    "update_mif_target": { "type": "string", "description": "Optional glob/path relative to project dir for update_mif (defaults to 'db/*.ram0_sprom_*.hdl.mif')." },
                    "qsf_append_files": { "type": "array", "items": { "type": "string" }, "description": "Local QSF fragment files (macros/assignments) uploaded and appended to the target .qsf before compiling, placed before apdt seed/global overrides." },
                    "agent": { "type": "string", "description": "Optional caller/AI agent identifier (auto-detected from MCP clientInfo or environment when omitted)." },
                    "project_name": { "type": "string", "description": "Optional local project/repo name override (auto-detected from git root or local_src when omitted)." },
                    "git_branch": { "type": "string", "description": "Optional local git branch override (auto-detected from .git/HEAD when omitted)." }
                }
            }),
            ToolHints {
                title: "Start Queued VM Quartus Fit",
                read_only: false,
                destructive: false,
                idempotent: false,
                open_world: true,
            },
        ),
        tool_def(
            "pocket_quartus_fit_status",
            "Check live queue/lock status, PID liveness, log tail, or cancel a detached SSH Quartus fit job (pass job_id for a single job, or omit job_id to list recent VM jobs and lock holder).",
            json!({
                "type": "object",
                "properties": {
                    "host": { "type": "string" },
                    "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "identity_file": { "type": "string" },
                    "job_id": { "type": "string", "description": "Job ID returned by pocket_quartus_fit_start (omit to list recent jobs & lock status)." },
                    "tail_lines": { "type": "integer", "minimum": 0, "maximum": 500, "description": "Trailing lines of fit.log to return (default 40)." },
                    "cancel": { "type": "boolean", "description": "Send SIGTERM to the queued/running job and mark it canceled (default false)." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "List mode: max recent jobs returned (default 20, max 200)." },
                    "state": { "type": "string", "enum": ["queued", "running", "succeeded", "failed", "canceled", "lost"], "description": "List mode: only jobs in this state." },
                    "label_prefix": { "type": "string", "description": "List mode: only jobs whose label starts with this prefix." },
                    "project": { "type": "string", "description": "List mode: only jobs recorded for this project name." },
                    "mine": { "type": "boolean", "description": "List mode: only jobs whose agent and project match this caller's detected values." }
                }
            }),
            ToolHints::read_only("Check VM Quartus Fit Status"),
        ),
        tool_def(
            "pocket_quartus_fit_cancel",
            "Cancel ONE detached SSH Quartus fit job by explicit job_id: SIGTERM to the queued/running job's own child and wrapper process group, marks it canceled. Never touches a job, lock or process the caller did not name. Same payload as pocket_quartus_fit_status (job state after the cancel). `pocket_quartus_fit_status` with cancel=true still works.",
            json!({
                "type": "object",
                "required": ["job_id"],
                "properties": {
                    "host": { "type": "string" },
                    "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "identity_file": { "type": "string" },
                    "job_id": { "type": "string", "description": "Job ID returned by pocket_quartus_fit_start (required: cancel never applies to 'all' or 'mine')." }
                }
            }),
            ToolHints::destructive("Cancel VM Quartus Fit Job", true, false),
        ),
        tool_def(
            "pocket_quartus_fit_start_now",
            "Start ONE queued Quartus fit job right now, past the queue order and the capacity limits, so it runs in parallel with the fits already running. Use it when you accept the extra CPU and memory load (the VM can slow down or run out of memory). Only the named job is touched; it fails when the job is not queued. Same payload as pocket_quartus_fit_status (job state after the request).",
            json!({
                "type": "object",
                "required": ["job_id"],
                "properties": {
                    "host": { "type": "string" },
                    "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "identity_file": { "type": "string" },
                    "job_id": { "type": "string", "description": "Job ID of a queued job (from pocket_quartus_fit_start or pocket_quartus_fit_status)." }
                }
            }),
            ToolHints::write("Start Queued VM Quartus Fit Now", false),
        ),
        tool_def(
            "pocket_quartus_fit_pause",
            "Pause (default) or resume ONE Quartus fit job. A queued job is held out of the line (the jobs behind it can start; resume puts it back in its old place). A running job is frozen with SIGSTOP and keeps its memory, so pausing frees CPU, not RAM; resume continues exactly where it stopped. The time spent paused is reported as paused_secs on the job. Fails when the job is not queued or running, was adopted from outside apdt, is already paused, or (with resume) is not paused. A paused job is never reported as stalled. Same payload as pocket_quartus_fit_status (job state after the change).",
            json!({
                "type": "object",
                "required": ["job_id"],
                "properties": {
                    "host": { "type": "string" },
                    "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "identity_file": { "type": "string" },
                    "job_id": { "type": "string", "description": "Job ID of a queued or running job (from pocket_quartus_fit_start or pocket_quartus_fit_status)." },
                    "resume": { "type": "boolean", "description": "true to resume a paused job instead of pausing it (default false)." }
                }
            }),
            ToolHints::write("Pause or Resume VM Quartus Fit Job", true),
        ),
        tool_def(
            "pocket_quartus_fit_reorder",
            "Change the order of the QUEUED Quartus fit jobs: the listed job_ids go to the front of the line in the order given (the first one starts first when a slot frees), and queued jobs you did not list follow in arrival order. Jobs that are not queued are skipped; nothing is started, paused or canceled. Fails when none of the jobs is queued. Same payload as pocket_quartus_fit_status in list mode; queued jobs carry queue_rank (1 = next).",
            json!({
                "type": "object",
                "required": ["job_ids"],
                "properties": {
                    "host": { "type": "string" },
                    "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "identity_file": { "type": "string" },
                    "job_ids": { "type": "array", "items": { "type": "string" }, "minItems": 1, "description": "Queued job IDs in the order they should run." }
                }
            }),
            ToolHints::write("Reorder Queued VM Quartus Fit Jobs", true),
        ),
        tool_def(
            "pocket_jtag_probe",
            "List the JTAG cables and chain devices of a USB Blaster attached to the Quartus VM (jtagconfig over the stored SSH config) and report whether the Analogue Pocket's Cyclone V IDCODE (default 0x02B050DD) is on the chain. Read-only; never programs anything.",
            json!({
                "type": "object",
                "properties": {
                    "host": { "type": "string" },
                    "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "identity_file": { "type": "string" },
                    "idcode": { "type": "string", "description": "IDCODE to look for, 8 hex digits (default 02B050DD, the Pocket's 5CEBA4F23C8)." }
                }
            }),
            ToolHints::read_only("Probe VM JTAG Chain"),
        ),
        tool_def(
            "pocket_jtag_flash",
            "Program a local .sof into the FPGA over JTAG: probes the chain first (refusing when the expected IDCODE is absent unless skip_idcode_check), uploads the file to the Quartus VM and runs quartus_pgm there. Volatile: the FPGA loses the design at power-off. Returns success, the exit code and the programmer output tail.",
            json!({
                "type": "object",
                "required": ["sof"],
                "properties": {
                    "host": { "type": "string" },
                    "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "identity_file": { "type": "string" },
                    "sof": { "type": "string", "description": "Local path of the .sof file (for example pulled with include_sof)." },
                    "cable": { "type": "string", "description": "Cable name as pocket_jtag_probe prints it (default: the cable whose chain holds the expected IDCODE)." },
                    "idcode": { "type": "string", "description": "Expected IDCODE, 8 hex digits (default 02B050DD)." },
                    "skip_idcode_check": { "type": "boolean", "description": "Program even if the expected IDCODE is not on the chain (default false)." }
                }
            }),
            ToolHints::write("Flash SOF Over VM JTAG", true),
        ),
        tool_def(
            "pocket_quartus_fit_adopt",
            "Register a Quartus run that was started OUTSIDE apdt (by hand on the VM, by another tool) as a job record, so pocket_quartus_fit_status/events/pull and cancel work on it by job_id. A detached watcher on the VM follows the run's Quartus processes (those whose working directory is remote_dir, or the given pid) and records the final state from the flow report (or the Analysis & Synthesis summary of a map-only run). A run that already finished is recorded from its reports. Returns the job_id and state; the entry also lands in the local registry so history and ETA include it.",
            json!({
                "type": "object",
                "required": ["remote_dir"],
                "properties": {
                    "host": { "type": "string" },
                    "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "identity_file": { "type": "string" },
                    "remote_dir": { "type": "string", "description": "Directory on the VM the run uses as its working directory (supports ~/ expansion)." },
                    "label": { "type": "string", "description": "Label for the job (defaults to the remote_dir name). The label family drives duration estimates." },
                    "pid": { "type": "integer", "minimum": 2, "description": "Follow this process only, instead of every Quartus process under remote_dir." },
                    "log_file": { "type": "string", "description": "Existing log file on the VM to expose as the job's fit.log (phases and progress come from it)." },
                    "agent": { "type": "string" },
                    "project_name": { "type": "string", "description": "Project name to record (match the name of past fits so ETAs use them)." },
                    "git_branch": { "type": "string" }
                }
            }),
            ToolHints {
                title: "Adopt External VM Quartus Fit",
                read_only: false,
                destructive: false,
                idempotent: false,
                open_world: true,
            },
        ),
        tool_def(
            "pocket_quartus_fit_events",
            "Derived, append-only events for one detached SSH Quartus fit job (queued, waiting_on, started, phase_started/phase_finished, settings_confirmed/settings_mismatch, error_seen, succeeded/failed/canceled/lost), read-only on the VM. after=N returns only events with seq > N; wait_secs (0-55) long-polls for a new event. Result: {job, events, next_after, terminal, signals, status}.",
            json!({
                "type": "object",
                "required": ["job_id"],
                "properties": {
                    "host": { "type": "string" },
                    "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "identity_file": { "type": "string" },
                    "job_id": { "type": "string", "description": "Job ID returned by pocket_quartus_fit_start." },
                    "after": { "type": "integer", "minimum": 0, "description": "Return only events with seq greater than this (default 0 = all)." },
                    "wait_secs": { "type": "integer", "minimum": 0, "maximum": 55, "description": "Long-poll: return as soon as a new event exists (or the job is terminal), or after this many seconds (default 0)." }
                }
            }),
            ToolHints::read_only("Quartus Fit Job Events"),
        ),
        tool_def(
            "pocket_quartus_fit_history",
            "Read the local Quartus fit job registry (quartus-fit-jobs.jsonl in the apdt config dir): one merged entry per job started from this Mac or seen terminal by any apdt command (label, project, branch, requested settings, queued/started/finished UTC, duration, exit code, apdt version + commit). Read-only; never contacts the VM.",
            json!({
                "type": "object",
                "properties": {
                    "label_prefix": { "type": "string", "description": "Only jobs whose label starts with this prefix." },
                    "project": { "type": "string", "description": "Only jobs recorded for this project name." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Max jobs returned, newest first (default 20)." }
                }
            }),
            ToolHints::read_only("Quartus Fit Job History"),
        ),
        tool_def(
            "pocket_quartus_fit_pull",
            "Pull .map/.fit/.sta/.asm.rpt, *.summary, *.flow.rpt, *.smsg, *.done (and optionally .rbf/extra globs) plus the job record (_apdt_job/: fit.log, meta.env, run.sh, exit_code, manifest.json with sha256 of every pulled file) from a finished SSH VM job into local_out_dir (searching output_files/, then project root, then recursively discovering the newest *.fit/map/sta.rpt under remote_dir, and failing cleanly if 0 files match), then automatically analyze/compare reports.",
            json!({
                "type": "object",
                "required": ["local_out_dir"],
                "properties": {
                    "host": { "type": "string" },
                    "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "identity_file": { "type": "string" },
                    "job_id": { "type": "string", "description": "Job ID whose remote_dir should be pulled." },
                    "remote_dir": { "type": "string", "description": "Explicit remote project directory (alternative to job_id)." },
                    "remote_output_subdir": { "type": "string", "description": "Output directory inside remote_dir (default 'output_files')." },
                    "local_out_dir": { "type": "string", "description": "Local destination directory where reports/.rbf are written." },
                    "include_rbf": { "type": "boolean", "description": "Also pull *.rbf bitstream files alongside .rpt reports (default false)." },
                    "include_sof": { "type": "boolean", "description": "Also pull *.sof JTAG programming files (shortcut for extra_files ['*.sof'], default false); pairs with pocket_jtag_flash." },
                    "extra_files": { "type": "array", "items": { "type": "string" }, "description": "Additional filename/glob patterns relative to remote_output_dir (e.g. 'post_map_sta.log', '*.log') to copy alongside default .map/.fit/.sta/.asm.rpt files." },
                    "manifest": { "type": "boolean", "description": "Write <rbf filename>.json beside the pulled RBF (name, seed, macros, rbf_sha256, append, commit, rtl_dirty) from the job record, for the Tau Alpha packager. Needs include_rbf and job_id; errors when the job has no RBF or no recorded commit. The path is returned as rbf_manifest." },
                    "force_manifest": { "type": "boolean", "description": "Replace an existing <rbf>.json whose rbf_sha256 differs (default: refuse with a warning)." },
                    "baseline_dir": { "type": "string", "description": "Optional baseline to diff automatically via quartus_report::compare: a Quartus report directory, or a job id (pulled next to local_out_dir as <out>.baseline-<id>). The result reports baseline_age_secs and a baseline_warning when the newest baseline report is over 7 days old." },
                    "summary": { "type": "boolean", "description": "Use compact summary mode for auto-parsed report (default true)." }
                }
            }),
            ToolHints::write("Pull & Analyze VM Fit Outputs", true),
        ),
        tool_def(
            "pocket_verify_bitstream",
            "Verify that an installed card bitstream (.rbf_r) or target .rbf_r matches the expected reversed SHA-256 of a raw .rbf, .rbf_r, or .build.json record (detecting stale or accidentally unreversed raw bitstreams).",
            json!({
                "type": "object",
                "required": ["source_path"],
                "properties": {
                    "source_path": { "type": "string", "description": "Path to raw .rbf, converted .rbf_r, or *.build.json." },
                    "target_rbf_r": { "type": "string", "description": "Direct path to target .rbf_r file." },
                    "card_root": { "type": "string", "description": "SD card root (used with core_id when target_rbf_r is omitted)." },
                    "core_id": { "type": "string", "description": "Installed core ID (Author.Shortname) on card_root." },
                    "bitstream_filename": { "type": "string", "description": "Optional filename inside Cores/<core_id>/ (defaults to core.json cores[0].filename or bitstream.rbf_r)." }
                }
            }),
            ToolHints::read_only("Verify Installed Bitstream SHA-256"),
        ),
        tool_def(
            "pocket_convert_image",
            "Convert PNG or JPEG into Analogue Pocket 16bpp monochrome .bin (icon = 36x36 / 2,592 B; platform = 521x165 / 171,930 B).",
            json!({
                "type": "object",
                "required": ["src", "dest"],
                "properties": {
                    "src": { "type": "string" },
                    "dest": { "type": "string" },
                    "slot": { "type": "string", "enum": ["icon", "platform"] },
                    "fit": { "type": "string", "enum": ["contain", "cover", "stretch"] }
                }
            }),
            ToolHints::write("Convert Image to Pocket .bin", true),
        ),
        tool_def(
            "pocket_edit_image",
            "Edit a PNG, JPEG or Pocket .bin image pixel-exactly (nearest-neighbour, never smoothed) and write the result as a PNG, ready for pocket_convert_image. ops are applied in order: flip-h, flip-v, rotate-cw, rotate-ccw, invert, grayscale, threshold[:N] (default 128), brightness:N, contrast:N (-100..100), crop:x,y,w,h, resize:WxH|icon|platform (stretch), fit:WxH|icon|platform (keeps the shape, transparent padding), pixel:x,y,#rrggbb|clear, rect:x,y,w,h,#rrggbb|clear, fill:x,y,#rrggbb|clear[,tolerance]. Returns {dest, width, height, ops_applied}. Same operations as the app's image editor.",
            json!({
                "type": "object",
                "required": ["src", "dest", "ops"],
                "properties": {
                    "src": { "type": "string", "description": "PNG, JPEG or Pocket .bin (36x36 icon or 521x165 banner)." },
                    "dest": { "type": "string", "description": "Output PNG path." },
                    "ops": { "type": "array", "minItems": 1, "items": { "type": "string" }, "description": "Edits applied in order, e.g. [\"crop:2,2,32,32\", \"invert\", \"fit:icon\"]." }
                }
            }),
            ToolHints::write("Edit Image Pixels", true),
        ),
        tool_def(
            "pocket_decode_bin",
            "Inspect an Analogue Pocket .bin bitmap and export it back to PNG.",
            json!({
                "type": "object",
                "required": ["src_bin", "dest_png"],
                "properties": {
                    "src_bin": { "type": "string" },
                    "dest_png": { "type": "string" }
                }
            }),
            ToolHints::write("Decode Pocket .bin to PNG", true),
        ),
        tool_def(
            "pocket_list_mounted_cards",
            "Discover mounted Analogue Pocket SD cards or removable volumes containing Cores/ or Platforms/ directories.",
            json!({
                "type": "object",
                "properties": {}
            }),
            ToolHints::read_only("List Mounted Pocket SD Cards"),
        ),
        tool_def(
            "pocket_check_card",
            "Scan an Analogue Pocket SD card root, lint installed cores, and diagnose menu-visibility symptoms. Returns checked_count, issue_count, core_count, and errors with NotFound if a filtered core_id is not installed.",
            json!({
                "type": "object",
                "required": ["card_root"],
                "properties": {
                    "card_root": { "type": "string", "description": "Mounted SD card root directory." },
                    "core_id": { "type": "string", "description": "Optional installed core ID filter (Author.Shortname)." },
                    "only_issues": { "type": "boolean", "description": "Return only cores with lint errors/warnings or menu symptoms (default false)." }
                }
            }),
            ToolHints::read_only("Check Pocket SD Card"),
        ),
        tool_def(
            "pocket_card_install_plan",
            "Dry-run installing a package .zip onto a card root, reporting exact file operations, confirmation_token (also aliased as id), and preserved/skipped user assets.",
            json!({
                "type": "object",
                "required": ["zip_path", "card_root"],
                "properties": {
                    "zip_path": { "type": "string", "description": "Path to core package .zip." },
                    "card_root": { "type": "string", "description": "Mounted SD card root directory." },
                    "preserve_assets": { "type": "boolean", "description": "Keep existing Assets/... files already on the card (skip overwriting them while still installing new assets). Must match between install_plan and install." },
                    "skip_assets": { "type": "boolean", "description": "Skip all Assets/... entries from the package zip unconditionally (update Cores/ and Platforms/ only). Must match between install_plan and install." }
                }
            }),
            ToolHints::read_only("Plan Card Package Install"),
        ),
        tool_def(
            "pocket_card_install",
            "Install a vetted core .zip onto a Pocket SD card with backup, per-file SHA-256 read-back verification, and /System/*_cache.bin clearing. Requires confirm: true and confirmation_token matching plan.confirmation_token (or plan.id).",
            json!({
                "type": "object",
                "required": ["zip_path", "card_root", "confirmation_token", "confirm"],
                "properties": {
                    "zip_path": { "type": "string", "description": "Path to core package .zip." },
                    "card_root": { "type": "string", "description": "Mounted SD card root directory." },
                    "backup_dir": { "type": "string", "description": "Backup directory outside card_root (defaults to system temp apdt-card-backups)." },
                    "confirmation_token": { "type": "string", "description": "Exact plan.confirmation_token (or plan.id) returned by pocket_card_install_plan for this zip and card_root." },
                    "confirm": { "type": "boolean", "description": "Must be true to execute the SD card write." },
                    "preserve_assets": { "type": "boolean", "description": "Keep existing Assets/... files already on the card (skip overwriting them while still installing new assets). Must match between install_plan and install." },
                    "skip_assets": { "type": "boolean", "description": "Skip all Assets/... entries from the package zip unconditionally (update Cores/ and Platforms/ only). Must match between install_plan and install." }
                }
            }),
            ToolHints::destructive("Install Core Package to Card", false, false),
        ),
        tool_def(
            "pocket_card_eject",
            "Safely eject a mounted removable Analogue Pocket SD card volume after acquiring the card-write lock. Refuses non-removable/system directories and requires confirm: true.",
            json!({
                "type": "object",
                "required": ["card_root", "confirm"],
                "properties": {
                    "card_root": { "type": "string", "description": "Mounted removable SD card root directory (e.g. /Volumes/POCKET)." },
                    "confirm": { "type": "boolean", "description": "Must be true to execute the volume eject." }
                }
            }),
            ToolHints::destructive("Eject Mounted Pocket SD Card", false, false),
        ),
        tool_def(
            "pocket_card_role",
            "[Tau-specific] Read or set a card's .omega-role safeguard ('real' or 'test').",
            json!({
                "type": "object",
                "required": ["card_root"],
                "properties": {
                    "card_root": { "type": "string" },
                    "set_role": { "type": "string", "enum": ["real", "test"] }
                }
            }),
            ToolHints::write("Read or Set Tau Card Role", true),
        ),
        tool_def(
            "pocket_decode_screenshot_report",
            "[Tau-specific] Decode a Tau Alpha TAUD1 QR or TPG pixel-grid check screenshot PNG.",
            json!({
                "type": "object",
                "required": ["png_path"],
                "properties": { "png_path": { "type": "string" } }
            }),
            ToolHints::read_only("Decode Tau Screenshot Report"),
        ),
        tool_def(
            "pocket_decode_report_code",
            "Decode a pocket-testkit or Tau Alpha report code from a PNG/JPEG screenshot or photo (any screen size: Tier L lossless grid, Tier R robust grid with optional native_width/native_height, Tier Q QR with 1x-4x upscaling, plus Analogue Pocket PNG trailer metadata), or decode a pasted TAUD1:... text string or 36-char Tau Alpha short code.",
            json!({
                "type": "object",
                "properties": {
                    "image_path": { "type": "string", "description": "Path to PNG or JPEG screenshot/photo." },
                    "native_width": { "type": "integer", "description": "Original framebuffer width when decoding a resized Tier R grid (requires native_height)." },
                    "native_height": { "type": "integer", "description": "Original framebuffer height when decoding a resized Tier R grid (requires native_width)." },
                    "text": { "type": "string", "description": "Direct TAUD1:... payload text to parse." },
                    "short_code": { "type": "string", "description": "Direct 36-character Tau Alpha short code (XXXXXX-...)." },
                    "grep": { "type": "string", "description": "Keep only the report rows (tests, info_rows, track_info) whose text contains this string, case-insensitively; adds rows_matched and rows_total." }
                }
            }),
            ToolHints::read_only("Decode Pocket Report Code"),
        ),
        tool_def(
            "pocket_read_persisted_settings",
            "[Tau-specific] Decode interact_persist.json as saved settings rows or a Tau Alpha check summary.",
            json!({
                "type": "object",
                "required": ["path"],
                "properties": {
                    "path": { "type": "string" },
                    "mode": { "type": "string", "enum": ["settings", "check_summary"] }
                }
            }),
            ToolHints::read_only("Read Tau Persisted Settings"),
        ),
        tool_def(
            "pocket_collect_diagnostics",
            "Collect card/firmware/index/screenshot telemetry and optionally write an offline diagnostic .zip.",
            json!({
                "type": "object",
                "required": ["card_root"],
                "properties": {
                    "card_root": { "type": "string" },
                    "dest_zip_dir": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 0, "maximum": 50 }
                }
            }),
            ToolHints::write("Collect Pocket Diagnostics", false),
        ),
        tool_def(
            "pocket_builds_list",
            "Scan a builds directory, classify build series versions, and optionally compute the next build identifier.",
            json!({
                "type": "object",
                "required": ["builds_dir"],
                "properties": {
                    "builds_dir": { "type": "string" },
                    "suggest_next_from": { "type": "string" },
                    "field": { "type": "string", "enum": ["core_id", "shortname", "version", "file"] }
                }
            }),
            ToolHints::read_only("List Core Builds"),
        ),
        tool_def(
            "pocket_openfpga_validate_submission",
            "Validate a core repository slug/URL and format the openfpga-library/analogue-pocket [New Core] issue title, markdown body, and browser URL.",
            json!({
                "type": "object",
                "required": ["repository"],
                "properties": {
                    "repository": { "type": "string" },
                    "title": { "type": "string" },
                    "asset_filter": { "type": "string" },
                    "content_path": { "type": "string" }
                }
            }),
            ToolHints::read_only("Validate openFPGA Library Issue"),
        ),
        tool_def(
            "pocket_openfpga_submit",
            "Submit a formatted [New Core] issue directly to openfpga-library/analogue-pocket using the user's linked GitHub OAuth / gh CLI account. Requires confirm: true.",
            json!({
                "type": "object",
                "required": ["repository", "confirm"],
                "properties": {
                    "repository": { "type": "string" },
                    "title": { "type": "string" },
                    "asset_filter": { "type": "string" },
                    "content_path": { "type": "string" },
                    "confirm": { "type": "boolean" }
                }
            }),
            ToolHints::destructive("Submit Issue to openFPGA Library", false, true),
        ),
        tool_def(
            "pocket_skill_list",
            "List all documents (SKILL.md, references/*.md, and KB-NNN entries) available in the analogue-pocket-dev skill.",
            json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["all", "skill", "reference", "kb"] },
                    "prefix": { "type": "string", "description": "Optional path prefix filter (e.g. references/knowledge-base/)." },
                    "status": {
                        "type": "string",
                        "enum": ["all", "hardware-validated", "source-verified", "docs-verified", "community-reported", "disputed", "refuted"]
                    },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500 }
                }
            }),
            ToolHints::read_only("List Skill & KB Files"),
        ),
        tool_def(
            "pocket_skill_status",
            "Return active analogue-pocket-dev skill version/commit metadata, doc/KB counts, queued /learn drafts, and optional upstream GitHub drift check.",
            json!({
                "type": "object",
                "properties": {
                    "check_upstream": { "type": "boolean", "description": "Also query GitHub for upstream commit SHA drift (default false)." }
                }
            }),
            ToolHints {
                title: "Get Skill Sync & KB Status",
                read_only: true,
                destructive: false,
                idempotent: true,
                open_world: true,
            },
        ),
        tool_def(
            "pocket_skill_sync",
            "Check or pull updates for the bundled analogue-pocket-dev skill & KB from GitHub (alfatreze/analogue-pocket-dev-skill).",
            json!({
                "type": "object",
                "properties": {
                    "force": { "type": "boolean", "description": "Re-extract archive even when local commit SHA matches upstream (default false)." },
                    "check_only": { "type": "boolean", "description": "Report local vs upstream commit SHA without downloading or modifying files (default false)." }
                }
            }),
            ToolHints {
                title: "Sync Skill & KB from GitHub",
                read_only: false,
                destructive: false,
                idempotent: true,
                open_world: true,
            },
        ),
        tool_def(
            "pocket_skill_search",
            "Search the bundled & GitHub-synced analogue-pocket-dev skill references and evidence-graded KB entries (hardware-validated > source-verified > docs-verified > community-reported).",
            json!({
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string" },
                    "status": {
                        "type": "string",
                        "enum": ["all", "hardware-validated", "source-verified", "docs-verified", "community-reported", "disputed", "refuted"]
                    },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                }
            }),
            ToolHints::read_only("Search Skill & Knowledge Base"),
        ),
        tool_def(
            "pocket_skill_read",
            "Read SKILL.md, INDEX.md, a KB entry by ID (e.g. KB-079), or a relative file path inside the analogue-pocket-dev skill. Accepts `target` (or alias `path`).",
            json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "Document path or KB ID (e.g. 'SKILL.md', 'KB-079', or 'references/json-files.md')." },
                    "path": { "type": "string", "description": "Alias for 'target'." }
                }
            }),
            ToolHints::read_only("Read Skill Document or KB Entry"),
        ),
        tool_def(
            "pocket_skill_learn",
            "Record a validated Analogue Pocket finding, evidence update, or local-only project note into the /learn queue (enforces leak-guard and required title_contains for evidence_update).",
            json!({
                "type": "object",
                "required": ["kind", "evidence"],
                "properties": {
                    "kind": { "type": "string", "enum": ["new_entry", "evidence_update"] },
                    "target_kb_id": { "type": "string" },
                    "title_contains": { "type": "string", "description": "Required distinctive substring of target KB title when kind=evidence_update." },
                    "title": { "type": "string" },
                    "status": {
                        "type": "string",
                        "enum": ["community-reported", "docs-verified", "source-verified", "hardware-validated", "disputed", "refuted"]
                    },
                    "confidence": { "type": "string", "enum": ["low", "medium", "high"] },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "applies_to": { "type": "string" },
                    "claim": { "type": "string" },
                    "evidence": { "type": "string" },
                    "how_to_validate": { "type": "string" },
                    "sources": { "type": "array", "items": { "type": "string" } },
                    "local_only": { "type": "boolean", "description": "Keep private to this workspace/queue and never submit as a public PR (default false)." },
                    "project_note": { "type": "string", "description": "Optional private project note kept out of public PR markdown." },
                    "private_patterns": { "type": "array", "items": { "type": "string" }, "description": "Additional project-private strings blocked by the leak guard." }
                }
            }),
            ToolHints::write("Queue Skill Learning Draft", false),
        ),
        tool_def(
            "pocket_skill_queue_list",
            "List queued /learn drafts and local-only notes with validation status and optional markdown previews.",
            json!({
                "type": "object",
                "properties": {
                    "filter": { "type": "string", "enum": ["all", "public", "local_only", "submitted"] },
                    "include_preview": { "type": "boolean" }
                }
            }),
            ToolHints::read_only("List Queued Learnings"),
        ),
        tool_def(
            "pocket_skill_validate",
            "Validate a queued draft (by id) or an inline learning payload for schema completeness, title_contains guard, claim immutability, duplicates, and leak-guard rules.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Queued learning draft ID to validate." },
                    "kind": { "type": "string", "enum": ["new_entry", "evidence_update"] },
                    "target_kb_id": { "type": "string" },
                    "title_contains": { "type": "string" },
                    "title": { "type": "string" },
                    "status": {
                        "type": "string",
                        "enum": ["community-reported", "docs-verified", "source-verified", "hardware-validated", "disputed", "refuted"]
                    },
                    "confidence": { "type": "string", "enum": ["low", "medium", "high"] },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "applies_to": { "type": "string" },
                    "claim": { "type": "string" },
                    "evidence": { "type": "string" },
                    "how_to_validate": { "type": "string" },
                    "sources": { "type": "array", "items": { "type": "string" } },
                    "local_only": { "type": "boolean" },
                    "project_note": { "type": "string" },
                    "private_patterns": { "type": "array", "items": { "type": "string" } }
                }
            }),
            ToolHints::read_only("Validate Skill Learning Draft"),
        ),
        tool_def(
            "pocket_skill_queue_remove",
            "Remove a queued draft or local note from the /learn queue. Requires confirm: true.",
            json!({
                "type": "object",
                "required": ["id", "confirm"],
                "properties": {
                    "id": { "type": "string" },
                    "confirm": { "type": "boolean" }
                }
            }),
            ToolHints::destructive("Remove Queued Learning", true, false),
        ),
        tool_def(
            "pocket_skill_submit_pr",
            "Validate a public queued /learn draft (refusing local_only notes or leak-guard errors) and open a GitHub PR against alfatreze/analogue-pocket-dev-skill. Requires confirm: true.",
            json!({
                "type": "object",
                "required": ["id", "confirm"],
                "properties": {
                    "id": { "type": "string" },
                    "confirm": { "type": "boolean" }
                }
            }),
            ToolHints::destructive("Submit Skill KB Pull Request", false, true),
        ),
    ]
}

pub fn list_resource_templates() -> Vec<Value> {
    vec![
        json!({
            "uriTemplate": "apdt://skill/analogue-pocket-dev/{+path}",
            "name": "analogue-pocket-dev Skill Document",
            "description": "Read any SKILL.md, references/*.md, or KB markdown file from the analogue-pocket-dev skill by relative path.",
            "mimeType": "text/markdown"
        }),
        json!({
            "uriTemplate": "apdt://skill/analogue-pocket-dev/kb/{id}",
            "name": "analogue-pocket-dev Knowledge Base Entry",
            "description": "Read a specific evidence-graded knowledge base entry by ID (e.g. KB-079).",
            "mimeType": "text/markdown"
        }),
    ]
}

pub(crate) fn pct_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push(((h << 4) | l) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn list_resources() -> Vec<Value> {
    vec![
        json!({
            "uri": "apdt://specs/pocket-limits",
            "name": "Analogue Pocket Core & Hardware Limits",
            "description": "Exact JSON field limits, icon/banner .bin byte dimensions, .rbf_r bit-reversal spec, and FAT32 constraints.",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "apdt://specs/library-platforms",
            "name": "openFPGA Library Platform Catalog",
            "description": "Bundled openfpga-library platform descriptors (platform ids, names, categories, manufacturers, years).",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "apdt://specs/openfpga-submission",
            "name": "openFPGA Library Submission Issue Format",
            "description": "Schema and URL rules matching openfpga-library/analogue-pocket/.github/ISSUE_TEMPLATE/new-core.yml.",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "apdt://skill/analogue-pocket-dev/SKILL.md",
            "name": "analogue-pocket-dev SKILL.md",
            "description": "Main openFPGA / APF development reference, rules, and knowledge-base workflow.",
            "mimeType": "text/markdown"
        }),
        json!({
            "uri": "apdt://skill/analogue-pocket-dev/INDEX.md",
            "name": "analogue-pocket-dev Knowledge Base INDEX.md",
            "description": "Evidence-graded index of all KB-NNN claims (hardware-validated, source-verified, docs-verified, community-reported).",
            "mimeType": "text/markdown"
        }),
    ]
}

pub fn read_resource(uri: &str) -> Result<Value, TauError> {
    read_resource_at(uri, None)
}

pub fn read_resource_at(uri: &str, callbacks: Option<&McpCallbacks>) -> Result<Value, TauError> {
    if let Some(id_raw) = uri.strip_prefix("apdt://skill/analogue-pocket-dev/kb/") {
        let root = resolve_skill_root(callbacks);
        let id = pct_decode(id_raw);
        let (_, text) = skill_kb::read_file(&root, &id)?;
        return Ok(json!({
            "contents": [{
                "uri": uri,
                "mimeType": "text/markdown",
                "text": text
            }]
        }));
    }
    if let Some(rel_raw) = uri.strip_prefix("apdt://skill/analogue-pocket-dev/") {
        let root = resolve_skill_root(callbacks);
        let rel = pct_decode(rel_raw);
        let (_, text) = skill_kb::read_file(&root, &rel)?;
        return Ok(json!({
            "contents": [{
                "uri": uri,
                "mimeType": "text/markdown",
                "text": text
            }]
        }));
    }
    let limits = Limits::default();
    let text = match uri {
        "apdt://specs/pocket-limits" => serde_json::to_string_pretty(&json!({
            "icon_bin": {
                "path": "Cores/<author>.<shortname>/icon.bin",
                "width": 36,
                "height": 36,
                "bytes": 2592,
                "format": "16bpp monochrome, 2 bytes/pixel [brightness, 0x00] (0xFF00 BE / 0x00FF LE = on), stored rotated 90 deg CCW",
                "byte_layout": "[brightness_u8, 0x00]",
                "rotation": "90deg_ccw"
            },
            "platform_bin": {
                "path": "Platforms/_images/<platform_id>.bin",
                "width": 521,
                "height": 165,
                "bytes": 171930,
                "format": "16bpp monochrome, 2 bytes/pixel [brightness, 0x00] (0xFF00 BE / 0x00FF LE = on), stored rotated 90 deg CCW",
                "byte_layout": "[brightness_u8, 0x00]",
                "rotation": "90deg_ccw"
            },
            "bitstream": { "extension": ".rbf_r", "rule": "reverse bits of every byte once from raw Quartus .rbf; converting twice causes Bridge not responding" },
            "required_json_files": ["audio.json", "core.json", "data.json", "input.json", "interact.json", "variants.json", "video.json"],
            "interact_max_variables": core_lint::INTERACT_CAP,
            "limits": {
                "max_zip_bytes": limits.max_zip_bytes,
                "max_total_bytes": limits.max_total_bytes,
                "max_entries": limits.max_entries,
                "max_ratio": limits.max_ratio,
            }
        }))
        .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?,
        "apdt://specs/library-platforms" => LIBRARY_PLATFORMS_JSON.to_string(),
        "apdt://specs/openfpga-submission" => serde_json::to_string_pretty(&json!({
            "repository": openfpga_submit::LIBRARY_REPO,
            "template": openfpga_submit::TEMPLATE_NAME,
            "title_format": "[New Core]: <title>",
            "sections": ["### GitHub Repository", "### Asset Filter", "### Path"],
            "blank_placeholder": "_No response_"
        }))
        .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?,
        other => {
            return Err(TauError::e(
                ErrorCode::InvalidPathReference,
                format!("unknown resource URI '{other}'"),
            ));
        }
    };
    Ok(json!({
        "contents": [{
            "uri": uri,
            "mimeType": "application/json",
            "text": text
        }]
    }))
}

pub fn list_prompts() -> Vec<Value> {
    vec![
        json!({
            "name": "build-and-lint-core",
            "title": "Build and Lint openFPGA Core",
            "description": "Convert a raw Quartus .rbf bitstream, assemble an openFPGA package from a template, and verify lint/install readiness.",
            "arguments": [
                { "name": "rbf_path", "description": "Path to raw Quartus .rbf bitstream.", "required": true },
                { "name": "template_path", "description": "Path to template core folder or .zip.", "required": true },
                { "name": "shortname", "description": "Target core shortname (metadata.shortname).", "required": true },
                { "name": "version", "description": "Target core release version string.", "required": false },
                { "name": "date_release", "description": "Release date formatted as YYYY-MM-DD.", "required": false }
            ]
        }),
        json!({
            "name": "prepare-openfpga-submission",
            "title": "Prepare openFPGA Library Submission",
            "description": "Lint a core package zip, verify its metadata, and prepare an openfpga-library submission payload.",
            "arguments": [
                { "name": "package_path", "description": "Path to built core .zip package.", "required": true },
                { "name": "repository", "description": "GitHub owner/repo slug for the core.", "required": true }
            ]
        }),
        json!({
            "name": "learn-pocket-finding",
            "title": "Capture Skill Knowledge Finding",
            "description": "Structured /learn workflow: search existing KB entries, verify evidence & leak hygiene, and save a draft PR entry via pocket_skill_learn.",
            "arguments": [
                { "name": "topic", "description": "Finding topic or keyword to search first.", "required": true },
                { "name": "hardware_result", "description": "Observed hardware/Quartus result summary.", "required": false }
            ]
        }),
        json!({
            "name": "triage-quartus-timing",
            "title": "Triage Quartus Fit & Timing Reports",
            "description": "Inspect Quartus .map/.fit/.sta reports for Cyclone V resource limits, 4-corner setup/hold/recovery/removal slack, Fmax, and ignored SDC filters.",
            "arguments": [
                { "name": "quartus_dir", "description": "Quartus build directory or project root.", "required": true },
                { "name": "target_fmax_mhz", "description": "Optional target clock frequency in MHz.", "required": false }
            ]
        }),
        json!({
            "name": "diagnose-pocket-card",
            "title": "Diagnose Pocket SD Card & Bitstream",
            "description": "Discover mounted SD cards, check core lint/menu symptoms, verify bitstream SHA-256 parity, and collect diagnostics if needed.",
            "arguments": [
                { "name": "card_root", "description": "Mounted SD card root directory.", "required": true },
                { "name": "core_id", "description": "Optional core ID (Author.Shortname) to focus on.", "required": false }
            ]
        }),
    ]
}

pub fn get_prompt(name: &str, args: &Value) -> Result<Value, TauError> {
    let get = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("<unset>");
    let text = match name {
        "build-and-lint-core" => format!(
            "Build and verify an Analogue Pocket openFPGA core without Python scripts:\n\
             1. Read `apdt://specs/pocket-limits`.\n\
             2. Call `pocket_plan_build` with `spec.rbf`: `{}`, `spec.template`: {{ `kind`: `folder` or `zip`, `path`: `{}` }}, `spec.shortname`: `{}`, `spec.version`: `{}`, and `spec.date_release`: `{}` (use today's YYYY-MM-DD if unset).\n\
             3. Resolve any `lint` errors via `pocket_package_edit_save` or `pocket_convert_image`.\n\
             4. Call `pocket_build_core` to emit the final `.zip` and `.build.json`, then verify with `pocket_lint_package`.",
            get("rbf_path"),
            get("template_path"),
            get("shortname"),
            get("version"),
            get("date_release"),
        ),
        "prepare-openfpga-submission" => format!(
            "Prepare an openFPGA Library submission:\n\
             1. Call `pocket_lint_package` on `{}` and verify 0 errors.\n\
             2. Call `pocket_package_open` to double-check metadata, Dock flags, and `Platforms/<id>.json`.\n\
             3. Call `pocket_openfpga_validate_submission` with `repository`: `{}` and review the issue body.\n\
             4. Only call `pocket_openfpga_submit` with `confirm: true` after explicit user confirmation.",
            get("package_path"),
            get("repository"),
        ),
        "learn-pocket-finding" => format!(
            "Capture a new verified learning for `analogue-pocket-dev` (/learn workflow):\n\
             1. Call `pocket_skill_search` for `{}` to check if a `KB-NNN` entry already exists.\n\
             2. Ensure zero project-private identifiers leak into public notes and classify confidence conservatively (`community-reported` vs `hardware-validated`).\n\
             3. Call `pocket_skill_learn` (with `{}` observation details if provided) using `evidence_update` (with `title_contains`) for an existing KB or `new_entry` for a new finding.\n\
             4. Review with `pocket_skill_queue_list` / `pocket_skill_validate` before submitting a PR.",
            get("topic"),
            get("hardware_result"),
        ),
        "triage-quartus-timing" => format!(
            "Triage Quartus synthesis, fitter, and TimeQuest timing reports:\n\
             1. Call `pocket_quartus_report` with `dir`: `{}`.\n\
             2. Compare worst 4-corner setup/hold/recovery/removal slack and Fmax against target `{}` MHz.\n\
             3. Inspect `ignored_sdc_filters`, `unconstrained_paths`, and M10K/ALM/MLAB usage against Cyclone V 5CEBA4F23C8 budgets.\n\
             4. Search `pocket_skill_search` for relevant timing closure or SDRAM/Clock KB notes if violations exist.",
            get("quartus_dir"),
            get("target_fmax_mhz"),
        ),
        "diagnose-pocket-card" => format!(
            "Diagnose an Analogue Pocket SD card:\n\
             1. Call `pocket_list_mounted_cards` if card path isn't confirmed, then call `pocket_check_card` on `{}` (filtering `core_id`: `{}` if provided).\n\
             2. Check `symptoms`, `lint`, and `card_role` for missing core.json/rbf_r or `.omega-role` safeguards.\n\
             3. If testing a recent build, call `pocket_verify_bitstream` against `core_id`: `{}` to confirm the installed `.rbf_r` hash matches and wasn't unreversed.\n\
             4. Optionally collect offline telemetry with `pocket_collect_diagnostics`.",
            get("card_root"),
            get("core_id"),
            get("core_id"),
        ),
        other => {
            return Err(TauError::e(
                ErrorCode::InvalidPathReference,
                format!("unknown prompt '{other}'"),
            ));
        }
    };
    Ok(json!({
        "description": name,
        "messages": [{
            "role": "user",
            "content": { "type": "text", "text": text }
        }]
    }))
}

fn str_vec(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|xs| {
            xs.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn draft_from_args(args: &Value, allow_empty_evidence: bool) -> Result<LearningDraft, TauError> {
    let kind = match args.get("kind").and_then(Value::as_str).map(str::trim) {
        Some("evidence_update") => LearningKind::EvidenceUpdate,
        _ => LearningKind::NewEntry,
    };
    let evidence = if allow_empty_evidence {
        opt_str(args, "evidence").unwrap_or_default().to_string()
    } else {
        req_str(args, "evidence")?.to_string()
    };
    Ok(LearningDraft {
        id: opt_str(args, "id").unwrap_or_default().to_string(),
        kind,
        target_kb_id: opt_str(args, "target_kb_id").map(str::to_string),
        title: opt_str(args, "title").unwrap_or_default().to_string(),
        status: opt_str(args, "status")
            .unwrap_or("community-reported")
            .to_string(),
        confidence: opt_str(args, "confidence").unwrap_or("low").to_string(),
        tags: str_vec(args, "tags"),
        applies_to: opt_str(args, "applies_to").unwrap_or_default().to_string(),
        claim: opt_str(args, "claim").unwrap_or_default().to_string(),
        evidence,
        how_to_validate: opt_str(args, "how_to_validate")
            .unwrap_or_default()
            .to_string(),
        sources: str_vec(args, "sources"),
        created_at: unix_now(),
        created_by: "mcp-agent".to_string(),
        pr_url: None,
        pr_number: None,
        assigned_kb_id: None,
        local_only: args
            .get("local_only")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        project_note: opt_str(args, "project_note").map(str::to_string),
        title_contains: opt_str(args, "title_contains").map(str::to_string),
        private_patterns: str_vec(args, "private_patterns"),
    })
}

fn validate_safe_filename(name: &str, what: &str) -> Result<String, TauError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.contains('\0')
        || trimmed.contains(':')
        || trimmed.contains('\\')
        || trimmed.contains('/')
    {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid {what} '{trimmed}'"),
        ));
    }
    let mut comps = Path::new(trimmed).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => Ok(trimmed.to_string()),
        _ => Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid {what} '{trimmed}'"),
        )),
    }
}

fn read_capped_file(path: &Path, cap: u64, what: &str) -> Result<Vec<u8>, TauError> {
    let meta = fs::metadata(path)?;
    if !meta.is_file() {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("{what} '{}' is not a file.", path.display()),
        ));
    }
    if meta.len() > cap {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!(
                "{what} '{}' exceeds the {} MB limit.",
                path.display(),
                cap >> 20
            ),
        ));
    }
    let f = fs::File::open(path)?;
    let mut buf = Vec::new();
    f.take(cap + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > cap {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!(
                "{what} '{}' exceeds the {} MB limit.",
                path.display(),
                cap >> 20
            ),
        ));
    }
    Ok(buf)
}

fn call_tool_inner(
    name: &str,
    args: &Value,
    callbacks: Option<&McpCallbacks>,
) -> Result<Value, TauError> {
    crate::tcc_guard::check_mcp_args_tcc(args)?;
    match name {
        "pocket_reverse_bitstream" => {
            let src = Path::new(req_str(args, "src_rbf")?);
            let dest = Path::new(req_str(args, "dest_rbf_r")?);
            let known = str_vec(args, "known_converted_sha256s");
            let raw = builder::read_raw_bitstream(src, &known)?;
            let rev = builder::reverse_bits(&raw);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(dest, &rev)?;
            json_tool_ok(&json!({
                "src": src.to_string_lossy(),
                "dest": dest.to_string_lossy(),
                "bytes": rev.len(),
                "raw_sha256": builder::sha256(&raw),
                "converted_sha256": builder::sha256(&rev),
            }))
        }
        "pocket_plan_build" => {
            let spec: builder::BuildSpec =
                serde_json::from_value(args.get("spec").cloned().unwrap_or(Value::Null))
                    .map_err(|e| TauError::e(ErrorCode::Json, format!("invalid BuildSpec: {e}")))?;
            let known = str_vec(args, "known_converted_sha256s");
            let plan = builder::plan(&spec, &known)?;
            json_tool_ok(&plan)
        }
        "pocket_build_core" => {
            let spec: builder::BuildSpec =
                serde_json::from_value(args.get("spec").cloned().unwrap_or(Value::Null))
                    .map_err(|e| TauError::e(ErrorCode::Json, format!("invalid BuildSpec: {e}")))?;
            let out_dir = Path::new(req_str(args, "out_dir")?);
            let known = builder::known_converted(out_dir);
            let res = builder::build(&spec, &known, out_dir, "apdt-mcp", unix_now())?;
            json_tool_ok(&res)
        }
        "pocket_package_scaffold" => {
            let spec: ScaffoldSpec = serde_json::from_value(
                args.get("spec").cloned().unwrap_or(Value::Null),
            )
            .map_err(|e| TauError::e(ErrorCode::Json, format!("invalid ScaffoldSpec: {e}")))?;
            let dest = Path::new(req_str(args, "dest")?);
            let res = package_editor::scaffold_package(&spec, dest)?;
            json_tool_ok(&res)
        }
        "pocket_package_open" => {
            let source: builder::TemplateSource =
                serde_json::from_value(args.get("source").cloned().unwrap_or(Value::Null))
                    .map_err(|e| {
                        TauError::e(ErrorCode::Json, format!("invalid TemplateSource: {e}"))
                    })?;
            let include_previews = args
                .get("include_previews")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mut doc = package_editor::open_package(&source)?;
            if !include_previews {
                doc.icon_preview_data_url = None;
                doc.banner_preview_data_url = None;
            }
            json_tool_ok(&doc)
        }
        "pocket_package_edit_save" => {
            let source: builder::TemplateSource =
                serde_json::from_value(args.get("source").cloned().unwrap_or(Value::Null))
                    .map_err(|e| {
                        TauError::e(ErrorCode::Json, format!("invalid TemplateSource: {e}"))
                    })?;
            let patch: PackagePatch = serde_json::from_value(
                args.get("edits").cloned().unwrap_or(Value::Null),
            )
            .map_err(|e| TauError::e(ErrorCode::Json, format!("invalid PackagePatch: {e}")))?;
            let dest = Path::new(req_str(args, "dest_zip")?);
            let mut doc = package_editor::open_package(&source)?;
            package_editor::apply_patch(&mut doc, &patch);
            let res = package_editor::save_package_zip(&source, &doc, dest)?;
            json_tool_ok(&res)
        }
        "pocket_lint_package" => {
            let p = Path::new(req_str(args, "path")?);
            let report = if p.is_dir() {
                let tmp = env::temp_dir().join("apdt-mcp-lint-tmp");
                fs::create_dir_all(&tmp)?;
                core_lint::lint_folder(p, &tmp)?
            } else {
                core_lint::lint_zip(p)?
            };
            json_tool_ok(&report)
        }
        "pocket_quartus_report" => {
            let input = parse_quartus_report_input(args)?;
            let summary = quartus_report::analyze(&input)?;
            json_tool_ok(&summary)
        }
        "pocket_quartus_compare" => {
            let baseline = if let Some(b) = args.get("baseline").filter(|v| !v.is_null()) {
                parse_quartus_report_input(b)?
            } else if let Some(dir) = opt_str(args, "baseline_dir") {
                QuartusReportInput {
                    dir: Some(dir.to_string()),
                    ..Default::default()
                }
            } else {
                return Err(TauError::e(
                    ErrorCode::InvalidPathReference,
                    "missing required 'baseline' object/path or 'baseline_dir'",
                ));
            };
            let candidate = if let Some(c) = args.get("candidate").filter(|v| !v.is_null()) {
                parse_quartus_report_input(c)?
            } else if let Some(dir) = opt_str(args, "candidate_dir") {
                QuartusReportInput {
                    dir: Some(dir.to_string()),
                    ..Default::default()
                }
            } else {
                return Err(TauError::e(
                    ErrorCode::InvalidPathReference,
                    "missing required 'candidate' object/path or 'candidate_dir'",
                ));
            };
            let cmp = quartus_report::compare(&QuartusCompareInput {
                baseline,
                candidate,
                max_ram_diffs: opt_usize(args, "max_ram_diffs")?,
                include_unchanged_rams: opt_bool(args, "include_unchanged_rams").unwrap_or(false),
            })?;
            json_tool_ok(&cmp)
        }
        "pocket_quartus_fit_config" => {
            let input = VmConfigInput {
                host: opt_str(args, "host").map(str::to_string),
                port: args
                    .get("port")
                    .and_then(Value::as_u64)
                    .and_then(|n| u16::try_from(n).ok()),
                identity_file: opt_str(args, "identity_file").map(str::to_string),
                remote_base_dir: opt_str(args, "remote_base_dir").map(str::to_string),
                quartus_bin_dir: opt_str(args, "quartus_bin_dir").map(str::to_string),
                lock_file: opt_str(args, "lock_file").map(str::to_string),
                jobs_dir: opt_str(args, "jobs_dir").map(str::to_string),
                sync_excludes: args
                    .get("sync_excludes")
                    .map(|_| str_vec(args, "sync_excludes")),
                max_concurrent: opt_u32(args, "max_concurrent")?,
                mem_per_fit_mb: opt_u32(args, "mem_per_fit_mb")?,
                mem_reserve_mb: opt_u32(args, "mem_reserve_mb")?,
                cores_per_fit: opt_u32(args, "cores_per_fit")?,
                clear: opt_bool(args, "clear").unwrap_or(false),
                test: opt_bool(args, "test").unwrap_or(false),
            };
            let cfg_dir = quartus_fit::resolve_default_config_dir();
            let res = quartus_fit::configure_vm(&SystemSshTransport, &cfg_dir, &input)?;
            json_tool_ok(&res)
        }
        "pocket_quartus_fit_start" => {
            let input = StartFitInput {
                host: opt_str(args, "host").map(str::to_string),
                port: args
                    .get("port")
                    .and_then(Value::as_u64)
                    .and_then(|n| u16::try_from(n).ok()),
                identity_file: opt_str(args, "identity_file").map(str::to_string),
                local_src: opt_str(args, "local_src").map(str::to_string),
                remote_dir: opt_str(args, "remote_dir").map(str::to_string),
                project: opt_str(args, "project").map(str::to_string),
                revision: opt_str(args, "revision").map(str::to_string),
                command: opt_str(args, "command").map(str::to_string),
                label: opt_str(args, "label").map(str::to_string),
                map_only: opt_bool(args, "map_only").unwrap_or(false),
                set_params: str_vec(args, "set_params"),
                set_param_via: opt_str(args, "set_param_via").map(str::to_string),
                skip_sync: opt_bool(args, "skip_sync").unwrap_or(false),
                extra_excludes: str_vec(args, "extra_excludes"),
                if_busy: opt_str(args, "if_busy").map(str::to_string),
                virtual_pins: opt_bool(args, "virtual_pins").unwrap_or(false),
                virtual_pins_except: str_vec(args, "virtual_pins_except"),
                top_entity: opt_str(args, "top_entity").map(str::to_string),
                seed: args
                    .get("seed")
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok()),
                optimization_mode: opt_str(args, "optimization_mode").map(str::to_string),
                global_assignments: str_vec(args, "global_assignments"),
                verilog_files: str_vec(args, "verilog_files"),
                sdc_files: str_vec(args, "sdc_files"),
                sanitize_identifiers: opt_bool(args, "sanitize_identifiers").unwrap_or(false),
                update_mif: opt_str(args, "update_mif").map(str::to_string),
                update_mif_target: opt_str(args, "update_mif_target").map(str::to_string),
                qsf_append_files: str_vec(args, "qsf_append_files"),
                agent: opt_str(args, "agent").map(str::to_string),
                project_name: opt_str(args, "project_name").map(str::to_string),
                git_branch: opt_str(args, "git_branch").map(str::to_string),
            };
            let cfg_dir = quartus_fit::resolve_default_config_dir();
            let res = quartus_fit::start_fit(&SystemSshTransport, &cfg_dir, &input)?;
            quartus_registry::record_start(&cfg_dir, &input, &res);
            let mut out = serde_json::to_value(&res)
                .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?;
            quartus_registry::annotate_start_json(&cfg_dir, &input, &res, &mut out);
            json_tool_ok(&out)
        }
        "pocket_quartus_fit_status" => {
            let input = FitStatusInput {
                host: opt_str(args, "host").map(str::to_string),
                port: args
                    .get("port")
                    .and_then(Value::as_u64)
                    .and_then(|n| u16::try_from(n).ok()),
                identity_file: opt_str(args, "identity_file").map(str::to_string),
                job_id: opt_str(args, "job_id").map(str::to_string),
                tail_lines: opt_usize(args, "tail_lines")?,
                cancel: opt_bool(args, "cancel").unwrap_or(false),
                limit: opt_usize(args, "limit")?,
                state: opt_str(args, "state").map(str::to_string),
                label_prefix: opt_str(args, "label_prefix").map(str::to_string),
                project: opt_str(args, "project").map(str::to_string),
                mine: opt_bool(args, "mine").unwrap_or(false),
            };
            let cfg_dir = quartus_fit::resolve_default_config_dir();
            let res = quartus_fit::check_status(&SystemSshTransport, &cfg_dir, &input)?;
            quartus_registry::record_status(&cfg_dir, &res);
            let mut out = serde_json::to_value(&res)
                .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?;
            quartus_registry::annotate_status_json(&cfg_dir, &res, &mut out);
            json_tool_ok(&out)
        }
        "pocket_quartus_fit_cancel" => {
            let input = FitStatusInput {
                host: opt_str(args, "host").map(str::to_string),
                port: args
                    .get("port")
                    .and_then(Value::as_u64)
                    .and_then(|n| u16::try_from(n).ok()),
                identity_file: opt_str(args, "identity_file").map(str::to_string),
                job_id: Some(req_str(args, "job_id")?.to_string()),
                tail_lines: None,
                cancel: true,
                limit: None,
                state: None,
                label_prefix: None,
                project: None,
                mine: false,
            };
            let cfg_dir = quartus_fit::resolve_default_config_dir();
            let res = quartus_fit::check_status(&SystemSshTransport, &cfg_dir, &input)?;
            quartus_registry::record_status(&cfg_dir, &res);
            let mut out = serde_json::to_value(&res)
                .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?;
            quartus_registry::annotate_status_json(&cfg_dir, &res, &mut out);
            json_tool_ok(&out)
        }
        "pocket_quartus_fit_start_now" => {
            let input = FitStatusInput {
                host: opt_str(args, "host").map(str::to_string),
                port: args
                    .get("port")
                    .and_then(Value::as_u64)
                    .and_then(|n| u16::try_from(n).ok()),
                identity_file: opt_str(args, "identity_file").map(str::to_string),
                job_id: Some(req_str(args, "job_id")?.to_string()),
                ..Default::default()
            };
            let cfg_dir = quartus_fit::resolve_default_config_dir();
            let res = quartus_fit::force_start_job(&SystemSshTransport, &cfg_dir, &input)?;
            quartus_registry::record_status(&cfg_dir, &res);
            let mut out = serde_json::to_value(&res)
                .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?;
            quartus_registry::annotate_status_json(&cfg_dir, &res, &mut out);
            json_tool_ok(&out)
        }
        "pocket_quartus_fit_pause" => {
            let input = FitStatusInput {
                host: opt_str(args, "host").map(str::to_string),
                port: args
                    .get("port")
                    .and_then(Value::as_u64)
                    .and_then(|n| u16::try_from(n).ok()),
                identity_file: opt_str(args, "identity_file").map(str::to_string),
                job_id: Some(req_str(args, "job_id")?.to_string()),
                ..Default::default()
            };
            let resume = args.get("resume").and_then(Value::as_bool).unwrap_or(false);
            let cfg_dir = quartus_fit::resolve_default_config_dir();
            let res = quartus_fit::pause_job(&SystemSshTransport, &cfg_dir, &input, resume)?;
            quartus_registry::record_status(&cfg_dir, &res);
            let mut out = serde_json::to_value(&res)
                .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?;
            quartus_registry::annotate_status_json(&cfg_dir, &res, &mut out);
            json_tool_ok(&out)
        }
        "pocket_quartus_fit_reorder" => {
            let ids: Vec<String> = args
                .get("job_ids")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let port = args
                .get("port")
                .and_then(Value::as_u64)
                .and_then(|n| u16::try_from(n).ok());
            let cfg_dir = quartus_fit::resolve_default_config_dir();
            let res = quartus_fit::reorder_queue(
                &SystemSshTransport,
                &cfg_dir,
                opt_str(args, "host"),
                port,
                opt_str(args, "identity_file"),
                &ids,
            )?;
            quartus_registry::record_status(&cfg_dir, &res);
            let mut out = serde_json::to_value(&res)
                .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?;
            quartus_registry::annotate_status_json(&cfg_dir, &res, &mut out);
            json_tool_ok(&out)
        }
        "pocket_jtag_probe" => {
            let input = crate::jtag::JtagProbeInput {
                host: opt_str(args, "host").map(str::to_string),
                port: args
                    .get("port")
                    .and_then(Value::as_u64)
                    .and_then(|n| u16::try_from(n).ok()),
                identity_file: opt_str(args, "identity_file").map(str::to_string),
                idcode: opt_str(args, "idcode").map(str::to_string),
            };
            let cfg_dir = quartus_fit::resolve_default_config_dir();
            let res = crate::jtag::jtag_probe(&SystemSshTransport, &cfg_dir, &input)?;
            json_tool_ok(&res)
        }
        "pocket_jtag_flash" => {
            let input = crate::jtag::JtagFlashInput {
                host: opt_str(args, "host").map(str::to_string),
                port: args
                    .get("port")
                    .and_then(Value::as_u64)
                    .and_then(|n| u16::try_from(n).ok()),
                identity_file: opt_str(args, "identity_file").map(str::to_string),
                sof: req_str(args, "sof")?.to_string(),
                cable: opt_str(args, "cable").map(str::to_string),
                idcode: opt_str(args, "idcode").map(str::to_string),
                skip_idcode_check: opt_bool(args, "skip_idcode_check").unwrap_or(false),
            };
            let cfg_dir = quartus_fit::resolve_default_config_dir();
            let res = crate::jtag::jtag_flash(&SystemSshTransport, &cfg_dir, &input)?;
            json_tool_ok(&res)
        }
        "pocket_quartus_fit_adopt" => {
            let input = quartus_fit::AdoptFitInput {
                host: opt_str(args, "host").map(str::to_string),
                port: args
                    .get("port")
                    .and_then(Value::as_u64)
                    .and_then(|n| u16::try_from(n).ok()),
                identity_file: opt_str(args, "identity_file").map(str::to_string),
                remote_dir: Some(req_str(args, "remote_dir")?.to_string()),
                label: opt_str(args, "label").map(str::to_string),
                pid: args
                    .get("pid")
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok()),
                log_file: opt_str(args, "log_file").map(str::to_string),
                agent: opt_str(args, "agent").map(str::to_string),
                project_name: opt_str(args, "project_name").map(str::to_string),
                git_branch: opt_str(args, "git_branch").map(str::to_string),
            };
            let cfg_dir = quartus_fit::resolve_default_config_dir();
            let res = quartus_fit::adopt_fit(&SystemSshTransport, &cfg_dir, &input)?;
            quartus_registry::record_adopt(&cfg_dir, &res);
            json_tool_ok(&res)
        }
        "pocket_quartus_fit_events" => {
            let cfg_dir = quartus_fit::resolve_default_config_dir();
            let res = quartus_events::events_tool(
                &SystemSshTransport,
                &cfg_dir,
                opt_str(args, "host"),
                args.get("port")
                    .and_then(Value::as_u64)
                    .and_then(|n| u16::try_from(n).ok()),
                opt_str(args, "identity_file"),
                req_str(args, "job_id")?,
                args.get("after").and_then(Value::as_u64).unwrap_or(0),
                args.get("wait_secs").and_then(Value::as_u64).unwrap_or(0),
            )?;
            json_tool_ok(&res)
        }
        "pocket_quartus_fit_history" => {
            let cfg_dir = quartus_fit::resolve_default_config_dir();
            let res = quartus_registry::history(
                &cfg_dir,
                &quartus_registry::HistoryQuery {
                    label_prefix: opt_str(args, "label_prefix").map(str::to_string),
                    project: opt_str(args, "project").map(str::to_string),
                    limit: opt_usize(args, "limit")?,
                },
            )?;
            json_tool_ok(&res)
        }
        "pocket_quartus_fit_pull" => {
            let input = PullFitInput {
                host: opt_str(args, "host").map(str::to_string),
                port: args
                    .get("port")
                    .and_then(Value::as_u64)
                    .and_then(|n| u16::try_from(n).ok()),
                identity_file: opt_str(args, "identity_file").map(str::to_string),
                job_id: opt_str(args, "job_id").map(str::to_string),
                remote_dir: opt_str(args, "remote_dir").map(str::to_string),
                remote_output_subdir: opt_str(args, "remote_output_subdir").map(str::to_string),
                local_out_dir: req_str(args, "local_out_dir")?.to_string(),
                include_rbf: opt_bool(args, "include_rbf").unwrap_or(false),
                include_sof: opt_bool(args, "include_sof").unwrap_or(false),
                extra_files: str_vec(args, "extra_files"),
                baseline_dir: opt_str(args, "baseline_dir").map(str::to_string),
                summary: opt_bool(args, "summary"),
                manifest: opt_bool(args, "manifest").unwrap_or(false),
                force_manifest: opt_bool(args, "force_manifest").unwrap_or(false),
            };
            let cfg_dir = quartus_fit::resolve_default_config_dir();
            let res = quartus_fit::pull_fit(&SystemSshTransport, &cfg_dir, &input)?;
            json_tool_ok(&res)
        }
        "pocket_verify_bitstream" => {
            let src_path = Path::new(req_str(args, "source_path")?);
            if !src_path.is_file() {
                return Err(TauError::e(
                    ErrorCode::NotFound,
                    format!("source_path '{}' does not exist.", src_path.display()),
                ));
            }
            let src_name_lower = src_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let (source_kind, expected_rbf_r_sha256, raw_sha256) = if src_name_lower
                .ends_with(".json")
            {
                let v: Value =
                    serde_json::from_slice(&read_capped_file(src_path, 1024 * 1024, "build JSON")?)
                        .map_err(|e| {
                            TauError::e(ErrorCode::Json, format!("Invalid build JSON: {e}"))
                        })?;
                let conv = v
                    .pointer("/bitstream/converted_sha256")
                    .or_else(|| v.get("converted_sha256"))
                    .or_else(|| v.pointer("/plan/converted_sha256"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        TauError::e(
                            ErrorCode::InvalidPathReference,
                            "Build JSON is missing bitstream.converted_sha256.",
                        )
                    })?
                    .to_string();
                let raw = v
                    .pointer("/bitstream/raw_sha256")
                    .or_else(|| v.get("raw_sha256"))
                    .or_else(|| v.pointer("/plan/raw_sha256"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                ("build_json", conv, raw)
            } else if src_name_lower.ends_with(".rbf_r") {
                let bytes = read_capped_file(src_path, builder::MAX_RBF, "bitstream")?;
                let conv = builder::sha256(&bytes);
                let raw = builder::sha256(&builder::reverse_bits(&bytes));
                ("converted_rbf_r", conv, Some(raw))
            } else {
                let bytes = read_capped_file(src_path, builder::MAX_RBF, "bitstream")?;
                let raw = builder::sha256(&bytes);
                let conv = builder::sha256(&builder::reverse_bits(&bytes));
                ("raw_rbf", conv, Some(raw))
            };

            let target_path = if let Some(tp) = opt_str(args, "target_rbf_r") {
                PathBuf::from(tp)
            } else {
                let card = Path::new(req_str(args, "card_root")?);
                let core_id = req_str(args, "core_id")?;
                core_install::validate_core_id(core_id)?;
                let core_dir = card.join("Cores").join(core_id);
                let filename = if let Some(f) = opt_str(args, "bitstream_filename") {
                    validate_safe_filename(f, "bitstream_filename")?
                } else {
                    let cj = core_dir.join("core.json");
                    let from_cj = fs::read(&cj)
                        .ok()
                        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                        .and_then(|v| {
                            v.pointer("/core/cores/0/filename")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string)
                        })
                        .unwrap_or_else(|| "bitstream.rbf_r".to_string());
                    validate_safe_filename(&from_cj, "core.json bitstream filename")?
                };
                core_dir.join(filename)
            };

            let (status, matches, target_sha256, target_bytes) = if !target_path.is_file() {
                ("missing", false, None, None)
            } else {
                let tbytes = read_capped_file(&target_path, builder::MAX_RBF, "target bitstream")?;
                let tsha = builder::sha256(&tbytes);
                let len = tbytes.len() as u64;
                if tsha == expected_rbf_r_sha256 {
                    ("match", true, Some(tsha), Some(len))
                } else if raw_sha256.as_deref() == Some(tsha.as_str()) {
                    ("unreversed_raw_on_target", false, Some(tsha), Some(len))
                } else {
                    ("mismatch", false, Some(tsha), Some(len))
                }
            };

            json_tool_ok(&json!({
                "status": status,
                "matches": matches,
                "source_path": src_path.to_string_lossy(),
                "source_kind": source_kind,
                "expected_rbf_r_sha256": expected_rbf_r_sha256,
                "raw_sha256": raw_sha256,
                "target_path": target_path.to_string_lossy(),
                "target_sha256": target_sha256,
                "target_bytes": target_bytes,
            }))
        }
        "pocket_convert_image" => {
            let src = Path::new(req_str(args, "src")?);
            let dest = Path::new(req_str(args, "dest")?);
            let slot = parse_slot(opt_str(args, "slot").unwrap_or("icon"))?;
            let fit = parse_fit(opt_str(args, "fit"))?;
            let res = image_convert::convert_to_pocket_bin(src, dest, slot, fit)?;
            json_tool_ok(&res)
        }
        "pocket_edit_image" => {
            let src = Path::new(req_str(args, "src")?);
            let dest = Path::new(req_str(args, "dest")?);
            let ops: Vec<String> = args
                .get("ops")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let res = crate::image_edit::edit_image(src, dest, &ops)?;
            json_tool_ok(&res)
        }
        "pocket_decode_bin" => {
            let src = Path::new(req_str(args, "src_bin")?);
            let dest = Path::new(req_str(args, "dest_png")?);
            let res = image_convert::export_pocket_bin_to_png(src, dest)?;
            json_tool_ok(&res)
        }
        "pocket_list_mounted_cards" => {
            let report = device::discover_mounted_cards_report();
            json_tool_ok(&json!({
                "count": report.cards.len(),
                "cards": report.cards,
                "blocked_volumes": report.blocked_volumes,
            }))
        }
        "pocket_check_card" => {
            let root = Path::new(req_str(args, "card_root")?);
            let core_filter = opt_str(args, "core_id");
            let only_issues = args
                .get("only_issues")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let cores: Vec<_> = if let Some(id) = core_filter {
                core_install::validate_core_id(id)?;
                let found = inspect_card_core(root, id)?.ok_or_else(|| {
                    TauError::e(
                        ErrorCode::NotFound,
                        format!("core '{id}' is not installed under Cores/ on this card."),
                    )
                })?;
                vec![found]
            } else {
                inspect_card(root)?.cores
            };
            let checked_count = cores.len();
            let mut issue_count = 0usize;
            let mut reports = Vec::with_capacity(cores.len());
            for c in &cores {
                let lint = core_lint::lint_card_core(root, &c.id)?;
                let symptoms = menu_symptoms::symptoms_with_lint(root, &c.id, Some(&lint));
                let has_issue = lint.errors > 0 || lint.warnings > 0 || !symptoms.is_empty();
                if has_issue {
                    issue_count += 1;
                }
                if only_issues && !has_issue {
                    continue;
                }
                reports.push(json!({
                    "id": c.id,
                    "shortname": c.shortname,
                    "version": c.version,
                    "lint": lint,
                    "symptoms": symptoms,
                }));
            }
            json_tool_ok(&json!({
                "card_root": root.to_string_lossy(),
                "card_role": card_role::read(root),
                "checked_count": checked_count,
                "issue_count": issue_count,
                "core_count": reports.len(),
                "cores": reports,
            }))
        }
        "pocket_card_install_plan" => {
            let zip_path = Path::new(req_str(args, "zip_path")?);
            let root = Path::new(req_str(args, "card_root")?);
            let options = core_install::InstallOptions {
                preserve_assets: args
                    .get("preserve_assets")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                skip_assets: args
                    .get("skip_assets")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            };
            let plan = core_install::plan_install_with_options(zip_path, root, options)?;
            json_tool_ok(&plan)
        }
        "pocket_card_install" => {
            let confirm = args
                .get("confirm")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !confirm {
                return Err(TauError::e(
                    ErrorCode::InstallRefused,
                    "Refused: pass confirm=true after reviewing pocket_card_install_plan before writing to the SD card.",
                ));
            }
            let _card_lock = core_install::try_lock_card_write()?;
            let zip_path = Path::new(req_str(args, "zip_path")?);
            let root = Path::new(req_str(args, "card_root")?);
            let tok = req_str(args, "confirmation_token")?;
            let options = core_install::InstallOptions {
                preserve_assets: args
                    .get("preserve_assets")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                skip_assets: args
                    .get("skip_assets")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            };
            let backup_dir = opt_str(args, "backup_dir")
                .map(PathBuf::from)
                .unwrap_or_else(|| env::temp_dir().join("apdt-card-backups"));
            if crate::sync::backup_is_inside(&backup_dir, root) {
                return Err(TauError::e(
                    ErrorCode::InstallRefused,
                    "Refused: backup_dir must not be inside card_root.",
                ));
            }
            let stamp = unix_now().to_string();
            let report = core_install::execute_install_with_options(
                zip_path,
                root,
                &backup_dir,
                tok,
                &stamp,
                options,
            )?;
            json_tool_ok(&report)
        }
        "pocket_card_eject" => {
            let confirm = args
                .get("confirm")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !confirm {
                return Err(TauError::e(
                    ErrorCode::InstallRefused,
                    "Refused: pass confirm=true to eject a mounted Pocket SD card volume.",
                ));
            }
            let _card_lock = core_install::try_lock_card_write()?;
            let root = Path::new(req_str(args, "card_root")?);
            let report = device::eject_mounted_card(root)?;
            json_tool_ok(&report)
        }
        "pocket_card_role" => {
            let root = Path::new(req_str(args, "card_root")?);
            if let Some(new_role) = opt_str(args, "set_role") {
                match new_role.to_ascii_lowercase().as_str() {
                    "real" => {
                        let _ = card_role::clear(root)?;
                    }
                    "test" => {
                        let name = root
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("PocketCard");
                        card_role::set_test(root, name, unix_now())?;
                    }
                    other => {
                        return Err(TauError::e(
                            ErrorCode::InvalidPathReference,
                            format!("unknown role '{other}' (expected 'real' or 'test')"),
                        ));
                    }
                }
            }
            let info = card_role::read(root);
            json_tool_ok(&info)
        }
        "pocket_decode_screenshot_report" => {
            let p = req_str(args, "png_path")?;
            let report = taud::read_screenshot_report(p)?;
            json_tool_ok(&report)
        }
        "pocket_decode_report_code" => {
            if let Some(img_path) = opt_str(args, "image_path") {
                let nw = args.get("native_width").and_then(Value::as_u64);
                let nh = args.get("native_height").and_then(Value::as_u64);
                let native = match (nw, nh) {
                    (Some(w), Some(h)) => {
                        if !(16..=4096).contains(&w) || !(16..=4096).contains(&h) {
                            return Err(TauError::e(
                                ErrorCode::InvalidPathReference,
                                "native_width and native_height must each be between 16 and 4096.",
                            ));
                        }
                        Some((w as usize, h as usize))
                    }
                    (None, None) => None,
                    _ => {
                        return Err(TauError::e(
                            ErrorCode::InvalidPathReference,
                            "both native_width and native_height must be specified together.",
                        ));
                    }
                };
                let opts = tpg::DecodeOptions {
                    native,
                    ..tpg::DecodeOptions::default()
                };
                let mut decoded = tpg::decode_report_code_file(Path::new(img_path), &opts)?;
                let counts = match (opt_str(args, "grep"), decoded.taud_report.as_mut()) {
                    (Some(g), Some(r)) => Some(r.filter_rows(g)),
                    _ => None,
                };
                json_tool_ok(&json!({
                    "rows_matched": counts.map(|c| c.0),
                    "rows_total": counts.map(|c| c.1),
                    "kind": "image_report_code",
                    "tier": decoded.tier.as_str(),
                    "width": decoded.width,
                    "height": decoded.height,
                    "bytes_len": decoded.bytes_len,
                    "payload_utf8": decoded.payload_utf8,
                    "payload_json": decoded.payload_json,
                    "payload_base64": decoded.payload_base64,
                    "taud_report": decoded.taud_report,
                    "pocket_meta": decoded.pocket_meta,
                }))
            } else if let Some(text) = opt_str(args, "text") {
                let mut report = taud::parse_text(text)?;
                let counts = opt_str(args, "grep").map(|g| report.filter_rows(g));
                json_tool_ok(&json!({
                    "rows_matched": counts.map(|c| c.0),
                    "rows_total": counts.map(|c| c.1),
                    "kind": "taud_text",
                    "taud_report": report,
                }))
            } else if let Some(code) = opt_str(args, "short_code") {
                let sc = taud::parse_short_code(code)?;
                json_tool_ok(&json!({
                    "kind": "tau_short_code",
                    "bitstream": sc.bitstream,
                    "check": sc.check,
                }))
            } else {
                Err(TauError::e(
                    ErrorCode::InvalidPathReference,
                    "provide one of 'image_path', 'text', or 'short_code'.",
                ))
            }
        }
        "pocket_read_persisted_settings" => {
            let p = req_str(args, "path")?;
            let mode = opt_str(args, "mode").unwrap_or("settings");
            match mode {
                "check_summary" => {
                    let s = diag::read_check_summary(p)?;
                    json_tool_ok(&s)
                }
                _ => {
                    let s = diag::read_persisted_settings(p)?;
                    json_tool_ok(&json!({
                        "count": s.len(),
                        "settings": s,
                    }))
                }
            }
        }
        "pocket_collect_diagnostics" => {
            let root = Path::new(req_str(args, "card_root")?);
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|n| usize::try_from(n).unwrap_or(diagnostics::DEFAULT_SCREENSHOT_LIMIT))
                .unwrap_or(diagnostics::DEFAULT_SCREENSHOT_LIMIT);
            let reading = diagnostics::read(root, limit)?;
            let zip_path = if let Some(dest) = opt_str(args, "dest_zip_dir") {
                Some(
                    diagnostics::create_zip(&reading, root, Path::new(dest), unix_now())?
                        .to_string_lossy()
                        .into_owned(),
                )
            } else {
                None
            };
            json_tool_ok(&json!({
                "zip_path": zip_path,
                "reading": reading,
            }))
        }
        "pocket_builds_list" => {
            let dir = Path::new(req_str(args, "builds_dir")?);
            let schemes = build_series::builtin();
            let entries = builds::scan(dir, &schemes)?;
            let next_suggestion = if let Some(text) = opt_str(args, "suggest_next_from") {
                let field = match opt_str(args, "field").unwrap_or("version") {
                    "core_id" => build_series::Field::CoreId,
                    "shortname" => build_series::Field::Shortname,
                    "file" => build_series::Field::File,
                    _ => build_series::Field::Version,
                };
                build_series::next_name(&schemes, field, text)
                    .map(|(scheme, next)| json!({ "scheme": scheme, "next": next }))
            } else {
                None
            };
            json_tool_ok(&json!({
                "entries": entries,
                "next_suggestion": next_suggestion,
            }))
        }
        "pocket_openfpga_validate_submission" => {
            let draft = openfpga_submit::SubmissionDraft {
                repository: req_str(args, "repository")?.to_string(),
                title: opt_str(args, "title").unwrap_or_default().to_string(),
                asset_filter: opt_str(args, "asset_filter").map(str::to_string),
                content_path: opt_str(args, "content_path").map(str::to_string),
            };
            let formatted = openfpga_submit::prepare_submission(&draft)?;
            json_tool_ok(&formatted)
        }
        "pocket_openfpga_submit" => {
            let confirm = args
                .get("confirm")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !confirm {
                return Err(TauError::e(
                    ErrorCode::InstallRefused,
                    "Refused: pass confirm=true after reviewing pocket_openfpga_validate_submission output to post a public GitHub issue.",
                ));
            }
            let draft = openfpga_submit::SubmissionDraft {
                repository: req_str(args, "repository")?.to_string(),
                title: opt_str(args, "title").unwrap_or_default().to_string(),
                asset_filter: opt_str(args, "asset_filter").map(str::to_string),
                content_path: opt_str(args, "content_path").map(str::to_string),
            };
            let Some(submit_fn) = callbacks.and_then(|c| c.submit_openfpga_core.as_ref()) else {
                return Err(TauError::e(
                    ErrorCode::InstallRefused,
                    "GitHub submission callback is unavailable in offline core mode; run via `apdt mcp`.",
                ));
            };
            let res = submit_fn(&draft)?;
            json_tool_ok(&res)
        }
        "pocket_skill_list" => {
            let root = resolve_skill_root(callbacks);
            let ov = skill_kb::overview(&root)?;
            let kind_filter = opt_str(args, "kind")
                .map(str::to_ascii_lowercase)
                .filter(|k| k != "all");
            let prefix_filter = opt_str(args, "prefix").map(str::to_ascii_lowercase);
            let status_filter = opt_str(args, "status")
                .map(str::to_ascii_lowercase)
                .filter(|s| s != "all");
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|n| usize::try_from(n).unwrap_or(200))
                .unwrap_or(200)
                .clamp(1, 500);

            let docs: Vec<_> = ov
                .docs
                .into_iter()
                .filter(|d| kind_filter.as_ref().is_none_or(|k| d.kind == *k))
                .filter(|d| {
                    prefix_filter
                        .as_ref()
                        .is_none_or(|p| d.path.to_ascii_lowercase().starts_with(p))
                })
                .filter(|d| {
                    status_filter.as_ref().is_none_or(|want| {
                        d.kb.as_ref()
                            .is_some_and(|kb| kb.status.eq_ignore_ascii_case(want))
                    })
                })
                .take(limit)
                .collect();

            json_tool_ok(&json!({
                "root": ov.root,
                "sync": ov.sync,
                "total_docs": ov.total_docs,
                "kb_count": ov.kb_count,
                "returned": docs.len(),
                "docs": docs,
            }))
        }
        "pocket_skill_status" => {
            let root = resolve_skill_root(callbacks);
            let ov = skill_kb::overview(&root)?;
            let learnings = skill_kb::list_learnings(&root)?;
            let local_only_notes = learnings.iter().filter(|l| l.local_only).count();
            let pending_public = learnings
                .iter()
                .filter(|l| !l.local_only && l.pr_url.is_none())
                .count();
            let check_upstream = args
                .get("check_upstream")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let upstream_check = if check_upstream {
                match callbacks.and_then(|c| c.sync_skill.as_ref()) {
                    Some(sync_fn) => Some(sync_fn(false, true)?),
                    None => Some(json!({
                        "available": false,
                        "reason": "sync_skill callback unavailable in offline core mode; run via `apdt mcp` or desktop app."
                    })),
                }
            } else {
                None
            };
            json_tool_ok(&json!({
                "root": ov.root,
                "sync": ov.sync,
                "total_docs": ov.total_docs,
                "kb_count": ov.kb_count,
                "status_counts": ov.status_counts,
                "queued_learnings": learnings.len(),
                "pending_public_learnings": pending_public,
                "local_only_notes": local_only_notes,
                "upstream_check": upstream_check,
            }))
        }
        "pocket_skill_sync" => {
            let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);
            let check_only = args
                .get("check_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let Some(sync_fn) = callbacks.and_then(|c| c.sync_skill.as_ref()) else {
                return Err(TauError::e(
                    ErrorCode::InstallRefused,
                    "Skill sync callback is unavailable in offline core mode; run via `apdt mcp` or desktop app.",
                ));
            };
            let res = sync_fn(force, check_only)?;
            json_tool_ok(&res)
        }
        "pocket_skill_search" => {
            let root = resolve_skill_root(callbacks);
            let query = req_str(args, "query")?;
            let status = opt_str(args, "status");
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|n| usize::try_from(n).unwrap_or(15))
                .unwrap_or(15);
            let hits = skill_kb::search(&root, query, status, limit)?;
            json_tool_ok(&json!({
                "count": hits.len(),
                "hits": hits,
            }))
        }
        "pocket_skill_read" => {
            let root = resolve_skill_root(callbacks);
            let target = opt_str(args, "target")
                .or_else(|| opt_str(args, "path"))
                .ok_or_else(|| {
                    TauError::e(
                        ErrorCode::InvalidPathReference,
                        "missing required string 'target' (or alias 'path')",
                    )
                })?;
            let (path, content) = skill_kb::read_file(&root, target)?;
            json_tool_ok(&json!({ "path": path, "content": content }))
        }
        "pocket_skill_learn" => {
            let root = resolve_skill_root(callbacks);
            let draft = draft_from_args(args, false)?;
            if draft.kind == LearningKind::EvidenceUpdate
                && draft
                    .title_contains
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none()
            {
                return Err(TauError::e(
                    ErrorCode::InvalidPathReference,
                    "evidence_update requires 'title_contains' (a distinctive substring of the target KB title) to prevent updating the wrong KB entry.",
                ));
            }
            let validation = skill_kb::validate_learning(&root, &draft, &draft.private_patterns)?;
            if !validation.valid {
                return Err(TauError::e(
                    ErrorCode::InvalidPathReference,
                    format!(
                        "Learning validation failed: {}",
                        validation.errors.join("; ")
                    ),
                ));
            }
            let saved = skill_kb::save_learning(&root, draft)?;
            let (rel_path, preview_markdown) = skill_kb::preview_learning_markdown(&root, &saved)?;
            json_tool_ok(&json!({
                "draft": saved,
                "target_path": rel_path,
                "markdown_preview": preview_markdown,
                "validation": validation,
            }))
        }
        "pocket_skill_queue_list" => {
            let root = resolve_skill_root(callbacks);
            let filter = opt_str(args, "filter").unwrap_or("all");
            let include_preview = args
                .get("include_preview")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let all = skill_kb::list_learnings(&root)?;
            let mut items = Vec::new();
            for d in all {
                let keep = match filter {
                    "public" => !d.local_only && d.pr_url.is_none(),
                    "local_only" => d.local_only,
                    "submitted" => d.pr_url.is_some(),
                    _ => true,
                };
                if !keep {
                    continue;
                }
                let validation = skill_kb::validate_learning(&root, &d, &[]).ok();
                let preview = if include_preview {
                    skill_kb::preview_learning_markdown(&root, &d).ok().map(
                        |(path, markdown)| json!({ "target_path": path, "markdown": markdown }),
                    )
                } else {
                    None
                };
                items.push(json!({
                    "draft": d,
                    "validation": validation,
                    "preview": preview,
                }));
            }
            json_tool_ok(&json!({
                "count": items.len(),
                "items": items,
            }))
        }
        "pocket_skill_validate" => {
            let root = resolve_skill_root(callbacks);
            let private_patterns = str_vec(args, "private_patterns");
            let draft = if let Some(id) = opt_str(args, "id") {
                skill_kb::load_learning(&root, id)?
            } else {
                draft_from_args(args, true)?
            };
            let validation = skill_kb::validate_learning(&root, &draft, &private_patterns)?;
            json_tool_ok(&validation)
        }
        "pocket_skill_queue_remove" => {
            let confirm = args
                .get("confirm")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !confirm {
                return Err(TauError::e(
                    ErrorCode::InstallRefused,
                    "Refused: pass confirm=true to delete a queued learning draft.",
                ));
            }
            let root = resolve_skill_root(callbacks);
            let id = req_str(args, "id")?;
            let loaded = skill_kb::load_learning(&root, id)?;
            skill_kb::delete_learning(&root, &loaded.id)?;
            json_tool_ok(&json!({
                "removed": true,
                "id": loaded.id,
            }))
        }
        "pocket_skill_submit_pr" => {
            let confirm = args
                .get("confirm")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !confirm {
                return Err(TauError::e(
                    ErrorCode::InstallRefused,
                    "Refused: pass confirm=true after reviewing pocket_skill_queue_list / pocket_skill_validate to open a public GitHub Pull Request.",
                ));
            }
            let root = resolve_skill_root(callbacks);
            let id = req_str(args, "id")?;
            let draft = skill_kb::load_learning(&root, id)?;
            if draft.local_only {
                return Err(TauError::e(
                    ErrorCode::InstallRefused,
                    "Refused: draft is marked local_only and cannot be submitted as a public Pull Request.",
                ));
            }
            let validation = skill_kb::validate_learning(&root, &draft, &[])?;
            if !validation.valid {
                return Err(TauError::e(
                    ErrorCode::InvalidPathReference,
                    format!(
                        "Refused: draft failed validation ({}).",
                        validation.errors.join("; ")
                    ),
                ));
            }
            let Some(submit_pr_fn) = callbacks.and_then(|c| c.submit_skill_pr.as_ref()) else {
                return Err(TauError::e(
                    ErrorCode::InstallRefused,
                    "Skill PR submission callback is unavailable in offline core mode; run via `apdt mcp` or desktop app.",
                ));
            };
            let res = submit_pr_fn(&draft.id)?;
            json_tool_ok(&res)
        }
        other => Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("unknown MCP tool '{other}'"),
        )),
    }
}

/// Executes an MCP tool by name and returns its unwrapped JSON payload (`structuredContent`).
///
/// Shares the exact same validation, TCC guards, and host callbacks as `tools/call`
/// so CLI subcommands and `apdt call` stay in strict 1:1 parity with MCP.
pub fn invoke_tool_json(
    name: &str,
    args: &Value,
    callbacks: Option<&McpCallbacks>,
) -> Result<Value, TauError> {
    let envelope = call_tool_inner(name, args, callbacks)?;
    Ok(envelope
        .get("structuredContent")
        .cloned()
        .unwrap_or(envelope))
}

fn rpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn rpc_err(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into()
        }
    })
}

fn complete_reference(params: &Value, callbacks: Option<&McpCallbacks>) -> Result<Value, TauError> {
    let ref_obj = params
        .get("ref")
        .and_then(Value::as_object)
        .ok_or_else(|| TauError::e(ErrorCode::InvalidPathReference, "missing params.ref object"))?;
    let ref_type = ref_obj
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let arg = params
        .get("argument")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            TauError::e(
                ErrorCode::InvalidPathReference,
                "missing params.argument object",
            )
        })?;
    let arg_name = arg.get("name").and_then(Value::as_str).unwrap_or_default();
    let prefix = arg
        .get("value")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();

    let root = resolve_skill_root(callbacks);
    let mut candidates: Vec<String> = match ref_type {
        "ref/resource" => {
            let uri = ref_obj
                .get("uri")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let docs = skill_kb::overview(&root)
                .map(|ov| ov.docs)
                .unwrap_or_default();
            if uri.contains("/kb/{id}") || arg_name == "id" {
                docs.into_iter()
                    .filter_map(|d| d.kb.map(|k| k.id))
                    .collect()
            } else {
                docs.into_iter().map(|d| d.path).collect()
            }
        }
        "ref/prompt" => {
            let prompt_name = ref_obj
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match (prompt_name, arg_name) {
                ("learn-pocket-finding", "topic") => skill_kb::overview(&root)
                    .map(|ov| ov.docs)
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|d| d.kb.map(|k| k.id))
                    .collect(),
                ("build-and-lint-core", "version") => {
                    vec!["0.1.0".into(), "0.2.0".into(), "1.0.0".into()]
                }
                ("triage-quartus-timing", "target_fmax_mhz") => {
                    vec![
                        "50".into(),
                        "74.25".into(),
                        "96".into(),
                        "100".into(),
                        "133".into(),
                    ]
                }
                ("diagnose-pocket-card", "card_root") => device::discover_mounted_cards()
                    .into_iter()
                    .map(|c| c.path)
                    .collect(),
                _ => Vec::new(),
            }
        }
        _ => Vec::new(),
    };

    candidates.retain(|v| v.to_ascii_lowercase().starts_with(&prefix));
    candidates.sort();
    candidates.dedup();
    let total = candidates.len();
    let has_more = total > 100;
    candidates.truncate(100);
    Ok(json!({
        "completion": {
            "values": candidates,
            "total": total,
            "hasMore": has_more
        }
    }))
}

const SERVER_INSTRUCTIONS: &str = "Analogue Pocket Dev Tools exposes openFPGA core building, package editing/linting, Quartus timing analysis, verified SD card installation, and the analogue-pocket-dev knowledge base. Call pocket_lint_package before packaging/installing, review pocket_card_install_plan and pass confirm=true + confirmation_token for SD card writes, and check pocket_skill_search before writing /learn entries.";

/// Dispatches one parsed JSON-RPC 2.0 MCP message (`None` for notifications or responses).
pub fn handle_message(msg: &Value, callbacks: Option<&McpCallbacks>) -> Option<Value> {
    handle_message_with_protocol(msg, callbacks, None)
}

/// Dispatches one parsed JSON-RPC 2.0 MCP message under an optional negotiated `protocolVersion`.
pub fn handle_message_with_protocol(
    msg: &Value,
    callbacks: Option<&McpCallbacks>,
    protocol: Option<&str>,
) -> Option<Value> {
    let Some(obj) = msg.as_object() else {
        return Some(rpc_err(
            Value::Null,
            -32600,
            "Invalid Request: expected JSON-RPC object",
        ));
    };
    let id_raw = obj.get("id").cloned();
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(rpc_err(
            id_raw.unwrap_or(Value::Null),
            -32600,
            "Invalid Request: jsonrpc must be '2.0'",
        ));
    }
    let Some(method_val) = obj.get("method") else {
        if obj.contains_key("result") || obj.contains_key("error") {
            return None;
        }
        return Some(rpc_err(
            id_raw.unwrap_or(Value::Null),
            -32600,
            "Invalid Request: missing method",
        ));
    };
    let Some(method) = method_val.as_str().map(str::trim).filter(|m| !m.is_empty()) else {
        return Some(rpc_err(
            id_raw.unwrap_or(Value::Null),
            -32600,
            "Invalid Request: method must be a non-empty string",
        ));
    };

    // Notifications (no `id`) must never emit a response frame.
    let req_id = id_raw.filter(|v| !v.is_null())?;
    let params = obj.get("params").cloned().unwrap_or(Value::Null);

    let resp = match method {
        "initialize" => {
            let negotiated = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| SUPPORTED_PROTOCOL_VERSIONS.contains(v))
                .unwrap_or(PROTOCOL_VERSION);
            rpc_ok(
                req_id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "subscribe": false, "listChanged": false },
                        "prompts": { "listChanged": false },
                        "completions": {}
                    },
                    "serverInfo": {
                        "name": SERVER_NAME,
                        "title": "Analogue Pocket Dev Tools",
                        "version": SERVER_VERSION
                    },
                    "instructions": SERVER_INSTRUCTIONS
                }),
            )
        }
        "ping" => rpc_ok(req_id, json!({})),
        "tools/list" => rpc_ok(req_id, json!({ "tools": list_tools() })),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !list_tools()
                .iter()
                .any(|t| t.get("name").and_then(Value::as_str) == Some(name))
            {
                return Some(rpc_err(
                    req_id,
                    -32602,
                    format!("Unknown MCP tool '{name}'"),
                ));
            }
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| Value::Object(Map::new()));
            let mut result = match call_tool_inner(name, &args, callbacks) {
                Ok(v) => v,
                Err(e) => json_tool_err(e.to_string()),
            };
            if protocol == Some("2024-11-05")
                && let Some(robj) = result.as_object_mut()
            {
                robj.remove("structuredContent");
            }
            rpc_ok(req_id, result)
        }
        "resources/list" => rpc_ok(req_id, json!({ "resources": list_resources() })),
        "resources/templates/list" => rpc_ok(
            req_id,
            json!({ "resourceTemplates": list_resource_templates() }),
        ),
        "resources/read" => {
            let uri = params
                .get("uri")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match read_resource_at(uri, callbacks) {
                Ok(v) => rpc_ok(req_id, v),
                Err(e)
                    if matches!(
                        e.code,
                        ErrorCode::NotFound | ErrorCode::InvalidPathReference
                    ) =>
                {
                    rpc_err(req_id, -32002, e.to_string())
                }
                Err(e) => rpc_err(req_id, -32602, e.to_string()),
            }
        }
        "prompts/list" => rpc_ok(req_id, json!({ "prompts": list_prompts() })),
        "prompts/get" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| Value::Object(Map::new()));
            match get_prompt(name, &args) {
                Ok(v) => rpc_ok(req_id, v),
                Err(e) => rpc_err(req_id, -32602, e.to_string()),
            }
        }
        "completion/complete" => match complete_reference(&params, callbacks) {
            Ok(v) => rpc_ok(req_id, v),
            Err(e) => rpc_err(req_id, -32602, e.to_string()),
        },
        other => rpc_err(req_id, -32601, format!("Method not found: {other}")),
    };
    Some(resp)
}

fn dispatch_stdio_frame(
    val: &Value,
    callbacks: Option<&McpCallbacks>,
    protocol: &mut Option<String>,
) -> Option<Value> {
    match val {
        Value::Array(items) => {
            if items.is_empty() {
                return Some(rpc_err(
                    Value::Null,
                    -32600,
                    "Invalid Request: empty JSON-RPC batch",
                ));
            }
            let mut out = Vec::new();
            for item in items {
                if let Some(resp) =
                    handle_message_with_protocol(item, callbacks, protocol.as_deref())
                {
                    if item.get("method").and_then(Value::as_str) == Some("initialize")
                        && let Some(pv) = resp
                            .pointer("/result/protocolVersion")
                            .and_then(Value::as_str)
                    {
                        *protocol = Some(pv.to_string());
                    }
                    out.push(resp);
                }
            }
            if out.is_empty() {
                None
            } else {
                Some(Value::Array(out))
            }
        }
        single => {
            let resp = handle_message_with_protocol(single, callbacks, protocol.as_deref())?;
            if single.get("method").and_then(Value::as_str) == Some("initialize")
                && let Some(pv) = resp
                    .pointer("/result/protocolVersion")
                    .and_then(Value::as_str)
            {
                *protocol = Some(pv.to_string());
            }
            Some(resp)
        }
    }
}

fn extract_initialize_client_name(val: &Value) -> Option<String> {
    let pick = |item: &Value| -> Option<String> {
        if item.get("method").and_then(Value::as_str) != Some("initialize") {
            return None;
        }
        item.pointer("/params/clientInfo/name")
            .and_then(Value::as_str)
            .map(normalize_agent_name)
            .filter(|s| !s.is_empty())
    };
    match val {
        Value::Array(items) => items.iter().find_map(pick),
        single => pick(single),
    }
}

/// Runs the newline-delimited JSON-RPC 2.0 MCP server loop over `reader` and `writer`.
pub fn serve_stdio<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    callbacks: Option<&McpCallbacks>,
) -> io::Result<()> {
    let mut line = String::new();
    let mut protocol: Option<String> = None;
    let mut client_name: Option<String> = None;
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(trimmed) {
            Ok(msg) => {
                if let Some(cn) = extract_initialize_client_name(&msg) {
                    client_name = Some(cn);
                }
                with_caller_agent(client_name.as_deref(), || {
                    dispatch_stdio_frame(&msg, callbacks, &mut protocol)
                })
            }
            Err(e) => Some(rpc_err(Value::Null, -32700, format!("Parse error: {e}"))),
        };
        if let Some(frame) = reply {
            let json = serde_json::to_string(&frame)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            writer.write_all(json.as_bytes())?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
    }
    Ok(())
}
