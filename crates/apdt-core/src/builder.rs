//! The Builder (`docs/DEV_LOOP_SPEC.md`, section 4): a raw Quartus bitstream plus a template core becomes an installable package, without Python. It never
//! writes to a card; the zip goes to a folder the developer chooses (usually the build folder the Builds page reads).
//!
//! What it does, in the order it does it: refuses a file that is not a raw `.rbf` (a `.sof`, an already converted `.rbf_r`, an empty or blank file, or one
//! whose hash a previous build record already lists as converted: converting twice is the "Bridge not responding" mistake); reads the template core's own
//! files (an installed core, a package zip, or a package or core folder); sets the new shortname, version, release date and (optionally) description in
//! `core.json`; reverses the bits of every byte of the bitstream once (the Pocket's `.rbf_r`); optionally replaces `icon.bin` from a 36x36 PNG and adds
//! extra files (a firmware ROM, data) under `Cores/<id>/`, `Assets/` or `Platforms/`; runs the core checker on the finished package and refuses to write it
//! while that finds an Error; and writes a build record (every hash, the inputs) beside the zip.

use crate::{
    ErrorCode, TauError,
    core_lint::{self, LintReport},
    core_pack,
    core_package::Limits,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

/// Largest bitstream accepted (a Cyclone V E A4 raw file is about 4 MB).
pub const MAX_RBF: u64 = 64 << 20;
/// Largest single extra or template file.
pub const MAX_FILE: u64 = 64 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
pub enum TemplateSource {
    /// A core installed on a card (a disabled core too).
    Card { card: String, id: String },
    /// A package zip.
    Zip { path: String },
    /// A package folder or a core folder.
    Folder { path: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ExtraFile {
    pub src: String,
    /// Where it goes in the package, relative to the package root: `Cores/<id>/…`, `Assets/…` or `Platforms/…`. `{id}` stands for the new core id.
    pub dest: String,
}

/// The platform's own record (`Platforms/<id>.json`): how the Pocket names and groups the system.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct PlatformEdit {
    pub id: String,
    pub name: String,
    pub category: String,
    pub manufacturer: String,
    pub year: Option<u32>,
}

/// A picture to turn into a Pocket bitmap, and how to fit it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct ImageEdit {
    pub path: String,
    pub fit: crate::icon::Fit,
}

/// Changes made to the template before it becomes the new build. Every field is optional; what is left out stays as the template has it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct TemplateEdits {
    /// How `BuildSpec::icon_png` is fitted into the 36x36 icon.
    pub icon_fit: crate::icon::Fit,
    pub author: Option<String>,
    pub url: Option<String>,
    pub firmware_required: Option<String>,
    pub dock_supported: Option<bool>,
    pub link_port: Option<bool>,
    pub sleep_supported: Option<bool>,
    pub platform_ids: Option<Vec<String>>,
    /// The platform's name, category, manufacturer and year, written to `Platforms/<id>.json`.
    pub platform: Option<PlatformEdit>,
    /// The platform banner (521x165) from a PNG or JPEG, written to `Platforms/_images/<id>.bin` for `platform.id` (or the first platform).
    pub banner: Option<ImageEdit>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BuildSpec {
    pub rbf: String,
    pub template: TemplateSource,
    pub shortname: String,
    pub version: String,
    /// `YYYY-MM-DD`.
    pub date_release: String,
    pub description: Option<String>,
    /// A PNG or JPEG of any size for the author icon, fitted by `edits.icon_fit`.
    pub icon_png: Option<String>,
    #[cfg_attr(feature = "serde", serde(default))]
    pub extra: Vec<ExtraFile>,
    #[cfg_attr(feature = "serde", serde(default))]
    pub edits: TemplateEdits,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PlanFile {
    pub rel: String,
    pub bytes: u64,
    /// `bitstream`, `template`, `generated` (core.json, platform json), `icon`, `banner` or `extra`.
    pub origin: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BuildPlan {
    pub core_id: String,
    pub files: Vec<PlanFile>,
    pub raw_sha256: String,
    pub converted_sha256: String,
    pub bitstream_bytes: u64,
    pub lint: LintReport,
    /// Why the package would not be written (the first core-check error); `None` when it is fine.
    pub blocked: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BuildResult {
    pub zip: String,
    pub record: String,
    pub zip_bytes: u64,
    pub zip_sha256: String,
    pub plan: BuildPlan,
}

fn refuse(m: impl Into<String>) -> TauError {
    TauError::e(ErrorCode::InstallRefused, m)
}

fn hex(b: &[u8]) -> String {
    use std::fmt::Write as _;
    b.iter().fold(String::new(), |mut s, x| {
        let _ = write!(s, "{x:02x}");
        s
    })
}

pub fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// The Pocket's `.rbf_r`: every byte with its bits in reverse order (`0b0000_0001` becomes `0b1000_0000`). Applying it twice gives the original, which is
/// why converting an already converted file silently produces a bitstream the Pocket cannot load.
pub fn reverse_bits(raw: &[u8]) -> Vec<u8> {
    raw.iter().map(|b| b.reverse_bits()).collect()
}

fn read_capped(p: &Path, cap: u64, what: &str) -> Result<Vec<u8>, TauError> {
    let meta = fs::metadata(p).map_err(|e| refuse(format!("{what} {}: {e}", p.display())))?;
    if !meta.is_file() {
        return Err(refuse(format!("{what} {} is not a file.", p.display())));
    }
    if meta.len() > cap {
        return Err(refuse(format!(
            "{what} {} is {} MB, over the {} MB limit.",
            p.display(),
            meta.len() >> 20,
            cap >> 20
        )));
    }
    let mut v = Vec::new();
    fs::File::open(p)?.read_to_end(&mut v)?;
    Ok(v)
}

/// Checks that `path` is a raw Quartus bitstream and returns its bytes. `known_converted` are SHA-256s of bitstreams earlier builds already converted.
pub fn read_raw_bitstream(path: &Path, known_converted: &[String]) -> Result<Vec<u8>, TauError> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "rbf" => {}
        "rbf_r" => {
            return Err(refuse(
                "This is already a converted bitstream (.rbf_r). Choose the raw .rbf from Quartus: converting twice makes a bitstream the Pocket cannot load.",
            ));
        }
        "sof" | "pof" => {
            return Err(refuse(
                "A .sof is the JTAG programming file. Choose the raw binary file Quartus writes to output_files (.rbf): turn on Raw Binary File in Programming Files.",
            ));
        }
        _ => {
            return Err(refuse(
                "Choose the raw .rbf file Quartus writes to output_files.",
            ));
        }
    }
    let bytes = read_capped(path, MAX_RBF, "The bitstream")?;
    if bytes.is_empty() {
        return Err(refuse("The bitstream is empty."));
    }
    if bytes.iter().all(|b| *b == 0) || bytes.iter().all(|b| *b == 0xFF) {
        return Err(refuse(
            "The bitstream is blank (all zeros or all ones): the build did not produce a real one.",
        ));
    }
    if known_converted.iter().any(|h| *h == sha256(&bytes)) {
        return Err(refuse(
            "This file is a bitstream an earlier build already converted (its hash is in a build record). Choose the raw .rbf.",
        ));
    }
    Ok(bytes)
}

type Files = Vec<(String, Vec<u8>)>;

struct Template {
    /// Relative to `Cores/<id>/`.
    core: Files,
    /// Relative to the package root (`Platforms/…`).
    platform: Files,
}

fn is_bitstream(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.ends_with(".rbf_r") || l.ends_with(".rbf")
}

fn from_dir(
    core_dir: &Path,
    platforms_dir: Option<&Path>,
    platform_ids: &[String],
) -> Result<Template, TauError> {
    let mut core = Vec::new();
    for (rel, p) in crate::core_files::walk(core_dir) {
        if !is_bitstream(&rel) {
            core.push((rel, read_capped(&p, MAX_FILE, "A template file")?));
        }
    }
    let mut platform = Vec::new();
    if let Some(pd) = platforms_dir {
        for id in platform_ids {
            for rel in [format!("{id}.json"), format!("_images/{id}.bin")] {
                let p = pd.join(&rel);
                if p.is_file() {
                    platform.push((
                        format!("Platforms/{rel}"),
                        read_capped(&p, MAX_FILE, "A platform file")?,
                    ));
                }
            }
        }
    }
    Ok(Template { core, platform })
}

fn from_zip(zip_path: &Path) -> Result<Template, TauError> {
    let id = core_pack::zip_core_id(zip_path)?;
    let mut a =
        zip::ZipArchive::new(fs::File::open(zip_path)?).map_err(|e| refuse(e.to_string()))?;
    let prefix = format!("Cores/{id}/");
    let (mut core, mut platform) = (Vec::new(), Vec::new());
    for i in 0..a.len() {
        let mut e = a.by_index(i).map_err(|e| refuse(e.to_string()))?;
        if !e.is_file() || e.size() > MAX_FILE {
            continue;
        }
        let name = e.name().to_string();
        let mut buf = Vec::new();
        if let Some(rel) = name.strip_prefix(&prefix) {
            if !is_bitstream(rel) && !rel.is_empty() {
                e.read_to_end(&mut buf).map_err(|e| refuse(e.to_string()))?;
                core.push((rel.to_string(), buf));
            }
        } else if name.starts_with("Platforms/") {
            e.read_to_end(&mut buf).map_err(|e| refuse(e.to_string()))?;
            platform.push((name, buf));
        }
    }
    Ok(Template { core, platform })
}

fn read_template(src: &TemplateSource, tmp: &Path) -> Result<Template, TauError> {
    match src {
        TemplateSource::Card { card, id } => {
            let card = Path::new(card);
            let dir = crate::corehub::core_dir(card, id)?;
            let ids = crate::cardlayout::core_platforms(card, id).0;
            // core_platforms reads Cores/<id>; a disabled core's platforms come from its own core.json instead
            let ids = if ids.is_empty() {
                fs::read(dir.join("core.json"))
                    .ok()
                    .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
                    .map(|j| crate::cardlayout::platform_ids(&j))
                    .unwrap_or_default()
            } else {
                ids
            };
            from_dir(&dir, Some(&card.join("Platforms")), &ids)
        }
        TemplateSource::Zip { path } => from_zip(Path::new(path)),
        TemplateSource::Folder { path } => {
            fs::create_dir_all(tmp)?;
            let packed = core_pack::pack_folder(Path::new(path), tmp, Limits::default())?;
            let t = from_zip(&packed.zip);
            let _ = fs::remove_file(&packed.zip);
            t
        }
    }
}

fn platform_id_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 31
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Sets `doc[a][b]...` to `value`, creating the objects on the way.
fn set_path(doc: &mut serde_json::Value, path: &[&str], value: serde_json::Value) {
    let mut cur = doc;
    for (i, k) in path.iter().enumerate() {
        if !cur.is_object() {
            *cur = serde_json::json!({});
        }
        let obj = cur.as_object_mut().expect("made an object above");
        if i + 1 == path.len() {
            obj.insert((*k).into(), value);
            return;
        }
        cur = obj
            .entry((*k).to_string())
            .or_insert_with(|| serde_json::json!({}));
    }
}

/// `dest` must stay inside the package: under `Cores/<id>/`, `Assets/` or `Platforms/`, no `..`, and never user data.
fn check_dest(dest: &str, id: &str) -> Result<String, TauError> {
    let d = dest.replace("{id}", id).replace('\\', "/");
    let bad = d.is_empty()
        || d.starts_with('/')
        || d.split('/')
            .any(|p| p.is_empty() || p == ".." || p == "." || p.starts_with('.'))
        || d.contains('\0');
    if bad {
        return Err(refuse(format!(
            "{dest:?} is not a place inside the package."
        )));
    }
    let ok = d.starts_with(&format!("Cores/{id}/"))
        || d.starts_with("Assets/")
        || d.starts_with("Platforms/");
    if !ok {
        return Err(refuse(format!(
            "{dest:?}: extra files go under Cores/{id}/, Assets/ or Platforms/ (never Saves, Settings or Memories)."
        )));
    }
    Ok(d)
}

struct Assembled {
    core_id: String,
    files: BTreeMap<String, (Vec<u8>, &'static str)>,
    raw_sha256: String,
    converted_sha256: String,
    bitstream_bytes: u64,
}

fn assemble(
    spec: &BuildSpec,
    known_converted: &[String],
    tmp: &Path,
) -> Result<Assembled, TauError> {
    let raw = read_raw_bitstream(Path::new(&spec.rbf), known_converted)?;
    let template = read_template(&spec.template, tmp)?;
    let core_json = template
        .core
        .iter()
        .find(|(n, _)| n == "core.json")
        .ok_or_else(|| refuse("The template has no core.json."))?;
    let mut json: serde_json::Value = serde_json::from_slice(&core_json.1)
        .map_err(|e| refuse(format!("The template's core.json is not valid JSON: {e}")))?;
    let name = spec.shortname.trim();
    if name.is_empty() {
        return Err(refuse("Give the build a shortname."));
    }
    let meta = json
        .pointer_mut("/core/metadata")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or_else(|| refuse("The template's core.json has no core.metadata."))?;
    let author = meta
        .get("author")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if author.is_empty() {
        return Err(refuse(
            "The template's core.json has no author, so the core id cannot be made.",
        ));
    }
    let ed = &spec.edits;
    let author = match ed.author.as_deref().map(str::trim) {
        Some(a) if !a.is_empty() => {
            meta.insert("author".into(), a.into());
            a.to_string()
        }
        _ => author,
    };
    if let Some(u) = &ed.url {
        meta.insert("url".into(), u.trim().into());
    }
    if let Some(ids) = &ed.platform_ids {
        if ids.is_empty() || !ids.iter().all(|i| platform_id_ok(i)) {
            return Err(refuse(
                "Platform ids are lowercase letters, digits and underscores, and there must be at least one.",
            ));
        }
        meta.insert("platform_ids".into(), serde_json::json!(ids));
    }
    meta.insert("shortname".into(), name.into());
    meta.insert("version".into(), spec.version.trim().into());
    meta.insert("date_release".into(), spec.date_release.trim().into());
    if let Some(d) = &spec.description {
        meta.insert("description".into(), d.trim().into());
    }
    let id = format!("{author}.{name}");
    let ids_now: Vec<String> = json
        .pointer("/core/metadata/platform_ids")
        .and_then(serde_json::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if let Some(v) = &ed.firmware_required {
        set_path(
            &mut json,
            &["core", "framework", "version_required"],
            v.trim().into(),
        );
    }
    if let Some(v) = ed.dock_supported {
        set_path(
            &mut json,
            &["core", "framework", "dock", "supported"],
            v.into(),
        );
    }
    if let Some(v) = ed.link_port {
        set_path(
            &mut json,
            &["core", "framework", "hardware", "link_port"],
            v.into(),
        );
    }
    if let Some(v) = ed.sleep_supported {
        set_path(
            &mut json,
            &["core", "framework", "sleep_supported"],
            v.into(),
        );
    }
    let bitstream_name = json
        .pointer("/core/cores/0/filename")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("bitstream.rbf_r")
        .to_string();
    if !bitstream_name.to_ascii_lowercase().ends_with(".rbf_r")
        || bitstream_name.contains(['/', '\\'])
    {
        return Err(refuse(format!(
            "core.json names the bitstream {bitstream_name:?}; it must be a plain .rbf_r file name."
        )));
    }
    if json.pointer("/core/cores/0").is_none() {
        json["core"]["cores"] =
            serde_json::json!([{ "id": 0, "name": id, "filename": bitstream_name }]);
    }
    let pretty = serde_json::to_vec_pretty(&json).map_err(|e| refuse(e.to_string()))?;

    let mut files: BTreeMap<String, (Vec<u8>, &'static str)> = BTreeMap::new();
    for (rel, bytes) in template.core {
        let origin = if rel == "core.json" {
            "generated"
        } else {
            "template"
        };
        files.insert(
            format!("Cores/{id}/{rel}"),
            (
                if rel == "core.json" {
                    pretty.clone()
                } else {
                    bytes
                },
                origin,
            ),
        );
    }
    for (rel, bytes) in template.platform {
        files.insert(rel, (bytes, "template"));
    }
    let converted = reverse_bits(&raw);
    let (raw_sha256, converted_sha256) = (sha256(&raw), sha256(&converted));
    let bitstream_bytes = converted.len() as u64;
    files.insert(
        format!("Cores/{id}/{bitstream_name}"),
        (converted, "bitstream"),
    );
    if let Some(png) = &spec.icon_png {
        let bin = crate::icon::encode_icon_from_image(
            &read_capped(Path::new(png), 8 << 20, "The icon")?,
            spec.edits.icon_fit,
        )?;
        files.insert(format!("Cores/{id}/icon.bin"), (bin, "icon"));
    }
    if let Some(pe) = &ed.platform {
        if !ids_now.contains(&pe.id) {
            return Err(refuse(format!(
                "The platform record is for {:?}, which is not one of this core's platforms ({}).",
                pe.id,
                ids_now.join(", ")
            )));
        }
        let rel = format!("Platforms/{}.json", pe.id);
        let mut doc = files
            .get(&rel)
            .and_then(|(b, _)| serde_json::from_slice::<serde_json::Value>(b).ok())
            .unwrap_or_else(|| serde_json::json!({}));
        set_path(&mut doc, &["platform", "name"], pe.name.trim().into());
        set_path(
            &mut doc,
            &["platform", "category"],
            pe.category.trim().into(),
        );
        set_path(
            &mut doc,
            &["platform", "manufacturer"],
            pe.manufacturer.trim().into(),
        );
        if let Some(y) = pe.year {
            set_path(&mut doc, &["platform", "year"], y.into());
        }
        files.insert(
            rel,
            (
                serde_json::to_vec_pretty(&doc).map_err(|e| refuse(e.to_string()))?,
                "generated",
            ),
        );
    }
    if let Some(b) = &ed.banner {
        let pid = ed
            .platform
            .as_ref()
            .map(|p| p.id.clone())
            .or_else(|| ids_now.first().cloned())
            .ok_or_else(|| refuse("The core declares no platform to put the banner on."))?;
        if !ids_now.contains(&pid) {
            return Err(refuse(format!(
                "The banner is for {pid:?}, which is not one of this core's platforms."
            )));
        }
        let bin = crate::icon::encode_platform_image(
            &read_capped(Path::new(&b.path), 16 << 20, "The banner picture")?,
            b.fit,
        )?;
        files.insert(format!("Platforms/_images/{pid}.bin"), (bin, "banner"));
    }
    for e in &spec.extra {
        let dest = check_dest(&e.dest, &id)?;
        if files
            .get(&dest)
            .is_some_and(|(_, o)| *o == "bitstream" || *o == "generated")
        {
            return Err(refuse(format!(
                "{dest} is made by the Builder and cannot be replaced by an extra file."
            )));
        }
        files.insert(
            dest,
            (
                read_capped(Path::new(&e.src), MAX_FILE, "An extra file")?,
                "extra",
            ),
        );
    }
    Ok(Assembled {
        core_id: id,
        files,
        raw_sha256,
        converted_sha256,
        bitstream_bytes,
    })
}

fn write_zip(path: &Path, a: &Assembled) -> Result<(), TauError> {
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};
    let mut w = ZipWriter::new(fs::File::create(path)?);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (rel, (bytes, _)) in &a.files {
        w.start_file(rel.as_str(), opts)
            .map_err(|e| refuse(e.to_string()))?;
        w.write_all(bytes)?;
    }
    w.finish().map_err(|e| refuse(e.to_string()))?;
    Ok(())
}

fn plan_of(a: &Assembled, lint: LintReport) -> BuildPlan {
    let blocked = lint
        .findings
        .iter()
        .find(|f| f.severity == core_lint::Severity::Error)
        .map(|f| format!("The core check found an error: {} {}", f.message, f.fix));
    BuildPlan {
        core_id: a.core_id.clone(),
        files: a
            .files
            .iter()
            .map(|(rel, (b, o))| PlanFile {
                rel: rel.clone(),
                bytes: b.len() as u64,
                origin: (*o).into(),
                sha256: sha256(b),
            })
            .collect(),
        raw_sha256: a.raw_sha256.clone(),
        converted_sha256: a.converted_sha256.clone(),
        bitstream_bytes: a.bitstream_bytes,
        lint,
        blocked,
    }
}

/// A working folder no two calls ever share: the clock alone is not fine enough (two builds that start in the same microsecond on macOS got
/// the same folder and clobbered each other's `package.zip`), so a process-wide counter is part of the name.
fn scratch(tag: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    std::env::temp_dir().join(format!(
        "omega-builder-{tag}-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
        N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ))
}

/// Shows what would be built and what the core checker says, writing nothing but a temporary zip that is removed again.
pub fn plan(spec: &BuildSpec, known_converted: &[String]) -> Result<BuildPlan, TauError> {
    let tmp = scratch("plan");
    fs::create_dir_all(&tmp)?;
    let result = (|| {
        let a = assemble(spec, known_converted, &tmp)?;
        let z = tmp.join("check.zip");
        write_zip(&z, &a)?;
        Ok(plan_of(&a, core_lint::lint_zip(&z)?))
    })();
    let _ = fs::remove_dir_all(&tmp);
    result
}

/// Builds the package into `out_dir`: `<core id>.zip` and `<core id>.zip.build.json` (the record). Refuses while the core check finds an Error, and never
/// replaces a file that is already there.
pub fn build(
    spec: &BuildSpec,
    known_converted: &[String],
    out_dir: &Path,
    tool: &str,
    now: u64,
) -> Result<BuildResult, TauError> {
    let tmp = scratch("build");
    fs::create_dir_all(&tmp)?;
    let result = (|| {
        let a = assemble(spec, known_converted, &tmp)?;
        let safe: String = a
            .core_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        fs::create_dir_all(out_dir)?;
        let zip_path = out_dir.join(format!("{safe}.zip"));
        let record_path = out_dir.join(format!("{safe}.zip.build.json"));
        if zip_path.exists() || record_path.exists() {
            return Err(refuse(format!(
                "{} already exists in that folder. Change the shortname or choose another folder: a build is never overwritten.",
                zip_path.file_name().unwrap_or_default().to_string_lossy()
            )));
        }
        let staged = tmp.join("package.zip");
        write_zip(&staged, &a)?;
        let plan = plan_of(&a, core_lint::lint_zip(&staged)?);
        if let Some(b) = &plan.blocked {
            return Err(refuse(b.clone()));
        }
        fs::copy(&staged, &zip_path)?;
        let bytes = fs::read(&zip_path)?;
        let zip_sha256 = sha256(&bytes);
        let record = serde_json::json!({
            "tool": tool, "built_at": now, "core_id": plan.core_id, "zip": zip_path.file_name().map(|n| n.to_string_lossy()), "zip_sha256": zip_sha256,
            "bitstream": { "input": Path::new(&spec.rbf).file_name().map(|n| n.to_string_lossy()), "raw_sha256": plan.raw_sha256, "converted_sha256": plan.converted_sha256, "bytes": plan.bitstream_bytes },
            "identity": { "shortname": spec.shortname.trim(), "version": spec.version.trim(), "date_release": spec.date_release.trim() },
            "template": spec.template_label(),
            "files": plan.files.iter().map(|f| serde_json::json!({ "path": f.rel, "bytes": f.bytes, "sha256": f.sha256, "origin": f.origin })).collect::<Vec<_>>(),
            "core_check": { "errors": plan.lint.errors, "warnings": plan.lint.warnings, "notes": plan.lint.notes },
        });
        fs::write(
            &record_path,
            serde_json::to_vec_pretty(&record).map_err(|e| refuse(e.to_string()))?,
        )?;
        Ok(BuildResult {
            zip: zip_path.to_string_lossy().into_owned(),
            record: record_path.to_string_lossy().into_owned(),
            zip_bytes: bytes.len() as u64,
            zip_sha256,
            plan,
        })
    })();
    let _ = fs::remove_dir_all(&tmp);
    result
}

impl BuildSpec {
    fn template_label(&self) -> String {
        match &self.template {
            TemplateSource::Card { id, .. } => format!("installed core {id}"),
            TemplateSource::Zip { path } | TemplateSource::Folder { path } => {
                path.rsplit('/').next().unwrap_or(path).to_string()
            }
        }
    }
}

/// What a template holds, as fields to look at and change, plus its pictures (as PNG bytes) and the files it would put on a card.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TemplateView {
    pub core_id: String,
    pub shortname: String,
    pub author: String,
    pub description: String,
    pub url: String,
    pub version: String,
    pub date_release: String,
    pub firmware_required: String,
    pub dock_supported: Option<bool>,
    pub link_port: Option<bool>,
    pub sleep_supported: Option<bool>,
    pub platform_ids: Vec<String>,
    /// The first platform's own record, when the template carries `Platforms/<id>.json`.
    pub platform: Option<PlatformEdit>,
    /// `(path in the package, bytes)` for every file the template contributes (not its bitstream).
    pub files: Vec<(String, u64)>,
    #[cfg_attr(feature = "serde", serde(skip))]
    pub icon_png: Option<Vec<u8>>,
    #[cfg_attr(feature = "serde", serde(skip))]
    pub banner_png: Option<Vec<u8>>,
}

/// Reads a template for viewing and editing. Reads only.
pub fn view_template(src: &TemplateSource) -> Result<TemplateView, TauError> {
    let tmp = scratch("view");
    fs::create_dir_all(&tmp)?;
    let t = read_template(src, &tmp);
    let _ = fs::remove_dir_all(&tmp);
    let t = t?;
    let core = t
        .core
        .iter()
        .find(|(n, _)| n == "core.json")
        .ok_or_else(|| refuse("The template has no core.json."))?;
    let json: serde_json::Value = serde_json::from_slice(&core.1)
        .map_err(|e| refuse(format!("The template's core.json is not valid JSON: {e}")))?;
    let text = |p: &str| {
        json.pointer(p)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let flag = |p: &str| json.pointer(p).and_then(serde_json::Value::as_bool);
    let (author, shortname) = (
        text("/core/metadata/author"),
        text("/core/metadata/shortname"),
    );
    let platform_ids: Vec<String> = json
        .pointer("/core/metadata/platform_ids")
        .and_then(serde_json::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let core_id = format!("{author}.{shortname}");
    let first = platform_ids.first().cloned().unwrap_or_default();
    let pjson = t
        .platform
        .iter()
        .find(|(n, _)| *n == format!("Platforms/{first}.json"))
        .and_then(|(_, b)| serde_json::from_slice::<serde_json::Value>(b).ok());
    let platform = pjson.map(|d| {
        let g = |k: &str| {
            d.pointer(&format!("/platform/{k}"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        PlatformEdit {
            id: first.clone(),
            name: g("name"),
            category: g("category"),
            manufacturer: g("manufacturer"),
            year: d
                .pointer("/platform/year")
                .and_then(serde_json::Value::as_u64)
                .and_then(|y| u32::try_from(y).ok()),
        }
    });
    let icon_png = t
        .core
        .iter()
        .find(|(n, _)| n == "icon.bin")
        .and_then(|(_, b)| crate::icon::decode_icon_bin(b).ok());
    let banner_png = t
        .platform
        .iter()
        .find(|(n, _)| *n == format!("Platforms/_images/{first}.bin"))
        .and_then(|(_, b)| crate::icon::decode_platform_image(b).ok());
    let mut files: Vec<(String, u64)> = t
        .core
        .iter()
        .map(|(n, b)| (format!("Cores/{core_id}/{n}"), b.len() as u64))
        .chain(t.platform.iter().map(|(n, b)| (n.clone(), b.len() as u64)))
        .collect();
    files.sort();
    Ok(TemplateView {
        core_id,
        shortname,
        author,
        description: text("/core/metadata/description"),
        url: text("/core/metadata/url"),
        version: text("/core/metadata/version"),
        date_release: text("/core/metadata/date_release"),
        firmware_required: text("/core/framework/version_required"),
        dock_supported: flag("/core/framework/dock/supported"),
        link_port: flag("/core/framework/hardware/link_port"),
        sleep_supported: flag("/core/framework/sleep_supported"),
        platform_ids,
        platform,
        files,
        icon_png,
        banner_png,
    })
}

/// SHA-256s of every converted bitstream the build records in `dir` list, so a later build can refuse a file that was already converted.
pub fn known_converted(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".build.json"))
        .filter_map(|e| serde_json::from_slice::<serde_json::Value>(&fs::read(e.path()).ok()?).ok())
        .filter_map(|v| {
            v.pointer("/bitstream/converted_sha256")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .collect()
}
