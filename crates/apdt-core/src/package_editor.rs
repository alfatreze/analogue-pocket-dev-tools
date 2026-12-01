//! Full Analogue Pocket core package editor: opens any package `.zip`, unpacked
//! folder, or core installed on an SD card; exposes every metadata field, framework
//! capability flag, platform descriptor, `info.txt`, artwork (`icon.bin` / platform banner),
//! and advanced JSON configs (`data.json`, `interact.json`, `video.json`, `audio.json`,
//! `input.json`) for manual editing, live preview, linting, and clean `.zip` export.

use crate::{
    ErrorCode, TauError,
    builder::{self, PlatformEdit, TemplateSource},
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
pub struct PreviousCoreRef {
    pub author: String,
    pub shortname: String,
    pub platform_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct UpdatersMeta {
    pub license_filename: String,
    pub previous: Vec<PreviousCoreRef>,
    pub plugins: Vec<String>,
    pub declare_ai: Vec<String>,
}

impl UpdatersMeta {
    pub fn is_empty(&self) -> bool {
        self.license_filename.trim().is_empty()
            && self.previous.iter().all(|p| {
                p.author.trim().is_empty()
                    && p.shortname.trim().is_empty()
                    && p.platform_id.trim().is_empty()
            })
            && self.plugins.iter().all(|s| s.trim().is_empty())
            && self.declare_ai.iter().all(|s| s.trim().is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct EcosystemSignals {
    pub has_updaters_json: bool,
    pub has_instance_packager: bool,
    pub has_data_slot_md5: bool,
    pub has_alternate_filenames: bool,
    pub has_jotego_analogizer: bool,
    pub has_standard_analogizer: bool,
    pub has_display_modes: bool,
    pub has_alternatives_folder: bool,
    pub has_tau_compat: bool,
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
    pub variants_json: Option<String>,
    pub updaters: UpdatersMeta,
    pub instance_packager_json: Option<String>,
    pub ecosystem: EcosystemSignals,
    pub assets_summary: Vec<DataSlotSummary>,
    pub files: Vec<(String, u64)>,
    pub new_rbf_path: Option<String>,
    pub extra_files: Vec<builder::ExtraFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PackageSaveResult {
    pub zip: String,
    pub core_id: String,
    pub bytes: u64,
    pub sha256: String,
    pub lint: LintReport,
    #[cfg_attr(feature = "serde", serde(default))]
    pub raw_bitstream_sha256: Option<String>,
    #[cfg_attr(feature = "serde", serde(default))]
    pub converted_bitstream_sha256: Option<String>,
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
            let limits = Limits::default();
            let meta = fs::metadata(p)?;
            if meta.len() > limits.max_zip_bytes {
                return Err(err_bad(format!(
                    "Zip exceeds {} MiB limit ({} bytes).",
                    limits.max_zip_bytes >> 20,
                    meta.len()
                )));
            }
            let core_id = core_pack::zip_core_id(p)?;
            let mut archive =
                zip::ZipArchive::new(fs::File::open(p)?).map_err(|e| err_bad(e.to_string()))?;
            if archive.len() > limits.max_entries {
                return Err(err_bad(format!(
                    "Zip contains too many entries ({} > {}).",
                    archive.len(),
                    limits.max_entries
                )));
            }
            let mut total_uncompressed: u64 = 0;
            for i in 0..archive.len() {
                let mut e = archive.by_index(i).map_err(|e| err_bad(e.to_string()))?;
                if !e.is_file() {
                    continue;
                }
                let compressed = e.compressed_size();
                let claimed = e.size();
                if claimed > limits.max_total_bytes
                    || total_uncompressed.saturating_add(claimed) > limits.max_total_bytes
                {
                    return Err(err_bad(format!(
                        "Zip uncompressed payload exceeds {} MiB limit.",
                        limits.max_total_bytes >> 20
                    )));
                }
                if compressed > 0 && claimed / compressed > limits.max_ratio {
                    return Err(err_bad(format!(
                        "Zip entry '{}' exceeds maximum compression ratio ({}:1).",
                        e.name(),
                        limits.max_ratio
                    )));
                }
                let cap = limits.max_total_bytes - total_uncompressed;
                let mut buf = Vec::new();
                e.by_ref().take(cap + 1).read_to_end(&mut buf)?;
                if (buf.len() as u64) > cap {
                    return Err(err_bad(format!(
                        "Zip uncompressed payload exceeds {} MiB limit.",
                        limits.max_total_bytes >> 20
                    )));
                }
                total_uncompressed += buf.len() as u64;
                map.insert(e.name().to_string(), buf);
            }
            Ok((core_id, map))
        }
        TemplateSource::Folder { path } => {
            static OPEN_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let seq = OPEN_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tmp = std::env::temp_dir().join(format!("apdt-open-{}-{seq}", std::process::id()));
            fs::create_dir_all(&tmp)?;
            let res = core_pack::pack_folder(Path::new(path), &tmp, Limits::default()).and_then(
                |packed| {
                    collect_all_files(&TemplateSource::Zip {
                        path: packed.zip.to_string_lossy().into_owned(),
                    })
                },
            );
            let _ = fs::remove_dir_all(&tmp);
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

fn parse_updaters(raw: Option<&[u8]>) -> UpdatersMeta {
    let Some(bytes) = raw else {
        return UpdatersMeta::default();
    };
    let Ok(v) = serde_json::from_slice::<Value>(bytes) else {
        return UpdatersMeta::default();
    };
    let str_vec = |key: &str| -> Vec<String> {
        v.get(key)
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let previous = v
        .get("previous")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|p| PreviousCoreRef {
                    author: p
                        .get("author")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string(),
                    shortname: p
                        .get("shortname")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string(),
                    platform_id: p
                        .get("platform_id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string(),
                })
                .filter(|p| {
                    !p.author.is_empty() || !p.shortname.is_empty() || !p.platform_id.is_empty()
                })
                .collect()
        })
        .unwrap_or_default();

    UpdatersMeta {
        license_filename: v
            .pointer("/license/filename")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
        previous,
        plugins: str_vec("plugins"),
        declare_ai: str_vec("declare_ai"),
    }
}

fn detect_ecosystem(
    map: &BTreeMap<String, Vec<u8>>,
    core_prefix: &str,
    data_json: Option<&str>,
    video_json: Option<&str>,
) -> EcosystemSignals {
    let mut sig = EcosystemSignals {
        has_updaters_json: map.contains_key(&format!("{core_prefix}updaters.json")),
        has_instance_packager: map.contains_key(&format!("{core_prefix}instance-packager.json")),
        ..EcosystemSignals::default()
    };

    if let Some(dj) = data_json.and_then(|s| serde_json::from_str::<Value>(s).ok())
        && let Some(slots) = dj.pointer("/data/data_slots").and_then(Value::as_array)
    {
        for slot in slots {
            if slot
                .get("md5")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
            {
                sig.has_data_slot_md5 = true;
            }
            if slot
                .get("alternate_filenames")
                .and_then(Value::as_array)
                .is_some_and(|arr| !arr.is_empty())
            {
                sig.has_alternate_filenames = true;
            }
            if let Some(fname) = slot.get("filename").and_then(Value::as_str) {
                let base = fname
                    .trim()
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if base == "crtcfg.bin" {
                    sig.has_jotego_analogizer = true;
                } else if base == "analogizer.bin" {
                    sig.has_standard_analogizer = true;
                }
            }
        }
    }

    if let Some(vj) = video_json.and_then(|s| serde_json::from_str::<Value>(s).ok())
        && vj
            .pointer("/video/display_modes")
            .and_then(Value::as_array)
            .is_some_and(|arr| !arr.is_empty())
    {
        sig.has_display_modes = true;
    }

    for k in map.keys() {
        let lower = k.to_ascii_lowercase();
        if lower.contains("/_alternatives/") || lower.starts_with("_alternatives/") {
            sig.has_alternatives_folder = true;
        }
        if lower == "tau-compat.json" || lower.ends_with("/tau-compat.json") {
            sig.has_tau_compat = true;
        }
    }

    sig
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
    let video_json = read_opt("video.json");
    let updaters = parse_updaters(
        map.get(&format!("{prefix}updaters.json"))
            .map(Vec::as_slice),
    );
    let ecosystem = detect_ecosystem(&map, &prefix, data_json.as_deref(), video_json.as_deref());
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
        video_json,
        audio_json: read_opt("audio.json"),
        input_json: read_opt("input.json"),
        variants_json: read_opt("variants.json"),
        updaters,
        instance_packager_json: read_opt("instance-packager.json"),
        ecosystem,
        assets_summary,
        files: map
            .iter()
            .map(|(k, v)| (k.clone(), v.len() as u64))
            .collect(),
        new_rbf_path: None,
        extra_files: Vec::new(),
    })
}

fn validate_json_text(label: &str, text: &str) -> Result<Vec<u8>, TauError> {
    let val: Value = serde_json::from_str(text)
        .map_err(|e| TauError::e(ErrorCode::Json, format!("{label} is invalid JSON: {e}")))?;
    serde_json::to_vec_pretty(&val).map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))
}

fn resolve_extra_dest(raw_dest: &str, core_id: &str) -> Result<String, TauError> {
    let dest = raw_dest.trim().replace("{id}", core_id).replace('\\', "/");
    if dest.starts_with('/')
        || dest
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        || !(dest.starts_with("Cores/")
            || dest.starts_with("Assets/")
            || dest.starts_with("Platforms/"))
    {
        return Err(err_bad(format!(
            "Extra file destination '{raw_dest}' must be a relative path under Cores/, Assets/, or Platforms/ without '..'."
        )));
    }
    Ok(dest)
}

/// Applies manual edits cleanly onto the opened package, updates `core.json` /
/// `Platforms/<id>.json` / `info.txt` / artwork / optional JSON files, writes a
/// clean `.zip` atomically to `dest_zip`, and runs the core pre-flight linter.
pub fn save_package_zip(
    source: &TemplateSource,
    edits: &PackageDocument,
    dest_zip: &Path,
) -> Result<PackageSaveResult, TauError> {
    save_package_zip_with_known(source, edits, dest_zip, &[])
}

/// Same as [`save_package_zip`], also checking optional `known_converted` SHA-256
/// bitstream hashes so an already bit-reversed `.rbf_r` from prior builds cannot
/// be inverted a second time.
pub fn save_package_zip_with_known(
    source: &TemplateSource,
    edits: &PackageDocument,
    dest_zip: &Path,
    known_converted: &[String],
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
        ("variants.json", &edits.variants_json),
    ] {
        if let Some(txt) = content {
            let pretty = validate_json_text(filename, txt)?;
            out_map.insert(format!("{new_prefix}{filename}"), pretty);
        }
    }

    // Ecosystem updater metadata (updaters.json — PocketSync, pupdate, openFPGA Library)
    let updaters_key = format!("{new_prefix}updaters.json");
    let mut updaters_obj: Map<String, Value> = out_map
        .get(&updaters_key)
        .and_then(|b| serde_json::from_slice::<Value>(b).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let license_name = edits.updaters.license_filename.trim();
    if !license_name.is_empty() {
        updaters_obj.insert("license".into(), json!({ "filename": license_name }));
    } else {
        updaters_obj.remove("license");
    }
    let previous: Vec<Value> = edits
        .updaters
        .previous
        .iter()
        .filter(|p| {
            !p.author.trim().is_empty()
                || !p.shortname.trim().is_empty()
                || !p.platform_id.trim().is_empty()
        })
        .map(|p| {
            json!({
                "author": p.author.trim(),
                "shortname": p.shortname.trim(),
                "platform_id": p.platform_id.trim(),
            })
        })
        .collect();
    if !previous.is_empty() {
        updaters_obj.insert("previous".into(), Value::Array(previous));
    } else {
        updaters_obj.remove("previous");
    }
    let plugins: Vec<Value> = edits
        .updaters
        .plugins
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| json!(s))
        .collect();
    if !plugins.is_empty() {
        updaters_obj.insert("plugins".into(), Value::Array(plugins));
    } else {
        updaters_obj.remove("plugins");
    }
    let declare_ai: Vec<Value> = edits
        .updaters
        .declare_ai
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| json!(s))
        .collect();
    if !declare_ai.is_empty() {
        updaters_obj.insert("declare_ai".into(), Value::Array(declare_ai));
    } else {
        updaters_obj.remove("declare_ai");
    }
    if updaters_obj.is_empty() {
        out_map.remove(&updaters_key);
    } else {
        let updaters_bytes = serde_json::to_vec_pretty(&Value::Object(updaters_obj))
            .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?;
        out_map.insert(updaters_key, updaters_bytes);
    }

    // instance-packager.json (PocketSync + pupdate)
    let packager_key = format!("{new_prefix}instance-packager.json");
    match edits
        .instance_packager_json
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(txt) => {
            let pretty = validate_json_text("instance-packager.json", txt)?;
            out_map.insert(packager_key, pretty);
        }
        None => {
            out_map.remove(&packager_key);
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

    // Optional raw Quartus .rbf -> bit-reversed .rbf_r replacement (folded Builder flow)
    let mut raw_bitstream_sha256: Option<String> = None;
    let mut converted_bitstream_sha256: Option<String> = None;
    if let Some(rbf_src) = edits
        .new_rbf_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let raw_bytes = builder::read_raw_bitstream(Path::new(rbf_src), known_converted)?;
        let raw_sha = builder::sha256(&raw_bytes);
        let converted = builder::reverse_bits(&raw_bytes);
        let conv_sha = builder::sha256(&converted);
        let primary_name = edits
            .cores
            .first()
            .map(|c| c.filename.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("bitstream.rbf_r");
        if edits.cores.len() <= 1 {
            out_map.retain(|k, _| {
                let Some(rest) = k.strip_prefix(&new_prefix) else {
                    return true;
                };
                if rest.contains('/') {
                    return true;
                }
                let lower = rest.to_ascii_lowercase();
                !(lower.ends_with(".rbf_r") || lower.ends_with(".rbf"))
            });
        }
        out_map.insert(format!("{new_prefix}{primary_name}"), converted);
        raw_bitstream_sha256 = Some(raw_sha);
        converted_bitstream_sha256 = Some(conv_sha);
    }

    // Optional extra files injected into Cores/<id>/, Assets/, or Platforms/
    for extra in &edits.extra_files {
        let src = extra.src.trim();
        let dest = extra.dest.trim();
        if src.is_empty() && dest.is_empty() {
            continue;
        }
        if src.is_empty() || dest.is_empty() {
            return Err(err_bad(
                "Extra package files require both a source file and a destination path.",
            ));
        }
        let rel = resolve_extra_dest(dest, &new_core_id)?;
        let src_path = Path::new(src);
        let meta = fs::metadata(src_path)
            .map_err(|e| err_bad(format!("Extra file {}: {e}", src_path.display())))?;
        if !meta.is_file() {
            return Err(err_bad(format!(
                "Extra file {} is not a file.",
                src_path.display()
            )));
        }
        if meta.len() > builder::MAX_FILE {
            return Err(err_bad(format!(
                "Extra file {} is {} MB, over the {} MB limit.",
                src_path.display(),
                meta.len() >> 20,
                builder::MAX_FILE >> 20
            )));
        }
        let bytes = fs::read(src_path)?;
        out_map.insert(rel, bytes);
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
        raw_bitstream_sha256,
        converted_bitstream_sha256,
    })
}

