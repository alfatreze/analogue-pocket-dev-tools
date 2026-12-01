//! Built-in Model Context Protocol (MCP) JSON-RPC 2.0 server over stdio.
//!
//! Exposes Analogue Pocket openFPGA core authoring, `.rbf` -> `.rbf_r` bitstream
//! reversal, package scaffolding & editing, linting, `.bin` image conversion,
//! card checks, diagnostics decoding, and openFPGA Library submission tools so AI
//! assistants and toolchains can build/edit Pocket cores without custom Python.

use crate::{
    ErrorCode, TauError, build_series, builder, builds, card_role, core_install, core_lint,
    core_package::Limits,
    diag, diagnostics,
    icon::Fit,
    image_convert::{self, ImageSlot},
    inspect_card, menu_symptoms, openfpga_submit,
    package_editor::{self, PackagePatch, ScaffoldSpec},
    taud,
};
use serde_json::{Map, Value, json};
use std::{
    env, fs,
    io::{self, BufRead, Write},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

pub const PROTOCOL_VERSION: &str = "2024-11-05";
pub const SERVER_NAME: &str = "analogue-pocket-dev-tools";
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

const LIBRARY_PLATFORMS_JSON: &str = include_str!("../data/library_platforms.json");

type SubmitCallback =
    Box<dyn Fn(&openfpga_submit::SubmissionDraft) -> Result<Value, TauError> + Send + Sync>;

/// Host callbacks injected by CLI/app binaries for operations requiring network access.
#[derive(Default)]
pub struct McpCallbacks {
    pub submit_openfpga_core: Option<SubmitCallback>,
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

fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn json_tool_ok<T: serde::Serialize>(data: &T) -> Result<Value, TauError> {
    let text = serde_json::to_string_pretty(data)
        .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?;
    Ok(json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": data,
        "isError": false
    }))
}

fn json_tool_err(msg: impl Into<String>) -> Value {
    json!({
        "content": [{ "type": "text", "text": msg.into() }],
        "isError": true
    })
}

fn tool_def(name: &str, description: &str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema
    })
}

