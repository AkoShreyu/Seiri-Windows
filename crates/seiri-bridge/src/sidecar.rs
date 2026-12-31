//! Sidecar formatting profiles (`desktop` and `android`) using unified `.seiri.json` metadata
//! and `Franchise` category naming.

use std::collections::BTreeSet;

use seiri_core::{TagCategory, normalize_tag_name};
use seiri_media::{SeiriMetadataSidecar, round_confidence};

use crate::models::CachedTagEntry;

pub const PROFILE_DESKTOP: &str = "desktop";
pub const PROFILE_ANDROID: &str = "android";

/// Format tags into unified JSON (`"desktop"`) or flat LF Android profile text (`"android"`).
#[must_use]
pub fn format_profile(tags: &[CachedTagEntry], rating: Option<&str>, profile: &str) -> String {
    let is_desktop = profile.eq_ignore_ascii_case(PROFILE_DESKTOP);
    if is_desktop {
        let mut doc = SeiriMetadataSidecar::default();
        if let Some(r) = rating.map(normalize_tag_name).filter(|s| !s.is_empty()) {
            doc.rating.insert(r, None);
        }
        for t in tags {
            let name = normalize_tag_name(&t.name);
            if name.is_empty() {
                continue;
            }
            let cat = TagCategory::parse(&t.category).unwrap_or(TagCategory::General);
            if cat == TagCategory::Rating {
                continue;
            }
            if let Some(map) = doc.model_map_mut(cat) {
                map.insert(name, Some(round_confidence(t.confidence)));
            }
        }
        if doc.is_empty() {
            return String::new();
        }
        return serde_json::to_string_pretty(&doc).unwrap_or_default();
    }

    let mut lines = Vec::new();
    let mut seen = BTreeSet::new();
    if let Some(r) = rating.map(normalize_tag_name).filter(|s| !s.is_empty()) {
        seen.insert(format!("rating:{r}"));
        lines.push(format!("rating: {r}"));
    }

    let mut characters = Vec::new();
    let mut general = Vec::new();
    for t in tags {
        let name = normalize_tag_name(&t.name);
        if name.is_empty() {
            continue;
        }
        let cat = TagCategory::parse(&t.category).unwrap_or(TagCategory::General);
        if cat == TagCategory::Rating || !seen.insert(name.clone()) {
            continue;
        }
        if cat == TagCategory::Character {
            characters.push(name);
        } else {
            general.push(name);
        }
    }
    if !characters.is_empty() {
        lines.push(format!("character: {}", characters.join(", ")));
    }
    if !general.is_empty() {
        lines.push(general.join(", "));
    }
    if lines.is_empty() {
        return String::new();
    }
    format!("{}\n", lines.join("\n"))
}

/// Count non-rating tags present in formatted sidecar text (`.seiri.json` or Android profile text).
#[must_use]
pub fn count_tags(sidecar_text: &str) -> i32 {
    let trimmed = sidecar_text.trim();
    if trimmed.is_empty() {
        return 0;
    }
    if trimmed.starts_with('{')
        && let Ok(doc) = serde_json::from_str::<SeiriMetadataSidecar>(trimmed)
    {
        let mut names = BTreeSet::new();
        for (_, name, _) in doc.iter_model_tags() {
            names.insert(name.to_string());
        }
        for (_, name) in doc.iter_manual_tags() {
            names.insert(name.to_string());
        }
        return i32::try_from(names.len()).unwrap_or(i32::MAX);
    }

    let mut seen = BTreeSet::new();
    for line in trimmed.replace("\r\n", "\n").lines() {
        let payload = if let Some((prefix, rest)) = line.split_once(':') {
            let p = prefix.trim().to_ascii_lowercase();
            if p == "rating" {
                continue;
            }
            if matches!(
                p.as_str(),
                "character" | "franchise" | "artist" | "meta" | "general"
            ) {
                rest
            } else {
                line
            }
        } else {
            line
        };
        for raw in payload.split(',') {
            let name = normalize_tag_name(raw);
            if !name.is_empty() {
                seen.insert(name);
            }
        }
    }
    i32::try_from(seen.len()).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(name: &str, category: &str) -> CachedTagEntry {
        CachedTagEntry {
            name: name.to_string(),
            category: category.to_string(),
            confidence: 0.9,
        }
    }

    #[test]
    fn android_profile_uses_lf_trailing_newline_and_folds_extra_categories() {
        let tags = vec![
            tag("frieren", "character"),
            tag("fern", "character"),
            tag("sousou_no_frieren", "franchise"),
            tag("artist_name", "artist"),
            tag("highres", "meta"),
            tag("1girl", "general"),
            tag("long_hair", "general"),
            tag("^_^", "general"),
        ];
        let text = format_profile(&tags, Some("sensitive"), PROFILE_ANDROID);
        assert!(!text.contains('\r'));
        assert!(text.ends_with('\n'));
        assert_eq!(
            text,
            "rating: sensitive\ncharacter: frieren, fern\nsousou no frieren, artist name, highres, 1girl, long hair, ^ ^\n"
        );
        assert_eq!(count_tags(&text), 8);
    }

    #[test]
    fn desktop_profile_outputs_unified_json_with_franchise_and_no_version() {
        let tags = vec![
            tag("frieren", "character"),
            tag("sousou_no_frieren", "franchise"),
            tag("long_hair", "general"),
        ];
        let text = format_profile(&tags, Some("general"), PROFILE_DESKTOP);
        assert!(!text.contains("\"version\""));
        assert!(text.contains("\"franchise\""));
        assert!(text.contains("sousou no frieren"));
        assert_eq!(count_tags(&text), 3);
    }
}
