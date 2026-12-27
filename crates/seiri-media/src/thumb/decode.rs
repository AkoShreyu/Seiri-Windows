//! Pure-Rust thumbnail decode, with Windows Shell and WIC as later fallbacks.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use image::codecs::gif::GifDecoder;
use image::codecs::webp::WebPDecoder;
use image::imageops::FilterType;
use image::{AnimationDecoder, DynamicImage, GenericImageView, RgbaImage};

use crate::classify::classify_ext;
use crate::container::{find_embedded_jpeg, probe_container};
use crate::error::MediaError;
use crate::probe::PROBE_FULL_LIMIT;
use seiri_core::MediaKind;

/// Longest side requested for a gallery thumbnail.
pub const DEFAULT_EDGE_PX: u32 = 256;

/// Decoded thumbnail pixels, packed RGBA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaThumb {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl RgbaThumb {
    #[must_use]
    pub fn from_rgba(image: &RgbaImage) -> Self {
        Self {
            width: image.width(),
            height: image.height(),
            pixels: image.as_raw().clone(),
        }
    }
}

/// Fit `width`/`height` inside a square of `edge` pixels, preserving aspect.
#[must_use]
pub fn fit_size(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let edge = edge.max(1);
    if width == 0 || height == 0 {
        return (edge, edge);
    }
    if width.max(height) <= edge {
        return (width, height);
    }
    if width >= height {
        let height = (u64::from(height) * u64::from(edge) / u64::from(width)).max(1);
        (edge, u32::try_from(height).unwrap_or(1))
    } else {
        let width = (u64::from(width) * u64::from(edge) / u64::from(height)).max(1);
        (u32::try_from(width).unwrap_or(1), edge)
    }
}

/// Single RGBA frame from [`decode_preview_frames`] (still or animated GIF/WebP).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub delay_ms: u32,
}

const MAX_ANIMATED_FRAMES: usize = 240;

/// Decode a still image or animated GIF/WebP sequence scaled inside `max_edge_px`
/// for the Preview Pane (`M5-T01`) and Lightbox (`M5-T04`).
///
/// # Errors
///
/// Returns an error if the image cannot be decoded.
pub fn decode_preview_frames(
    path: &Path,
    max_edge_px: u32,
) -> Result<Vec<DecodedFrame>, MediaError> {
    let max_edge = max_edge_px.max(256);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    if ext == "gif"
        && let Ok(file) = File::open(path)
        && let Ok(decoder) = GifDecoder::new(BufReader::new(file))
        && let Ok(frames) = collect_animated(decoder.into_frames(), max_edge)
        && !frames.is_empty()
    {
        return Ok(frames);
    }

    if ext == "webp"
        && let Ok(file) = File::open(path)
        && let Ok(decoder) = WebPDecoder::new(BufReader::new(file))
        && decoder.has_animation()
        && let Ok(frames) = collect_animated(decoder.into_frames(), max_edge)
        && !frames.is_empty()
    {
        return Ok(frames);
    }

    let thumb = decode_thumbnail(path, max_edge)?;
    Ok(vec![DecodedFrame {
        width: thumb.width,
        height: thumb.height,
        rgba: thumb.pixels,
        delay_ms: 0,
    }])
}

fn collect_animated<'a>(
    frames: image::Frames<'a>,
    max_edge: u32,
) -> Result<Vec<DecodedFrame>, MediaError> {
    let mut out = Vec::new();
    for frame_res in frames.take(MAX_ANIMATED_FRAMES) {
        let frame =
            frame_res.map_err(|err| MediaError::message(format!("animation frame: {err}")))?;
        let (num, den) = frame.delay().numer_denom_ms();
        let delay_ms = (num / den.max(1)).max(20);
        let rgba = frame.into_buffer();
        let dyn_img = DynamicImage::ImageRgba8(rgba);
        let fitted = fit_image(&dyn_img, max_edge);
        out.push(DecodedFrame {
            width: fitted.width,
            height: fitted.height,
            rgba: fitted.pixels,
            delay_ms,
        });
    }
    Ok(out)
}

/// Decode a thumbnail for `path`, longest side `edge`.
///
/// Still images use the `image` crate. HEIC/RAW fall back to an embedded JPEG
/// preview, then (on Windows) Shell and WIC. Video tries Shell, which gives up
/// after a few seconds, then a sized poster. WIC is not a video decoder.
///
/// # Errors
///
/// Returns an error when every decoder misses and the file is not a video.
pub fn decode_thumbnail(path: &Path, edge: u32) -> Result<RgbaThumb, MediaError> {
    let edge = if edge == 0 { DEFAULT_EDGE_PX } else { edge };
    if let Ok(image) = image::open(path) {
        return Ok(fit_image(&image, edge));
    }
    let window = read_prefix(path, PROBE_FULL_LIMIT).unwrap_or_default();
    if let Some(jpeg) = find_embedded_jpeg(&window)
        && let Ok(image) = image::load_from_memory(&jpeg)
    {
        return Ok(fit_image(&image, edge));
    }
    #[cfg(windows)]
    if let Ok(thumb) = crate::win::shell_thumbnail(path, edge) {
        return Ok(thumb);
    }
    let ext = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    let kind = classify_ext(ext);
    // WIC registers still-image codecs (HEIC, AVIF, RAW). A video container
    // can stall a codec lookup the same way Shell can, and it cannot supply
    // the poster below.
    #[cfg(windows)]
    if kind != Some(MediaKind::Video)
        && let Ok(thumb) = crate::win::wic_rgba(path, edge)
    {
        return Ok(fit_thumb(&thumb, edge));
    }
    if kind == Some(MediaKind::Video) {
        let info = probe_container(&window);
        let (width, height) = (info.width.unwrap_or(320), info.height.unwrap_or(180));
        return Ok(poster(width, height, edge));
    }
    Err(MediaError::message(format!(
        "no thumbnail decoder for {}",
        path.display()
    )))
}

