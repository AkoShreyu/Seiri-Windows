//! Fast 64-bit perceptual difference hash (dHash) for near-duplicate image clustering.

use std::path::Path;

use image::imageops::{FilterType, resize};
use image::{ImageBuffer, Luma};

use crate::error::MediaError;
use crate::thumb::{decode_cached_thumb, decode_thumbnail};

/// Compute a 64-bit horizontal gradient difference hash (dHash) from packed RGBA8 pixels.
///
/// Resizes the image to `9x8` grayscale and sets bit `(y * 8 + x)` when `luma(x, y) > luma(x + 1, y)`.
/// Returns `None` when dimensions are zero or the buffer is shorter than `width * height * 4`.
#[must_use]
pub fn dhash_rgba(rgba: &[u8], width: u32, height: u32) -> Option<u64> {
    if width == 0 || height == 0 {
        return None;
    }
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if rgba.len() < expected {
        return None;
    }

    let mut luma_buf = Vec::with_capacity((width * height) as usize);
    for px in rgba[..expected].as_chunks::<4>().0 {
        let r = u32::from(px[0]);
        let g = u32::from(px[1]);
        let b = u32::from(px[2]);
        // Alpha-blend over mid-gray so transparent borders don't collapse to black.
        let a = u32::from(px[3]);
        let y = if a == 255 {
            (299 * r + 587 * g + 114 * b) / 1000
        } else {
            let inv = 255 - a;
            let rb = (r * a + 128 * inv) / 255;
            let gb = (g * a + 128 * inv) / 255;
            let bb = (b * a + 128 * inv) / 255;
            (299 * rb + 587 * gb + 114 * bb) / 1000
        };
        luma_buf.push(y.min(255) as u8);
    }

    let gray: ImageBuffer<Luma<u8>, Vec<u8>> = ImageBuffer::from_raw(width, height, luma_buf)?;
    let small = resize(&gray, 9, 8, FilterType::Triangle);

    let mut hash = 0u64;
    for y in 0..8u32 {
        for x in 0..8u32 {
            let left = small.get_pixel(x, y)[0];
            let right = small.get_pixel(x + 1, y)[0];
            if left > right {
                hash |= 1u64 << (y * 8 + x);
            }
        }
    }
    Some(hash)
}

/// Compute a 64-bit dHash for `path`, preferring an already-cached thumbnail when present
/// so scanning large libraries stays fast.
///
/// # Errors
///
/// Returns [`MediaError`] if neither the cached thumbnail nor the original file can be decoded.
pub fn compute_dhash_for_media(
    path: &Path,
    cached_thumb: Option<&Path>,
) -> Result<u64, MediaError> {
    if let Some(tp) = cached_thumb
        && tp.is_file()
        && let Ok(thumb) = decode_cached_thumb(tp)
        && let Some(hash) = dhash_rgba(&thumb.pixels, thumb.width, thumb.height)
    {
        return Ok(hash);
    }
    #[cfg(windows)]
    if let Ok(thumb) = crate::win::wic_rgba(path, 64)
        && let Some(hash) = dhash_rgba(&thumb.pixels, thumb.width, thumb.height)
    {
        return Ok(hash);
    }
    let thumb = decode_thumbnail(path, 64)?;
    dhash_rgba(&thumb.pixels, thumb.width, thumb.height)
        .ok_or_else(|| MediaError::message("failed to compute dhash from decoded pixels"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::jpeg::JpegEncoder;
    use image::{ExtendedColorType, RgbaImage};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_pattern(w: u32, h: u32, noise: i32) -> RgbaImage {
        let mut img = RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let fx = x as f32 / w as f32;
                let fy = y as f32 / h as f32;
                let base =
                    ((fx * 180.0) + (fy * 60.0) + ((fx * std::f32::consts::TAU).sin() * 25.0))
                        as i32;
                let v = (base + noise).clamp(0, 255) as u8;
                let v2 = ((255 - base) / 2 + noise).clamp(0, 255) as u8;
                img.put_pixel(x, y, image::Rgba([v, v2, (v / 2).saturating_add(30), 255]));
            }
        }
        img
    }

    #[test]
    fn dhash_is_stable_across_resize_and_jpeg_reencode_and_distinct_for_unrelated() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("seiri-phash-test-{nanos}"));
        fs::create_dir_all(&dir).unwrap();

        let hi_res = make_pattern(256, 192, 0);
        let h_orig = dhash_rgba(hi_res.as_raw(), 256, 192).unwrap();

        // Save re-encoded smaller JPEG version
        let resized = resize(&hi_res, 128, 96, FilterType::Lanczos3);
        let jpg_path = dir.join("reencoded.jpg");
        let rgb = image::DynamicImage::ImageRgba8(resized).to_rgb8();
        let mut jpg_bytes = Vec::new();
        JpegEncoder::new_with_quality(&mut jpg_bytes, 75)
            .encode(rgb.as_raw(), 128, 96, ExtendedColorType::Rgb8)
            .unwrap();
        fs::write(&jpg_path, jpg_bytes).unwrap();

        let h_jpg = compute_dhash_for_media(&jpg_path, None).unwrap();
        let dist_near = (h_orig ^ h_jpg).count_ones();
        assert!(
            dist_near <= 4,
            "expected near-duplicate distance <= 4, got {dist_near}"
        );

        // Unrelated pattern (flipped brightness without flipping x) should have large Hamming distance
        let mut inverted = RgbaImage::new(256, 192);
        for (x, y, px) in hi_res.enumerate_pixels() {
            inverted.put_pixel(
                x,
                y,
                image::Rgba([255 - px[0], 255 - px[1], 255 - px[2], 255]),
            );
        }
        let h_inv = dhash_rgba(inverted.as_raw(), 256, 192).unwrap();
        let dist_far = (h_orig ^ h_inv).count_ones();
        assert!(
            dist_far >= 20,
            "expected unrelated distance >= 20, got {dist_far}"
        );

        assert_eq!(dhash_rgba(&[], 0, 0), None);
        assert_eq!(dhash_rgba(&[0u8; 4], 2, 2), None);

        let _ = fs::remove_dir_all(dir);
    }
}
