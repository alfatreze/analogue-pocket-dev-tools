//! Integration tests for PNG <-> Analogue Pocket monochrome `.bin` conversion.

use apdt_core::{
    ErrorCode, icon,
    image_convert::{
        ImageSlot, convert_to_pocket_bin, decode_bin_to_png, encode_slot_bytes,
        export_pocket_bin_to_png, inspect_pocket_bin, preview_conversion,
    },
};
use base64::Engine as _;
use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

struct ScratchDir {
    path: PathBuf,
}

impl ScratchDir {
    fn new(prefix: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()));
        fs::create_dir_all(&path).expect("create scratch dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn make_rgba_png(width: u32, height: u32, pixel_fn: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        let mut raw = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                raw.extend_from_slice(&pixel_fn(x, y));
            }
        }
        writer.write_image_data(&raw).expect("png data");
    }
    out
}

fn decode_png_dims_and_pixels(png_bytes: &[u8]) -> (u32, u32, png::ColorType, Vec<u8>) {
    let decoder = png::Decoder::new(Cursor::new(png_bytes));
    let mut reader = decoder.read_info().expect("read png info");
    let size = reader.output_buffer_size().expect("output buffer size");
    let mut buf = vec![0u8; size];
    let info = reader.next_frame(&mut buf).expect("decode png frame");
    buf.truncate(info.buffer_size());
    (info.width, info.height, info.color_type, buf)
}

#[test]
fn icon_slot_encodes_decodes_and_previews_exact_dimensions() {
    // Asymmetric pattern: bright white in top-left quadrant, black elsewhere.
    let src_png = make_rgba_png(36, 36, |x, y| {
        if x < 12 && y < 12 {
            [255, 255, 255, 255]
        } else {
            [0, 0, 0, 255]
        }
    });

    let bin = encode_slot_bytes(&src_png, ImageSlot::Icon, icon::Fit::Contain)
        .expect("encode 36x36 icon");
    assert_eq!(bin.len(), 2_592);
    assert_eq!(ImageSlot::Icon.byte_len(), 2_592);
    assert_eq!(ImageSlot::Icon.dimensions(), (36, 36));

    let (slot, decoded_png) = decode_bin_to_png(&bin).expect("decode 2592-byte icon.bin");
    assert_eq!(slot, ImageSlot::Icon);

    let (w, h, color, pixels) = decode_png_dims_and_pixels(&decoded_png);
    assert_eq!((w, h, color), (36, 36, png::ColorType::GrayscaleAlpha));
    // Verify orientation is upright (top-left pixel has high alpha, bottom-right has 0 alpha).
    let top_left_alpha = pixels[1];
    let bottom_right_alpha = pixels[(35 * 36 + 35) * 2 + 1];
    assert_eq!(top_left_alpha, 255);
    assert_eq!(bottom_right_alpha, 0);

    let preview = preview_conversion(&src_png, ImageSlot::Icon, icon::Fit::Contain)
        .expect("preview conversion");
    assert_eq!(preview.slot, ImageSlot::Icon);
    assert_eq!((preview.width, preview.height), (36, 36));
    assert_eq!(preview.bin_bytes, 2_592);
    let b64 = preview
        .preview_data_url
        .strip_prefix("data:image/png;base64,")
        .expect("valid png data url prefix");
    let preview_png = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .expect("valid base64");
    let (pw, ph, _, _) = decode_png_dims_and_pixels(&preview_png);
    assert_eq!((pw, ph), (36, 36));
}

#[test]
fn platform_banner_slot_encodes_and_decodes_exact_dimensions() {
    let src_png = make_rgba_png(521, 165, |x, y| {
        if x < 100 && y < 50 {
            [240, 240, 240, 255]
        } else {
            [16, 16, 16, 255]
        }
    });

    let bin = encode_slot_bytes(&src_png, ImageSlot::PlatformBanner, icon::Fit::Stretch)
        .expect("encode platform banner");
    assert_eq!(bin.len(), 171_930);
    assert_eq!(ImageSlot::PlatformBanner.byte_len(), 171_930);
    assert_eq!(ImageSlot::PlatformBanner.dimensions(), (521, 165));

    let (slot, decoded_png) = decode_bin_to_png(&bin).expect("decode 171930-byte banner.bin");
    assert_eq!(slot, ImageSlot::PlatformBanner);

    let (w, h, color, pixels) = decode_png_dims_and_pixels(&decoded_png);
    assert_eq!((w, h, color), (521, 165, png::ColorType::GrayscaleAlpha));
    assert!(pixels[1] >= 230);
    assert!(pixels[(164 * 521 + 520) * 2 + 1] <= 20);
}

