//! Which filename extensions the library indexes.

use seiri_core::MediaKind;

/// Image extensions, including formats Windows WIC decodes when the pure-Rust
/// decoder cannot (HEIC, AVIF, JXL, and common camera RAW).
const IMAGES: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff", "jxl", "avif", "heic", "heif",
    "cr2", "nef", "arw", "dng", "raf", "rw2",
];

const VIDEOS: &[&str] = &["mp4", "mkv", "webm", "mov", "avi", "wmv", "m4v"];

/// `Image` or `Video` for a lowercase extension without the dot.
#[must_use]
pub fn classify_ext(ext: &str) -> Option<MediaKind> {
    let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    if IMAGES.contains(&ext.as_str()) {
        Some(MediaKind::Image)
    } else if VIDEOS.contains(&ext.as_str()) {
        Some(MediaKind::Video)
    } else {
        None
    }
}

/// Lowercase extension without the dot, or an empty string.
#[must_use]
pub fn extension_of(file_name: &str) -> String {
    std::path::Path::new(file_name)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// Directory names the scanner does not enter.
#[must_use]
pub fn skip_directory(name: &str) -> bool {
    name.is_empty()
        || name.starts_with('.')
        || name.eq_ignore_ascii_case("$recycle.bin")
        || name.eq_ignore_ascii_case("system volume information")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_legacy_photo_and_video_extensions() {
        assert_eq!(classify_ext("JPG"), Some(MediaKind::Image));
        assert_eq!(classify_ext(".heic"), Some(MediaKind::Image));
        assert_eq!(classify_ext("dng"), Some(MediaKind::Image));
        assert_eq!(classify_ext("mp4"), Some(MediaKind::Video));
        assert_eq!(classify_ext("txt"), None);
        assert_eq!(extension_of("Photo.JPEG"), "jpeg");
        assert!(skip_directory(".git"));
        assert!(skip_directory(".seiri"));
        assert!(!skip_directory("Vacation"));
    }
}
