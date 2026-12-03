//! Tray icon overlay: a colored pill with the number of Quartus VM cores in
//! use, drawn onto the tray icon. Color steps green > blue > yellow > red by
//! the share of cores busy (keep thresholds in sync with `coreLevel` in
//! `ui/src/lib/quartusStages.ts`).

const GREEN: [u8; 3] = [0x34, 0xc7, 0x59];
const BLUE: [u8; 3] = [0x0a, 0x84, 0xff];
pub(crate) const YELLOW: [u8; 3] = [0xff, 0xcc, 0x00];
const RED: [u8; 3] = [0xff, 0x3b, 0x30];
/// Neutral glyph color: the base icon is a template (black) that would vanish
/// on a dark menu bar once the icon is no longer templated.
const GLYPH: [u8; 3] = [0x9a, 0x9a, 0xa0];

/// 3x5 digit bitmaps, one row per `u8` (low 3 bits, MSB = left pixel).
pub(crate) const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b001, 0b001, 0b001],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

pub(crate) fn level_color(used: u32, total: u32) -> [u8; 3] {
    let frac = if total == 0 {
        0.0
    } else {
        f64::from(used) / f64::from(total)
    };
    if frac < 0.25 {
        GREEN
    } else if frac < 0.5 {
        BLUE
    } else if frac < 0.75 {
        YELLOW
    } else {
        RED
    }
}

fn put(rgba: &mut [u8], w: usize, x: usize, y: usize, c: [u8; 3]) {
    let i = (y * w + x) * 4;
    rgba[i..i + 3].copy_from_slice(&c);
    rgba[i + 3] = 255;
}

/// Returns RGBA pixels of `base` (RGBA, `w`x`h`) with the badge drawn on it.
pub(crate) fn render(base: &[u8], w: usize, h: usize, used: u32, total: u32) -> Vec<u8> {
    let mut out = base.to_vec();
    for px in out.as_chunks_mut::<4>().0 {
        px[..3].copy_from_slice(&GLYPH);
    }
    draw_badge(&mut out, w, h, used, total, (h / 22).max(1), 0);
    out
}

/// Draws the colored count pill (bottom-right) onto `out` at the given pixel scale.
pub(crate) fn draw_badge(
    out: &mut [u8],
    w: usize,
    h: usize,
    used: u32,
    total: u32,
    scale: usize,
    inset: usize,
) {
    let text = used.min(99).to_string();
    let n = text.len();
    let (dw, dh) = (3 * scale, 5 * scale);
    let gap = scale;
    let text_w = n * dw + (n - 1) * gap;
    let pad = 2 * scale;
    let (bw, bh) = ((text_w + 2 * pad).max(dh + 2 * pad), dh + 2 * pad);
    let (x0, y0) = (w.saturating_sub(bw + inset), h.saturating_sub(bh + inset));
    let color = level_color(used, total);
    let r = bh as f64 / 2.0;
    for y in 0..bh.min(h) {
        for x in 0..bw.min(w) {
            // Pill = rectangle with fully rounded short sides.
            let cx = if (x as f64) < r {
                r
            } else if (x as f64) > bw as f64 - r {
                bw as f64 - r
            } else {
                x as f64
            };
            let (dx, dy) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - r);
            if dx * dx + dy * dy <= r * r {
                put(out, w, x0 + x, y0 + y, color);
            }
        }
    }
    let ink = if color == YELLOW {
        [0x2a, 0x22, 0x00]
    } else {
        [0xff, 0xff, 0xff]
    };
    let tx = x0 + (bw - text_w) / 2;
    let ty = y0 + pad;
    for (i, ch) in text.chars().enumerate() {
        let glyph = DIGITS[ch.to_digit(10).unwrap_or(0) as usize];
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..3 {
                if bits & (0b100 >> col) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = tx + i * (dw + gap) + col * scale + sx;
                            let py = ty + row * scale + sy;
                            if px < w && py < h {
                                put(out, w, px, py, ink);
                            }
                        }
                    }
                }
            }
        }
    }
}

