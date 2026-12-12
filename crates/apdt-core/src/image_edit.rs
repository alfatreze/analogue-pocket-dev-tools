//! Scriptable pixel-exact image edits (the same operations as the app's image editor), for the
//! CLI and MCP. Works on RGBA pixels with nearest-neighbour sampling only, so small sprites are
//! never smoothed. Operations are short strings applied in order, e.g. `invert`,
//! `crop:2,2,32,32`, `fit:icon`, `threshold:128`.

use crate::{ErrorCode, TauError, image_convert};
use std::{fs, path::Path};

pub const MAX_SIDE: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgba {
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EditResult {
    pub dest: String,
    pub width: usize,
    pub height: usize,
    pub ops_applied: Vec<String>,
}

fn bad(msg: impl Into<String>) -> TauError {
    TauError::e(ErrorCode::InvalidPathReference, msg)
}

impl Rgba {
    fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            data: vec![0; w * h * 4],
        }
    }
    fn px(&self, x: usize, y: usize) -> [u8; 4] {
        let i = (y * self.w + x) * 4;
        [
            self.data[i],
            self.data[i + 1],
            self.data[i + 2],
            self.data[i + 3],
        ]
    }
    fn set(&mut self, x: usize, y: usize, p: [u8; 4]) {
        let i = (y * self.w + x) * 4;
        self.data[i..i + 4].copy_from_slice(&p);
    }
}

/// Reads a PNG, JPEG or Pocket `.bin` (icon or banner) as RGBA.
pub fn load(path: &Path) -> Result<Rgba, TauError> {
    let bytes = fs::read(path)?;
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        return decode_png(&bytes);
    }
    if bytes.starts_with(&[0xFF, 0xD8]) {
        let (w, h, rgb) = crate::image::decode_source_image(&bytes)?;
        let mut data = Vec::with_capacity(rgb.len() / 3 * 4);
        for p in rgb.as_chunks::<3>().0 {
            data.extend_from_slice(&[p[0], p[1], p[2], 255]);
        }
        return Ok(Rgba {
            w: w as usize,
            h: h as usize,
            data,
        });
    }
    let (_, png) = image_convert::decode_bin_to_png(&bytes).map_err(|_| {
        bad(format!(
            "{} is not a PNG, JPEG or Pocket .bin image.",
            path.display()
        ))
    })?;
    decode_png(&png)
}

fn decode_png(bytes: &[u8]) -> Result<Rgba, TauError> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec
        .read_info()
        .map_err(|e| TauError::e(ErrorCode::Io, format!("PNG: {e}")))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| TauError::e(ErrorCode::Io, "PNG: too large"))?;
    let mut buf = vec![0u8; size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| TauError::e(ErrorCode::Io, format!("PNG: {e}")))?;
    let (w, h) = (info.width as usize, info.height as usize);
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(bad(format!(
            "image is {w}x{h}; the editor handles up to {MAX_SIDE} px per side."
        )));
    }
    let mut data = Vec::with_capacity(w * h * 4);
    let raw = &buf[..info.buffer_size()];
    match info.color_type {
        png::ColorType::Grayscale => raw
            .iter()
            .for_each(|&v| data.extend_from_slice(&[v, v, v, 255])),
        png::ColorType::GrayscaleAlpha => raw
            .as_chunks::<2>()
            .0
            .iter()
            .for_each(|p| data.extend_from_slice(&[p[0], p[0], p[0], p[1]])),
        png::ColorType::Rgb => raw
            .as_chunks::<3>()
            .0
            .iter()
            .for_each(|p| data.extend_from_slice(&[p[0], p[1], p[2], 255])),
        png::ColorType::Rgba => data.extend_from_slice(raw),
        png::ColorType::Indexed => return Err(TauError::e(ErrorCode::Io, "PNG: not expanded")),
    }
    Ok(Rgba { w, h, data })
}

/// Width and height of a PNG without decoding its pixels.
pub fn png_dimensions(bytes: &[u8]) -> Result<(usize, usize), TauError> {
    let reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .map_err(|e| TauError::e(ErrorCode::Io, format!("PNG: {e}")))?;
    let i = reader.info();
    Ok((i.width as usize, i.height as usize))
}

pub fn save_png(img: &Rgba, dest: &Path) -> Result<(), TauError> {
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, img.w as u32, img.h as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc
            .write_header()
            .map_err(|e| TauError::e(ErrorCode::Io, format!("PNG: {e}")))?;
        w.write_image_data(&img.data)
            .map_err(|e| TauError::e(ErrorCode::Io, format!("PNG: {e}")))?;
    }
    fs::write(dest, out)?;
    Ok(())
}

fn num<T: std::str::FromStr>(s: &str, what: &str) -> Result<T, TauError> {
    s.trim()
        .parse()
        .map_err(|_| bad(format!("{what}: '{s}' is not a number.")))
}

