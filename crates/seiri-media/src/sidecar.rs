//! Unified portable `<stem>.seiri.json` sidecars holding tags (model + manual),
//! confidence scores, rating, model metadata, captions, and transcripts.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use seiri_core::{TagCategory, normalize_tag_name};
use serde::{Deserialize, Serialize};

use crate::error::MediaError;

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

/// Manual tags and optional manual rating override stored in `<stem>.seiri.json`.
/// AI retagging never overwrites or removes entries in this section.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SeiriManualTags {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub character: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artist: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meta: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub franchise: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub general: Vec<String>,
}

impl SeiriManualTags {
    /// True when no manual rating or manual tags are recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rating.is_none()
            && self.character.is_empty()
            && self.artist.is_empty()
            && self.meta.is_empty()
            && self.franchise.is_empty()
            && self.general.is_empty()
    }

    /// Borrow the tag list for a non-rating category.
    #[must_use]
    pub fn list_for(&self, category: TagCategory) -> &[String] {
        match category {
            TagCategory::Character => &self.character,
            TagCategory::Artist => &self.artist,
            TagCategory::Meta => &self.meta,
            TagCategory::Franchise => &self.franchise,
            TagCategory::General => &self.general,
            TagCategory::Rating => &[],
        }
    }

    /// Mutably borrow the tag list for a non-rating category.
    pub fn list_for_mut(&mut self, category: TagCategory) -> Option<&mut Vec<String>> {
        match category {
            TagCategory::Character => Some(&mut self.character),
            TagCategory::Artist => Some(&mut self.artist),
            TagCategory::Meta => Some(&mut self.meta),
            TagCategory::Franchise => Some(&mut self.franchise),
            TagCategory::General => Some(&mut self.general),
            TagCategory::Rating => None,
        }
    }

    /// Add a canonical tag name into `category` without duplicates.
    pub fn add(&mut self, category: TagCategory, name: &str) {
        let canonical = normalize_tag_name(name);
        if canonical.is_empty() {
            return;
        }
        // Keep a tag in at most one manual category.
        self.remove(&canonical);
        if let Some(list) = self.list_for_mut(category) {
            list.push(canonical);
            list.sort();
            list.dedup();
        }
    }

    /// Remove a canonical tag name from all manual category lists.
    pub fn remove(&mut self, name: &str) {
        let canonical = normalize_tag_name(name);
        if canonical.is_empty() {
            return;
        }
        for list in [
            &mut self.character,
            &mut self.artist,
            &mut self.meta,
            &mut self.franchise,
            &mut self.general,
        ] {
            list.retain(|t| normalize_tag_name(t) != canonical);
        }
    }
}

/// Portable, per-media metadata sidecar stored alongside media as `<stem>.seiri.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SeiriMetadataSidecar {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rating: BTreeMap<String, Option<f32>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub character: BTreeMap<String, Option<f32>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub artist: BTreeMap<String, Option<f32>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub meta: BTreeMap<String, Option<f32>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub franchise: BTreeMap<String, Option<f32>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub general: BTreeMap<String, Option<f32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_tagged_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models_used: Vec<String>,
    #[serde(default, skip_serializing_if = "SeiriManualTags::is_empty")]
    pub manual_tags: SeiriManualTags,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub captions: BTreeMap<String, SeiriCaptionEntry>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub transcripts: BTreeMap<String, SeiriTranscriptEntry>,
}

impl SeiriMetadataSidecar {
    /// True when every section of the sidecar is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rating.is_empty()
            && self.character.is_empty()
            && self.artist.is_empty()
            && self.meta.is_empty()
            && self.franchise.is_empty()
            && self.general.is_empty()
            && self.last_tagged_at.is_none()
            && self.models_used.is_empty()
            && self.manual_tags.is_empty()
            && self.captions.is_empty()
            && self.transcripts.is_empty()
    }

    /// Mutably borrow the model tag map for a non-rating category.
    pub fn model_map_mut(
        &mut self,
        category: TagCategory,
    ) -> Option<&mut BTreeMap<String, Option<f32>>> {
        match category {
            TagCategory::Character => Some(&mut self.character),
            TagCategory::Artist => Some(&mut self.artist),
            TagCategory::Meta => Some(&mut self.meta),
            TagCategory::Franchise => Some(&mut self.franchise),
            TagCategory::General => Some(&mut self.general),
            TagCategory::Rating => None,
        }
    }

    /// Effective rating (`manual_tags.rating` takes precedence over model `rating`).
    #[must_use]
    pub fn effective_rating(&self) -> Option<&str> {
        self.manual_tags
            .rating
            .as_deref()
            .or_else(|| self.rating.keys().next().map(String::as_str))
    }

    /// Remove a tag name from all model category maps.
    pub fn remove_model_tag(&mut self, name: &str) {
        let canonical = normalize_tag_name(name);
        if canonical.is_empty() {
            return;
        }
        for map in [
            &mut self.character,
            &mut self.artist,
            &mut self.meta,
            &mut self.franchise,
            &mut self.general,
        ] {
            map.remove(&canonical);
        }
    }

    /// Clear all model and manual tag metadata while keeping captions and transcripts intact.
    pub fn clear_tags(&mut self) {
        self.rating.clear();
        self.character.clear();
        self.artist.clear();
        self.meta.clear();
        self.franchise.clear();
        self.general.clear();
        self.last_tagged_at = None;
        self.models_used.clear();
        self.manual_tags = SeiriManualTags::default();
    }

    /// Iterator over all model tags as `(category, name, confidence)`.
    pub fn iter_model_tags(&self) -> impl Iterator<Item = (TagCategory, &str, Option<f32>)> {
        [
            (TagCategory::Character, &self.character),
            (TagCategory::Artist, &self.artist),
            (TagCategory::Meta, &self.meta),
            (TagCategory::Franchise, &self.franchise),
            (TagCategory::General, &self.general),
        ]
        .into_iter()
        .flat_map(|(cat, map)| map.iter().map(move |(k, v)| (cat, k.as_str(), *v)))
    }

    /// Iterator over all manual tags as `(category, name)`.
    pub fn iter_manual_tags(&self) -> impl Iterator<Item = (TagCategory, &str)> {
        [
            (TagCategory::Character, &self.manual_tags.character),
            (TagCategory::Artist, &self.manual_tags.artist),
            (TagCategory::Meta, &self.manual_tags.meta),
            (TagCategory::Franchise, &self.manual_tags.franchise),
            (TagCategory::General, &self.manual_tags.general),
        ]
        .into_iter()
        .flat_map(|(cat, list)| list.iter().map(move |name| (cat, name.as_str())))
    }
}

