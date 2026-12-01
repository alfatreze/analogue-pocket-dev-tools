//! Full Analogue Pocket core package editor: opens any package `.zip`, unpacked
//! folder, or core installed on an SD card; exposes every metadata field, framework
//! capability flag, platform descriptor, `info.txt`, artwork (`icon.bin` / platform banner),
//! and advanced JSON configs (`data.json`, `interact.json`, `video.json`, `audio.json`,
//! `input.json`) for manual editing, live preview, linting, and clean `.zip` export.

use crate::{
    ErrorCode, TauError,
    builder::{PlatformEdit, TemplateSource},
    core_files,
    core_lint::{self, LintReport},
    core_pack,
    core_package::Limits,
    corehub, icon,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::Path,
};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct FrameworkMeta {
    pub target_product: String,
    pub version_required: String,
    pub sleep_supported: bool,
    pub dock_supported: bool,
    pub dock_analog_output: bool,
    pub link_port: bool,
    pub cartridge_adapter: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct CoreBitstreamEntry {
    pub name: String,
    pub id: u64,
    pub filename: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct DataSlotSummary {
    pub name: String,
    pub filename: String,
    pub extensions: Vec<String>,
    pub required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct PackageDocument {
    pub source_core_id: String,
    pub author: String,
    pub shortname: String,
    pub description: String,
    pub url: String,
    pub version: String,
    pub date_release: String,
    pub platform_ids: Vec<String>,
    pub framework: FrameworkMeta,
    pub cores: Vec<CoreBitstreamEntry>,
    pub platform: PlatformEdit,
    pub info_txt: String,
    pub icon_preview_data_url: Option<String>,
    pub banner_preview_data_url: Option<String>,
    pub new_icon_path: Option<String>,
    pub new_icon_fit: icon::Fit,
    pub new_banner_path: Option<String>,
    pub new_banner_fit: icon::Fit,
    pub data_json: Option<String>,
    pub interact_json: Option<String>,
    pub video_json: Option<String>,
    pub audio_json: Option<String>,
    pub input_json: Option<String>,
    pub assets_summary: Vec<DataSlotSummary>,
    pub files: Vec<(String, u64)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PackageSaveResult {
    pub zip: String,
    pub core_id: String,
    pub bytes: u64,
    pub sha256: String,
    pub lint: LintReport,
}

fn data_url(png: &[u8]) -> String {
    format!("data:image/png;base64,{}", STANDARD.encode(png))
}

fn err_bad(msg: impl Into<String>) -> TauError {
    TauError::e(ErrorCode::InstallRefused, msg)
}

fn collect_all_files(
    source: &TemplateSource,
) -> Result<(String, BTreeMap<String, Vec<u8>>), TauError> {
    let mut map = BTreeMap::new();
    match source {
        TemplateSource::Zip { path } => {
            let p = Path::new(path);
            let core_id = core_pack::zip_core_id(p)?;
            let mut archive =
                zip::ZipArchive::new(fs::File::open(p)?).map_err(|e| err_bad(e.to_string()))?;
            for i in 0..archive.len() {
                let mut e = archive.by_index(i).map_err(|e| err_bad(e.to_string()))?;
                if !e.is_file() {
                    continue;
                }
                let mut buf = Vec::new();
                e.read_to_end(&mut buf)?;
                map.insert(e.name().to_string(), buf);
            }
            Ok((core_id, map))
        }
        TemplateSource::Folder { path } => {
            let tmp = std::env::temp_dir().join(format!("apdt-open-{}", std::process::id()));
            fs::create_dir_all(&tmp)?;
            let packed = core_pack::pack_folder(Path::new(path), &tmp, Limits::default())?;
            let res = collect_all_files(&TemplateSource::Zip {
                path: packed.zip.to_string_lossy().into_owned(),
            });
            let _ = fs::remove_file(&packed.zip);
            res
        }
        TemplateSource::Card { card, id } => {
            let card_path = Path::new(card);
            let dir = corehub::core_dir(card_path, id)?;
            for (rel, abs) in core_files::walk(&dir) {
                map.insert(format!("Cores/{id}/{rel}"), fs::read(abs)?);
            }
            let pids = map
                .get(&format!("Cores/{id}/core.json"))
                .and_then(|b| serde_json::from_slice::<Value>(b).ok())
                .map(|v| crate::cardlayout::platform_ids(&v))
                .unwrap_or_default();
            for pid in pids {
                for rel in [
                    format!("Platforms/{pid}.json"),
                    format!("Platforms/_images/{pid}.bin"),
                ] {
                    let abs = card_path.join(&rel);
                    if abs.is_file() {
                        map.insert(rel, fs::read(abs)?);
                    }
                }
            }
            Ok((id.clone(), map))
        }
    }
}

fn parse_data_slots(raw: &str) -> Vec<DataSlotSummary> {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    v.pointer("/data/data_slots")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|s| DataSlotSummary {
                    name: s
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    filename: s
                        .get("filename")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    extensions: s
                        .get("extensions")
                        .and_then(Value::as_array)
                        .map(|xs| {
                            xs.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default(),
                    required: s.get("required").and_then(Value::as_bool).unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Loads every core manifest, framework field, platform JSON, artwork bitmap, and
/// auxiliary JSON file from a `.zip`, unpacked folder, or installed SD-card core.
pub fn open_package(source: &TemplateSource) -> Result<PackageDocument, TauError> {
    let (core_id, map) = collect_all_files(source)?;
    let prefix = format!("Cores/{core_id}/");
    let core_bytes = map
        .get(&format!("{prefix}core.json"))
        .ok_or_else(|| err_bad("Package is missing core.json"))?;
    let core_val: Value = serde_json::from_slice(core_bytes)
        .map_err(|e| TauError::e(ErrorCode::Json, format!("Invalid core.json: {e}")))?;

    let meta = core_val.pointer("/core/metadata");
    let fw = core_val.pointer("/core/framework");

    let str_at = |root: Option<&Value>, key: &str| -> String {
        root.and_then(|v| v.get(key))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };

    let platform_ids = crate::cardlayout::platform_ids(&core_val);
    let primary_platform = platform_ids.first().cloned().unwrap_or_default();

    let cores = core_val
        .pointer("/core/cores")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|c| CoreBitstreamEntry {
                    name: c
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("default")
                        .to_string(),
                    id: c.get("id").and_then(Value::as_u64).unwrap_or(0),
                    filename: c
                        .get("filename")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                })
                .collect()
        })
        .unwrap_or_default();

    let platform = map
        .get(&format!("Platforms/{primary_platform}.json"))
        .and_then(|b| serde_json::from_slice::<Value>(b).ok())
        .and_then(|v| v.get("platform").cloned())
        .map(|p| PlatformEdit {
            id: primary_platform.clone(),
            name: p
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            category: p
                .get("category")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            manufacturer: p
                .get("manufacturer")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            year: p
                .get("year")
                .and_then(Value::as_u64)
                .and_then(|y| u32::try_from(y).ok()),
        })
        .unwrap_or_else(|| PlatformEdit {
            id: primary_platform.clone(),
            ..Default::default()
        });

    let icon_preview_data_url = map
        .get(&format!("{prefix}icon.bin"))
        .and_then(|b| icon::decode_icon_bin(b).ok())
        .map(|png| data_url(&png));
    let banner_preview_data_url = (!primary_platform.is_empty())
        .then(|| {
            map.get(&format!("Platforms/_images/{primary_platform}.bin"))
                .and_then(|b| icon::decode_platform_image(b).ok())
                .map(|png| data_url(&png))
        })
        .flatten();

    let read_opt = |name: &str| -> Option<String> {
        map.get(&format!("{prefix}{name}"))
            .map(|b| String::from_utf8_lossy(b).into_owned())
    };
    let data_json = read_opt("data.json");
    let assets_summary = data_json
        .as_deref()
        .map(parse_data_slots)
        .unwrap_or_default();

    Ok(PackageDocument {
        source_core_id: core_id,
        author: str_at(meta, "author"),
        shortname: str_at(meta, "shortname"),
        description: str_at(meta, "description"),
        url: str_at(meta, "url"),
        version: str_at(meta, "version"),
        date_release: str_at(meta, "date_release"),
        platform_ids,
        framework: FrameworkMeta {
            target_product: fw
                .and_then(|v| v.get("target_product"))
                .and_then(Value::as_str)
                .unwrap_or("Analogue Pocket")
                .to_string(),
            version_required: fw
                .and_then(|v| v.get("version_required"))
                .and_then(Value::as_str)
                .unwrap_or("1.1")
                .to_string(),
            sleep_supported: fw
                .and_then(|v| v.get("sleep_supported"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            dock_supported: fw
                .and_then(|v| v.pointer("/dock/supported"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            dock_analog_output: fw
                .and_then(|v| v.pointer("/dock/analog_output"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            link_port: fw
                .and_then(|v| v.pointer("/hardware/link_port"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            cartridge_adapter: fw
                .and_then(|v| v.pointer("/hardware/cartridge_adapter"))
                .and_then(Value::as_i64)
                .unwrap_or(-1),
        },
        cores,
        platform,
        info_txt: read_opt("info.txt").unwrap_or_default(),
        icon_preview_data_url,
        banner_preview_data_url,
        new_icon_path: None,
        new_icon_fit: icon::Fit::Contain,
        new_banner_path: None,
        new_banner_fit: icon::Fit::Contain,
        data_json,
        interact_json: read_opt("interact.json"),
        video_json: read_opt("video.json"),
        audio_json: read_opt("audio.json"),
        input_json: read_opt("input.json"),
        assets_summary,
        files: map
            .iter()
            .map(|(k, v)| (k.clone(), v.len() as u64))
            .collect(),
    })
}

fn validate_json_text(label: &str, text: &str) -> Result<Vec<u8>, TauError> {
    let val: Value = serde_json::from_str(text)
        .map_err(|e| TauError::e(ErrorCode::Json, format!("{label} is invalid JSON: {e}")))?;
    serde_json::to_vec_pretty(&val).map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))
}

/// Applies manual edits cleanly onto the opened package, updates `core.json` /
/// `Platforms/<id>.json` / `info.txt` / artwork / optional JSON files, writes a
/// clean `.zip` atomically to `dest_zip`, and runs the core pre-flight linter.
pub fn save_package_zip(
    source: &TemplateSource,
    edits: &PackageDocument,
    dest_zip: &Path,
) -> Result<PackageSaveResult, TauError> {
    let author = edits.author.trim();
    let shortname = edits.shortname.trim();
    if author.is_empty() || shortname.is_empty() {
        return Err(err_bad("Author and shortname are both required."));
    }
    let new_core_id = format!("{author}.{shortname}");
    let (old_core_id, orig_map) = collect_all_files(source)?;
    let old_prefix = format!("Cores/{old_core_id}/");
    let new_prefix = format!("Cores/{new_core_id}/");

    let mut out_map: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (k, v) in orig_map {
        let mapped_key = if let Some(rest) = k.strip_prefix(&old_prefix) {
            format!("{new_prefix}{rest}")
        } else {
            k
        };
        out_map.insert(mapped_key, v);
    }

    // Rewrite core.json preserving any unknown top-level or framework fields.
    let core_bytes = out_map
        .get(&format!("{new_prefix}core.json"))
        .ok_or_else(|| err_bad("Package is missing core.json"))?;
    let mut core_val: Value = serde_json::from_slice(core_bytes)
        .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?;

    let root_obj = core_val
        .get_mut("core")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| err_bad("core.json missing root 'core' object"))?;

    let meta_obj = root_obj
        .entry("metadata")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| err_bad("core.json metadata is not an object"))?;
    meta_obj.insert("author".into(), json!(author));
    meta_obj.insert("shortname".into(), json!(shortname));
    meta_obj.insert("description".into(), json!(edits.description.trim()));
    meta_obj.insert("url".into(), json!(edits.url.trim()));
    meta_obj.insert("version".into(), json!(edits.version.trim()));
    meta_obj.insert("date_release".into(), json!(edits.date_release.trim()));
    meta_obj.insert("platform_ids".into(), json!(edits.platform_ids));

    let fw_obj = root_obj
        .entry("framework")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| err_bad("core.json framework is not an object"))?;
    fw_obj.insert(
        "target_product".into(),
        json!(edits.framework.target_product),
    );
    fw_obj.insert(
        "version_required".into(),
        json!(edits.framework.version_required.trim()),
    );
    fw_obj.insert(
        "sleep_supported".into(),
        json!(edits.framework.sleep_supported),
    );
    fw_obj.insert(
        "dock".into(),
        json!({
            "supported": edits.framework.dock_supported,
            "analog_output": edits.framework.dock_analog_output,
        }),
    );
    fw_obj.insert(
        "hardware".into(),
        json!({
            "link_port": edits.framework.link_port,
            "cartridge_adapter": edits.framework.cartridge_adapter,
        }),
    );

    if !edits.cores.is_empty() {
        let arr: Vec<Value> = edits
            .cores
            .iter()
            .map(|c| json!({ "name": c.name, "id": c.id, "filename": c.filename }))
            .collect();
        root_obj.insert("cores".into(), Value::Array(arr));
    }

    let core_json_out = serde_json::to_vec_pretty(&core_val)
        .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?;
    out_map.insert(format!("{new_prefix}core.json"), core_json_out);

    // info.txt
    if !edits.info_txt.trim().is_empty() {
        out_map.insert(
            format!("{new_prefix}info.txt"),
            edits.info_txt.as_bytes().to_vec(),
        );
    } else {
        out_map.remove(&format!("{new_prefix}info.txt"));
    }

    // Auxiliary core JSON files
    for (filename, content) in [
        ("data.json", &edits.data_json),
        ("interact.json", &edits.interact_json),
        ("video.json", &edits.video_json),
        ("audio.json", &edits.audio_json),
        ("input.json", &edits.input_json),
    ] {
        if let Some(txt) = content {
            let pretty = validate_json_text(filename, txt)?;
            out_map.insert(format!("{new_prefix}{filename}"), pretty);
        }
    }

    // Platform JSON
    let pid = if !edits.platform.id.trim().is_empty() {
        edits.platform.id.trim().to_string()
    } else {
        edits.platform_ids.first().cloned().unwrap_or_default()
    };
    if !pid.is_empty() {
        let mut p_obj = Map::new();
        p_obj.insert("category".into(), json!(edits.platform.category.trim()));
        p_obj.insert("name".into(), json!(edits.platform.name.trim()));
        if !edits.platform.manufacturer.trim().is_empty() {
            p_obj.insert(
                "manufacturer".into(),
                json!(edits.platform.manufacturer.trim()),
            );
        }
        if let Some(year) = edits.platform.year {
            p_obj.insert("year".into(), json!(year));
        }
        let p_doc = serde_json::to_vec_pretty(&json!({ "platform": p_obj }))
            .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?;
        out_map.insert(format!("Platforms/{pid}.json"), p_doc);
    }

    // Optional icon.bin replacement
    if let Some(icon_src) = edits
        .new_icon_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let raw = fs::read(icon_src)?;
        let bin = icon::encode_icon_from_image(&raw, edits.new_icon_fit)?;
        out_map.insert(format!("{new_prefix}icon.bin"), bin);
    }

    // Optional platform banner replacement
    if !pid.is_empty()
        && let Some(banner_src) = edits
            .new_banner_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        let raw = fs::read(banner_src)?;
        let bin = icon::encode_platform_image(&raw, edits.new_banner_fit)?;
        out_map.insert(format!("Platforms/_images/{pid}.bin"), bin);
    }

    if let Some(parent) = dest_zip.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = dest_zip.with_extension("zip.part");
    {
        let file = fs::File::create(&tmp)?;
        let mut zw = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (rel, bytes) in &out_map {
            zw.start_file(rel, opts)
                .map_err(|e| err_bad(format!("zip error: {e}")))?;
            zw.write_all(bytes)?;
        }
        zw.finish()
            .map_err(|e| err_bad(format!("zip finish: {e}")))?;
    }
    fs::rename(&tmp, dest_zip)?;

    let zip_bytes = fs::read(dest_zip)?;
    let mut hasher = Sha256::new();
    hasher.update(&zip_bytes);
    let sha256 = format!("{:x}", hasher.finalize());
    let lint = core_lint::lint_zip(dest_zip)?;

    Ok(PackageSaveResult {
        zip: dest_zip.to_string_lossy().into_owned(),
        core_id: new_core_id,
        bytes: zip_bytes.len() as u64,
        sha256,
        lint,
    })
}
