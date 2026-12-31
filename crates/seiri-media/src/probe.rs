//! Hash, dimensions, EXIF time, duration, and color for one file.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use seiri_core::MediaKind;

use crate::color::color_bucket_rgba;
use crate::container::{
    SniffedAnimFormat, find_embedded_jpeg, is_animated_gif, is_animated_webp, probe_container,
    sniff_anim_format,
};
use crate::error::MediaError;
use crate::timefmt::normalize_exif_datetime;

/// Bytes kept in memory while probing one file. Larger files are hashed in
/// full and only the head and tail are parsed for container headers.
pub const PROBE_FULL_LIMIT: u64 = 32 * 1024 * 1024;
const EDGE_BYTES: u64 = 4 * 1024 * 1024;

/// Facts a scan writes onto a media row. Favorites and tags are not touched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub content_hash: String,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub duration_ms: Option<i64>,
    pub taken_at: Option<String>,
    pub color_bucket: Option<String>,
    pub is_animated: Option<bool>,
}

/// Hash `path` and read dimensions, duration, EXIF time, and a color bucket.
///
/// # Errors
///
/// Returns an I/O error when the file cannot be read. A decoder miss leaves
/// the corresponding fields empty instead of failing the probe.
pub fn probe_file(path: &Path, kind: MediaKind) -> Result<Probe, MediaError> {
    let (hash, window) = read_window(path, PROBE_FULL_LIMIT)?;
    decode_window(path, kind, hash, &window)
}

/// Extract displayable EXIF key/value metadata pairs for the Preview Pane (`M5-T01`).
#[must_use]
pub fn read_exif_summary(path: &Path) -> Vec<(String, String)> {
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    let mut buf = vec![0u8; 512 * 1024];
    let n = file.read(&mut buf).unwrap_or(0);
    if n == 0 {
        return Vec::new();
    }
    let slice = &buf[..n];
    let mut cursor = std::io::Cursor::new(slice);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut cursor) else {
        return Vec::new();
    };
    let wanted = [
        (exif::Tag::Make, "Make"),
        (exif::Tag::Model, "Camera"),
        (exif::Tag::LensModel, "Lens"),
        (exif::Tag::FocalLength, "Focal"),
        (exif::Tag::FNumber, "Aperture"),
        (exif::Tag::ExposureTime, "Shutter"),
        (exif::Tag::PhotographicSensitivity, "ISO"),
        (exif::Tag::DateTimeOriginal, "Captured"),
    ];
    let mut out = Vec::new();
    for (tag, label) in wanted {
        if let Some(field) = exif.get_field(tag, exif::In::PRIMARY) {
            let val = field.display_value().with_unit(&exif).to_string();
            let clean = val.trim().trim_matches('"').to_string();
            if !clean.is_empty() {
                out.push((label.to_string(), clean));
            }
        }
    }
    out
}

pub(crate) fn read_window(path: &Path, full_limit: u64) -> Result<(String, Vec<u8>), MediaError> {
    read_window_parts(path, full_limit, EDGE_BYTES)
}

fn read_window_parts(
    path: &Path,
    full_limit: u64,
    edge_limit: u64,
) -> Result<(String, Vec<u8>), MediaError> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut hasher = blake3::Hasher::new();
    if len <= full_limit || len < 2 {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        hasher.update(&bytes);
        return Ok((hasher.finalize().to_hex().to_string(), bytes));
    }
    let edge = edge_limit.min(len / 2).max(1);
    let mut head = vec![0u8; usize::try_from(edge).unwrap_or(usize::MAX)];
    file.read_exact(&mut head)?;
    hasher.update(&head);
    let mut middle = vec![0u8; 64 * 1024];
    let mut left = len - edge - edge;
    while left > 0 {
        let chunk = usize::try_from(left.min(middle.len() as u64)).unwrap_or(middle.len());
        file.read_exact(&mut middle[..chunk])?;
        hasher.update(&middle[..chunk]);
        left -= u64::try_from(chunk).unwrap_or(0);
    }
    let mut tail = vec![0u8; usize::try_from(edge).unwrap_or(usize::MAX)];
    file.read_exact(&mut tail)?;
    hasher.update(&tail);
    let mut window = head;
    window.extend_from_slice(&tail);
    Ok((hasher.finalize().to_hex().to_string(), window))
}