/// Partial update patch for `PackageDocument` (ideal for MCP / automation edits
/// where callers only change selected fields without re-sending everything).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct PackagePatch {
    pub author: Option<String>,
    pub shortname: Option<String>,
    pub description: Option<String>,
    pub url: Option<String>,
    pub version: Option<String>,
    pub date_release: Option<String>,
    pub platform_ids: Option<Vec<String>>,
    pub target_product: Option<String>,
    pub version_required: Option<String>,
    pub sleep_supported: Option<bool>,
    pub dock_supported: Option<bool>,
    pub dock_analog_output: Option<bool>,
    pub link_port: Option<bool>,
    pub cartridge_adapter: Option<i64>,
    pub cores: Option<Vec<CoreBitstreamEntry>>,
    pub platform_id: Option<String>,
    pub platform_name: Option<String>,
    pub platform_category: Option<String>,
    pub platform_manufacturer: Option<String>,
    pub platform_year: Option<u32>,
    pub clear_platform_year: bool,
    pub info_txt: Option<String>,
    pub new_icon_path: Option<String>,
    pub new_icon_fit: Option<icon::Fit>,
    pub new_banner_path: Option<String>,
    pub new_banner_fit: Option<icon::Fit>,
    pub data_json: Option<String>,
    pub interact_json: Option<String>,
    pub video_json: Option<String>,
    pub audio_json: Option<String>,
    pub input_json: Option<String>,
    pub variants_json: Option<String>,
    pub updaters: Option<UpdatersMeta>,
    pub instance_packager_json: Option<String>,
    pub new_rbf_path: Option<String>,
    pub extra_files: Option<Vec<builder::ExtraFile>>,
}

