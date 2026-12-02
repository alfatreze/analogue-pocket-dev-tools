//! Multi-resolution report-code decoder (`pocket-testkit` TPG2/TPG1 grids,
//! dense 1x–4x QR codes, and Analogue Pocket screenshot trailer metadata).
//!
//! Decodes all three `pocket-testkit` carriers plus legacy Tau Alpha `TPG1`
//! 400×360 captures:
//! - **L** (`MODE_L`): lossless centered square block (`TPG2`, any screen size; or full-frame 400×360 `TPG1`)
//! - **R** (`MODE_R`): robust 2-bit/channel cell grid (`TPG2`, arbitrary cell sizes & resized copies with `native`; or 400×360 `TPG1`)
//! - **Q** (`Tier Q`): QR code (`rqrr`) with BT.601 luma and 1×–4× nearest-neighbor upscaling for 2 px modules
//!
//! Both lossless PNG screenshots and JPEG camera photos are supported (capped at 32 MiB).
//! Corrupt grid payloads fail loudly on CRC32 instead of returning guesses.

use crate::{ErrorCode, TauError, image};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use std::{borrow::Cow, fs::File, io::Read as _, path::Path};

pub const DEFAULT_W: usize = 400;
pub const DEFAULT_H: usize = 360;
pub const CELL: usize = 4;
pub const HDR: usize = 16;
pub const MODE_L: u8 = 0;
pub const MODE_R: u8 = 1;
/// A robust block needs at least this many cells on its short side.
pub const MIN_CELLS: usize = 8;
/// Robust cell sizes the decoder tries, default (4 px) first.
pub const CELLS: [usize; 12] = [4, 2, 3, 5, 6, 8, 10, 12, 16, 20, 24, 32];
pub const MAX_IMAGE_BYTES: u64 = 32 << 20;
const MIN_NATIVE_DIM: usize = 16;
const MAX_NATIVE_DIM: usize = 4096;

const MAGIC: &[u8; 4] = b"TPG2";
const MAGIC_V1: &[u8; 4] = b"TPG1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CarrierTier {
    L,
    R,
    Q,
}

impl CarrierTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::L => "L",
            Self::R => "R",
            Self::Q => "Q",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DecodeOptions {
    /// Original screen dimensions when decoding a resized copy (Tier R only).
    pub native: Option<(usize, usize)>,
    /// Cell sizes in pixels to probe for Tier R grids.
    pub cells: Vec<usize>,
}