fn template_source_schema() -> Value {
    json!({
        "type": "object",
        "description": "Source openFPGA package: Zip, Folder, or Card.",
        "required": ["kind"],
        "oneOf": [
            {
                "properties": { "kind": { "const": "zip" }, "path": { "type": "string" } },
                "required": ["kind", "path"]
            },
            {
                "properties": { "kind": { "const": "folder" }, "path": { "type": "string" } },
                "required": ["kind", "path"]
            },
            {
                "properties": { "kind": { "const": "card" }, "card": { "type": "string" }, "id": { "type": "string" } },
                "required": ["kind", "card", "id"]
            }
        ]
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
        ),
        tool_def(
            "pocket_plan_build",
            "Dry-run an Analogue Pocket core package build from a raw .rbf and template core, returning file manifest, hashes, and core_lint findings.",
            json!({
                "type": "object",
                "required": ["spec"],
                "properties": {
                    "spec": { "type": "object" },
                    "known_converted_sha256s": { "type": "array", "items": { "type": "string" } }
                }
            }),
        ),
        tool_def(
            "pocket_build_core",
            "Build a complete installable core .zip + .build.json record from a raw .rbf and template core; refuses if core_lint reports errors.",
            json!({
                "type": "object",
                "required": ["spec", "out_dir"],
                "properties": {
                    "spec": { "type": "object" },
                    "out_dir": { "type": "string" }
                }
            }),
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
        ),
        tool_def(
            "pocket_package_open",
            "Open an openFPGA package zip, unpacked directory, or installed SD-card core and inspect metadata, framework flags, platform info, data slots, and JSON files.",
            json!({
                "type": "object",
                "required": ["source"],
                "properties": {
                    "source": template_source_schema(),
                    "include_previews": { "type": "boolean", "description": "Include base64 PNG previews of icon.bin/platform banner (default false)." }
                }
            }),
        ),
        tool_def(
            "pocket_package_edit_save",
            "Apply partial edits (metadata, framework flags, platform JSON, info.txt, artwork paths, data/interact/video/audio/input JSON) onto an existing package and write a linted .zip.",
            json!({
                "type": "object",
                "required": ["source", "edits", "dest_zip"],
                "properties": {
                    "source": template_source_schema(),
                    "edits": { "type": "object", "description": "Partial PackagePatch fields to override." },
                    "dest_zip": { "type": "string" }
                }
            }),
        ),
        tool_def(
            "pocket_lint_package",
            "Run official Pocket pre-flight lint checks (JSON validity, limits, interact <=16 entries, bitstreams, FAT32 path safety) on a .zip or folder.",
            json!({
                "type": "object",
                "required": ["path"],
                "properties": { "path": { "type": "string" } }
            }),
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
        ),
        tool_def(
            "pocket_check_card",
            "Scan an Analogue Pocket SD card root, lint every installed core, and diagnose menu-visibility symptoms.",
            json!({
                "type": "object",
                "required": ["card_root"],
                "properties": { "card_root": { "type": "string" } }
            }),
        ),
        tool_def(
            "pocket_card_install_plan",
            "Dry-run installing a package .zip onto a card root, reporting exact file operations and preserved user assets.",
            json!({
                "type": "object",
                "required": ["zip_path", "card_root"],
                "properties": {
                    "zip_path": { "type": "string" },
                    "card_root": { "type": "string" }
                }
            }),
        ),
        tool_def(
            "pocket_card_role",
            "Read or set a card's .omega-role safeguard ('real' or 'test').",
            json!({
                "type": "object",
                "required": ["card_root"],
                "properties": {
                    "card_root": { "type": "string" },
                    "set_role": { "type": "string", "enum": ["real", "test"] }
                }
            }),
        ),
        tool_def(
            "pocket_decode_screenshot_report",
            "Decode a Tau Alpha TAUD1 QR or TPG pixel-grid check screenshot PNG.",
            json!({
                "type": "object",
                "required": ["png_path"],
                "properties": { "png_path": { "type": "string" } }
            }),
        ),
        tool_def(
            "pocket_read_persisted_settings",
            "Decode interact_persist.json as saved settings rows or a Tau Alpha check summary.",
            json!({
                "type": "object",
                "required": ["path"],
                "properties": {
                    "path": { "type": "string" },
                    "mode": { "type": "string", "enum": ["settings", "check_summary"] }
                }
            }),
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
        ),
    ]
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
    ]
}