/// Applies non-`None` fields from `patch` onto `doc`.
pub fn apply_patch(doc: &mut PackageDocument, patch: &PackagePatch) {
    if let Some(v) = &patch.author {
        doc.author = v.clone();
    }
    if let Some(v) = &patch.shortname {
        doc.shortname = v.clone();
    }
    if let Some(v) = &patch.description {
        doc.description = v.clone();
    }
    if let Some(v) = &patch.url {
        doc.url = v.clone();
    }
    if let Some(v) = &patch.version {
        doc.version = v.clone();
    }
    if let Some(v) = &patch.date_release {
        doc.date_release = v.clone();
    }
    if let Some(v) = &patch.platform_ids {
        doc.platform_ids = v.clone();
    }
    if let Some(v) = &patch.target_product {
        doc.framework.target_product = v.clone();
    }
    if let Some(v) = &patch.version_required {
        doc.framework.version_required = v.clone();
    }
    if let Some(v) = patch.sleep_supported {
        doc.framework.sleep_supported = v;
    }
    if let Some(v) = patch.dock_supported {
        doc.framework.dock_supported = v;
    }
    if let Some(v) = patch.dock_analog_output {
        doc.framework.dock_analog_output = v;
    }
    if let Some(v) = patch.link_port {
        doc.framework.link_port = v;
    }
    if let Some(v) = patch.cartridge_adapter {
        doc.framework.cartridge_adapter = v;
    }
    if let Some(v) = &patch.cores {
        doc.cores = v.clone();
    }
    if let Some(v) = &patch.platform_id {
        doc.platform.id = v.clone();
    }
    if let Some(v) = &patch.platform_name {
        doc.platform.name = v.clone();
    }
    if let Some(v) = &patch.platform_category {
        doc.platform.category = v.clone();
    }
    if let Some(v) = &patch.platform_manufacturer {
        doc.platform.manufacturer = v.clone();
    }
    if patch.clear_platform_year {
        doc.platform.year = None;
    } else if let Some(v) = patch.platform_year {
        doc.platform.year = Some(v);
    }
    if let Some(v) = &patch.info_txt {
        doc.info_txt = v.clone();
    }
    if let Some(v) = &patch.new_icon_path {
        doc.new_icon_path = Some(v.clone());
    }
    if let Some(v) = patch.new_icon_fit {
        doc.new_icon_fit = v;
    }
    if let Some(v) = &patch.new_banner_path {
        doc.new_banner_path = Some(v.clone());
    }
    if let Some(v) = patch.new_banner_fit {
        doc.new_banner_fit = v;
    }
    if let Some(v) = &patch.data_json {
        doc.data_json = Some(v.clone());
    }
    if let Some(v) = &patch.interact_json {
        doc.interact_json = Some(v.clone());
    }
    if let Some(v) = &patch.video_json {
        doc.video_json = Some(v.clone());
    }
    if let Some(v) = &patch.audio_json {
        doc.audio_json = Some(v.clone());
    }
    if let Some(v) = &patch.input_json {
        doc.input_json = Some(v.clone());
    }
    if let Some(v) = &patch.variants_json {
        doc.variants_json = Some(v.clone());
    }
    if let Some(u) = &patch.updaters {
        doc.updaters = u.clone();
    }
    if let Some(v) = &patch.instance_packager_json {
        if v.trim().is_empty() {
            doc.instance_packager_json = None;
        } else {
            doc.instance_packager_json = Some(v.clone());
        }
    }
    if let Some(v) = &patch.new_rbf_path {
        if v.trim().is_empty() {
            doc.new_rbf_path = None;
        } else {
            doc.new_rbf_path = Some(v.clone());
        }
    }
    if let Some(v) = &patch.extra_files {
        doc.extra_files = v.clone();
    }
}