/// Round confidence scores to 4 decimal places for compact, readable JSON output.
#[must_use]
pub fn round_confidence(score: f32) -> f32 {
    (score * 10_000.0).round() / 10_000.0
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

/// Read `<stem>.seiri.json` if it exists, otherwise return an empty [`SeiriMetadataSidecar`].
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
    if doc.is_empty() {
        remove_if_exists(&target)?;
        return Ok(target);
    }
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

fn remove_if_exists(path: &Path) -> Result<(), MediaError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(MediaError::Io(err)),
    }
}

/// Replace model tag maps in `<stem>.seiri.json` while preserving `manual_tags` (including
/// `manual_tags.rating`), `captions`, and `transcripts`.
///
/// # Errors
///
/// Propagates I/O and JSON errors.
pub fn apply_model_tags_to_seiri(
    media_path: &Path,
    rating: Option<(&str, f32)>,
    tags: &[(String, TagCategory, f32)],
    models_used: &[String],
    last_tagged_at: &str,
    save_confidences: bool,
) -> Result<SeiriMetadataSidecar, MediaError> {
    let target = seiri_sidecar_path_for(media_path);
    let mut doc = read_seiri_sidecar_or_default(&target)?;

    doc.character.clear();
    doc.artist.clear();
    doc.meta.clear();
    doc.franchise.clear();
    doc.general.clear();
    doc.rating.clear();

    // Preserve a manual rating override — never re-add top-level `rating`.
    if doc.manual_tags.rating.is_none()
        && let Some((name, score)) = rating
    {
        let canonical = normalize_tag_name(name);
        if !canonical.is_empty() {
            doc.rating
                .insert(canonical, save_confidences.then(|| round_confidence(score)));
        }
    }

    for (name, category, score) in tags {
        let canonical = normalize_tag_name(name);
        if canonical.is_empty() || *category == TagCategory::Rating {
            continue;
        }
        if let Some(map) = doc.model_map_mut(*category) {
            let val = save_confidences.then(|| round_confidence(*score));
            map.insert(canonical, val);
        }
    }

    let mut clean_models: Vec<String> = models_used
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    clean_models.sort();
    clean_models.dedup();
    doc.models_used = clean_models;
    doc.last_tagged_at = (!last_tagged_at.trim().is_empty()).then(|| last_tagged_at.to_string());

    write_seiri_sidecar_atomic(media_path, &doc)?;
    Ok(doc)
}

/// Apply manual tag additions, removals, and optional manual rating override to `<stem>.seiri.json`.
///
/// When `rating_change` is `Some(_)`, top-level model `rating` is removed and
/// `manual_tags.rating` is updated to the new value (or cleared if `Some(None)`).
///
/// # Errors
///
/// Propagates I/O and JSON errors.
pub fn sync_manual_edits_to_seiri(
    media_path: &Path,
    added: &[(String, TagCategory)],
    removed: &[String],
    rating_change: Option<Option<&str>>,
) -> Result<SeiriMetadataSidecar, MediaError> {
    let target = seiri_sidecar_path_for(media_path);
    let mut doc = read_seiri_sidecar_or_default(&target)?;

    for name in removed {
        doc.remove_model_tag(name);
        doc.manual_tags.remove(name);
    }
    for (name, category) in added {
        if *category == TagCategory::Rating {
            continue;
        }
        doc.manual_tags.add(*category, name);
    }
    if let Some(new_rating) = rating_change {
        // Always remove model `rating` when user explicitly sets or clears rating.
        doc.rating.clear();
        doc.manual_tags.rating = new_rating.map(normalize_tag_name).filter(|s| !s.is_empty());
    }

    write_seiri_sidecar_atomic(media_path, &doc)?;
    Ok(doc)
}

