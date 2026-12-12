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
