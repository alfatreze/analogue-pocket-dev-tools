use apdt_core::image_edit::{Rgba, apply_op, edit_image, load, save_png};
use std::{fs, path::PathBuf};

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("apdt-edit-{tag}-{}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    d
}

fn img(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 4]) -> Rgba {
    let mut data = Vec::new();
    for y in 0..h {
        for x in 0..w {
            data.extend_from_slice(&f(x, y));
        }
    }
    Rgba { w, h, data }
}
fn px(i: &Rgba, x: usize, y: usize) -> [u8; 4] {
    let k = (y * i.w + x) * 4;
    [i.data[k], i.data[k + 1], i.data[k + 2], i.data[k + 3]]
}

#[test]
fn flips_rotates_and_inverts() {
    let mut i = img(3, 2, |x, y| [(x * 10) as u8, (y * 10) as u8, 0, 255]);
    apply_op(&mut i, "flip-h").unwrap();
    assert_eq!(px(&i, 0, 0)[0], 20);
    apply_op(&mut i, "rotate-cw").unwrap();
    assert_eq!((i.w, i.h), (2, 3));
    apply_op(&mut i, "rotate-ccw").unwrap();
    assert_eq!((i.w, i.h), (3, 2));
    apply_op(&mut i, "invert").unwrap();
    assert_eq!(px(&i, 0, 0)[0], 235);
    assert_eq!(px(&i, 0, 0)[3], 255, "alpha is kept");
}

#[test]
fn crop_resize_and_fit_are_nearest_neighbour() {
    let mut i = img(4, 4, |x, y| {
        if (x + y) % 2 == 0 {
            [255, 255, 255, 255]
        } else {
            [0, 0, 0, 255]
        }
    });
    apply_op(&mut i, "crop:1,1,2,2").unwrap();
    assert_eq!((i.w, i.h), (2, 2));
    apply_op(&mut i, "resize:4x4").unwrap();
    let colours: std::collections::BTreeSet<_> = (0..4)
        .flat_map(|y| (0..4).map(move |x| (x, y)))
        .map(|(x, y)| px(&i, x, y)[0])
        .collect();
    assert_eq!(
        colours.into_iter().collect::<Vec<_>>(),
        [0, 255],
        "no blended greys"
    );
    let mut wide = img(10, 5, |_, _| [9, 9, 9, 255]);
    apply_op(&mut wide, "fit:icon").unwrap();
    assert_eq!((wide.w, wide.h), (36, 36));
    assert_eq!(px(&wide, 0, 0)[3], 0, "padding is transparent");
    assert_eq!(px(&wide, 18, 18)[3], 255);
}

#[test]
fn threshold_fill_pixel_and_rect() {
    let mut i = img(4, 4, |x, _| {
        if x < 2 {
            [200, 200, 200, 255]
        } else {
            [20, 20, 20, 255]
        }
    });
    apply_op(&mut i, "threshold").unwrap();
    assert_eq!((px(&i, 0, 0)[0], px(&i, 3, 0)[0]), (255, 0));
    apply_op(&mut i, "fill:0,0,#ff0000").unwrap();
    assert_eq!(px(&i, 1, 3), [255, 0, 0, 255]);
    assert_eq!(px(&i, 3, 3)[0], 0, "the other region is untouched");
    apply_op(&mut i, "pixel:3,3,clear").unwrap();
    assert_eq!(px(&i, 3, 3)[3], 0);
    apply_op(&mut i, "rect:2,0,2,1,#00ff00").unwrap();
    assert_eq!(px(&i, 3, 0), [0, 255, 0, 255]);
}

#[test]
fn bad_edits_are_named_and_write_nothing() {
    let d = dir("bad");
    let src = d.join("in.png");
    save_png(&img(4, 4, |_, _| [1, 2, 3, 255]), &src).unwrap();
    let out = d.join("out.png");
    for (op, needle) in [
        ("sparkle", "unknown edit"),
        ("crop:3,3,5,5", "outside"),
        ("pixel:9,9,#ffffff", "outside"),
        ("brightness:500", "-100..100"),
        ("fit:0x5", "per side"),
        ("fill:0,0,red", "colour"),
    ] {
        let e = edit_image(&src, &out, &[op.to_string()]).unwrap_err();
        assert!(e.message.contains(needle), "{op}: {}", e.message);
    }
    assert!(!out.exists());
    assert!(edit_image(&src, &out, &[]).is_err(), "needs an edit");
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn edits_a_png_and_writes_a_png_that_loads_back() {
    let d = dir("ok");
    let src = d.join("in.png");
    save_png(&img(6, 6, |x, _| [x as u8 * 40, 0, 0, 255]), &src).unwrap();
    let out = d.join("sub/out.png");
    let r = edit_image(&src, &out, &["flip-h".into(), "fit:4x4".into()]).unwrap();
    assert_eq!((r.width, r.height), (4, 4));
    assert_eq!(r.ops_applied.len(), 2);
    let back = load(&out).unwrap();
    assert_eq!((back.w, back.h), (4, 4));
    let _ = fs::remove_dir_all(&d);
}