impl Default for DecodeOptions {
    fn default() -> Self {
        Self {
            native: None,
            cells: CELLS.to_vec(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PocketScreenshotMeta {
    pub author: String,
    pub core: String,
    pub version: String,
    pub file: String,
    pub platform_id: String,
    pub platform_name: String,
    pub png_bytes: usize,
    pub thumbnail: (u16, u16),
    pub image2: (u16, u16),
    pub consistent: bool,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DecodedReportCode {
    pub tier: CarrierTier,
    pub width: usize,
    pub height: usize,
    pub bytes_len: usize,
    pub payload_utf8: Option<String>,
    pub payload_json: Option<serde_json::Value>,
    pub payload_base64: String,
    pub taud_report: Option<crate::taud::TaudReport>,
    pub pocket_meta: Option<PocketScreenshotMeta>,
}

fn base_l(i: usize) -> usize {
    if i < 5 {
        64 + 16 * i
    } else {
        128 + 32 * (i - 4)
    }
}

fn base_r(i: usize) -> usize {
    if i < 4 { 20 + 4 * i } else { 32 + 8 * (i - 3) }
}

fn ladder(cap: usize, base: fn(usize) -> usize) -> Vec<usize> {
    let mut v = Vec::new();
    let mut i = 0;
    while base(i) < cap {
        v.push(base(i));
        i += 1;
    }
    v.push(cap);
    v
}

/// Block sides in pixels for mode L on a `w` × `h` screen.
pub fn ladder_l(w: usize, h: usize) -> Vec<usize> {
    let cap = w.min(h);
    if cap == 0 {
        return Vec::new();
    }
    ladder(cap, base_l)
}

/// Block sides in cells for mode R, or `None` if the screen is too small for `cell`-px cells.
pub fn ladder_r(w: usize, h: usize, cell: usize) -> Option<Vec<usize>> {
    if cell == 0 || w.min(h) / cell < MIN_CELLS {
        return None;
    }
    Some(ladder(w.min(h) / cell, base_r))
}

fn units(side: usize, mode: u8) -> usize {
    if mode == MODE_L {
        side * side * 2
    } else {
        side * side * 6 / 8
    }
}

/// Payload capacity in bytes for a mode on a `w` × `h` screen (0 if unusable).
pub fn capacity(mode: u8, w: usize, h: usize, cell: usize) -> usize {
    let side = if mode == MODE_L {
        let cap = w.min(h);
        (cap > 0).then_some(cap)
    } else {
        ladder_r(w, h, cell).and_then(|l| l.last().copied())
    };
    side.map_or(0, |s| units(s, mode).saturating_sub(HDR))
}

fn parse_header(
    head: &[u8],
    mode: u8,
    magic: &[u8; 4],
    cap: usize,
    flag: u8,
) -> Result<Option<(usize, u32)>, TauError> {
    if head.len() < HDR
        || &head[..4] != magic
        || head[4] != mode
        || head[5] != flag
        || head[6] != 0
        || head[7] != 0
    {
        return Ok(None);
    }
    let n = u32::from_be_bytes([head[8], head[9], head[10], head[11]]) as usize;
    let crc = u32::from_be_bytes([head[12], head[13], head[14], head[15]]);
    if n > cap {
        return Err(damaged("the pixel grid header length is impossible"));
    }
    Ok(Some((n, crc)))
}

fn damaged(what: &str) -> TauError {
    TauError::e(
        ErrorCode::Io,
        format!("{what} (the picture was altered or cropped, or too much damage)"),
    )
}

fn check(raw: &[u8], n: usize, crc: u32, what: &str) -> Result<Vec<u8>, TauError> {
    if raw.len() != n || crc32fast::hash(raw) != crc {
        return Err(damaged(&format!("{what}: CRC mismatch")));
    }
    Ok(raw.to_vec())
}

fn rgb565(px: &[u8]) -> u16 {
    ((px[0] as u16 >> 3) << 11) | ((px[1] as u16 >> 2) << 5) | (px[2] as u16 >> 3)
}

fn lossless_stream(
    rgb: &[u8],
    stride: usize,
    x0: usize,
    y0: usize,
    side: usize,
    bytes: usize,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes + 1);
    'rows: for y in 0..side {
        for x in 0..side {
            if out.len() >= bytes {
                break 'rows;
            }
            let v = rgb565(&rgb[((y0 + y) * stride + x0 + x) * 3..][..3]);
            out.push((v >> 8) as u8);
            out.push(v as u8);
        }
    }
    out
}

fn robust_stream(
    img: &[u8],
    stride: usize,
    x0: usize,
    y0: usize,
    side: usize,
    cell: usize,
    cells: usize,
) -> Vec<u8> {
    let m = cell / 4;
    let (lo, hi) = (m, cell - m);
    let count = ((hi - lo) * (hi - lo)) as f32;
    let mut bits: Vec<u8> = Vec::with_capacity(cells * 6);
    for i in 0..cells.min(side * side) {
        let (cx, cy) = (i % side, i / side);
        for c in 0..3 {
            let mut sum = 0u32;
            for dy in lo..hi {
                for dx in lo..hi {
                    sum +=
                        img[((y0 + cy * cell + dy) * stride + x0 + cx * cell + dx) * 3 + c] as u32;
                }
            }
            let level = (((sum as f32 / count) / 85.0).round_ties_even() as i32).clamp(0, 3) as u8;
            bits.push(level >> 1);
            bits.push(level & 1);
        }
    }
    bits.as_chunks::<8>()
        .0
        .iter()
        .map(|b| b.iter().fold(0u8, |a, &bit| (a << 1) | bit))
        .collect()
}

fn axis_weights(src: usize, dst: usize) -> Vec<Vec<(usize, f32)>> {
    let mut out = Vec::with_capacity(dst);
    let scale = src as f32 / dst as f32;
    if dst < src {
        for i in 0..dst {
            let (a, b) = (i as f32 * scale, (i + 1) as f32 * scale);
            let mut ws = Vec::new();
            let mut total = 0.0f32;
            for s in (a.floor() as usize)..(b.ceil() as usize).min(src) {
                let w = (b.min(s as f32 + 1.0) - a.max(s as f32)).max(0.0);
                if w > 0.0 {
                    ws.push((s, w));
                    total += w;
                }
            }
            if total > 0.0 {
                for p in &mut ws {
                    p.1 /= total;
                }
            }
            out.push(ws);
        }
    } else {
        for i in 0..dst {
            let pos = (i as f32 + 0.5) * scale - 0.5;
            let i0 = pos.floor();
            let f = pos - i0;
            let a = (i0.max(0.0) as usize).min(src - 1);
            let b = ((i0 + 1.0).max(0.0) as usize).min(src - 1);
            out.push(vec![(a, 1.0 - f), (b, f)]);
        }
    }
    out
}

fn resize_rgb(rgb: &[u8], w: usize, h: usize, sw: usize, sh: usize) -> Vec<u8> {
    let (wx, wy) = (axis_weights(w, sw), axis_weights(h, sh));
    let mut tmp = vec![0f32; sw * h * 3];
    for y in 0..h {
        for (x, ws) in wx.iter().enumerate() {
            for c in 0..3 {
                tmp[(y * sw + x) * 3 + c] = ws
                    .iter()
                    .map(|&(s, wt)| rgb[(y * w + s) * 3 + c] as f32 * wt)
                    .sum();
            }
        }
    }
    let mut out = vec![0u8; sw * sh * 3];
    for (y, ws) in wy.iter().enumerate() {
        for x in 0..sw {
            for c in 0..3 {
                let v: f32 = ws
                    .iter()
                    .map(|&(s, wt)| tmp[(s * sw + x) * 3 + c] * wt)
                    .sum();
                out[(y * sw + x) * 3 + c] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

fn validate_dims(w: usize, h: usize) -> Result<(), TauError> {
    if !(MIN_NATIVE_DIM..=MAX_NATIVE_DIM).contains(&w)
        || !(MIN_NATIVE_DIM..=MAX_NATIVE_DIM).contains(&h)
    {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!(
                "native screen dimensions {w}x{h} must each be between {MIN_NATIVE_DIM} and {MAX_NATIVE_DIM}"
            ),
        ));
    }
    Ok(())
}

fn try_size(
    rgb: &[u8],
    w: usize,
    h: usize,
    size: (usize, usize),
    cells: &[usize],
) -> Result<Option<(CarrierTier, Vec<u8>)>, TauError> {
    let (sw, sh) = size;
    let exact = (w, h) == size;
    if exact {
        for s in ladder_l(sw, sh) {
            let (x0, y0) = ((sw - s) / 2, (sh - s) / 2);
            let head = lossless_stream(rgb, sw, x0, y0, s, HDR);
            if let Some((n, crc)) =
                parse_header(&head, MODE_L, MAGIC, capacity(MODE_L, sw, sh, CELL), 0)?
            {
                let all = lossless_stream(rgb, sw, x0, y0, s, HDR + n);
                let body = all.get(HDR..(HDR + n).min(all.len())).unwrap_or(&[]);
                return check(body, n, crc, "TPG2 mode L").map(|p| Some((CarrierTier::L, p)));
            }
        }
        if size == (DEFAULT_W, DEFAULT_H) {
            let mut all = Vec::with_capacity(sw * sh * 2);
            for i in 0..sw * sh {
                let v = rgb565(&rgb[i * 3..][..3]);
                all.push((v >> 8) as u8);
                all.push(v as u8);
            }
            if let Some((n, crc)) = parse_header(&all, MODE_L, MAGIC_V1, sw * sh * 2 - HDR, 0)? {
                return check(&all[HDR..HDR + n], n, crc, "TPG1 mode L")
                    .map(|p| Some((CarrierTier::L, p)));
            }
        }
    }

    let img: Cow<[u8]> = if exact {
        Cow::Borrowed(rgb)
    } else {
        validate_dims(sw, sh)?;
        Cow::Owned(resize_rgb(rgb, w, h, sw, sh))
    };

    for &cell in cells {
        let Some(ladder) = ladder_r(sw, sh, cell) else {
            continue;
        };
        let Ok(flag) = u8::try_from(cell).map(|c| if cell == CELL { 0 } else { c }) else {
            continue;
        };
        for s in ladder {
            let px = s * cell;
            let (x0, y0) = ((sw - px) / 2, (sh - px) / 2);
            let head = robust_stream(&img, sw, x0, y0, s, cell, (HDR * 8).div_ceil(6));
            if let Some((n, crc)) =
                parse_header(&head, MODE_R, MAGIC, capacity(MODE_R, sw, sh, cell), flag)?
            {
                let all = robust_stream(&img, sw, x0, y0, s, cell, s * s);
                let body = all.get(HDR..(HDR + n).min(all.len())).unwrap_or(&[]);
                return check(body, n, crc, "TPG2 mode R").map(|p| Some((CarrierTier::R, p)));
            }
        }
    }

    if size == (DEFAULT_W, DEFAULT_H) {
        let (gw, gh) = (sw / CELL, sh / CELL);
        let all = robust_stream(&img, sw, 0, 0, gw, CELL, gw * gh);
        if let Some((n, crc)) = parse_header(&all, MODE_R, MAGIC_V1, gw * gh * 6 / 8 - HDR, 0)? {
            return check(&all[HDR..HDR + n], n, crc, "TPG1 mode R")
                .map(|p| Some((CarrierTier::R, p)));
        }
    }

    Ok(None)
}

/// Decodes a Tier L or Tier R pixel grid from packed RGB (`w * h * 3` bytes) at any screen size.
///
/// `Ok(None)`: no pixel grid found. `Err`: a grid header was found but failed its CRC or bounds,
/// or explicit `opts.native` dimensions were invalid.
pub fn decode_grid_rgb(
    w: usize,
    h: usize,
    rgb: &[u8],
    opts: &DecodeOptions,
) -> Result<Option<(CarrierTier, Vec<u8>)>, TauError> {
    if w == 0 || h == 0 || rgb.len() < w.saturating_mul(h).saturating_mul(3) {
        return Ok(None);
    }
    let mut sizes = match opts.native {
        Some((nw, nh)) => {
            validate_dims(nw, nh)?;
            vec![(nw, nh)]
        }
        None => vec![(w, h)],
    };
    if opts.native.is_none() && (w, h) != (DEFAULT_W, DEFAULT_H) {
        sizes.push((DEFAULT_W, DEFAULT_H));
    }
    for size in sizes {
        if let Some(found) = try_size(rgb, w, h, size, &opts.cells)? {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// Backwards-compatible grid decoder using default options (`native: None`, standard cell ladder).
pub fn decode_rgb(width: usize, height: usize, rgb: &[u8]) -> Result<Option<Vec<u8>>, TauError> {
    Ok(decode_grid_rgb(width, height, rgb, &DecodeOptions::default())?.map(|(_, bytes)| bytes))
}

fn luma_bt601(w: usize, h: usize, rgb: &[u8]) -> Vec<u8> {
    (0..w * h)
        .map(|i| {
            let p = &rgb[i * 3..i * 3 + 3];
            ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8
        })
        .collect()
}

fn try_qr_grey(w: usize, h: usize, grey: &[u8]) -> Option<Vec<u8>> {
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| grey[y * w + x]);
    for grid in prepared.detect_grids() {
        let mut out = Vec::new();
        if grid.decode_to(&mut out).is_ok() {
            return Some(out);
        }
    }
    None
}

/// Decodes a Tier Q QR code from packed RGB (`w * h * 3` bytes), retrying 1×–4× nearest-neighbor
/// upscaling for dense 2 px-module screenshots.
pub fn decode_qr_rgb(w: usize, h: usize, rgb: &[u8]) -> Result<Option<Vec<u8>>, TauError> {
    if w == 0 || h == 0 || rgb.len() < w.saturating_mul(h).saturating_mul(3) {
        return Ok(None);
    }
    let g = luma_bt601(w, h, rgb);
    for scale in 1..=4usize {
        let found = if scale == 1 {
            try_qr_grey(w, h, &g)
        } else {
            let (sw, sh) = (w * scale, h * scale);
            let big: Vec<u8> = (0..sw * sh)
                .map(|i| g[(i / sw / scale) * w + (i % sw) / scale])
                .collect();
            try_qr_grey(sw, sh, &big)
        };
        if let Some(payload) = found {
            return Ok(Some(payload));
        }
    }
    Ok(None)
}

/// Decodes raw PNG or JPEG bytes into `(width, height, packed_rgb8)`.
pub fn decode_image_bytes(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>), TauError> {
    let (w, h, rgb) = image::decode_source_image(bytes)?;
    Ok((w as usize, h as usize, rgb))
}

/// Reads a PNG or JPEG file (capped at 32 MiB) and returns `(width, height, packed_rgb8, raw_bytes)`.
pub fn read_image_rgb(path: &Path) -> Result<(usize, usize, Vec<u8>, Vec<u8>), TauError> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("report image '{}' is not a file", path.display()),
        ));
    }
    if meta.len() > MAX_IMAGE_BYTES {
        return Err(TauError::e(
            ErrorCode::Io,
            format!(
                "report image '{}' exceeds {} MiB limit",
                path.display(),
                MAX_IMAGE_BYTES >> 20
            ),
        ));
    }
    let mut raw = Vec::new();
    File::open(path)?
        .take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_IMAGE_BYTES {
        return Err(TauError::e(
            ErrorCode::Io,
            format!(
                "report image '{}' exceeds {} MiB limit",
                path.display(),
                MAX_IMAGE_BYTES >> 20
            ),
        ));
    }
    let (w, h, rgb) = decode_image_bytes(&raw)?;
    Ok((w, h, rgb, raw))
}

/// PNG/JPEG file to `(width, height, packed_rgb8)` — preserves legacy signature while supporting JPEG.
pub fn read_png_rgb(path: &Path) -> Result<(usize, usize, Vec<u8>), TauError> {
    let (w, h, rgb, _) = read_image_rgb(path)?;
    Ok((w, h, rgb))
}

/// Reads the pixel-grid record from a PNG or JPEG screenshot; `Ok(None)` when it has no grid.
pub fn read_record(path: impl AsRef<Path>) -> Result<Option<Vec<u8>>, TauError> {
    let (w, h, rgb, _) = read_image_rgb(path.as_ref())?;
    decode_rgb(w, h, &rgb)
}

fn png_end_offset(bytes: &[u8]) -> Option<usize> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let mut i = 8usize;
    while i + 12 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[i..i + 4].try_into().ok()?) as usize;
        let next = i.checked_add(12)?.checked_add(len)?;
        if next > bytes.len() {
            return None;
        }
        if &bytes[i + 4..i + 8] == b"IEND" {
            return Some(next);
        }
        i = next;
    }
    None
}

