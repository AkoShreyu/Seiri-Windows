//! Reactive workspace, tab, sort/group, and query state for `seiri-app`.

use std::collections::{HashMap, HashSet};
use std::path::Path;

pub use seiri_core::{
    GalleryLayoutMode, Group, GroupField, GroupInput, GroupMode, MediaItem, MediaKind, QueryExpr,
    QuickAction, Rating, SortDir, SortKey, group_label, group_stable, parse_query, sort_natural,
};

use crate::query_ux::{SearchTagChip, compile_search_chips};

/// Active navigation destination in the left sidebar / tab.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum NavSection {
    #[default]
    AllMedia,
    Favorites,
    Folder(String),
    Subfolder {
        root: String,
        rel_dir: String,
    },
    Tags,
    Tagging,
    Organize,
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
                .unwrap_or_else(|| seiri_core::strip_verbatim_str(root)),
            Self::Subfolder { root, rel_dir } => rel_dir
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| Self::Folder(root.clone()).title()),
            Self::Tags => "Tags".to_string(),
            Self::Tagging => "Tagging".to_string(),
            Self::Organize => "Organize".to_string(),
            Self::Settings => "Settings".to_string(),
        }
    }

    #[must_use]
    pub const fn is_gallery(&self) -> bool {
        matches!(
            self,
            Self::AllMedia | Self::Favorites | Self::Folder(_) | Self::Subfolder { .. }
        )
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
            Self::All => "All",
            Self::General => "General",
            Self::Sensitive => "Sensitive",
            Self::Questionable => "Questionable",
            Self::Explicit => "Explicit",
        }
    }

    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::General => "G",
            Self::Sensitive => "S",
            Self::Questionable => "Q",
            Self::Explicit => "E",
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

/// Tag presence filter in the Filter popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TaggedFilter {
    #[default]
    All,
    Tagged,
    Untagged,
}

impl TaggedFilter {
    pub const ALL: &[Self] = &[Self::All, Self::Tagged, Self::Untagged];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Tagged => "Tagged",
            Self::Untagged => "Untagged",
        }
    }
}

/// Media type filter in the Filter popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileTypeFilter {
    #[default]
    All,
    Images,
    Videos,
    Animated,
}

impl FileTypeFilter {
    pub const ALL: &[Self] = &[Self::All, Self::Images, Self::Videos, Self::Animated];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Images => "Images",
            Self::Videos => "Videos",
            Self::Animated => "Animated",
        }
    }
}

/// Filters controlled via the Filter icon popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QuickFilters {
    pub tagged: TaggedFilter,
    pub rating: RatingFilter,
    pub file_type: FileTypeFilter,
}

impl QuickFilters {
    #[must_use]
    pub const fn is_active(self) -> bool {
        !matches!(self.tagged, TaggedFilter::All)
            || !matches!(self.rating, RatingFilter::All)
            || !matches!(self.file_type, FileTypeFilter::All)
    }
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
    pub random_seed: u64,
    pub filters: QuickFilters,
    pub search_chips: Vec<SearchTagChip>,
    pub search_text: String,
    pub similar_to: Option<(i64, String)>,
    pub selected_ids: HashSet<i64>,
    pub anchor_id: Option<i64>,
}

/// Generate a fresh non-deterministic seed from OS entropy (`RandomState`),
/// current wall-clock nanoseconds, and a monotonic sequence counter.
#[must_use]
pub fn fresh_random_seed() -> u64 {
    use std::collections::hash_map::RandomState;
    use std::hash::BuildHasher as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let r1 = RandomState::new().hash_one(seq);
    let r2 = RandomState::new().hash_one(nanos ^ seq.rotate_left(17));
    splitmix64(r1 ^ r2.rotate_left(31) ^ nanos)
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
            random_seed: fresh_random_seed(),
            filters: QuickFilters::default(),
            search_chips: Vec::new(),
            search_text: String::new(),
            similar_to: None,
            selected_ids: HashSet::new(),
            anchor_id: None,
        }
    }

    #[must_use]
    pub fn from_gallery_settings(
        id: u64,
        section: NavSection,
        gallery: &seiri_core::GallerySettings,
    ) -> Self {
        let mut tab = Self::new(id, section, gallery.layout.clone());
        tab.sort_key = gallery.sort_key;
        tab.sort_dir = gallery.sort_dir;
        tab.group_by = gallery.group_by;
        tab
    }
}

