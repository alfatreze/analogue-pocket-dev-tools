//! Tauri commands for Pocket diagnostics, persisted settings, Check QR/TPG
//! screenshot decoding, screenshots gallery, and core/platform icons.

use apdt_core::{ErrorCode, TauError};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Serialize;
use std::path::Path;

#[tauri::command(async)]
pub fn read_persisted_settings(
    path: String,
) -> Result<Vec<apdt_core::diag::PersistedSetting>, TauError> {
    apdt_core::diag::read_persisted_settings(path)
}

#[tauri::command(async)]
pub fn read_check_summary(path: String) -> Result<Option<apdt_core::diag::CheckSummary>, TauError> {
    match apdt_core::diag::read_check_summary(path) {
        Ok(summary) => Ok(Some(summary)),
        Err(error) if error.code() == ErrorCode::NotACheckSummary => Ok(None),
        Err(error) => Err(error),
    }
}

#[tauri::command(async)]
pub fn read_qr_report(path: String) -> Result<Option<apdt_core::taud::TaudReport>, TauError> {
    match apdt_core::taud::read_screenshot_report(Path::new(&path)) {
        Ok(report) => Ok(Some(report)),
        Err(error) if error.code() == ErrorCode::NoQrCodeFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[tauri::command(async)]
pub fn list_screenshots(
    card: String,
) -> Result<Vec<apdt_core::screenshots::ScreenshotEntry>, TauError> {
    apdt_core::screenshots::list_screenshots(Path::new(&card))
}

#[tauri::command(async)]
pub fn read_image_data_url(path: String) -> Result<String, TauError> {
    let bytes = std::fs::read(&path)?;
    let mime = match Path::new(&path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        _ => "image/png",
    };
    Ok(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

#[derive(Serialize)]
pub(super) struct DiagView {
    reading: apdt_core::diagnostics::DiagReading,
    summary: String,
}

#[tauri::command(async)]
pub fn diag_read(card: String) -> Result<DiagView, TauError> {
    let reading = apdt_core::diagnostics::read(Path::new(&card), 0)?;
    let summary = apdt_core::diagnostics::summary_markdown(&reading);
    Ok(DiagView { reading, summary })
}

#[tauri::command(async)]
pub fn diag_zip(card: String, dest_dir: String) -> Result<String, TauError> {
    let reading = apdt_core::diagnostics::read(Path::new(&card), 0)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path =
        apdt_core::diagnostics::create_zip(&reading, Path::new(&card), Path::new(&dest_dir), now)?;
    Ok(path.to_string_lossy().into_owned())
}

#[tauri::command(async)]
pub fn read_core_icon(card: String, core_id: String) -> Result<Option<String>, TauError> {
    let path = Path::new(&card)
        .join("Cores")
        .join(&core_id)
        .join("icon.bin");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(TauError::from(error)),
    };
    let png_bytes = apdt_core::icon::decode_icon_bin(&bytes)?;
    Ok(Some(format!(
        "data:image/png;base64,{}",
        STANDARD.encode(png_bytes)
    )))
}

#[tauri::command(async)]
pub fn read_platform_image(card: String, platform: String) -> Result<Option<String>, TauError> {
    let path = Path::new(&card)
        .join("Platforms")
        .join("_images")
        .join(format!("{platform}.bin"));
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(TauError::from(error)),
    };
    let png_bytes = apdt_core::icon::decode_platform_image(&bytes)?;
    Ok(Some(format!(
        "data:image/png;base64,{}",
        STANDARD.encode(png_bytes)
    )))
}

#[tauri::command(async)]
pub fn describe_persisted_layout(
    path: String,
) -> Result<Option<apdt_core::persist_layout::LayoutView>, TauError> {
    let components: Vec<String> = Path::new(&path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let core = components
        .iter()
        .position(|c| c == "Settings")
        .and_then(|i| components.get(i + 1));
    let is_tau = core.is_some_and(|c| {
        let l = c.to_ascii_lowercase();
        l == "alfatreze.tau" || l.starts_with("alfatreze.tau ") || l.starts_with("alfatreze.tau_")
    });
    if !is_tau {
        return Ok(None);
    }
    let settings = apdt_core::diag::read_persisted_settings(&path)?;
    Ok(Some(apdt_core::persist_layout::describe(&settings)))
}