fn blend(rgba: &mut [u8], w: usize, x: usize, y: usize, c: [u8; 3], a: f64) {
    if a <= 0.0 {
        return;
    }
    let i = (y * w + x) * 4;
    let dst_a = f64::from(rgba[i + 3]) / 255.0;
    let out_a = a + dst_a * (1.0 - a);
    for k in 0..3 {
        let v =
            (f64::from(c[k]) * a + f64::from(rgba[i + k]) * dst_a * (1.0 - a)) / out_a.max(1e-6);
        rgba[i + k] = v.round().clamp(0.0, 255.0) as u8;
    }
    rgba[i + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

/// Anti-aliased rounded-rect count badge tucked into the bottom-right corner of the opaque art in
/// `rgba` (an app icon): `inset` px from the art's edges, corner radius = the art's corner radius
/// minus `inset`, so the badge's outer corner is concentric with the icon's.
pub(crate) fn draw_corner_badge(rgba: &mut [u8], w: usize, h: usize, used: u32, total: u32) {
    // Bounding box of the artwork (opaque pixels).
    let (mut x1, mut y1, mut x0, mut y0) = (0usize, 0usize, w, h);
    for y in 0..h {
        for x in 0..w {
            if rgba[(y * w + x) * 4 + 3] > 128 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let art = (x1 - x0) as f64;
    let inset = (art * 0.03).max(2.0);
    let outer_r = art * 0.2237;
    let text = used.min(99).to_string();
    let n = text.len();
    let bh = art * 0.40;
    let scale = ((bh * 0.5) / 5.0).floor().max(1.0) as usize;
    let (dw, dh, gap) = (3 * scale, 5 * scale, scale);
    let text_w = n * dw + (n - 1) * gap;
    let bw = (text_w as f64 + bh * 0.5).max(bh * 1.12);
    let (right, bottom) = (x1 as f64 - inset, y1 as f64 - inset);
    let (left, top) = (right - bw, bottom - bh);
    let r = (outer_r - inset).clamp(2.0, bh.min(bw) / 2.0);
    let (cx, cy, hx, hy) = (
        (left + right) / 2.0,
        (top + bottom) / 2.0,
        bw / 2.0,
        bh / 2.0,
    );
    let color = level_color(used, total);
    for y in (top.floor() as usize).saturating_sub(1)..(bottom.ceil() as usize + 1).min(h) {
        for x in (left.floor() as usize).saturating_sub(1)..(right.ceil() as usize + 1).min(w) {
            let (px, py) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - cy);
            let (qx, qy) = (px.abs() - (hx - r), py.abs() - (hy - r));
            let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
            blend(rgba, w, x, y, color, (0.5 - d).clamp(0.0, 1.0));
        }
    }
    let ink = if color == YELLOW {
        [0x2a, 0x22, 0x00]
    } else {
        [0xff, 0xff, 0xff]
    };
    let tx = (cx - text_w as f64 / 2.0).round() as usize;
    let ty = (cy - dh as f64 / 2.0).round() as usize;
    for (i, ch) in text.chars().enumerate() {
        let glyph = DIGITS[ch.to_digit(10).unwrap_or(0) as usize];
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..3 {
                if bits & (0b100 >> col) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = tx + i * (dw + gap) + col * scale + sx;
                            let py = ty + row * scale + sy;
                            if px < w && py < h {
                                blend(rgba, w, px, py, ink, 1.0);
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_step_green_blue_yellow_red() {
        assert_eq!(level_color(0, 8), GREEN);
        assert_eq!(level_color(2, 8), BLUE);
        assert_eq!(level_color(4, 8), YELLOW);
        assert_eq!(level_color(7, 8), RED);
        assert_eq!(level_color(3, 0), GREEN);
    }

    #[test]
    fn render_keeps_size_and_draws_badge() {
        let base = vec![0u8; 44 * 44 * 4];
        let out = render(&base, 44, 44, 12, 16);
        assert_eq!(out.len(), base.len());
        let i = (43 * 44 + 43 - 8) * 4;
        assert!(out[i + 3] == 255 || out[(40 * 44 + 40) * 4 + 3] == 255);
    }
}
