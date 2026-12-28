//! Danbooru `.txt` sidecars and `.seiri.json` caption/transcript sidecars next to media files.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use seiri_core::{TagCategory, normalize_tag_name};
use serde::{Deserialize, Serialize};

use crate::error::MediaError;

/// Current `.seiri.json` schema version.
pub const SEIRI_SIDECAR_VERSION: u32 = 1;

static SIDECAR_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// One model caption stored in `<stem>.seiri.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeiriCaptionEntry {
    pub text: String,
    pub updated_at: String,
}

/// One model transcript stored in `<stem>.seiri.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeiriTranscriptEntry {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    pub updated_at: String,
}

/// Portable, per-media metadata sidecar stored alongside media as `<stem>.seiri.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SeiriMetadataSidecar {
    pub version: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub captions: BTreeMap<String, SeiriCaptionEntry>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub transcripts: BTreeMap<String, SeiriTranscriptEntry>,
}

impl Default for SeiriMetadataSidecar {
    fn default() -> Self {
        Self {
            version: SEIRI_SIDECAR_VERSION,
            captions: BTreeMap::new(),
            transcripts: BTreeMap::new(),
        }
    }
}

/// Return `<stem>.seiri.json` next to `media_path` (strips Windows `\\?\` prefix).
#[must_use]
pub fn seiri_sidecar_path_for(media_path: &Path) -> PathBuf {
    let clean = seiri_core::strip_verbatim_path(media_path);
    clean.with_extension("seiri.json")
}

/// Return the relative unix `.seiri.json` sidecar path matching `rel_path`.
#[must_use]
pub fn seiri_sidecar_rel_for(rel_path: &str) -> String {
    let normalized = rel_path.replace('\\', "/");
    let slash = normalized.rfind('/');
    let dot = normalized.rfind('.');
    match (slash, dot) {
        (Some(s), Some(d)) if d > s + 1 => format!("{}.seiri.json", &normalized[..d]),
        (None, Some(d)) if d > 0 => format!("{}.seiri.json", &normalized[..d]),
        _ => format!("{normalized}.seiri.json"),
    }
}

/// Read `<stem>.seiri.json` from `sidecar_path`.
///
/// # Errors
///
/// Returns an I/O error or invalid JSON error when the file cannot be read or parsed.
pub fn read_seiri_sidecar(sidecar_path: &Path) -> Result<SeiriMetadataSidecar, MediaError> {
    let text = fs::read_to_string(sidecar_path)?;
    serde_json::from_str::<SeiriMetadataSidecar>(&text)
        .map_err(|err| MediaError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, err)))
}

/// Read `<stem>.seiri.json` if it exists, otherwise return an empty v1 [`SeiriMetadataSidecar`].
///
/// # Errors
///
/// Returns I/O/JSON errors except `NotFound`.
pub fn read_seiri_sidecar_or_default(
    sidecar_path: &Path,
) -> Result<SeiriMetadataSidecar, MediaError> {
    match fs::read_to_string(sidecar_path) {
        Ok(text) => serde_json::from_str::<SeiriMetadataSidecar>(&text).map_err(|err| {
            MediaError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, err))
        }),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok(SeiriMetadataSidecar::default())
        }
        Err(err) => Err(MediaError::Io(err)),
    }
}

/// Atomically write `doc` to `<stem>.seiri.json` next to `media_path` using a sibling temp file + rename.
///
/// # Errors
///
/// Returns [`MediaError`] on serialization or filesystem failure.
pub fn write_seiri_sidecar_atomic(
    media_path: &Path,
    doc: &SeiriMetadataSidecar,
) -> Result<PathBuf, MediaError> {
    let target = seiri_sidecar_path_for(media_path);
    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(doc)
        .map_err(|err| MediaError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, err)))?;
    let seq = SIDECAR_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        "{}.tmp.{}.{}",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("meta.seiri.json"),
        std::process::id(),
        seq
    );
    let tmp_path = target.with_file_name(tmp_name);
    {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(json.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
    }
    if let Err(err) = fs::rename(&tmp_path, &target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(MediaError::Io(err));
    }
    Ok(target)
}

