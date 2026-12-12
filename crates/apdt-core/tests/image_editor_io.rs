use apdt_core::image_convert::{read_image_data_url, write_png_from_data_url};
use std::fs;

const PNG_1X1: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

#[test]
fn editor_png_round_trips_through_disk() {
    let dir = std::env::temp_dir().join(format!("apdt-editor-io-{}", std::process::id()));
    let png = dir.join("nested/out.edited.png");
    write_png_from_data_url(&png, PNG_1X1).unwrap();
    assert!(
        fs::read(&png)
            .unwrap()
            .starts_with(&[0x89, b'P', b'N', b'G'])
    );
    assert_eq!(read_image_data_url(&png).unwrap(), PNG_1X1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn editor_io_rejects_non_png_data_and_non_images() {
    let dir = std::env::temp_dir().join(format!("apdt-editor-io-bad-{}", std::process::id()));
    assert!(write_png_from_data_url(&dir.join("a.png"), "data:text/plain;base64,AAAA").is_err());
    assert!(
        write_png_from_data_url(&dir.join("a.png"), "data:image/png;base64,AAAA").is_err(),
        "bytes that are not a PNG"
    );
    fs::create_dir_all(&dir).unwrap();
    let txt = dir.join("x.txt");
    fs::write(&txt, b"hello").unwrap();
    assert!(read_image_data_url(&txt).is_err());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn composed_png_converts_to_a_bin_only_at_the_exact_slot_size() {
    use apdt_core::image_convert::{ImageSlot, convert_data_url_to_pocket_bin};
    use apdt_core::image_edit::{Rgba, save_png};
    use base64::Engine as _;
    let dir = std::env::temp_dir().join(format!("apdt-editor-bin-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let url = |w: usize, h: usize| {
        let img = Rgba {
            w,
            h,
            data: [255u8, 255, 255, 255].repeat(w * h),
        };
        let p = dir.join(format!("{w}x{h}.png"));
        save_png(&img, &p).unwrap();
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(fs::read(&p).unwrap())
        )
    };
    let bin = dir.join("icon.bin");
    let r = convert_data_url_to_pocket_bin(&url(36, 36), &bin, ImageSlot::Icon).unwrap();
    assert_eq!((r.width, r.height, r.bin_bytes), (36, 36, 2592));
    assert_eq!(fs::read(&bin).unwrap().len(), 2592);
    let e = convert_data_url_to_pocket_bin(&url(30, 30), &bin, ImageSlot::Icon).unwrap_err();
    assert!(e.message.contains("exactly 36x36"), "{}", e.message);
    let _ = fs::remove_dir_all(&dir);
}