/// Inputs that change the gallery rows a tab shows. Two tabs with the same key
/// can share one loaded snapshot. [`SortKey::Random`] includes the tab seed;
/// other sorts ignore it so a new tab can reuse an already-loaded gallery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GalleryQueryKey {
    pub section: NavSection,
    pub filters: QuickFilters,
    pub search_chips: Vec<SearchTagChip>,
    pub search_text: String,
    pub sort_key: SortKey,
    pub sort_dir: SortDir,
    pub group_by: GroupMode,
    pub similar_to: Option<(i64, String)>,
    pub random_seed: u64,
}

impl GalleryQueryKey {
    #[must_use]
    pub fn from_tab(tab: &TabState) -> Self {
        Self {
            section: tab.section.clone(),
            filters: tab.filters,
            search_chips: tab.search_chips.clone(),
            search_text: tab.search_text.clone(),
            sort_key: tab.sort_key,
            sort_dir: tab.sort_dir,
            group_by: tab.group_by,
            similar_to: tab.similar_to.clone(),
            random_seed: if tab.sort_key == SortKey::Random {
                tab.random_seed
            } else {
                0
            },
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
    build_query_expr_with_chips(section, filters, &[], search_text)
}

/// Build a structured [`QueryExpr`] combining sidebar destination, quick filters,
/// structured tag chips, and optional fallback query text.
#[must_use]
pub fn build_query_expr_with_chips(
    section: &NavSection,
    filters: &QuickFilters,
    search_chips: &[SearchTagChip],
    search_text: &str,
) -> QueryExpr {
    let mut clauses = Vec::new();
    if matches!(section, NavSection::Favorites) {
        clauses.push(QueryExpr::Favorite(true));
    }
    match filters.file_type {
        FileTypeFilter::All => {}
        FileTypeFilter::Images => clauses.push(QueryExpr::Kind(MediaKind::Image)),
        FileTypeFilter::Videos => clauses.push(QueryExpr::Kind(MediaKind::Video)),
        FileTypeFilter::Animated => clauses.push(QueryExpr::Animated),
    }
    match filters.tagged {
        TaggedFilter::All => {}
        TaggedFilter::Tagged => clauses.push(QueryExpr::Not(Box::new(QueryExpr::Untagged))),
        TaggedFilter::Untagged => clauses.push(QueryExpr::Untagged),
    }
    if let Some(rating) = filters.rating.to_rating() {
        clauses.push(QueryExpr::Rating(rating));
    }
    if !search_chips.is_empty() {
        clauses.extend(compile_search_chips(search_chips));
    } else {
        let trimmed = search_text.trim();
        if !trimmed.is_empty() {
            clauses.push(parse_query(trimmed));
        }
    }
    match clauses.len() {
        0 => QueryExpr::And(Vec::new()),
        1 => clauses.pop().expect("len == 1"),
        _ => QueryExpr::And(clauses),
    }
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn rating_rank(raw: Option<&str>) -> u8 {
    match raw.and_then(Rating::parse) {
        Some(Rating::General) => 0,
        Some(Rating::Sensitive) => 1,
        Some(Rating::Questionable) => 2,
        Some(Rating::Explicit) => 3,
        None => 4,
    }
}

fn pixel_area(item: &MediaItem) -> u64 {
    let w = item.width.unwrap_or(0).max(0) as u64;
    let h = item.height.unwrap_or(0).max(0) as u64;
    w.saturating_mul(h)
}

/// Sort and optionally group media items off the UI thread.
#[must_use]
pub fn sort_and_group_items(
    items: Vec<MediaItem>,
    sort_key: SortKey,
    sort_dir: SortDir,
    group_by: GroupMode,
    folder_names: &HashMap<i64, String>,
) -> Vec<Group<MediaItem>> {
    sort_and_group_items_with_seed(
        items,
        sort_key,
        sort_dir,
        group_by,
        folder_names,
        0x9E37_79B9_7F4A_7C15,
    )
}

/// Sort and optionally group media items off the UI thread using an explicit
/// seed for [`SortKey::Random`].
#[must_use]
pub fn sort_and_group_items_with_seed(
    mut items: Vec<MediaItem>,
    sort_key: SortKey,
    sort_dir: SortDir,
    group_by: GroupMode,
    folder_names: &HashMap<i64, String>,
    random_seed: u64,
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
        SortKey::DateModified => items.sort_by(|a, b| {
            let ord = a.mtime_utc.cmp(&b.mtime_utc).then_with(|| a.id.cmp(&b.id));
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
        SortKey::Dimensions => items.sort_by(|a, b| {
            let ord = pixel_area(a)
                .cmp(&pixel_area(b))
                .then_with(|| a.id.cmp(&b.id));
            if sort_dir == SortDir::Desc {
                ord.reverse()
            } else {
                ord
            }
        }),
        SortKey::Rating => items.sort_by(|a, b| {
            let ra = rating_rank(a.rating.as_deref());
            let rb = rating_rank(b.rating.as_deref());
            match (ra == 4, rb == 4) {
                (true, false) => std::cmp::Ordering::Greater,
                (false, true) => std::cmp::Ordering::Less,
                (true, true) => a.id.cmp(&b.id),
                (false, false) => {
                    let ord = ra.cmp(&rb).then_with(|| a.id.cmp(&b.id));
                    if sort_dir == SortDir::Desc {
                        ord.reverse()
                    } else {
                        ord
                    }
                }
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
        SortKey::Random => items.sort_by(|a, b| {
            let ka = splitmix64((a.id as u64) ^ random_seed);
            let kb = splitmix64((b.id as u64) ^ random_seed);
            let ord = ka.cmp(&kb).then_with(|| a.id.cmp(&b.id));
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

    let mut groups = group_stable(items, |item| {
        let folder = item
            .folder_id
            .and_then(|fid| folder_names.get(&fid))
            .map(String::as_str)
            .unwrap_or("");
        let input = GroupInput {
            taken_at: item.taken_at.as_deref().or(Some(item.mtime_utc.as_str())),
            folder,
            rating: item.rating.as_deref(),
            kind: item.kind.as_str(),
            color: item.color_bucket.as_deref(),
        };
        group_label(field, &input)
    });

    // Put fallback (empty key) group last while ordering real groups cleanly:
    // chronological date groups follow sort_dir (newest-first on Desc), and Rating
    // groups follow canonical Danbooru order (General -> Sensitive -> Questionable -> Explicit,
    // reversed on Desc).
    let trailing_empty = groups.last().is_some_and(|g| g.key.is_empty());
    let non_empty_len = if trailing_empty {
        groups.len() - 1
    } else {
        groups.len()
    };
    match group_by {
        GroupMode::Year | GroupMode::Month | GroupMode::Day => {
            if sort_dir == SortDir::Desc && non_empty_len > 1 {
                groups[..non_empty_len].reverse();
            }
        }
        GroupMode::Rating if non_empty_len > 1 => {
            groups[..non_empty_len].sort_by(|a, b| {
                let ord = rating_rank(Some(&a.key)).cmp(&rating_rank(Some(&b.key)));
                if sort_dir == SortDir::Desc {
                    ord.reverse()
                } else {
                    ord
                }
            });
        }
        _ => {}
    }
    let fallback_label = match group_by {
        GroupMode::Year | GroupMode::Month | GroupMode::Day => "Undated",
        GroupMode::Folder => "No Folder",
        GroupMode::Rating => "Unrated",
        GroupMode::Kind => "Other",
        GroupMode::Color => "No Color",
        GroupMode::None => "",
    };
    for group in &mut groups {
        if group.key.is_empty() && !fallback_label.is_empty() {
            group.key = fallback_label.to_string();
        }
    }
    groups
}

/// Format an integer count with thousands commas (e.g. `14768` -> `"14,768"`).
#[must_use]
pub fn format_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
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
    fn gallery_query_key_reuses_non_random_sorts_and_keeps_random_seeds() {
        let mut a = TabState::new(1, NavSection::AllMedia, GalleryLayoutMode::Grid);
        let mut b = TabState::new(2, NavSection::AllMedia, GalleryLayoutMode::River);
        assert_ne!(a.random_seed, b.random_seed);
        assert_eq!(GalleryQueryKey::from_tab(&a), GalleryQueryKey::from_tab(&b));
        a.sort_key = SortKey::Random;
        b.sort_key = SortKey::Random;
        assert_ne!(GalleryQueryKey::from_tab(&a), GalleryQueryKey::from_tab(&b));
        b.section = NavSection::Favorites;
        a.section = NavSection::Favorites;
        a.random_seed = b.random_seed;
        assert_eq!(GalleryQueryKey::from_tab(&a), GalleryQueryKey::from_tab(&b));
        a.search_text = "cat".to_string();
        assert_ne!(GalleryQueryKey::from_tab(&a), GalleryQueryKey::from_tab(&b));
    }

    #[test]
    fn fresh_random_seed_varies_across_same_tab_id() {
        let a = TabState::new(1, NavSection::AllMedia, GalleryLayoutMode::Grid);
        let b = TabState::new(1, NavSection::AllMedia, GalleryLayoutMode::Grid);
        assert_ne!(a.random_seed, b.random_seed);
    }

    #[test]
    fn query_builder_combines_favorites_quick_filters_and_text() {
        let filters = QuickFilters {
            tagged: TaggedFilter::Untagged,
            rating: RatingFilter::General,
            file_type: FileTypeFilter::Videos,
        };
        assert!(filters.is_active());
        assert!(!QuickFilters::default().is_active());
        let expr = build_query_expr(&NavSection::Favorites, &filters, "1girl");
        let QueryExpr::And(parts) = expr else {
            panic!("expected combined And query");
        };
        assert_eq!(parts.len(), 5);

        let tagged_expr = build_query_expr(
            &NavSection::AllMedia,
            &QuickFilters {
                tagged: TaggedFilter::Tagged,
                rating: RatingFilter::All,
                file_type: FileTypeFilter::Animated,
            },
            "",
        );
        assert_eq!(
            tagged_expr,
            QueryExpr::And(vec![
                QueryExpr::Animated,
                QueryExpr::Not(Box::new(QueryExpr::Untagged)),
            ])
        );
    }

    #[test]
    fn format_count_adds_commas() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(7), "7");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1000), "1,000");
        assert_eq!(format_count(14768), "14,768");
        assert_eq!(format_count(1_234_567), "1,234,567");
    }

    #[test]
    fn format_bytes_scales_cleanly() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(2 * 1024 * 1024), "2.0 MB");
    }

    fn make_item(id: i64, name: &str, mtime: &str, size: i64) -> MediaItem {
        MediaItem {
            id,
            folder_id: Some(1),
            rel_path: name.to_string(),
            file_name: name.to_string(),
            ext: "png".to_string(),
            kind: MediaKind::Image,
            byte_size: size,
            width: Some((100 * id) as i32),
            height: Some(100),
            duration_ms: None,
            content_hash: None,
            mtime_utc: mtime.to_string(),
            taken_at: None,
            added_at: mtime.to_string(),
            is_favorite: false,
            is_missing: false,
            sidecar_rel: None,
            sidecar_mtime: None,
            tag_count: id as i32,
            tagged_at: None,
            thumb_rel: None,
            rating: None,
            tag_error: None,
            color_bucket: None,
        }
    }

    #[test]
    fn all_sort_keys_work_in_both_directions() {
        let mut a = make_item(1, "img10.png", "2026-01-02T00:00:00Z", 500);
        a.rating = Some("explicit".to_string());
        let mut b = make_item(2, "img2.png", "2026-03-01T00:00:00Z", 200);
        b.rating = Some("general".to_string());
        let mut c = make_item(3, "img3.png", "2025-12-01T00:00:00Z", 900);
        c.kind = MediaKind::Video;
        let items = vec![a, b, c];
        let folders = HashMap::from([(1, "Pics".to_string())]);

        let by_name_asc = sort_and_group_items(
            items.clone(),
            SortKey::Name,
            SortDir::Asc,
            GroupMode::None,
            &folders,
        );
        let names_asc: Vec<&str> = by_name_asc[0]
            .items
            .iter()
            .map(|i| i.file_name.as_str())
            .collect();
        assert_eq!(names_asc, vec!["img2.png", "img3.png", "img10.png"]);

        let by_mod_desc = sort_and_group_items(
            items.clone(),
            SortKey::DateModified,
            SortDir::Desc,
            GroupMode::None,
            &folders,
        );
        assert_eq!(
            by_mod_desc[0]
                .items
                .iter()
                .map(|i| i.id)
                .collect::<Vec<_>>(),
            vec![2, 1, 3]
        );

        let by_dims_desc = sort_and_group_items(
            items.clone(),
            SortKey::Dimensions,
            SortDir::Desc,
            GroupMode::None,
            &folders,
        );
        assert_eq!(
            by_dims_desc[0]
                .items
                .iter()
                .map(|i| i.id)
                .collect::<Vec<_>>(),
            vec![3, 2, 1]
        );

        let by_rating_asc = sort_and_group_items(
            items.clone(),
            SortKey::Rating,
            SortDir::Asc,
            GroupMode::None,
            &folders,
        );
        // General (2), Explicit (1), Unrated (3)
        assert_eq!(
            by_rating_asc[0]
                .items
                .iter()
                .map(|i| i.id)
                .collect::<Vec<_>>(),
            vec![2, 1, 3]
        );

        let rand1 = sort_and_group_items_with_seed(
            items.clone(),
            SortKey::Random,
            SortDir::Asc,
            GroupMode::None,
            &folders,
            42,
        );
        let rand2 = sort_and_group_items_with_seed(
            items,
            SortKey::Random,
            SortDir::Desc,
            GroupMode::None,
            &folders,
            42,
        );
        let r1: Vec<i64> = rand1[0].items.iter().map(|i| i.id).collect();
        let mut r2: Vec<i64> = rand2[0].items.iter().map(|i| i.id).collect();
        r2.reverse();
        assert_eq!(r1, r2);
    }

    #[test]
    fn grouping_uses_mtime_fallback_nonempty_fallback_headers_and_desc_dates() {
        let mut a = make_item(1, "a.png", "2024-05-10T00:00:00Z", 100);
        a.rating = Some("sensitive".to_string());
        let mut b = make_item(2, "b.mp4", "2026-02-11T00:00:00Z", 100);
        b.kind = MediaKind::Video;
        let folders = HashMap::from([(1, "Pics".to_string())]);

        let months = sort_and_group_items(
            vec![a.clone(), b.clone()],
            SortKey::DateTaken,
            SortDir::Desc,
            GroupMode::Month,
            &folders,
        );
        assert_eq!(months[0].key, "2026-02");
        assert_eq!(months[1].key, "2024-05");

        let ratings = sort_and_group_items(
            vec![a.clone(), b.clone()],
            SortKey::DateTaken,
            SortDir::Desc,
            GroupMode::Rating,
            &folders,
        );
        assert_eq!(ratings[0].key, "sensitive");
        assert_eq!(ratings[1].key, "Unrated");

        let kinds = sort_and_group_items(
            vec![a, b],
            SortKey::DateTaken,
            SortDir::Desc,
            GroupMode::Kind,
            &folders,
        );
        assert_eq!(kinds[0].key, "Images");
        assert_eq!(kinds[1].key, "Videos");
    }
}
