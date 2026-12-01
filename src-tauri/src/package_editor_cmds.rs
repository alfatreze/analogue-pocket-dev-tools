//! Tauri commands for the full Package Editor (`pkg_editor_*` + prefilled submit URL).

use apdt_core::{
    TauError,
    builder::TemplateSource,
    icon::Fit,
    image_convert::{self, ImageConvertPreview, ImageSlot},
    openfpga_submit::{self, FormattedSubmission, SubmissionDraft},
    package_editor::{self, PackageDocument, PackageSaveResult},
};
use std::path::Path;

#[tauri::command(async)]
pub fn pkg_editor_open(source: TemplateSource) -> Result<PackageDocument, TauError> {
    package_editor::open_package(&source)
}

#[tauri::command(async)]
pub fn pkg_editor_save_zip(
    source: TemplateSource,
    edits: PackageDocument,
    dest_zip: String,
) -> Result<PackageSaveResult, TauError> {
    package_editor::save_package_zip(&source, &edits, Path::new(&dest_zip))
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