/// Specification for scaffolding a new Analogue Pocket openFPGA core package from scratch.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct ScaffoldSpec {
    pub author: String,
    pub shortname: String,
    pub version: String,
    pub date_release: String,
    pub description: String,
    pub url: String,
    pub platform_id: String,
    pub platform_name: String,
    pub platform_category: String,
    pub platform_manufacturer: String,
    pub platform_year: Option<u32>,
    /// Optional raw Quartus `.rbf` file to bit-reverse and include as `bitstream.rbf_r`.
    pub rbf_path: Option<String>,
    /// Optional PNG/JPEG source to encode as `Cores/<id>/icon.bin` (36×36).
    pub icon_path: Option<String>,
    /// Optional PNG/JPEG source to encode as `Platforms/_images/<platform_id>.bin` (521×165).
    pub banner_path: Option<String>,
    pub dock_supported: bool,
    pub link_port: bool,
    pub sleep_supported: bool,
}

/// Scaffolds a clean, lint-ready openFPGA package folder or `.zip` archive from scratch
/// (replacing ad-hoc Python scaffolding scripts).
pub fn scaffold_package(
    spec: &ScaffoldSpec,
    dest_dir_or_zip: &Path,
) -> Result<PackageSaveResult, TauError> {
    let author = spec.author.trim();
    let shortname = spec.shortname.trim();
    let pid = spec.platform_id.trim();
    if author.is_empty() || shortname.is_empty() || pid.is_empty() {
        return Err(err_bad(
            "author, shortname, and platform_id are required to scaffold a package.",
        ));
    }
    let version = if spec.version.trim().is_empty() {
        "0.1.0"
    } else {
        spec.version.trim()
    };
    let date_release = if spec.date_release.trim().is_empty() {
        "2026-01-01"
    } else {
        spec.date_release.trim()
    };
    let core_id = format!("{author}.{shortname}");
    let prefix = format!("Cores/{core_id}/");

    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let core_doc = json!({
        "core": {
            "magic": "APF_VER_1",
            "metadata": {
                "platform_ids": [pid],
                "shortname": shortname,
                "author": author,
                "url": spec.url.trim(),
                "version": version,
                "date_release": date_release,
                "description": spec.description.trim(),
            },
            "framework": {
                "target_product": "Analogue Pocket",
                "version_required": "1.1",
                "sleep_supported": spec.sleep_supported,
                "dock": { "supported": spec.dock_supported, "analog_output": false },
                "hardware": { "link_port": spec.link_port, "cartridge_adapter": -1 },
            },
            "cores": [
                { "name": "default", "id": 0, "filename": "bitstream.rbf_r" }
            ]
        }
    });
    files.insert(
        format!("{prefix}core.json"),
        serde_json::to_vec_pretty(&core_doc)
            .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?,
    );
    files.insert(
        format!("{prefix}data.json"),
        serde_json::to_vec_pretty(&json!({ "data": { "magic": "APF_VER_1", "data_slots": [] } }))
            .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?,
    );
    files.insert(
        format!("{prefix}interact.json"),
        serde_json::to_vec_pretty(
            &json!({ "interact": { "magic": "APF_VER_1", "variables": [], "messages": [] } }),
        )
        .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?,
    );
    files.insert(
        format!("{prefix}video.json"),
        serde_json::to_vec_pretty(&json!({ "video": { "magic": "APF_VER_1", "scaler_modes": [{ "width": 160, "height": 144, "aspect_w": 10, "aspect_h": 9, "rotation": 0, "mirror": 0 }] } }))
            .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?,
    );
    files.insert(
        format!("{prefix}audio.json"),
        serde_json::to_vec_pretty(&json!({ "audio": { "magic": "APF_VER_1" } }))
            .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?,
    );
    files.insert(
        format!("{prefix}input.json"),
        serde_json::to_vec_pretty(&json!({ "input": { "magic": "APF_VER_1", "controllers": [{ "type": "default", "mappings": [] }] } }))
            .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?,
    );
    files.insert(
        format!("{prefix}variants.json"),
        serde_json::to_vec_pretty(
            &json!({ "variants": { "magic": "APF_VER_1", "variant_list": [] } }),
        )
        .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?,
    );
    files.insert(
        format!("{prefix}info.txt"),
        format!("{shortname} v{version} by {author}\n").into_bytes(),
    );

    let bitstream = match spec
        .rbf_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(rbf) => {
            let raw = builder::read_raw_bitstream(Path::new(rbf), &[])?;
            builder::reverse_bits(&raw)
        }
        None => b"APDT_SCAFFOLD_PLACEHOLDER".to_vec(),
    };
    files.insert(format!("{prefix}bitstream.rbf_r"), bitstream);

    let pname = if spec.platform_name.trim().is_empty() {
        pid.to_string()
    } else {
        spec.platform_name.trim().to_string()
    };
    let pcat = if spec.platform_category.trim().is_empty() {
        "Console".to_string()
    } else {
        spec.platform_category.trim().to_string()
    };
    let mut pobj = Map::new();
    pobj.insert("category".into(), json!(pcat));
    pobj.insert("name".into(), json!(pname));
    if !spec.platform_manufacturer.trim().is_empty() {
        pobj.insert(
            "manufacturer".into(),
            json!(spec.platform_manufacturer.trim()),
        );
    }
    if let Some(year) = spec.platform_year {
        pobj.insert("year".into(), json!(year));
    }
    files.insert(
        format!("Platforms/{pid}.json"),
        serde_json::to_vec_pretty(&json!({ "platform": pobj }))
            .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?,
    );

    if let Some(icon_src) = spec
        .icon_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let raw = fs::read(icon_src)?;
        let bin = icon::encode_icon_from_image(&raw, icon::Fit::Contain)?;
        files.insert(format!("{prefix}icon.bin"), bin);
    }
    if let Some(banner_src) = spec
        .banner_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let raw = fs::read(banner_src)?;
        let bin = icon::encode_platform_image(&raw, icon::Fit::Contain)?;
        files.insert(format!("Platforms/_images/{pid}.bin"), bin);
    }

    let is_zip = dest_dir_or_zip
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    if is_zip {
        if let Some(parent) = dest_dir_or_zip.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = dest_dir_or_zip.with_extension("zip.part");
        {
            let file = fs::File::create(&tmp)?;
            let mut zw = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (rel, bytes) in &files {
                zw.start_file(rel, opts)
                    .map_err(|e| err_bad(format!("zip error: {e}")))?;
                zw.write_all(bytes)?;
            }
            zw.finish()
                .map_err(|e| err_bad(format!("zip finish: {e}")))?;
        }
        fs::rename(&tmp, dest_dir_or_zip)?;
        let zip_bytes = fs::read(dest_dir_or_zip)?;
        let mut h = Sha256::new();
        h.update(&zip_bytes);
        let lint = core_lint::lint_zip(dest_dir_or_zip)?;
        return Ok(PackageSaveResult {
            zip: dest_dir_or_zip.to_string_lossy().into_owned(),
            core_id,
            bytes: zip_bytes.len() as u64,
            sha256: format!("{:x}", h.finalize()),
            lint,
            raw_bitstream_sha256: None,
            converted_bitstream_sha256: None,
        });
    }

    fs::create_dir_all(dest_dir_or_zip)?;
    let mut total_bytes = 0u64;
    let mut hasher = Sha256::new();
    for (rel, bytes) in &files {
        let p = dest_dir_or_zip.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&p, bytes)?;
        total_bytes += bytes.len() as u64;
        hasher.update(bytes);
    }
    let lint_tmp = std::env::temp_dir().join("apdt-lint-tmp");
    fs::create_dir_all(&lint_tmp)?;
    let lint = core_lint::lint_folder(dest_dir_or_zip, &lint_tmp)?;
    Ok(PackageSaveResult {
        zip: dest_dir_or_zip.to_string_lossy().into_owned(),
        core_id,
        bytes: total_bytes,
        sha256: format!("{:x}", hasher.finalize()),
        lint,
        raw_bitstream_sha256: None,
        converted_bitstream_sha256: None,
    })
}