fn decode_window(
    path: &Path,
    kind: MediaKind,
    hash: String,
    window: &[u8],
) -> Result<Probe, MediaError> {
    let mut probe = Probe {
        content_hash: hash,
        width: None,
        height: None,
        duration_ms: None,
        taken_at: None,
        color_bucket: None,
        is_animated: None,
    };
    if kind == MediaKind::Image {
        probe.is_animated = Some(match sniff_anim_format(window) {
            Some(SniffedAnimFormat::Gif) => is_animated_gif(path),
            Some(SniffedAnimFormat::Webp) => is_animated_webp(window),
            None => false,
        });
        if let Ok(image) = image::open(path) {
            apply_image(&mut probe, &image);
        }
        if probe.taken_at.is_none() {
            probe.taken_at = exif_taken_at(window);
        }
    }
    if probe.width.is_none() || kind == MediaKind::Video {
        let container = probe_container(window);
        if probe.width.is_none() {
            probe.width = container.width.and_then(|value| i32::try_from(value).ok());
            probe.height = container.height.and_then(|value| i32::try_from(value).ok());
        }
        if probe.duration_ms.is_none() {
            probe.duration_ms = container.duration_ms;
        }
        if kind == MediaKind::Video && probe.duration_ms.is_none_or(|d| d <= 0) {
            if let Some(ffmpeg) = crate::thumb::find_ffmpeg_path(None)
                && let Some(secs) = crate::thumb::probe_duration_ffmpeg(&ffmpeg, path)
            {
                let ms = (secs * 1000.0).round() as i64;
                if ms > 0 {
                    probe.duration_ms = Some(ms);
                }
            }
            #[cfg(windows)]
            if probe.duration_ms.is_none_or(|d| d <= 0)
                && let Some(ms) = crate::win::probe_video_duration_mf(path)
            {
                probe.duration_ms = Some(ms);
            }
        }
    }
    if (probe.width.is_none() || probe.color_bucket.is_none())
        && let Some(jpeg) = find_embedded_jpeg(window)
        && let Ok(image) = image::load_from_memory(&jpeg)
    {
        if probe.width.is_none() {
            apply_image(&mut probe, &image);
        } else if probe.color_bucket.is_none() {
            probe.color_bucket = Some(
                color_bucket_rgba(image.to_rgba8().as_raw(), image.width(), image.height())
                    .to_string(),
            );
        }
        if probe.taken_at.is_none() {
            probe.taken_at = exif_taken_at(&jpeg);
        }
    }
    #[cfg(windows)]
    if kind == MediaKind::Image
        && probe.width.is_none()
        && let Ok((width, height)) = crate::win::wic_size(path)
    {
        probe.width = i32::try_from(width).ok();
        probe.height = i32::try_from(height).ok();
    }
    Ok(probe)
}

fn apply_image(probe: &mut Probe, image: &image::DynamicImage) {
    probe.width = i32::try_from(image.width()).ok();
    probe.height = i32::try_from(image.height()).ok();
    let rgba = image.to_rgba8();
    probe.color_bucket =
        Some(color_bucket_rgba(rgba.as_raw(), rgba.width(), rgba.height()).to_string());
}

fn exif_taken_at(bytes: &[u8]) -> Option<String> {
    let mut cursor = std::io::Cursor::new(bytes);
    let exif = exif::Reader::new().read_from_container(&mut cursor).ok()?;
    let mut fallback = None;
    for field in exif.fields() {
        let number = field.tag.number();
        let preferred = number == exif::Tag::DateTimeOriginal.number();
        let accepted = preferred || number == exif::Tag::DateTime.number();
        if !accepted {
            continue;
        }
        let parsed = ascii_datetime(&field.value)
            .or_else(|| normalize_exif_datetime(&field.display_value().to_string()));
        if preferred {
            return parsed;
        }
        fallback = parsed;
    }
    fallback
}

fn ascii_datetime(value: &exif::Value) -> Option<String> {
    let exif::Value::Ascii(values) = value else {
        return None;
    };
    let raw = std::str::from_utf8(values.first()?).ok()?;
    normalize_exif_datetime(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn hashes_a_file_larger_than_the_full_read_limit_without_dropping_bytes() {
        let dir = std::env::temp_dir().join(format!(
            "seiri-probe-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wide.bin");
        let mut body = vec![7u8; 64];
        body.extend_from_slice(&[9u8; 64]);
        std::fs::write(&path, &body).unwrap();
        let (hash, window) = read_window_parts(&path, 32, 32).unwrap();
        assert_eq!(hash, blake3::hash(&body).to_hex().to_string());
        assert_eq!(window.len(), 64);
        assert_eq!(&window[..32], &body[..32]);
        assert_eq!(&window[32..], &body[body.len() - 32..]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reads_exif_datetime_original_from_a_jpeg_header() {
        let bytes = jpeg_with_datetime("2024:05:06 07:08:09");
        let mut cursor = std::io::Cursor::new(bytes.as_slice());
        let exif = exif::Reader::new()
            .read_from_container(&mut cursor)
            .unwrap_or_else(|err| panic!("exif parse failed: {err}"));
        let fields: Vec<String> = exif
            .fields()
            .map(|field| format!("{} {}", field.tag, field.display_value()))
            .collect();
        assert!(
            exif_taken_at(&bytes).as_deref() == Some("2024-05-06T07:08:09"),
            "fields {fields:?}"
        );
        let mut file = tempfile_jpeg(&bytes);
        let probe = probe_file(&file, MediaKind::Image).unwrap();
        assert_eq!(probe.taken_at.as_deref(), Some("2024-05-06T07:08:09"));
        assert!(!probe.content_hash.is_empty());
        let _ = std::fs::remove_file(&file);
        file.set_extension("gone");
    }

    fn tempfile_jpeg(bytes: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "seiri-exif-{}.jpg",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut file = File::create(&path).unwrap();
        file.write_all(bytes).unwrap();
        path
    }

    fn jpeg_with_datetime(stamp: &str) -> Vec<u8> {
        assert_eq!(stamp.len(), 19);
        let mut tiff = Vec::new();
        tiff.extend_from_slice(&[0x49, 0x49, 0x2A, 0x00, 0x08, 0x00, 0x00, 0x00]);
        tiff.extend_from_slice(&[0x01, 0x00]);
        tiff.extend_from_slice(&[
            0x03, 0x90, 0x02, 0x00, 0x14, 0x00, 0x00, 0x00, 0x1A, 0x00, 0x00, 0x00,
        ]);
        tiff.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]);
        tiff.extend_from_slice(stamp.as_bytes());
        tiff.push(0);
        let mut payload = b"Exif\0\0".to_vec();
        payload.extend_from_slice(&tiff);
        let length = u16::try_from(payload.len() + 2).unwrap();
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpeg.extend_from_slice(&length.to_be_bytes());
        jpeg.extend_from_slice(&payload);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);
        jpeg
    }
}