pub fn read_resource(uri: &str) -> Result<Value, TauError> {
    let limits = Limits::default();
    let text = match uri {
        "apdt://specs/pocket-limits" => serde_json::to_string_pretty(&json!({
            "icon_bin": { "path": "Cores/<author>.<shortname>/icon.bin", "width": 36, "height": 36, "bytes": 2592, "format": "16bpp BE monochrome" },
            "platform_bin": { "path": "Platforms/_images/<platform_id>.bin", "width": 521, "height": 165, "bytes": 171930, "format": "16bpp BE monochrome" },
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
            "description": "Convert a raw Quartus .rbf bitstream, assemble an openFPGA package from a template, and verify lint/install readiness.",
            "arguments": [
                { "name": "rbf_path", "required": true },
                { "name": "template_path", "required": true },
                { "name": "shortname", "required": true },
                { "name": "version", "required": false }
            ]
        }),
        json!({
            "name": "prepare-openfpga-submission",
            "description": "Lint a core package zip, verify its metadata, and prepare an openfpga-library submission payload.",
            "arguments": [
                { "name": "package_path", "required": true },
                { "name": "repository", "required": true }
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
             2. Call `pocket_plan_build` with `rbf`: `{}`, template: `{}`, `shortname`: `{}`, `version`: `{}`.\n\
             3. Resolve any `lint` errors via `pocket_package_edit_save` or `pocket_convert_image`.\n\
             4. Call `pocket_build_core` to emit the final `.zip` and `.build.json`, then verify with `pocket_lint_package`.",
            get("rbf_path"),
            get("template_path"),
            get("shortname"),
            get("version"),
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

fn call_tool_inner(
    name: &str,
    args: &Value,
    callbacks: Option<&McpCallbacks>,
) -> Result<Value, TauError> {
    match name {
        "pocket_reverse_bitstream" => {
            let src = Path::new(req_str(args, "src_rbf")?);
            let dest = Path::new(req_str(args, "dest_rbf_r")?);
            let known: Vec<String> = args
                .get("known_converted_sha256s")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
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
            let known: Vec<String> = args
                .get("known_converted_sha256s")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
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
        "pocket_convert_image" => {
            let src = Path::new(req_str(args, "src")?);
            let dest = Path::new(req_str(args, "dest")?);
            let slot = parse_slot(opt_str(args, "slot").unwrap_or("icon"))?;
            let fit = parse_fit(opt_str(args, "fit"))?;
            let res = image_convert::convert_to_pocket_bin(src, dest, slot, fit)?;
            json_tool_ok(&res)
        }
        "pocket_decode_bin" => {
            let src = Path::new(req_str(args, "src_bin")?);
            let dest = Path::new(req_str(args, "dest_png")?);
            let res = image_convert::export_pocket_bin_to_png(src, dest)?;
            json_tool_ok(&res)
        }
        "pocket_check_card" => {
            let root = Path::new(req_str(args, "card_root")?);
            let card_info = inspect_card(root)?;
            let mut reports = Vec::with_capacity(card_info.cores.len());
            for c in &card_info.cores {
                let lint = core_lint::lint_card_core(root, &c.id)?;
                let symptoms = menu_symptoms::symptoms(root, &c.id);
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
                "core_count": reports.len(),
                "cores": reports,
            }))
        }
        "pocket_card_install_plan" => {
            let zip_path = Path::new(req_str(args, "zip_path")?);
            let root = Path::new(req_str(args, "card_root")?);
            let plan = core_install::plan_install(zip_path, root)?;
            json_tool_ok(&plan)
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
                    json_tool_ok(&s)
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
        other => Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("unknown MCP tool '{other}'"),
        )),
    }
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

/// Dispatches one parsed JSON-RPC 2.0 MCP message (`None` for notifications).
pub fn handle_message(msg: &Value, callbacks: Option<&McpCallbacks>) -> Option<Value> {
    let method = msg
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let id = msg.get("id").cloned();

    // Notifications (no `id`) must never emit a response frame.
    let req_id = id.filter(|v| !v.is_null())?;
    let params = msg.get("params").cloned().unwrap_or(Value::Null);

    let resp = match method {
        "initialize" => rpc_ok(
            req_id,
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "subscribe": false, "listChanged": false },
                    "prompts": { "listChanged": false }
                },
                "serverInfo": {
                    "name": SERVER_NAME,
                    "version": SERVER_VERSION
                }
            }),
        ),
        "ping" => rpc_ok(req_id, json!({})),
        "tools/list" => rpc_ok(req_id, json!({ "tools": list_tools() })),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| Value::Object(Map::new()));
            let result = match call_tool_inner(name, &args, callbacks) {
                Ok(v) => v,
                Err(e) => json_tool_err(e.to_string()),
            };
            rpc_ok(req_id, result)
        }
        "resources/list" => rpc_ok(req_id, json!({ "resources": list_resources() })),
        "resources/read" => {
            let uri = params
                .get("uri")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match read_resource(uri) {
                Ok(v) => rpc_ok(req_id, v),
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
        other => rpc_err(req_id, -32601, format!("Method not found: {other}")),
    };
    Some(resp)
}

/// Runs the newline-delimited JSON-RPC 2.0 MCP server loop over `reader` and `writer`.
pub fn serve_stdio<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    callbacks: Option<&McpCallbacks>,
) -> io::Result<()> {
    let mut line = String::new();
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
            Ok(msg) => handle_message(&msg, callbacks),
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