fn nul_utf8(slice: &[u8]) -> String {
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).into_owned()
}

/// Parses the Analogue Pocket screenshot trailer (` IPA` thumbnail + full copy + `\x01RPA`
/// 600-byte footer appended after PNG `IEND`), returning `None` for plain PNGs/JPEGs.
pub fn parse_pocket_screenshot_meta(bytes: &[u8]) -> Option<PocketScreenshotMeta> {
    const MAGIC_IMG: &[u8; 4] = b" IPA";
    const MAGIC_FOOT: &[u8; 4] = b"\x01RPA";
    const FOOTER_LEN: usize = 600;

    let end = png_end_offset(bytes)?;
    let t = bytes.get(end..)?;
    if t.get(..4)? != MAGIC_IMG {
        return None;
    }
    let wa = u16::from_le_bytes(t.get(4..6)?.try_into().ok()?);
    let ha = u16::from_le_bytes(t.get(6..8)?.try_into().ok()?);
    let a_bytes = (wa as usize).checked_mul(ha as usize)?.checked_mul(4)?;
    let a_end = 8usize.checked_add(a_bytes)?;

    if t.get(a_end..a_end.checked_add(4)?)? != MAGIC_IMG {
        return None;
    }
    let wb = u16::from_le_bytes(t.get(a_end + 4..a_end + 6)?.try_into().ok()?);
    let hb = u16::from_le_bytes(t.get(a_end + 6..a_end + 8)?.try_into().ok()?);
    let b_bytes = (wb as usize).checked_mul(hb as usize)?.checked_mul(4)?;
    let b_end = a_end.checked_add(8)?.checked_add(b_bytes)?;

    let foot = t.get(b_end..)?;
    if foot.len() < FOOTER_LEN || foot.get(..4)? != MAGIC_FOOT {
        return None;
    }
    let png_len = u32::from_le_bytes(foot.get(4..8)?.try_into().ok()?) as usize;
    let off_b = u32::from_le_bytes(foot.get(8..12)?.try_into().ok()?) as usize;
    let size_b = u32::from_le_bytes(foot.get(12..16)?.try_into().ok()?) as usize;

    Some(PocketScreenshotMeta {
        author: nul_utf8(foot.get(72..104)?),
        core: nul_utf8(foot.get(104..136)?),
        version: nul_utf8(foot.get(136..168)?),
        file: nul_utf8(foot.get(168..200)?),
        platform_id: nul_utf8(foot.get(424..440)?),
        platform_name: nul_utf8(foot.get(440..472)?),
        png_bytes: end,
        thumbnail: (wa, ha),
        image2: (wb, hb),
        consistent: png_len == end
            && off_b == end + a_end
            && size_b == 8 + b_bytes
            && foot.len() == FOOTER_LEN,
    })
}