fn size_arg(s: &str) -> Result<(usize, usize), TauError> {
    let (w, h) = match s.trim().to_ascii_lowercase().as_str() {
        "icon" => (36, 36),
        "platform" | "banner" => (521, 165),
        other => {
            let (a, b) = other
                .split_once('x')
                .ok_or_else(|| bad(format!("size '{s}': expected WxH, icon or platform.")))?;
            (num(a, "width")?, num(b, "height")?)
        }
    };
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err(bad(format!(
            "size {w}x{h} must be 1..={MAX_SIDE} per side."
        )));
    }
    Ok((w, h))
}

/// `#rrggbb` (or `rrggbb`); `clear` is a transparent pixel.
fn colour_arg(s: &str) -> Result<[u8; 4], TauError> {
    let t = s.trim();
    if t.eq_ignore_ascii_case("clear") {
        return Ok([0, 0, 0, 0]);
    }
    let h = t.trim_start_matches('#');
    if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(bad(format!("colour '{s}': expected #rrggbb or clear.")));
    }
    let n = u32::from_str_radix(h, 16).unwrap_or(0);
    Ok([(n >> 16) as u8, (n >> 8) as u8, n as u8, 255])
}

fn scale_nearest(
    src: &Rgba,
    dw: usize,
    dh: usize,
    cw: usize,
    ch: usize,
    ox: usize,
    oy: usize,
) -> Rgba {
    let mut out = Rgba::new(cw, ch);
    for y in 0..dh {
        let sy = (((y as f64 + 0.5) * src.h as f64 / dh as f64) as usize).min(src.h - 1);
        for x in 0..dw {
            let sx = (((x as f64 + 0.5) * src.w as f64 / dw as f64) as usize).min(src.w - 1);
            if x + ox < cw && y + oy < ch {
                out.set(x + ox, y + oy, src.px(sx, sy));
            }
        }
    }
    out
}

fn luma(p: [u8; 4]) -> f64 {
    (f64::from(p[0]) * 299.0 + f64::from(p[1]) * 587.0 + f64::from(p[2]) * 114.0) / 1000.0
}

fn inside(img: &Rgba, x: usize, y: usize, op: &str) -> Result<(), TauError> {
    if x >= img.w || y >= img.h {
        return Err(bad(format!(
            "{op}: ({x},{y}) is outside the {}x{} image.",
            img.w, img.h
        )));
    }
    Ok(())
}

