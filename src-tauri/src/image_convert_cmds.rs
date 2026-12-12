//! Tauri commands for converting PNG/JPEG images to Analogue Pocket monochrome
//! `.bin` assets (`icon.bin` 36x36, `platform.bin` 521x165) and inspecting/exporting `.bin`.

use apdt_core::{
    TauError,
    icon::Fit,
    image_convert::{self, BinInspectResult, ImageConvertPreview, ImageSlot},
};
use serde::Serialize;
use std::path::Path;

#[tauri::command(async)]
pub fn pocket_image_preview(
    source_path: String,
    slot: ImageSlot,
    fit: Fit,
) -> Result<ImageConvertPreview, TauError> {
    let bytes = std::fs::read(&source_path)?;
    image_convert::preview_conversion(&bytes, slot, fit)
}

/// The image as a data URL for the in-app editor.
#[tauri::command(async)]
pub fn pocket_image_read_data_url(path: String) -> Result<String, TauError> {
    image_convert::read_image_data_url(Path::new(&path))
}

/// Writes a `.bin` from the PNG the editor composed at exactly the slot's size.
#[tauri::command(async)]
pub fn pocket_image_convert_data_url(
    dest_path: String,
    data_url: String,
    slot: ImageSlot,
) -> Result<ImageConvertPreview, TauError> {
    image_convert::convert_data_url_to_pocket_bin(&data_url, Path::new(&dest_path), slot)
}

/// Saves the editor's PNG (data URL) to `dest_path`.
#[tauri::command(async)]
pub fn pocket_image_save_png(dest_path: String, data_url: String) -> Result<String, TauError> {
    image_convert::write_png_from_data_url(Path::new(&dest_path), &data_url)?;
    Ok(dest_path)
}

#[tauri::command(async)]
pub fn pocket_image_convert(
    source_path: String,
    dest_path: String,
    slot: ImageSlot,
    fit: Fit,
) -> Result<ImageConvertPreview, TauError> {
    image_convert::convert_to_pocket_bin(Path::new(&source_path), Path::new(&dest_path), slot, fit)
}

#[derive(Serialize)]
pub struct BatchItemResult {
    pub source_path: String,
    pub dest_path: String,
    pub ok: bool,
    pub preview: Option<ImageConvertPreview>,
    pub error: Option<String>,
}

#[tauri::command(async)]
pub fn pocket_image_batch_convert(
    sources: Vec<String>,
    dest_dir: String,
    slot: ImageSlot,
    fit: Fit,
) -> Result<Vec<BatchItemResult>, TauError> {
    let out_dir = Path::new(&dest_dir);
    std::fs::create_dir_all(out_dir)?;
    let mut results = Vec::with_capacity(sources.len());
    for src in sources {
        let p = Path::new(&src);
        let stem = p
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("converted");
        let dest = out_dir.join(format!("{stem}.bin"));
        match image_convert::convert_to_pocket_bin(p, &dest, slot, fit) {
            Ok(preview) => results.push(BatchItemResult {
                source_path: src,
                dest_path: dest.to_string_lossy().into_owned(),
                ok: true,
                preview: Some(preview),
                error: None,
            }),
            Err(e) => results.push(BatchItemResult {
                source_path: src,
                dest_path: dest.to_string_lossy().into_owned(),
                ok: false,
                preview: None,
                error: Some(e.message),
            }),
        }
    }
    Ok(results)
}

#[tauri::command(async)]
pub fn pocket_bin_inspect(bin_path: String) -> Result<BinInspectResult, TauError> {
    image_convert::inspect_pocket_bin(Path::new(&bin_path))
}

#[tauri::command(async)]
pub fn pocket_bin_export_png(
    bin_path: String,
    dest_png_path: String,
) -> Result<BinInspectResult, TauError> {
    image_convert::export_pocket_bin_to_png(Path::new(&bin_path), Path::new(&dest_png_path))
}
