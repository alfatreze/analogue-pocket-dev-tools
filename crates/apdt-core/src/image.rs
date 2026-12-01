//! Minimal PNG/JPEG RGB8 decoder shared by the Analogue Pocket `.bin` bitmap converter.

use crate::{ErrorCode, TauError};

pub(crate) fn decode_source_image(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), TauError> {
    if bytes.starts_with(&[0xff, 0xd8]) {
        decode_jpeg(bytes)
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        decode_png(bytes)
    } else {
        Err(TauError::e(
            ErrorCode::UnsupportedCover,
            "unrecognised image format (expected JPEG or PNG)",
        ))
    }
}

fn decode_jpeg(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), TauError> {
    let mut decoder = zune_jpeg::JpegDecoder::new(std::io::Cursor::new(bytes));
    let pixels = decoder.decode().map_err(|error| {
        TauError::e(
            ErrorCode::UnsupportedCover,
            format!("invalid JPEG image: {error}"),
        )
    })?;
    let info = decoder
        .info()
        .ok_or_else(|| TauError::e(ErrorCode::UnsupportedCover, "JPEG had no image info"))?;
    let channels = decoder
        .output_colorspace()
        .map(|space| space.num_components())
        .unwrap_or(3);
    let rgb = to_rgb8(&pixels, channels)?;
    Ok((info.width as u32, info.height as u32, rgb))
}

fn decode_png(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), TauError> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|error| {
        TauError::e(
            ErrorCode::UnsupportedCover,
            format!("invalid PNG image: {error}"),
        )
    })?;
    let buffer_size = reader
        .output_buffer_size()
        .ok_or_else(|| TauError::e(ErrorCode::UnsupportedCover, "PNG image too large to decode"))?;
    let mut buffer = vec![0u8; buffer_size];
    let info = reader.next_frame(&mut buffer).map_err(|error| {
        TauError::e(
            ErrorCode::UnsupportedCover,
            format!("invalid PNG frame: {error}"),
        )
    })?;
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => {
            return Err(TauError::e(
                ErrorCode::UnsupportedCover,
                "indexed PNG was not expanded to a plain colour type",
            ));
        }
    };
    let rgb = to_rgb8(&buffer[..info.buffer_size()], channels)?;
    Ok((info.width, info.height, rgb))
}

fn to_rgb8(buffer: &[u8], channels: usize) -> Result<Vec<u8>, TauError> {
    if channels == 0 || !buffer.len().is_multiple_of(channels) {
        return Err(TauError::e(
            ErrorCode::UnsupportedCover,
            "decoded image buffer size does not match its channel count",
        ));
    }
    let mut rgb = Vec::with_capacity((buffer.len() / channels) * 3);
    for pixel in buffer.chunks_exact(channels) {
        match channels {
            1 | 2 => rgb.extend_from_slice(&[pixel[0], pixel[0], pixel[0]]),
            3 | 4 => rgb.extend_from_slice(&pixel[..3]),
            _ => {
                return Err(TauError::e(
                    ErrorCode::UnsupportedCover,
                    format!("unsupported channel count {channels}"),
                ));
            }
        }
    }
    Ok(rgb)
}
