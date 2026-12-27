//! Danbooru `.txt` sidecars next to a media file.

use std::fs;
use std::path::{Path, PathBuf};

use seiri_core::{TagCategory, normalize_tag_name};

use crate::error::MediaError;

/// One tag stored in a sidecar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarTag {
    pub name: String,
    pub category: TagCategory,
}

const PREFIXES: &[&str] = &[
    "rating",
    "character",
    "copyright",
    "artist",
    "meta",
    "general",
];

/// Path of the `.txt` sidecar beside `media`.
#[must_use]
pub fn sidecar_path_for(media: &Path) -> PathBuf {
    media.with_extension("txt")
}

/// Library-relative sidecar path using `/` separators.
#[must_use]
pub fn sidecar_rel_for(media_rel: &str) -> String {
    let path = Path::new(media_rel);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("tags");
    match path.parent().and_then(|parent| parent.to_str()) {
        Some(parent) if !parent.is_empty() => format!("{parent}/{stem}.txt"),
        _ => format!("{stem}.txt"),
    }
}

/// Parse sidecar text. A file with no category prefix is a comma-separated general list.
#[must_use]
pub fn parse_sidecar(text: &str) -> Vec<SidecarTag> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.lines().collect();
    let prefixed = lines.iter().any(|line| split_prefix(line).is_some());
    let mut tags = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let push = |name: &str,
                category: TagCategory,
                tags: &mut Vec<SidecarTag>,
                seen: &mut std::collections::BTreeSet<String>| {
        let name = normalize_tag_name(name);
        if name.is_empty() || !seen.insert(name.clone()) {
            return;
        }
        tags.push(SidecarTag { name, category });
    };
    if !prefixed {
        for name in normalized.replace('\n', ",").split(',') {
            push(name, TagCategory::General, &mut tags, &mut seen);
        }
        return tags;
    }
    for line in lines {
        let (category, payload) = match split_prefix(line) {
            Some((prefix, rest)) => (prefix, rest),
            None => (TagCategory::General, line),
        };
        for name in payload.split(',') {
            push(name, category, &mut tags, &mut seen);
        }
    }
    tags
}

/// Write tags in the Legacy prefixed layout.
#[must_use]
pub fn format_sidecar(tags: &[SidecarTag]) -> String {
    let mut blocks = Vec::new();
    for prefix in ["rating", "character", "copyright", "artist", "meta"] {
        let names: Vec<&str> = tags
            .iter()
            .filter(|tag| tag.category.as_str() == prefix)
            .map(|tag| tag.name.as_str())
            .collect();
        if !names.is_empty() {
            blocks.push(format!("{prefix}: {}", names.join(", ")));
        }
    }
    let general: Vec<&str> = tags
        .iter()
        .filter(|tag| {
            !matches!(
                tag.category,
                TagCategory::Rating
                    | TagCategory::Character
                    | TagCategory::Copyright
                    | TagCategory::Artist
                    | TagCategory::Meta
            )
        })
        .map(|tag| tag.name.as_str())
        .collect();
    if !general.is_empty() {
        blocks.push(general.join(", "));
    }
    blocks.join("\n")
}

/// Read and parse a sidecar file.
///
/// # Errors
///
/// Returns an I/O error when the file cannot be read.
pub fn read_sidecar(path: &Path) -> Result<Vec<SidecarTag>, MediaError> {
    let text = fs::read_to_string(path)?;
    Ok(parse_sidecar(&text))
}

/// Format `tags` and write them to `path`.
///
/// # Errors
///
/// Returns an I/O error when the file cannot be written.
pub fn write_sidecar(path: &Path, tags: &[SidecarTag]) -> Result<(), MediaError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, format_sidecar(tags))?;
    Ok(())
}

fn split_prefix(line: &str) -> Option<(TagCategory, &str)> {
    let trimmed = line.trim();
    let (prefix, rest) = trimmed.split_once(':')?;
    if !PREFIXES.contains(&prefix.trim().to_ascii_lowercase().as_str()) {
        return None;
    }
    let category = TagCategory::parse(prefix.trim())?;
    Some((category, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_prefixed_and_plain_sidecars() {
        let tags = vec![
            SidecarTag {
                name: "hatsune miku".to_string(),
                category: TagCategory::Character,
            },
            SidecarTag {
                name: "smile".to_string(),
                category: TagCategory::General,
            },
            SidecarTag {
                name: "safe".to_string(),
                category: TagCategory::Rating,
            },
        ];
        let text = format_sidecar(&tags);
        let parsed = parse_sidecar(&text);
        assert!(
            parsed
                .iter()
                .any(|tag| tag.name == "hatsune miku" && tag.category == TagCategory::Character)
        );
        assert!(parsed.iter().any(|tag| tag.name == "smile"));
        assert_eq!(
            parse_sidecar("Black_Shirt, smile, smile"),
            vec![
                SidecarTag {
                    name: "black shirt".to_string(),
                    category: TagCategory::General,
                },
                SidecarTag {
                    name: "smile".to_string(),
                    category: TagCategory::General,
                },
            ]
        );
        assert_eq!(sidecar_rel_for("album/photo.jpg"), "album/photo.txt");
        assert_eq!(sidecar_rel_for("clips/clip.mp4"), "clips/clip.txt");
        assert_eq!(
            sidecar_path_for(Path::new("clips/clip.mp4")),
            PathBuf::from("clips/clip.txt")
        );
        let dir = std::env::temp_dir().join(format!(
            "seiri-side-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = sidecar_path_for(&dir.join("photo.jpg"));
        write_sidecar(&path, &tags).unwrap();
        assert_eq!(read_sidecar(&path).unwrap().len(), parsed.len());
        let _ = std::fs::remove_dir_all(dir);
    }
}