/// Clear all model and manual tags/rating/metadata from `<stem>.seiri.json`,
/// keeping captions and transcripts intact (deleting the file if completely empty).
///
/// # Errors
///
/// Propagates I/O and JSON errors.
pub fn clear_tags_in_seiri(media_path: &Path) -> Result<SeiriMetadataSidecar, MediaError> {
    let target = seiri_sidecar_path_for(media_path);
    if !target.is_file() {
        return Ok(SeiriMetadataSidecar::default());
    }
    let mut doc = read_seiri_sidecar_or_default(&target)?;
    doc.clear_tags();
    write_seiri_sidecar_atomic(media_path, &doc)?;
    Ok(doc)
}

/// Upsert one caption entry in `<stem>.seiri.json` without touching tags or other models.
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

/// Upsert one transcript entry in `<stem>.seiri.json` without touching tags or other models.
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

/// Remove one model's caption or transcript entry from `<stem>.seiri.json` (deleting the file only if completely empty).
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
    write_seiri_sidecar_atomic(media_path, &doc)?;
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "seiri-json-{label}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn unified_seiri_json_omits_version_and_empty_sections_and_preserves_manual_override() {
        let dir = temp_dir("unified");
        let media = dir.join("art.png");
        let models = vec!["pixai-tagger-v1.0".to_string()];

        let d1 = apply_model_tags_to_seiri(
            &media,
            Some(("general", 0.99034)),
            &[
                ("ganyu".to_string(), TagCategory::Character, 0.81),
                ("original".to_string(), TagCategory::Franchise, 0.58),
                ("2girl".to_string(), TagCategory::General, 0.79),
            ],
            &models,
            "2026-12-31T15:10:00Z",
            true,
        )
        .unwrap();
        assert_eq!(d1.rating.get("general"), Some(&Some(0.9903)));
        assert_eq!(d1.franchise.get("original"), Some(&Some(0.58)));

        let raw = fs::read_to_string(seiri_sidecar_path_for(&media)).unwrap();
        assert!(!raw.contains("\"version\""));
        assert!(!raw.contains("\"captions\""));
        assert!(!raw.contains("\"manual_tags\""));

        // Manual override removes top-level `rating` and moves it to `manual_tags.rating`.
        let d2 = sync_manual_edits_to_seiri(
            &media,
            &[
                ("miku".to_string(), TagCategory::Character),
                ("custom tag".to_string(), TagCategory::General),
            ],
            &["2girl".to_string()],
            Some(Some("sensitive")),
        )
        .unwrap();
        assert!(d2.rating.is_empty());
        assert_eq!(d2.manual_tags.rating.as_deref(), Some("sensitive"));
        assert_eq!(d2.manual_tags.character, vec!["miku".to_string()]);
        assert_eq!(d2.manual_tags.general, vec!["custom tag".to_string()]);
        assert!(!d2.general.contains_key("2girl"));

        // Retagging preserves manual_tags and manual_tags.rating (does not restore top-level rating).
        let d3 = apply_model_tags_to_seiri(
            &media,
            Some(("explicit", 0.92)),
            &[("solo".to_string(), TagCategory::General, 0.85)],
            &["wd-swinv2-tagger-v3".to_string()],
            "2026-12-31T16:00:00Z",
            false,
        )
        .unwrap();
        assert!(d3.rating.is_empty());
        assert_eq!(d3.manual_tags.rating.as_deref(), Some("sensitive"));
        assert_eq!(d3.manual_tags.character, vec!["miku".to_string()]);
        assert_eq!(d3.general.get("solo"), Some(&None));
        assert_eq!(d3.effective_rating(), Some("sensitive"));

        // Clearing tags preserves captions/transcripts; removes file when nothing remains.
        upsert_seiri_caption(&media, "manual", "keep me", "2026-12-31T16:05:00Z").unwrap();
        let after_clear = clear_tags_in_seiri(&media).unwrap();
        assert!(after_clear.rating.is_empty());
        assert!(after_clear.manual_tags.is_empty());
        assert_eq!(after_clear.captions["manual"].text, "keep me");
        assert!(seiri_sidecar_path_for(&media).exists());

        remove_seiri_entry(&media, "manual", false).unwrap();
        assert!(!seiri_sidecar_path_for(&media).exists());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn seiri_json_sidecar_preserves_multi_model_entries_and_writes_atomically() {
        let dir = temp_dir("captions");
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

        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty());

        remove_seiri_entry(&media, "toriigate-0.5", false).unwrap();
        remove_seiri_entry(&media, "qwen3-vl-8b-abliterated", false).unwrap();
        let after_rm = remove_seiri_entry(&media, "whisper-large-v3-turbo-q5_0", true).unwrap();
        assert!(after_rm.is_empty());
        assert!(!seiri_sidecar_path_for(&media).exists());

        let _ = fs::remove_dir_all(dir);
    }
}