#[test]
fn all_three_fit_modes_work_on_non_square_images() {
    let wide_png = make_rgba_png(120, 40, |x, _| {
        if x % 2 == 0 {
            [255, 255, 255, 255]
        } else {
            [64, 64, 64, 255]
        }
    });
    let tall_png = make_rgba_png(30, 110, |_, y| {
        if y < 55 {
            [220, 220, 220, 255]
        } else {
            [30, 30, 30, 255]
        }
    });

    for fit in [icon::Fit::Contain, icon::Fit::Cover, icon::Fit::Stretch] {
        for src in [&wide_png, &tall_png] {
            let icon_bin = encode_slot_bytes(src, ImageSlot::Icon, fit).expect("icon fit");
            assert_eq!(icon_bin.len(), 2_592);
            let banner_bin =
                encode_slot_bytes(src, ImageSlot::PlatformBanner, fit).expect("banner fit");
            assert_eq!(banner_bin.len(), 171_930);
        }
    }
}

#[test]
fn disk_round_trips_convert_inspect_and_export() {
    let dir = ScratchDir::new("apdt-img-rt");
    let src_png_path = dir.path().join("source.png");
    let nested_bin_path = dir.path().join("out/Cores/dev.Core/icon.bin");
    let exported_png_path = dir.path().join("export/icon.png");

    let src_png = make_rgba_png(64, 48, |x, y| {
        [((x * 4) % 256) as u8, ((y * 5) % 256) as u8, 200, 255]
    });
    fs::write(&src_png_path, &src_png).expect("write source png");

    let converted = convert_to_pocket_bin(
        &src_png_path,
        &nested_bin_path,
        ImageSlot::Icon,
        icon::Fit::Cover,
    )
    .expect("convert_to_pocket_bin");
    assert_eq!(converted.slot, ImageSlot::Icon);
    assert_eq!(converted.bin_bytes, 2_592);
    assert!(
        converted
            .preview_data_url
            .starts_with("data:image/png;base64,")
    );
    assert_eq!(
        fs::metadata(&nested_bin_path).expect("bin metadata").len(),
        2_592
    );

    let inspected = inspect_pocket_bin(&nested_bin_path).expect("inspect_pocket_bin");
    assert_eq!(inspected.slot, ImageSlot::Icon);
    assert_eq!((inspected.width, inspected.height), (36, 36));
    assert_eq!(inspected.bin_bytes, 2_592);
    assert_eq!(inspected.preview_data_url, converted.preview_data_url);

    let exported =
        export_pocket_bin_to_png(&nested_bin_path, &exported_png_path).expect("export png");
    assert_eq!(exported.slot, ImageSlot::Icon);
    assert_eq!((exported.width, exported.height), (36, 36));

    let exported_bytes = fs::read(&exported_png_path).expect("read exported png");
    let (w, h, _, _) = decode_png_dims_and_pixels(&exported_bytes);
    assert_eq!((w, h), (36, 36));
}

#[test]
fn rejects_corrupt_image_bytes_and_wrong_length_bins() {
    let err = encode_slot_bytes(b"not a png or jpeg", ImageSlot::Icon, icon::Fit::Contain)
        .expect_err("corrupt bytes must fail");
    assert_eq!(err.code(), ErrorCode::UnsupportedCover);

    let err = encode_slot_bytes(&[], ImageSlot::PlatformBanner, icon::Fit::Stretch)
        .expect_err("empty bytes must fail");
    assert_eq!(err.code(), ErrorCode::UnsupportedCover);

    // PNG signature followed by garbage
    let err = preview_conversion(
        b"\x89PNG\r\n\x1a\nnot-valid-ihdr",
        ImageSlot::Icon,
        icon::Fit::Contain,
    )
    .expect_err("truncated png must fail");
    assert_eq!(err.code(), ErrorCode::Io);

    for bad_len in [0usize, 1, 2_591, 2_593, 10_000, 171_929, 171_931] {
        let bad_bin = vec![0u8; bad_len];
        let err = decode_bin_to_png(&bad_bin).expect_err("wrong-length bin must fail");
        assert_eq!(err.code(), ErrorCode::InvalidPathReference);
    }

    let err = icon::decode_icon_bin(&vec![0u8; 2_591]).expect_err("wrong icon len");
    assert_eq!(err.code(), ErrorCode::Io);
    let err = icon::decode_platform_image(&vec![0u8; 171_929]).expect_err("wrong banner len");
    assert_eq!(err.code(), ErrorCode::Io);
}
