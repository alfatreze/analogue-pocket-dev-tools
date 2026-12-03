//! Dock icon badge: the app icon with the same colored "cores in use" pill as the tray icon
//! (the stock Dock badge is always red, so the color scheme needs a redrawn icon). macOS only.

#[cfg(target_os = "macos")]
pub(crate) fn set(app: &tauri::AppHandle, used: Option<u32>, total: u32) {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let png: Vec<u8> = match used {
        None => Vec::new(),
        Some(u) => {
            let Ok(base) = tauri::image::Image::from_bytes(include_bytes!("../icons/icon.png"))
            else {
                return;
            };
            let (w, h) = (base.width() as usize, base.height() as usize);
            let mut rgba = base.rgba().to_vec();
            crate::tray_badge::draw_corner_badge(&mut rgba, w, h, u, total);
            let mut out = Vec::new();
            {
                let mut enc = png::Encoder::new(&mut out, w as u32, h as u32);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                let Ok(mut wr) = enc.write_header() else {
                    return;
                };
                if wr.write_image_data(&rgba).is_err() {
                    return;
                }
            }
            out
        }
    };
    let _ = app.run_on_main_thread(move || {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let nsapp = NSApplication::sharedApplication(mtm);
        let image = if png.is_empty() {
            None
        } else {
            let data = NSData::with_bytes(&png);
            NSImage::initWithData(NSImage::alloc(), &data)
        };
        // `None` restores the bundle icon.
        unsafe { nsapp.setApplicationIconImage(image.as_deref()) };
    });
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn set(_app: &tauri::AppHandle, _used: Option<u32>, _total: u32) {}
