//! Keeps a screenshot inside one answer frame. A PNG that would make the answer larger than the
//! protocol's 16 MiB frame limit is scaled down until it fits, and the answer says so; the
//! request never fails for being too large.

use super::protocol::{ControlError, ErrorCode, MAX_SERVER_FRAME};
use image::imageops::FilterType;

/// The largest PNG whose base64 text, with room for the rest of the answer, fits one frame.
pub const MAX_PNG_BYTES: usize = (MAX_SERVER_FRAME - 64 * 1024) / 4 * 3;

/// Attempts at a smaller size before giving up (each one aims a little under the limit).
const MAX_ATTEMPTS: usize = 8;

/// A screenshot ready to send.
#[derive(Debug)]
pub struct Shot {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The window's size when the PNG was scaled down to fit; `None` when it is full size.
    pub scaled_from: Option<(u32, u32)>,
}

/// Width and height from a PNG's header (`IHDR` is always the first chunk).
pub fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || &png[..8] != b"\x89PNG\r\n\x1a\n" || &png[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(png[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(png[20..24].try_into().ok()?);
    Some((w, h))
}

/// `png` as it is when it is at most `max_bytes`, otherwise scaled down (aspect kept) until it is.
pub fn fit(png: Vec<u8>, max_bytes: usize) -> Result<Shot, ControlError> {
    let (width, height) = png_size(&png)
        .ok_or_else(|| ControlError::new(ErrorCode::Internal, "the window answered with something that is not a PNG"))?;
    if png.len() <= max_bytes {
        return Ok(Shot { png, width, height, scaled_from: None });
    }
    let full = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
        .map_err(|e| ControlError::new(ErrorCode::Internal, format!("the screenshot couldn't be read back: {e}")))?
        .to_rgba8();
    let mut len = png.len();
    drop(png);
    // PNG size grows about with the pixel count, so each side shrinks by the square root of
    // the overshoot, aimed 10% under the limit.
    let mut factor = 1.0f64;
    let mut last_len = usize::MAX;
    for _ in 0..MAX_ATTEMPTS {
        factor *= ((max_bytes as f64 / len as f64).sqrt() * 0.9).min(0.9);
        let w = ((f64::from(width) * factor).floor() as u32).max(1);
        let h = ((f64::from(height) * factor).floor() as u32).max(1);
        let small = image::imageops::resize(&full, w, h, FilterType::Triangle);
        let mut out = std::io::Cursor::new(Vec::new());
        small
            .write_to(&mut out, image::ImageFormat::Png)
            .map_err(|e| ControlError::new(ErrorCode::Internal, format!("PNG encoding failed: {e}")))?;
        let out = out.into_inner();
        if out.len() <= max_bytes {
            return Ok(Shot { png: out, width: w, height: h, scaled_from: Some((width, height)) });
        }
        if (w == 1 && h == 1) || out.len() >= last_len {
            break;
        }
        last_len = out.len();
        len = out.len();
    }
    Err(ControlError::new(
        ErrorCode::Internal,
        "the screenshot could not be made small enough for one answer",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pixels that do not compress, so the PNG is about 4 bytes a pixel.
    fn noise_png(width: u32, height: u32) -> Vec<u8> {
        let mut seed = 0x2545_f491_u32;
        let img = image::RgbaImage::from_fn(width, height, |_, _| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let [r, g, b, _] = seed.to_le_bytes();
            image::Rgba([r, g, b, 255])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn a_screenshot_that_fits_is_sent_as_it_is() {
        let png = noise_png(40, 30);
        let shot = fit(png.clone(), png.len()).unwrap();
        assert_eq!(shot.png, png);
        assert_eq!((shot.width, shot.height, shot.scaled_from), (40, 30, None));
    }

    #[test]
    fn a_screenshot_too_large_for_one_answer_is_scaled_down_to_fit() {
        let png = noise_png(400, 300);
        let max = png.len() / 5;
        let shot = fit(png, max).unwrap();
        assert!(shot.png.len() <= max, "{} > {max}", shot.png.len());
        assert_eq!(shot.scaled_from, Some((400, 300)));
        assert!(shot.width < 400 && shot.height < 300);
        // Aspect kept to within a pixel.
        let expected_h = f64::from(shot.width) * 300.0 / 400.0;
        assert!((f64::from(shot.height) - expected_h).abs() <= 1.0, "{}x{}", shot.width, shot.height);
        assert_eq!(png_size(&shot.png), Some((shot.width, shot.height)));
        image::load_from_memory_with_format(&shot.png, image::ImageFormat::Png).expect("valid PNG");
    }

    #[test]
    fn the_budget_leaves_room_for_base64_and_the_rest_of_the_answer() {
        let base64_len = MAX_PNG_BYTES.div_ceil(3) * 4;
        assert!(base64_len + 64 * 1024 <= MAX_SERVER_FRAME);
    }

    #[test]
    fn something_that_is_not_a_png_is_an_error_not_a_panic() {
        assert!(fit(b"not a png at all, no".to_vec(), 4).is_err());
        assert_eq!(png_size(b"short"), None);
    }
}
