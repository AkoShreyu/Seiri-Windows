//! Library media rows. Timestamps are RFC3339 strings so the SQLite text columns
//! stay compatible with Legacy v5 without a datetime crate.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Strip Windows verbatim path prefixes (`\\?\` and `\\?\UNC\` → `\\`) for clean
/// display and shell compatibility.
#[must_use]
pub fn strip_verbatim_str(raw: &str) -> String {
    let bytes = raw.as_bytes();
    if bytes.len() >= 4 && &bytes[..4] == br"\\?\" {
        let rest = &raw[4..];
        if rest.len() >= 4
            && rest.as_bytes()[..3].eq_ignore_ascii_case(b"unc")
            && rest.as_bytes()[3] == b'\\'
        {
            return format!(r"\\{}", &rest[4..]);
        }
        return rest.to_string();
    }
    raw.to_string()
}

/// Strip Windows verbatim path prefixes (`\\?\` / `\\?\UNC\`) from a [`Path`].
#[must_use]
pub fn strip_verbatim_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let stripped = strip_verbatim_str(&raw);
    if stripped.as_str() == raw.as_ref() {
        path.to_path_buf()
    } else {
        PathBuf::from(stripped)
    }
}

/// Format a [`Path`] for UI display without `\\?\` verbatim prefixes.
#[must_use]
pub fn display_path(path: &Path) -> String {
    strip_verbatim_str(&path.to_string_lossy())
}

/// Image or video. Stored in SQLite as `image` / `video`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    Image,
    Video,
}

impl MediaKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "image" | "images" | "photo" | "photos" | "picture" | "pictures" => Some(Self::Image),
            "video" | "videos" | "vid" => Some(Self::Video),
            _ => None,
        }
    }
}

impl std::fmt::Display for MediaKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Danbooru rating stored on `media.rating` and matched by `rating:` queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Rating {
    General,
    Sensitive,
    Questionable,
    Explicit,
}

impl Rating {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Sensitive => "sensitive",
            Self::Questionable => "questionable",
            Self::Explicit => "explicit",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "g" | "general" | "safe" => Some(Self::General),
            "s" | "sensitive" => Some(Self::Sensitive),
            "q" | "questionable" => Some(Self::Questionable),
            "e" | "explicit" => Some(Self::Explicit),
            _ => None,
        }
    }
}

impl std::fmt::Display for Rating {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One indexed file. `rel_path` is unique across the library (Legacy v5 contract).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaItem {
    pub id: i64,
    pub folder_id: Option<i64>,
    pub rel_path: String,
    pub file_name: String,
    pub ext: String,
    pub kind: MediaKind,
    pub byte_size: i64,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub duration_ms: Option<i64>,
    pub content_hash: Option<String>,
    pub mtime_utc: String,
    pub taken_at: Option<String>,
    pub added_at: String,
    pub is_favorite: bool,
    pub is_missing: bool,
    pub sidecar_rel: Option<String>,
    pub sidecar_mtime: Option<String>,
    pub tag_count: i32,
    pub tagged_at: Option<String>,
    pub thumb_rel: Option<String>,
    pub rating: Option<String>,
    pub tag_error: Option<String>,
    pub color_bucket: Option<String>,
}

/// Filesystem fields written by a scan. Favorites, tags, and ratings are left alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaUpsert {
    pub folder_id: Option<i64>,
    pub rel_path: String,
    pub file_name: String,
    pub ext: String,
    pub kind: MediaKind,
    pub byte_size: i64,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub duration_ms: Option<i64>,
    pub content_hash: Option<String>,
    pub mtime_utc: String,
    pub taken_at: Option<String>,
    pub added_at: String,
    pub sidecar_rel: Option<String>,
    pub sidecar_mtime: Option<String>,
    pub thumb_rel: Option<String>,
    pub is_animated: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_and_rating_accept_legacy_spellings() {
        assert_eq!(MediaKind::parse("Image"), Some(MediaKind::Image));
        assert_eq!(MediaKind::parse("videos"), Some(MediaKind::Video));
        assert_eq!(MediaKind::parse("audio"), None);
        assert_eq!(Rating::parse("e"), Some(Rating::Explicit));
        assert_eq!(Rating::parse("SAFE"), Some(Rating::General));
        assert_eq!(Rating::parse("q"), Some(Rating::Questionable));
        assert_eq!(Rating::parse("nope"), None);
        assert_eq!(Rating::Explicit.as_str(), "explicit");
    }

    #[test]
    fn strip_verbatim_handles_drive_and_unc_paths() {
        assert_eq!(
            strip_verbatim_str(r"\\?\C:\Users\Test\pic.png"),
            r"C:\Users\Test\pic.png"
        );
        assert_eq!(
            strip_verbatim_str(r"\\?\UNC\nas\media\a.jpg"),
            r"\\nas\media\a.jpg"
        );
        assert_eq!(
            strip_verbatim_str(r"\\?\unc\nas\media\a.jpg"),
            r"\\nas\media\a.jpg"
        );
        assert_eq!(strip_verbatim_str(r"D:\Photos\01.png"), r"D:\Photos\01.png");
        assert_eq!(
            display_path(Path::new(r"\\?\E:\Art\test.webp")),
            r"E:\Art\test.webp"
        );
    }
}
