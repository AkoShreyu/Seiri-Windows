//! Reactive workspace, tab, sort/group, and query state for `seiri-app`.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use seiri_core::{
    GalleryLayoutMode, Group, GroupField, GroupInput, MediaItem, MediaKind, QueryExpr, Rating,
    group_label, group_stable, parse_query, sort_natural,
};

/// Active navigation destination in the left sidebar / tab.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum NavSection {
    #[default]
    AllMedia,
    Favorites,
    Folder(String),
    Tags,
    TaggingQueue,
    Settings,
}

impl NavSection {
    #[must_use]
    pub fn title(&self) -> String {
        match self {
            Self::AllMedia => "All Media".to_string(),
            Self::Favorites => "Favorites".to_string(),
            Self::Folder(root) => Path::new(root)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| root.clone()),
            Self::Tags => "Tags".to_string(),
            Self::TaggingQueue => "Tagging Queue".to_string(),
            Self::Settings => "Settings".to_string(),
        }
    }

    #[must_use]
    pub const fn is_gallery(&self) -> bool {
        matches!(self, Self::AllMedia | Self::Favorites | Self::Folder(_))
    }
}

/// Sort key exposed by the command bar Sort menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortKey {
    #[default]
    DateTaken,
    DateAdded,
    Name,
    Size,
    TagCount,
}

impl SortKey {
    pub const ALL: &[Self] = &[
        Self::DateTaken,
        Self::DateAdded,
        Self::Name,
        Self::Size,
        Self::TagCount,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::DateTaken => "Date taken",
            Self::DateAdded => "Date added",
            Self::Name => "Name",
            Self::Size => "Size",
            Self::TagCount => "Tag count",
        }
    }
}

/// Sort direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortDir {
    #[default]
    Desc,
    Asc,
}

impl SortDir {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Desc => "Descending",
            Self::Asc => "Ascending",
        }
    }
}

/// Grouping field exposed by the command bar Group menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GroupMode {
    #[default]
    None,
    Year,
    Month,
    Day,
    Folder,
    Rating,
    Color,
}

impl GroupMode {
    pub const ALL: &[Self] = &[
        Self::None,
        Self::Year,
        Self::Month,
        Self::Day,
        Self::Folder,
        Self::Rating,
        Self::Color,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Year => "Year",
            Self::Month => "Month",
            Self::Day => "Day",
            Self::Folder => "Folder",
            Self::Rating => "Rating",
            Self::Color => "Color",
        }
    }

    #[must_use]
    pub const fn to_field(self) -> Option<GroupField> {
        match self {
            Self::None => None,
            Self::Year => Some(GroupField::Year),
            Self::Month => Some(GroupField::Month),
            Self::Day => Some(GroupField::Day),
            Self::Folder => Some(GroupField::Folder),
            Self::Rating => Some(GroupField::Rating),
            Self::Color => Some(GroupField::Color),
        }
    }
}

/// Quick rating filter on the command bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RatingFilter {
    #[default]
    All,
    General,
    Sensitive,
    Questionable,
    Explicit,
}

impl RatingFilter {
    pub const ALL: &[Self] = &[
        Self::All,
        Self::General,
        Self::Sensitive,
        Self::Questionable,
        Self::Explicit,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "Rating",
            Self::General => "General",
            Self::Sensitive => "Sensitive",
            Self::Questionable => "Questionable",
            Self::Explicit => "Explicit",
        }
    }

    #[must_use]
    pub const fn to_rating(self) -> Option<Rating> {
        match self {
            Self::All => None,
            Self::General => Some(Rating::General),
            Self::Sensitive => Some(Rating::Sensitive),
            Self::Questionable => Some(Rating::Questionable),
            Self::Explicit => Some(Rating::Explicit),
        }
    }
}

/// Toggleable quick filters in the command bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QuickFilters {
    pub favorites_only: bool,
    pub videos_only: bool,
    pub untagged_only: bool,
    pub rating: RatingFilter,
}

/// State owned by a single browser-style tab.
#[derive(Debug, Clone)]
pub struct TabState {
    pub id: u64,
    pub section: NavSection,
    pub layout: GalleryLayoutMode,
    pub sort_key: SortKey,
    pub sort_dir: SortDir,
    pub group_by: GroupMode,
    pub filters: QuickFilters,
    pub search_text: String,
    pub similar_to: Option<(i64, String)>,
    pub selected_ids: HashSet<i64>,
    pub anchor_id: Option<i64>,
}