/// Decodes any `pocket-testkit` (Tier L / R / Q, any screen resolution) or Tau Alpha report image.
pub fn decode_report_code_file(
    path: &Path,
    opts: &DecodeOptions,
) -> Result<DecodedReportCode, TauError> {
    let (w, h, rgb, raw_bytes) = read_image_rgb(path)?;
    let pocket_meta = parse_pocket_screenshot_meta(&raw_bytes);

    let (tier, payload) = if let Some((tier, bytes)) = decode_grid_rgb(w, h, &rgb, opts)? {
        (tier, bytes)
    } else if let Some(bytes) = decode_qr_rgb(w, h, &rgb)? {
        (CarrierTier::Q, bytes)
    } else {
        return Err(TauError::e(
            ErrorCode::NoQrCodeFound,
            "no pixel grid or QR code found in this image",
        ));
    };

    let bytes_len = payload.len();
    let payload_base64 = BASE64_STANDARD.encode(&payload);
    let payload_utf8 = String::from_utf8(payload.clone()).ok();
    let payload_json = payload_utf8
        .as_deref()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok());
    let taud_report = if payload.starts_with(b"TD") {
        crate::taud::parse_record(&payload).ok()
    } else {
        payload_utf8
            .as_deref()
            .and_then(|s| crate::taud::parse_text(s).ok())
    };

    Ok(DecodedReportCode {
        tier,
        width: w,
        height: h,
        bytes_len,
        payload_utf8,
        payload_json,
        payload_base64,
        taud_report,
        pocket_meta,
    })
}
