//! Canonical Danbooru tags and where a tag assignment came from.

use serde::{Deserialize, Serialize};

/// Danbooru tag category stored on `tags.category`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TagCategory {
    General,
    Artist,
    Copyright,
    Character,
    Meta,
    Rating,
}

impl TagCategory {
    pub const ALL: &[Self] = &[
        Self::Rating,
        Self::Copyright,
        Self::Character,
        Self::Artist,
        Self::General,
        Self::Meta,
    ];

    #[must_use]
    pub fn default_inspector_order() -> Vec<Self> {
        Self::ALL.to_vec()
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Artist => "Artist",
            Self::Copyright => "Copyright",
            Self::Character => "Character",
            Self::Meta => "Meta",
            Self::Rating => "Rating",
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Artist => "artist",
            Self::Copyright => "copyright",
            Self::Character => "character",
            Self::Meta => "meta",
            Self::Rating => "rating",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "general" => Some(Self::General),
            "artist" => Some(Self::Artist),
            "copyright" => Some(Self::Copyright),
            "character" => Some(Self::Character),
            "meta" => Some(Self::Meta),
            "rating" => Some(Self::Rating),
            _ => None,
        }
    }
}

impl std::fmt::Display for TagCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Where a `media_tags` row came from. Model retagging must never overwrite `Manual`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TagSource {
    Manual,
    Sidecar,
    Model,
}

impl TagSource {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Sidecar => "sidecar",
            Self::Model => "model",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "manual" => Some(Self::Manual),
            "sidecar" => Some(Self::Sidecar),
            "model" => Some(Self::Model),
            _ => None,
        }
    }
}

impl std::fmt::Display for TagSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A canonical tag row (`tags` table).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tag {
    pub name: String,
    pub category: TagCategory,
    pub use_count: i64,
}

/// Canonical Danbooru tag normalization (trim, lowercase, underscores to spaces,
/// collapse repeated whitespace). `*` and `?` are kept so wildcard patterns survive.
#[must_use]
pub fn normalize_tag_name(raw: &str) -> String {
    let replaced = raw.trim().replace('_', " ");
    let mut out = String::with_capacity(replaced.len());
    for (idx, part) in replaced.split_whitespace().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        for ch in part.chars().flat_map(char::to_lowercase) {
            out.push(ch);
        }
    }
    out
}

/// Normalize each name, drop empties, and drop duplicates while keeping the first occurrence.
#[must_use]
pub fn normalize_tag_list<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for raw in names {
        let name = normalize_tag_name(raw);
        if name.is_empty() {
            continue;
        }
        if seen.insert(name.clone()) {
            out.push(name);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_tag_name_canonicalizes_danbooru_tags() {
        assert_eq!(normalize_tag_name("  Black_Shirt  "), "black shirt");
        assert_eq!(normalize_tag_name("finger___on   LIPS"), "finger on lips");
        assert_eq!(normalize_tag_name("1girl"), "1girl");
        assert_eq!(normalize_tag_name(""), "");
    }

    #[test]
    fn normalize_keeps_wildcard_markers() {
        assert_eq!(normalize_tag_name("*_hair"), "* hair");
        assert_eq!(normalize_tag_name("long_?_hair"), "long ? hair");
    }

    #[test]
    fn normalize_list_trims_lowercases_and_dedupes_in_order() {
        let names = normalize_tag_list([" Hatsune_Miku ", "hatsune miku", "", "1girl", "1Girl"]);
        assert_eq!(names, vec!["hatsune miku".to_string(), "1girl".to_string()]);
    }

    #[test]
    fn category_and_source_round_trip_their_sql_spellings() {
        for category in [
            TagCategory::General,
            TagCategory::Artist,
            TagCategory::Copyright,
            TagCategory::Character,
            TagCategory::Meta,
            TagCategory::Rating,
        ] {
            assert_eq!(TagCategory::parse(category.as_str()), Some(category));
        }
        assert_eq!(
            TagCategory::parse("CHARACTER"),
            Some(TagCategory::Character)
        );
        assert_eq!(TagCategory::parse("nope"), None);
        assert_eq!(TagSource::parse("Manual"), Some(TagSource::Manual));
        assert_eq!(TagSource::parse("sidecar"), Some(TagSource::Sidecar));
        assert_eq!(TagSource::parse("model"), Some(TagSource::Model));
        assert_eq!(TagSource::parse("user"), None);
    }
}