/// Applies one operation string.
pub fn apply_op(img: &mut Rgba, op: &str) -> Result<(), TauError> {
    let (name, arg) = match op.split_once(':') {
        Some((n, a)) => (n.trim().to_ascii_lowercase(), a.trim()),
        None => (op.trim().to_ascii_lowercase(), ""),
    };
    let need = |what: &str| -> Result<(), TauError> {
        if arg.is_empty() {
            Err(bad(format!("{name} needs a value: {what}")))
        } else {
            Ok(())
        }
    };
    match name.as_str() {
        "flip-h" | "flip-v" => {
            let src = img.clone();
            for y in 0..img.h {
                for x in 0..img.w {
                    let (sx, sy) = if name == "flip-h" {
                        (img.w - 1 - x, y)
                    } else {
                        (x, img.h - 1 - y)
                    };
                    img.set(x, y, src.px(sx, sy));
                }
            }
        }
        "rotate-cw" | "rotate-ccw" => {
            let src = img.clone();
            let mut out = Rgba::new(src.h, src.w);
            for y in 0..src.h {
                for x in 0..src.w {
                    let (nx, ny) = if name == "rotate-cw" {
                        (src.h - 1 - y, x)
                    } else {
                        (y, src.w - 1 - x)
                    };
                    out.set(nx, ny, src.px(x, y));
                }
            }
            *img = out;
        }
        "invert" => {
            for p in img.data.as_chunks_mut::<4>().0 {
                p[0] = 255 - p[0];
                p[1] = 255 - p[1];
                p[2] = 255 - p[2];
            }
        }
        "grayscale" => {
            for p in img.data.as_chunks_mut::<4>().0 {
                let v = luma([p[0], p[1], p[2], 255]).round() as u8;
                p[..3].fill(v);
            }
        }
        "threshold" => {
            let t: f64 = if arg.is_empty() {
                128.0
            } else {
                num(arg, "threshold")?
            };
            for p in img.data.as_chunks_mut::<4>().0 {
                let v = if luma([p[0], p[1], p[2], 255]) >= t {
                    255
                } else {
                    0
                };
                p[..3].fill(v);
            }
        }
        "brightness" | "contrast" => {
            need("-100..100")?;
            let v: f64 = num(arg, &name)?;
            if !(-100.0..=100.0).contains(&v) {
                return Err(bad(format!("{name} must be -100..100.")));
            }
            let (f, add) = if name == "contrast" {
                (1.0 + v / 100.0, 0.0)
            } else {
                (1.0, v * 2.55)
            };
            for p in img.data.as_chunks_mut::<4>().0 {
                for c in &mut p[..3] {
                    *c = ((f64::from(*c) - 128.0) * f + 128.0 + add).clamp(0.0, 255.0) as u8;
                }
            }
        }
        "crop" => {
            need("x,y,w,h")?;
            let v: Vec<usize> = arg
                .split(',')
                .map(|s| num(s, "crop"))
                .collect::<Result<_, _>>()?;
            if v.len() != 4 || v[2] == 0 || v[3] == 0 {
                return Err(bad("crop: expected x,y,w,h with w and h above 0."));
            }
            let (x0, y0, w, h) = (v[0], v[1], v[2], v[3]);
            if x0 + w > img.w || y0 + h > img.h {
                return Err(bad(format!(
                    "crop {x0},{y0},{w},{h} reaches outside the {}x{} image.",
                    img.w, img.h
                )));
            }
            let mut out = Rgba::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    out.set(x, y, img.px(x0 + x, y0 + y));
                }
            }
            *img = out;
        }
        "resize" => {
            need("WxH, icon or platform")?;
            let (w, h) = size_arg(arg)?;
            *img = scale_nearest(img, w, h, w, h, 0, 0);
        }
        "fit" => {
            need("WxH, icon or platform")?;
            let (w, h) = size_arg(arg)?;
            let k = (w as f64 / img.w as f64).min(h as f64 / img.h as f64);
            let dw = ((img.w as f64 * k).round() as usize).clamp(1, w);
            let dh = ((img.h as f64 * k).round() as usize).clamp(1, h);
            *img = scale_nearest(img, dw, dh, w, h, (w - dw) / 2, (h - dh) / 2);
        }
        "pixel" => {
            need("x,y,#rrggbb|clear")?;
            let v: Vec<&str> = arg.split(',').collect();
            if v.len() != 3 {
                return Err(bad("pixel: expected x,y,#rrggbb or clear."));
            }
            let (x, y): (usize, usize) = (num(v[0], "x")?, num(v[1], "y")?);
            inside(img, x, y, "pixel")?;
            img.set(x, y, colour_arg(v[2])?);
        }
        "rect" => {
            need("x,y,w,h,#rrggbb|clear")?;
            let v: Vec<&str> = arg.split(',').collect();
            if v.len() != 5 {
                return Err(bad("rect: expected x,y,w,h,#rrggbb or clear."));
            }
            let (x0, y0, w, h): (usize, usize, usize, usize) = (
                num(v[0], "x")?,
                num(v[1], "y")?,
                num(v[2], "w")?,
                num(v[3], "h")?,
            );
            let c = colour_arg(v[4])?;
            for y in y0..(y0 + h).min(img.h) {
                for x in x0..(x0 + w).min(img.w) {
                    img.set(x, y, c);
                }
            }
        }
        "fill" => {
            need("x,y,#rrggbb|clear[,tolerance]")?;
            let v: Vec<&str> = arg.split(',').collect();
            if v.len() < 3 || v.len() > 4 {
                return Err(bad("fill: expected x,y,#rrggbb or clear[,tolerance]."));
            }
            let (x, y): (usize, usize) = (num(v[0], "x")?, num(v[1], "y")?);
            inside(img, x, y, "fill")?;
            let c = colour_arg(v[2])?;
            let tol: i32 = if v.len() == 4 {
                num(v[3], "tolerance")?
            } else {
                0
            };
            let target = img.px(x, y);
            if target == c && tol == 0 {
                return Ok(());
            }
            let same =
                |p: [u8; 4]| (0..4).all(|i| (i32::from(p[i]) - i32::from(target[i])).abs() <= tol);
            let mut seen = vec![false; img.w * img.h];
            let mut stack = vec![(x, y)];
            while let Some((px, py)) = stack.pop() {
                if seen[py * img.w + px] || !same(img.px(px, py)) {
                    continue;
                }
                seen[py * img.w + px] = true;
                img.set(px, py, c);
                if px + 1 < img.w {
                    stack.push((px + 1, py));
                }
                if px > 0 {
                    stack.push((px - 1, py));
                }
                if py + 1 < img.h {
                    stack.push((px, py + 1));
                }
                if py > 0 {
                    stack.push((px, py - 1));
                }
            }
        }
        other => {
            return Err(bad(format!(
                "unknown edit '{other}' (expected flip-h, flip-v, rotate-cw, rotate-ccw, invert, grayscale, threshold[:N], brightness:N, contrast:N, crop:x,y,w,h, resize:WxH|icon|platform, fit:WxH|icon|platform, pixel:x,y,#rrggbb|clear, rect:x,y,w,h,#rrggbb|clear, fill:x,y,#rrggbb|clear[,tol])."
            )));
        }
    }
    Ok(())
}

/// Loads `src`, applies `ops` in order and writes a PNG to `dest`.
pub fn edit_image(src: &Path, dest: &Path, ops: &[String]) -> Result<EditResult, TauError> {
    if ops.is_empty() {
        return Err(bad("give at least one edit (for example invert)."));
    }
    let mut img = load(src)?;
    for op in ops {
        apply_op(&mut img, op).map_err(|e| bad(format!("{op}: {}", e.message)))?;
    }
    save_png(&img, dest)?;
    Ok(EditResult {
        dest: dest.display().to_string(),
        width: img.w,
        height: img.h,
        ops_applied: ops.to_vec(),
    })
}