/// Extract `count` evenly spaced RGB/RGBA keyframes for video tagging (`M6-T03`).
/// Uses Media Foundation on Windows when available and falls back to `decode_thumbnail`.
///
/// # Errors
///
/// Returns an error when even the fallback thumbnail decode fails.
pub fn extract_video_keyframes(
    path: &Path,
    count: u32,
    edge: u32,
) -> Result<Vec<RgbaThumb>, MediaError> {
    let edge = edge.max(224);
    #[cfg(windows)]
    if let Ok(frames) = crate::win::extract_video_keyframes_mf(path, count, edge)
        && !frames.is_empty()
    {
        return Ok(frames);
    }
    let _ = count;
    Ok(vec![decode_thumbnail(path, edge)?])
}

fn read_prefix(path: &Path, limit: u64) -> Result<Vec<u8>, MediaError> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len().min(limit);
    let mut bytes = vec![0u8; usize::try_from(len).unwrap_or(0)];
    use std::io::Read;
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn fit_image(image: &DynamicImage, edge: u32) -> RgbaThumb {
    let (width, height) = fit_size(image.width(), image.height(), edge);
    let fitted = if (width, height) == image.dimensions() {
        image.to_rgba8()
    } else {
        image
            .resize_exact(width, height, FilterType::Triangle)
            .to_rgba8()
    };
    RgbaThumb::from_rgba(&fitted)
}

#[cfg(windows)]
fn fit_thumb(thumb: &RgbaThumb, edge: u32) -> RgbaThumb {
    if thumb.width.max(thumb.height) <= edge {
        return thumb.clone();
    }
    let image = RgbaImage::from_raw(thumb.width, thumb.height, thumb.pixels.clone())
        .map(DynamicImage::ImageRgba8);
    match image {
        Some(image) => fit_image(&image, edge),
        None => thumb.clone(),
    }
}

fn poster(width: u32, height: u32, edge: u32) -> RgbaThumb {
    let (width, height) = fit_size(width, height, edge);
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..width * height {
        pixels.extend_from_slice(&[32, 48, 64, 255]);
    }
    RgbaThumb {
        width,
        height,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, ImageFormat, Rgb};
    use std::io::Cursor;

    #[test]
    fn fit_preserves_aspect_inside_the_edge() {
        assert_eq!(fit_size(400, 200, 100), (100, 50));
        assert_eq!(fit_size(20, 10, 100), (20, 10));
    }

    #[test]
    fn decodes_png_and_an_embedded_jpeg_heic_and_an_mp4_poster() {
        let dir = std::env::temp_dir().join(format!(
            "seiri-dec-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a.png");
        let image: ImageBuffer<Rgb<u8>, Vec<u8>> =
            ImageBuffer::from_fn(30, 10, |_, _| Rgb([0, 0, 255]));
        image.save(&png).unwrap();
        let thumb = decode_thumbnail(&png, 16).unwrap();
        assert_eq!(thumb.width, 16);
        assert!(thumb.height >= 1);

        let mut jpeg = Vec::new();
        DynamicImage::ImageRgb8(image)
            .write_to(&mut Cursor::new(&mut jpeg), ImageFormat::Jpeg)
            .unwrap();
        let mut heic = b"ftypheic".to_vec();
        heic.extend_from_slice(&jpeg);
        let heic_path = dir.join("b.heic");
        std::fs::write(&heic_path, heic).unwrap();
        let heic_thumb = decode_thumbnail(&heic_path, 64).unwrap();
        assert!(heic_thumb.width > 0 && heic_thumb.height > 0);

        let mut mp4 = b"....ftyp".to_vec();
        mp4.extend_from_slice(b"mvhd");
        let mut payload = vec![0u8; 24];
        payload[12..16].copy_from_slice(&1000u32.to_be_bytes());
        payload[16..20].copy_from_slice(&1500u32.to_be_bytes());
        mp4.extend_from_slice(&payload);
        mp4.extend_from_slice(b"tkhd");
        let mut track = vec![0u8; 84];
        track[76..80].copy_from_slice(&(640u32 << 16).to_be_bytes());
        track[80..84].copy_from_slice(&(360u32 << 16).to_be_bytes());
        mp4.extend_from_slice(&track);
        let mp4_path = dir.join("c.mp4");
        std::fs::write(&mp4_path, mp4).unwrap();
        let poster = decode_thumbnail(&mp4_path, 160).unwrap();
        assert_eq!(poster.width, 160);
        assert_eq!(poster.height, 90);
        let _ = std::fs::remove_dir_all(dir);
    }
}