impl TabState {
    #[must_use]
    pub fn new(id: u64, section: NavSection, layout: GalleryLayoutMode) -> Self {
        Self {
            id,
            section,
            layout,
            sort_key: SortKey::DateTaken,
            sort_dir: SortDir::Desc,
            group_by: GroupMode::None,
            filters: QuickFilters::default(),
            search_text: String::new(),
            similar_to: None,
            selected_ids: HashSet::new(),
            anchor_id: None,
        }
    }
}

/// Build a structured [`QueryExpr`] combining sidebar destination, quick filters,
/// and the user's query string.
#[must_use]
pub fn build_query_expr(
    section: &NavSection,
    filters: &QuickFilters,
    search_text: &str,
) -> QueryExpr {
    let mut clauses = Vec::new();
    if matches!(section, NavSection::Favorites) || filters.favorites_only {
        clauses.push(QueryExpr::Favorite(true));
    }
    if filters.videos_only {
        clauses.push(QueryExpr::Kind(MediaKind::Video));
    }
    if filters.untagged_only {
        clauses.push(QueryExpr::Untagged);
    }
    if let Some(rating) = filters.rating.to_rating() {
        clauses.push(QueryExpr::Rating(rating));
    }
    let trimmed = search_text.trim();
    if !trimmed.is_empty() {
        clauses.push(parse_query(trimmed));
    }
    match clauses.len() {
        0 => QueryExpr::And(Vec::new()),
        1 => clauses.pop().expect("len == 1"),
        _ => QueryExpr::And(clauses),
    }
}

/// Sort and optionally group media items off the UI thread.
#[must_use]
pub fn sort_and_group_items(
    mut items: Vec<MediaItem>,
    sort_key: SortKey,
    sort_dir: SortDir,
    group_by: GroupMode,
    folder_names: &HashMap<i64, String>,
) -> Vec<Group<MediaItem>> {
    match sort_key {
        SortKey::Name => {
            sort_natural(&mut items, |item| item.file_name.as_str());
            if sort_dir == SortDir::Desc {
                items.reverse();
            }
        }
        SortKey::DateTaken => items.sort_by(|a, b| {
            let ka = a.taken_at.as_deref().unwrap_or(a.mtime_utc.as_str());
            let kb = b.taken_at.as_deref().unwrap_or(b.mtime_utc.as_str());
            let ord = ka.cmp(kb).then_with(|| a.id.cmp(&b.id));
            if sort_dir == SortDir::Desc {
                ord.reverse()
            } else {
                ord
            }
        }),
        SortKey::DateAdded => items.sort_by(|a, b| {
            let ord = a.added_at.cmp(&b.added_at).then_with(|| a.id.cmp(&b.id));
            if sort_dir == SortDir::Desc {
                ord.reverse()
            } else {
                ord
            }
        }),
        SortKey::Size => items.sort_by(|a, b| {
            let ord = a.byte_size.cmp(&b.byte_size).then_with(|| a.id.cmp(&b.id));
            if sort_dir == SortDir::Desc {
                ord.reverse()
            } else {
                ord
            }
        }),
        SortKey::TagCount => items.sort_by(|a, b| {
            let ord = a.tag_count.cmp(&b.tag_count).then_with(|| a.id.cmp(&b.id));
            if sort_dir == SortDir::Desc {
                ord.reverse()
            } else {
                ord
            }
        }),
    }

    let Some(field) = group_by.to_field() else {
        return vec![Group {
            key: String::new(),
            items,
        }];
    };

    group_stable(items, |item| {
        let folder = item
            .folder_id
            .and_then(|fid| folder_names.get(&fid))
            .map(String::as_str)
            .unwrap_or("");
        let input = GroupInput {
            taken_at: item.taken_at.as_deref(),
            folder,
            rating: item.rating.as_deref(),
            color: item.color_bucket.as_deref(),
        };
        group_label(field, &input)
    })
}

/// Format byte size into a compact human-readable string.
#[must_use]
pub fn format_bytes(bytes: i64) -> String {
    let b = bytes.max(0) as f64;
    if b < 1024.0 {
        format!("{bytes} B")
    } else if b < 1024.0 * 1024.0 {
        format!("{:.1} KB", b / 1024.0)
    } else if b < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", b / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", b / (1024.0 * 1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_builder_combines_favorites_quick_filters_and_text() {
        let filters = QuickFilters {
            favorites_only: false,
            videos_only: true,
            untagged_only: true,
            rating: RatingFilter::General,
        };
        let expr = build_query_expr(&NavSection::Favorites, &filters, "1girl");
        let QueryExpr::And(parts) = expr else {
            panic!("expected combined And query");
        };
        assert_eq!(parts.len(), 5);
    }

    #[test]
    fn format_bytes_scales_cleanly() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(2 * 1024 * 1024), "2.0 MB");
    }
}
