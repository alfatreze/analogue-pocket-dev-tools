//! Tauri commands for the full Package Editor (`pkg_editor_*` + prefilled submit URL).

use super::read_prefs;
use apdt_core::{
    ErrorCode, TauError,
    builder::{self, TemplateSource},
    icon::Fit,
    image_convert::{self, ImageConvertPreview, ImageSlot},
    openfpga_submit::{self, FormattedSubmission, SubmissionDraft},
    package_editor::{self, PackageDocument, PackageSaveResult},
};
use std::path::Path;

fn known_from_prefs(app: &tauri::AppHandle) -> Vec<String> {
    read_prefs(app)
        .ok()
        .and_then(|p| p.builds_dir)
        .map(|d| builder::known_converted(Path::new(&d)))
        .unwrap_or_default()
}

fn sanitize_part(raw: &str) -> String {
    raw.trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[tauri::command(async)]
pub fn pkg_editor_open(source: TemplateSource) -> Result<PackageDocument, TauError> {
    package_editor::open_package(&source)
}

#[tauri::command(async)]
pub fn pkg_editor_save_zip(
    app: tauri::AppHandle,
    source: TemplateSource,
    edits: PackageDocument,
    dest_zip: String,
) -> Result<PackageSaveResult, TauError> {
    let known = known_from_prefs(&app);
    package_editor::save_package_zip_with_known(&source, &edits, Path::new(&dest_zip), &known)
}

#[tauri::command(async)]
pub fn pkg_editor_save_to_builds(
    app: tauri::AppHandle,
    source: TemplateSource,
    edits: PackageDocument,
    out_dir: Option<String>,
) -> Result<PackageSaveResult, TauError> {
    let dir = out_dir
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| read_prefs(&app).ok().and_then(|p| p.builds_dir))
        .ok_or_else(|| TauError {
            code: ErrorCode::InvalidPathReference,
            message: "Choose a Build folder on the Builds page first.".into(),
        })?;
    let known = builder::known_converted(Path::new(&dir));
    let author = sanitize_part(if edits.author.trim().is_empty() {
        "author"
    } else {
        &edits.author
    });
    let shortname = sanitize_part(if edits.shortname.trim().is_empty() {
        "core"
    } else {
        &edits.shortname
    });
    let version = sanitize_part(if edits.version.trim().is_empty() {
        "1.0.0"
    } else {
        &edits.version
    });
    let dest_zip = Path::new(&dir).join(format!("{author}.{shortname}_{version}.zip"));
    let res = package_editor::save_package_zip_with_known(&source, &edits, &dest_zip, &known)?;

    if let (Some(raw_sha), Some(conv_sha)) = (
        res.raw_bitstream_sha256.as_ref(),
        res.converted_bitstream_sha256.as_ref(),
    ) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let record_path =
            Path::new(&dir).join(format!("{author}.{shortname}_{version}.zip.build.json"));
        let record = serde_json::json!({
            "tool": format!("Analogue Pocket Dev Tools {}", env!("CARGO_PKG_VERSION")),
            "built_at": now,
            "core_id": res.core_id,
            "zip": dest_zip.file_name().map(|n| n.to_string_lossy()),
            "zip_sha256": res.sha256,
            "bitstream": {
                "input": edits.new_rbf_path.as_deref().and_then(|p| Path::new(p).file_name()).map(|n| n.to_string_lossy()),
                "raw_sha256": raw_sha,
                "converted_sha256": conv_sha,
            },
            "identity": {
                "shortname": edits.shortname.trim(),
                "version": edits.version.trim(),
                "date_release": edits.date_release.trim(),
            },
            "core_check": {
                "errors": res.lint.errors,
                "warnings": res.lint.warnings,
                "notes": res.lint.notes,
            }
        });
        if let Ok(bytes) = serde_json::to_vec_pretty(&record) {
            let _ = std::fs::write(record_path, bytes);
        }
    }

    Ok(res)
}

#[tauri::command(async)]
pub fn pkg_editor_preview_icon(
    source_path: String,
    fit: Fit,
) -> Result<ImageConvertPreview, TauError> {
    let bytes = std::fs::read(&source_path)?;
    image_convert::preview_conversion(&bytes, ImageSlot::Icon, fit)
}

#[tauri::command(async)]
pub fn pkg_editor_preview_banner(
    source_path: String,
    fit: Fit,
) -> Result<ImageConvertPreview, TauError> {
    let bytes = std::fs::read(&source_path)?;
    image_convert::preview_conversion(&bytes, ImageSlot::PlatformBanner, fit)
}

#[tauri::command(async)]
pub fn openfpga_prefilled_url(draft: SubmissionDraft) -> Result<FormattedSubmission, TauError> {
    openfpga_submit::prepare_submission(&draft)
}