/// Upsert one caption entry in `<stem>.seiri.json` without touching captions/transcripts from other models.
///
/// # Errors
///
/// Propagates I/O and JSON errors.
pub fn upsert_seiri_caption(
    media_path: &Path,
    model_id: &str,
    text: &str,
    updated_at: &str,
) -> Result<SeiriMetadataSidecar, MediaError> {
    let target = seiri_sidecar_path_for(media_path);
    let mut doc = read_seiri_sidecar_or_default(&target)?;
    doc.version = SEIRI_SIDECAR_VERSION;
    doc.captions.insert(
        model_id.to_string(),
        SeiriCaptionEntry {
            text: text.to_string(),
            updated_at: updated_at.to_string(),
        },
    );
    write_seiri_sidecar_atomic(media_path, &doc)?;
    Ok(doc)
}

/// Upsert one transcript entry in `<stem>.seiri.json` without touching captions/transcripts from other models.
///
/// # Errors
///
/// Propagates I/O and JSON errors.
pub fn upsert_seiri_transcript(
    media_path: &Path,
    model_id: &str,
    text: &str,
    lang: Option<&str>,
    updated_at: &str,
) -> Result<SeiriMetadataSidecar, MediaError> {
    let target = seiri_sidecar_path_for(media_path);
    let mut doc = read_seiri_sidecar_or_default(&target)?;
    doc.version = SEIRI_SIDECAR_VERSION;
    doc.transcripts.insert(
        model_id.to_string(),
        SeiriTranscriptEntry {
            text: text.to_string(),
            lang: lang.map(str::to_string),
            updated_at: updated_at.to_string(),
        },
    );
    write_seiri_sidecar_atomic(media_path, &doc)?;
    Ok(doc)
}

/// Remove one model's caption or transcript entry from `<stem>.seiri.json` (removing the file if empty).
///
/// # Errors
///
/// Propagates I/O and JSON errors.
pub fn remove_seiri_entry(
    media_path: &Path,
    model_id: &str,
    is_transcript: bool,
) -> Result<SeiriMetadataSidecar, MediaError> {
    let target = seiri_sidecar_path_for(media_path);
    let mut doc = read_seiri_sidecar_or_default(&target)?;
    if is_transcript {
        doc.transcripts.remove(model_id);
    } else {
        doc.captions.remove(model_id);
    }
    if doc.captions.is_empty() && doc.transcripts.is_empty() {
        match fs::remove_file(&target) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(MediaError::Io(err)),
        }
    } else {
        write_seiri_sidecar_atomic(media_path, &doc)?;
    }
    Ok(doc)
}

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

    #[test]
    fn seiri_json_sidecar_preserves_multi_model_entries_and_writes_atomically() {
        let dir = std::env::temp_dir().join(format!(
            "seiri-json-side-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let media = dir.join("clip.mp4");
        assert_eq!(seiri_sidecar_path_for(&media), dir.join("clip.seiri.json"));
        assert_eq!(
            seiri_sidecar_rel_for("folder/clip.mp4"),
            "folder/clip.seiri.json"
        );

        let d1 = upsert_seiri_caption(
            &media,
            "toriigate-0.5",
            "anime illustration caption",
            "2026-12-28T00:00:00Z",
        )
        .unwrap();
        assert_eq!(d1.captions.len(), 1);

        let d2 = upsert_seiri_caption(
            &media,
            "qwen3-vl-8b-abliterated",
            "qwen detailed caption",
            "2026-12-28T00:01:00Z",
        )
        .unwrap();
        assert_eq!(d2.captions.len(), 2);
        assert_eq!(
            d2.captions["toriigate-0.5"].text,
            "anime illustration caption"
        );

        let d3 = upsert_seiri_transcript(
            &media,
            "whisper-large-v3-turbo-q5_0",
            "hello world",
            Some("en"),
            "2026-12-28T00:02:00Z",
        )
        .unwrap();
        assert_eq!(d3.captions.len(), 2);
        assert_eq!(
            d3.transcripts["whisper-large-v3-turbo-q5_0"]
                .lang
                .as_deref(),
            Some("en")
        );

        let reread = read_seiri_sidecar(&seiri_sidecar_path_for(&media)).unwrap();
        assert_eq!(reread, d3);

        // No stray .tmp files left behind.
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty());

        remove_seiri_entry(&media, "toriigate-0.5", false).unwrap();
        remove_seiri_entry(&media, "qwen3-vl-8b-abliterated", false).unwrap();
        let after_rm = remove_seiri_entry(&media, "whisper-large-v3-turbo-q5_0", true).unwrap();
        assert!(after_rm.captions.is_empty());
        assert!(!seiri_sidecar_path_for(&media).exists());

        let _ = fs::remove_dir_all(dir);
    }
}
