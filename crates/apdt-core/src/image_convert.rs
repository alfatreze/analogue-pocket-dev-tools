//! High-level PNG/JPEG <-> Analogue Pocket monochrome `.bin` conversion helpers.

use crate::{ErrorCode, TauError, icon};
use base64::Engine as _;
use std::{fs, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ImageSlot {
    /// Core list icon (`Cores/<id>/icon.bin`, 36x36, 2,592 bytes).
    Icon,
    /// Platform banner (`Platforms/_images/<platform>.bin`, 521x165, 171,930 bytes).
    PlatformBanner,
}

impl ImageSlot {
    pub fn dimensions(self) -> (u32, u32) {
        match self {
            ImageSlot::Icon => (36, 36),
            ImageSlot::PlatformBanner => (521, 165),
        }
    }

    pub fn byte_len(self) -> usize {
        let (w, h) = self.dimensions();
        (w as usize) * (h as usize) * 2
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ImageConvertPreview {
    pub slot: ImageSlot,
    pub width: u32,
    pub height: u32,
    pub bin_bytes: usize,
    pub preview_data_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BinInspectResult {
    pub slot: ImageSlot,
    pub width: u32,
    pub height: u32,
    pub bin_bytes: usize,
    pub preview_data_url: String,
}

pub fn encode_slot_bytes(
    source_bytes: &[u8],
    slot: ImageSlot,
    fit: icon::Fit,
) -> Result<Vec<u8>, TauError> {
    match slot {
        ImageSlot::Icon => icon::encode_icon_from_image(source_bytes, fit),
        ImageSlot::PlatformBanner => icon::encode_platform_image(source_bytes, fit),
    }
}

pub fn decode_bin_to_png(bin_bytes: &[u8]) -> Result<(ImageSlot, Vec<u8>), TauError> {
    if bin_bytes.len() == ImageSlot::Icon.byte_len() {
        let png = icon::decode_icon_bin(bin_bytes)?;
        Ok((ImageSlot::Icon, png))
    } else if bin_bytes.len() == ImageSlot::PlatformBanner.byte_len() {
        let png = icon::decode_platform_image(bin_bytes)?;
        Ok((ImageSlot::PlatformBanner, png))
    } else {
        Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!(
                "Unrecognized Pocket .bin size: {} bytes (expected 2,592 bytes for 36x36 icon or 171,930 bytes for 521x165 banner).",
                bin_bytes.len()
            ),
        ))
    }
}

pub fn preview_conversion(
    source_bytes: &[u8],
    slot: ImageSlot,
    fit: icon::Fit,
) -> Result<ImageConvertPreview, TauError> {
    let encoded = encode_slot_bytes(source_bytes, slot, fit)?;
    let (_, png) = decode_bin_to_png(&encoded)?;
    let (width, height) = slot.dimensions();
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    Ok(ImageConvertPreview {
        slot,
        width,
        height,
        bin_bytes: encoded.len(),
        preview_data_url: format!("data:image/png;base64,{b64}"),
    })
}

pub fn convert_to_pocket_bin(
    source_path: &Path,
    dest_path: &Path,
    slot: ImageSlot,
    fit: icon::Fit,
) -> Result<ImageConvertPreview, TauError> {
    let source_bytes = fs::read(source_path)?;
    let encoded = encode_slot_bytes(&source_bytes, slot, fit)?;
    if let Some(parent) = dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(dest_path, &encoded)?;
    let (_, png) = decode_bin_to_png(&encoded)?;
    let (width, height) = slot.dimensions();
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    Ok(ImageConvertPreview {
        slot,
        width,
        height,
        bin_bytes: encoded.len(),
        preview_data_url: format!("data:image/png;base64,{b64}"),
    })
}

/// Writes a Pocket `.bin` from the image the editor composed at exactly the slot's size
/// (a `data:image/png;base64,` URL), so what was shown is what is encoded.
pub fn convert_data_url_to_pocket_bin(
    data_url: &str,
    dest_path: &Path,
    slot: ImageSlot,
) -> Result<ImageConvertPreview, TauError> {
    let b64 = data_url
        .strip_prefix("data:image/png;base64,")
        .ok_or_else(|| TauError::e(ErrorCode::InvalidPathReference, "Expected a PNG data URL."))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|e| {
            TauError::e(
                ErrorCode::InvalidPathReference,
                format!("Bad image data: {e}"),
            )
        })?;
    let (w, h) = crate::image_edit::png_dimensions(&bytes)?;
    let (sw, sh) = slot.dimensions();
    if (w as u32, h as u32) != (sw, sh) {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("The composed image is {w}x{h}; this slot needs exactly {sw}x{sh}."),
        ));
    }
    let encoded = encode_slot_bytes(&bytes, slot, icon::Fit::Stretch)?;
    if let Some(parent) = dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(dest_path, &encoded)?;
    let (_, png) = decode_bin_to_png(&encoded)?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    Ok(ImageConvertPreview {
        slot,
        width: sw,
        height: sh,
        bin_bytes: encoded.len(),
        preview_data_url: format!("data:image/png;base64,{b64}"),
    })
}

const MAX_EDITOR_IMAGE_BYTES: u64 = 25 * 1024 * 1024;

/// Reads a PNG or JPEG as a `data:` URL for the image editor.
pub fn read_image_data_url(path: &Path) -> Result<String, TauError> {
    let len = fs::metadata(path)?.len();
    if len > MAX_EDITOR_IMAGE_BYTES {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("{} is larger than 25 MB.", path.display()),
        ));
    }
    let bytes = fs::read(path)?;
    let mime = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        "image/jpeg"
    } else {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            "The editor opens PNG and JPEG files only.",
        ));
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(format!("data:{mime};base64,{b64}"))
}

/// Writes the PNG the image editor produced (a `data:image/png;base64,` URL) to `dest`.
pub fn write_png_from_data_url(dest: &Path, data_url: &str) -> Result<(), TauError> {
    let b64 = data_url
        .strip_prefix("data:image/png;base64,")
        .ok_or_else(|| TauError::e(ErrorCode::InvalidPathReference, "Expected a PNG data URL."))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|e| {
            TauError::e(
                ErrorCode::InvalidPathReference,
                format!("Bad image data: {e}"),
            )
        })?;
    if !bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            "The edited image is not a PNG.",
        ));
    }
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(dest, bytes)?;
    Ok(())
}

pub fn inspect_pocket_bin(bin_path: &Path) -> Result<BinInspectResult, TauError> {
    let bytes = fs::read(bin_path)?;
    let (slot, png) = decode_bin_to_png(&bytes)?;
    let (width, height) = slot.dimensions();
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    Ok(BinInspectResult {
        slot,
        width,
        height,
        bin_bytes: bytes.len(),
        preview_data_url: format!("data:image/png;base64,{b64}"),
    })
}

pub fn export_pocket_bin_to_png(
    bin_path: &Path,
    dest_png_path: &Path,
) -> Result<BinInspectResult, TauError> {
    let bytes = fs::read(bin_path)?;
    let (slot, png) = decode_bin_to_png(&bytes)?;
    if let Some(parent) = dest_png_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(dest_png_path, &png)?;
    let (width, height) = slot.dimensions();
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    Ok(BinInspectResult {
        slot,
        width,
        height,
        bin_bytes: bytes.len(),
        preview_data_url: format!("data:image/png;base64,{b64}"),
    })
}
