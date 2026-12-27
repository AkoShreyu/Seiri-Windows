//! Sidecar formatting profiles (`desktop` and `android`) matching Legacy `SidecarProfiles.cs`.

use std::collections::BTreeSet;

use seiri_core::{TagCategory, normalize_tag_name};
use seiri_media::{SidecarTag, format_sidecar, parse_sidecar};

use crate::models::CachedTagEntry;

pub const PROFILE_DESKTOP: &str = "desktop";
pub const PROFILE_ANDROID: &str = "android";

/// Format tags into `.txt` sidecar text using either `"desktop"` or `"android"` profile.
#[must_use]
pub fn format_profile(tags: &[CachedTagEntry], rating: Option<&str>, profile: &str) -> String {
    let is_desktop = profile.eq_ignore_ascii_case(PROFILE_DESKTOP);
    let mut normalized = Vec::with_capacity(tags.len() + 1);
    let mut seen = BTreeSet::new();

    if let Some(r) = rating.map(normalize_tag_name).filter(|s| !s.is_empty()) {
        seen.insert(format!("rating:{r}"));
        normalized.push(SidecarTag {
            name: r,
            category: TagCategory::Rating,
        });
    }

    for t in tags {
        let name = normalize_tag_name(&t.name);
        if name.is_empty() {
            continue;
        }
        let mut cat = TagCategory::parse(&t.category).unwrap_or(TagCategory::General);
        if cat == TagCategory::Rating {
            continue;
        }
        if !is_desktop && !matches!(cat, TagCategory::Character) {
            cat = TagCategory::General;
        }
        if seen.insert(name.clone()) {
            normalized.push(SidecarTag {
                name,
                category: cat,
            });
        }
    }

    if normalized.is_empty() {
        return String::new();
    }

    let formatted = format_sidecar(&normalized);
    if formatted.is_empty() {
        return String::new();
    }
    if is_desktop {
        return formatted;
    }

    let lf = formatted.replace("\r\n", "\n").replace('\r', "\n");
    if lf.ends_with('\n') {
        lf
    } else {
        format!("{lf}\n")
    }
}

/// Count non-rating tags present in `sidecar_text`.
#[must_use]
pub fn count_tags(sidecar_text: &str) -> i32 {
    let count = parse_sidecar(sidecar_text)
        .into_iter()
        .filter(|t| t.category != TagCategory::Rating)
        .count();
    i32::try_from(count).unwrap_or(i32::MAX)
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
            tag("sousou_no_frieren", "copyright"),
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
    fn desktop_profile_preserves_categories() {
        let tags = vec![
            tag("frieren", "character"),
            tag("sousou_no_frieren", "copyright"),
            tag("long_hair", "general"),
        ];
        let text = format_profile(&tags, Some("general"), PROFILE_DESKTOP);
        assert!(text.contains("copyright: sousou no frieren"));
        assert!(text.contains("character: frieren"));
        assert_eq!(count_tags(&text), 3);
    }

    #[test]
    fn empty_output_with_or_without_rating_handled_cleanly() {
        assert_eq!(format_profile(&[], None, PROFILE_ANDROID), "");
        assert_eq!(
            format_profile(&[], Some("general"), PROFILE_ANDROID),
            "rating: general\n"
        );
        assert_eq!(count_tags("rating: general\n"), 0);
    }
}
