//! Application settings persisted as TOML. The updater itself is `M5`; this schema
//! only stores the fields it will read (`updates.channel`, `check_on_startup`,
//! `last_checked`, `skipped_version`).

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::tag::TagCategory;

/// Which GitHub Releases the in-app updater considers (ADR-007, PLAN.md §1.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateChannel {
    /// `alpha` / `beta` / `rc` and stable releases.
    PreRelease,
    /// Non-prerelease versions only.
    Stable,
}

impl UpdateChannel {
    /// Pre-release while this build itself is a pre-release, otherwise stable.
    #[must_use]
    pub fn default_for_build() -> Self {
        if env!("CARGO_PKG_VERSION").contains('-') {
            Self::PreRelease
        } else {
            Self::Stable
        }
    }
}

impl Default for UpdateChannel {
    fn default() -> Self {
        Self::default_for_build()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    pub channel: UpdateChannel,
    #[serde(default = "default_true")]
    pub check_on_startup: bool,
    /// RFC3339 timestamp of the last successful update check, when one has run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_checked: Option<String>,
    /// A version the user chose to skip, compared as SemVer by the updater later.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped_version: Option<String>,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            channel: UpdateChannel::default(),
            check_on_startup: true,
            last_checked: None,
            skipped_version: None,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LibrarySettings {
    pub roots: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GalleryLayoutMode {
    #[default]
    Grid,
    River,
    Masonry,
}

/// Sort key for gallery ordering (persisted in `settings.toml`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SortKey {
    #[default]
    DateTaken,
    DateModified,
    DateAdded,
    Name,
    Size,
    Dimensions,
    Rating,
    TagCount,
    Random,
}

impl SortKey {
    pub const ALL: &[Self] = &[
        Self::DateTaken,
        Self::DateModified,
        Self::DateAdded,
        Self::Name,
        Self::Size,
        Self::Dimensions,
        Self::Rating,
        Self::TagCount,
        Self::Random,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::DateTaken => "Date taken",
            Self::DateModified => "Date modified",
            Self::DateAdded => "Date added",
            Self::Name => "Filename",
            Self::Size => "File size",
            Self::Dimensions => "Resolution",
            Self::Rating => "Rating",
            Self::TagCount => "Tag count",
            Self::Random => "Random",
        }
    }
}

/// Sort direction (persisted in `settings.toml`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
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

    #[must_use]
    pub const fn arrow(self) -> &'static str {
        match self {
            Self::Desc => "↓",
            Self::Asc => "↑",
        }
    }
}

/// Grouping mode for gallery headers (persisted in `settings.toml`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GroupMode {
    #[default]
    None,
    Year,
    Month,
    Day,
    Folder,
    Rating,
    Kind,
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
        Self::Kind,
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
            Self::Kind => "File type",
            Self::Color => "Color",
        }
    }

    #[must_use]
    pub const fn to_field(self) -> Option<crate::sort::GroupField> {
        match self {
            Self::None => None,
            Self::Year => Some(crate::sort::GroupField::Year),
            Self::Month => Some(crate::sort::GroupField::Month),
            Self::Day => Some(crate::sort::GroupField::Day),
            Self::Folder => Some(crate::sort::GroupField::Folder),
            Self::Rating => Some(crate::sort::GroupField::Rating),
            Self::Kind => Some(crate::sort::GroupField::Kind),
            Self::Color => Some(crate::sort::GroupField::Color),
        }
    }
}

/// Quick action buttons configurable for the Inspector action row and
/// the bottom floating selection bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QuickAction {
    Lightbox,
    Open,
    Favorite,
    Copy,
    Reveal,
    FindSimilar,
    TagRetag,
    MoveToTrash,
    DeletePermanently,
    CopyJson,
    OpenJson,
    ClearTags,
    CopyPath,
}

impl QuickAction {
    pub const ALL: &[Self] = &[
        Self::Lightbox,
        Self::Open,
        Self::Favorite,
        Self::Copy,
        Self::Reveal,
        Self::FindSimilar,
        Self::TagRetag,
        Self::MoveToTrash,
        Self::DeletePermanently,
        Self::CopyJson,
        Self::OpenJson,
        Self::ClearTags,
        Self::CopyPath,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Lightbox => "Lightbox",
            Self::Open => "Open",
            Self::Favorite => "Favorite",
            Self::Copy => "Copy",
            Self::Reveal => "Reveal in folder",
            Self::FindSimilar => "Find Similar",
            Self::TagRetag => "Tag / Retag",
            Self::MoveToTrash => "Move to Trash",
            Self::DeletePermanently => "Delete permanently",
            Self::CopyJson => "Copy JSON",
            Self::OpenJson => "Open JSON",
            Self::ClearTags => "Clear tags",
            Self::CopyPath => "Copy path",
        }
    }

    #[must_use]
    pub fn default_inspector() -> Vec<Self> {
        vec![
            Self::Lightbox,
            Self::Open,
            Self::Favorite,
            Self::Copy,
            Self::Reveal,
        ]
    }

    #[must_use]
    pub fn default_inspector_overflow() -> Vec<Self> {
        let pinned = Self::default_inspector();
        Self::ALL
            .iter()
            .copied()
            .filter(|a| !pinned.contains(a))
            .collect()
    }

    #[must_use]
    pub fn default_selection_bar() -> Vec<Self> {
        vec![
            Self::Favorite,
            Self::Copy,
            Self::TagRetag,
            Self::ClearTags,
            Self::MoveToTrash,
        ]
    }

    #[must_use]
    pub fn default_selection_bar_overflow() -> Vec<Self> {
        let pinned = Self::default_selection_bar();
        Self::ALL
            .iter()
            .copied()
            .filter(|a| !pinned.contains(a))
            .collect()
    }

    #[must_use]
    pub const fn supports_multi(self) -> bool {
        matches!(
            self,
            Self::Favorite
                | Self::Copy
                | Self::TagRetag
                | Self::MoveToTrash
                | Self::DeletePermanently
                | Self::ClearTags
                | Self::CopyPath
        )
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TileCornerRadius {
    None,
    Small,
    #[default]
    Medium,
    Large,
}

impl TileCornerRadius {
    pub const ALL: &[Self] = &[Self::None, Self::Small, Self::Medium, Self::Large];

    #[must_use]
    pub const fn px_value(self) -> f32 {
        match self {
            Self::None => 0.0,
            Self::Small => 6.0,
            Self::Medium => 10.0,
            Self::Large => 14.0,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Small => "Small",
            Self::Medium => "Medium",
            Self::Large => "Large",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SelectionIndicatorStyle {
    Off,
    Tick,
    Outline,
    #[default]
    Both,
}

impl SelectionIndicatorStyle {
    pub const ALL: &[Self] = &[Self::Tick, Self::Outline, Self::Both, Self::Off];

    #[must_use]
    pub const fn is_enabled(self) -> bool {
        !matches!(self, Self::Off)
    }

    #[must_use]
    pub const fn shows_tick(self) -> bool {
        matches!(self, Self::Tick | Self::Both)
    }

    #[must_use]
    pub const fn shows_outline(self) -> bool {
        matches!(self, Self::Outline | Self::Both)
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Tick => "Tick",
            Self::Outline => "Outline",
            Self::Both => "Both",
        }
    }
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum BadgeCorner {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl BadgeCorner {
    pub const ALL: &[Self] = &[
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
    ];

    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::TopLeft => "TL",
            Self::TopRight => "TR",
            Self::BottomLeft => "BL",
            Self::BottomRight => "BR",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InspectorActionBarMode {
    #[default]
    Both,
    HideFloatingBar,
    HideInspectorBar,
}

impl InspectorActionBarMode {
    pub const ALL: &[Self] = &[Self::Both, Self::HideFloatingBar, Self::HideInspectorBar];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Both => "Show both bars",
            Self::HideFloatingBar => "Hide floating bar",
            Self::HideInspectorBar => "Hide inspector bar",
        }
    }
}

/// Scale mode for the media preview inside the right Inspector sidebar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InspectorPreviewScaleMode {
    #[default]
    Fit,
    Fill,
}

impl InspectorPreviewScaleMode {
    pub const ALL: &[Self] = &[Self::Fit, Self::Fill];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fit => "Fit",
            Self::Fill => "Fill",
        }
    }
}

/// Fields selectable in the Inspector's compact summary metadata line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InspectorSummaryField {
    Format,
    Resolution,
    Size,
    Duration,
    Date,
}

impl InspectorSummaryField {
    pub const ALL: &[Self] = &[
        Self::Format,
        Self::Resolution,
        Self::Size,
        Self::Duration,
        Self::Date,
    ];

    #[must_use]
    pub fn defaults() -> Vec<Self> {
        vec![Self::Format, Self::Resolution, Self::Size]
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Format => "Format",
            Self::Resolution => "Resolution",
            Self::Size => "Size",
            Self::Duration => "Duration",
            Self::Date => "Date",
        }
    }
}

/// Ordering of tag chips inside each category section of the Inspector sidebar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TagSortOrder {
    #[default]
    Alpha,
    Confidence,
}

impl TagSortOrder {
    pub const ALL: &[Self] = &[Self::Alpha, Self::Confidence];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Alpha => "A–Z",
            Self::Confidence => "Confidence",
        }
    }

    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Alpha => "A–Z",
            Self::Confidence => "Conf",
        }
    }
}

/// Visual style for AI confidence bars drawn on Inspector tag chips.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TagConfidenceBarStyle {
    #[default]
    Fill,
    BottomBar,
    FillWithPercent,
}

impl TagConfidenceBarStyle {
    pub const ALL: &[Self] = &[Self::Fill, Self::BottomBar, Self::FillWithPercent];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fill => "Fill",
            Self::BottomBar => "Bottom bar",
            Self::FillWithPercent => "Fill + %",
        }
    }
}

/// Information fields selectable in the Inspector's `Details` card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InspectorDetailField {
    Filename,
    Path,
    Dimensions,
    FileSize,
    Format,
    Duration,
    DateModified,
    DateTaken,
    TagSource,
    ModelUsed,
    LastTagged,
}

impl InspectorDetailField {
    pub const ALL: &[Self] = &[
        Self::Filename,
        Self::Path,
        Self::Dimensions,
        Self::FileSize,
        Self::Format,
        Self::Duration,
        Self::DateModified,
        Self::DateTaken,
        Self::TagSource,
        Self::ModelUsed,
        Self::LastTagged,
    ];

    #[must_use]
    pub fn defaults() -> Vec<Self> {
        Self::ALL.to_vec()
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Filename => "Filename",
            Self::Path => "Folder / Path",
            Self::Dimensions => "Dimensions",
            Self::FileSize => "File Size",
            Self::Format => "Format",
            Self::Duration => "Duration",
            Self::DateModified => "Date Modified",
            Self::DateTaken => "Date Taken",
            Self::TagSource => "Tag Source",
            Self::ModelUsed => "Model Used",
            Self::LastTagged => "Last Tagged",
        }
    }
}

/// Background style for the bottom floating selection action bar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum FloatingBarBg {
    #[default]
    DefaultSurface,
    AccentTint,
    TranslucentDark,
    Custom(String),
}

impl FloatingBarBg {
    pub const PRESETS: &[Self] = &[
        Self::DefaultSurface,
        Self::AccentTint,
        Self::TranslucentDark,
    ];

    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::DefaultSurface => "Default Surface",
            Self::AccentTint => "Accent Tint",
            Self::TranslucentDark => "Translucent Dark",
            Self::Custom(_) => "Custom",
        }
    }

    #[must_use]
    pub fn as_setting_str(&self) -> &str {
        match self {
            Self::DefaultSurface => "default-surface",
            Self::AccentTint => "accent-tint",
            Self::TranslucentDark => "translucent-dark",
            Self::Custom(hex) => hex.as_str(),
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        match trimmed.to_ascii_lowercase().as_str() {
            "" | "default-surface" | "default" => Self::DefaultSurface,
            "accent-tint" | "accent" => Self::AccentTint,
            "translucent-dark" | "translucent" => Self::TranslucentDark,
            _ => Self::Custom(trimmed.to_string()),
        }
    }
}

impl Serialize for FloatingBarBg {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_setting_str())
    }
}

impl<'de> Deserialize<'de> for FloatingBarBg {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(Self::parse(&s))
    }
}

const fn default_favorite_corner() -> BadgeCorner {
    BadgeCorner::TopRight
}

const fn default_tag_count_corner() -> BadgeCorner {
    BadgeCorner::BottomLeft
}

const fn default_format_badge_corner() -> BadgeCorner {
    BadgeCorner::BottomLeft
}

const fn default_duration_badge_corner() -> BadgeCorner {
    BadgeCorner::BottomRight
}

const fn default_lightbox_button_corner() -> BadgeCorner {
    BadgeCorner::BottomRight
}

const fn default_tile_corner_radius() -> u32 {
    10
}

const fn default_inspector_preview_max_height() -> u32 {
    240
}

const fn default_inspector_preview_corner_radius() -> u32 {
    8
}

fn deserialize_tile_corner_radius<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<u32, D::Error> {
    struct RadiusVisitor;

    impl<'de> serde::de::Visitor<'de> for RadiusVisitor {
        type Value = u32;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an integer pixel radius (0..=24) or legacy string ('none', 'small', 'medium', 'large')")
        }

        fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
            Ok((v.min(24)) as u32)
        }

        fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
            Ok(v.clamp(0, 24) as u32)
        }

        fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Self::Value, E> {
            Ok((v.round().clamp(0.0, 24.0)) as u32)
        }

        fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
            match v.trim().to_ascii_lowercase().as_str() {
                "none" => Ok(0),
                "small" => Ok(6),
                "medium" => Ok(10),
                "large" => Ok(14),
                other => other
                    .parse::<u32>()
                    .map(|n| n.min(24))
                    .map_err(|_| E::custom(format!("unknown tile_corner_radius '{other}'"))),
            }
        }
    }

    deserializer.deserialize_any(RadiusVisitor)
}

fn normalize_category_order(order: Vec<TagCategory>) -> Vec<TagCategory> {
    let mut out = Vec::with_capacity(TagCategory::ALL.len());
    for cat in order {
        if !out.contains(&cat) {
            out.push(cat);
        }
    }
    for &cat in TagCategory::ALL {
        if !out.contains(&cat) {
            out.push(cat);
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GallerySettings {
    pub layout: GalleryLayoutMode,
    pub thumbnail_px: u32,
    pub preview_width_px: u32,
    pub sort_key: SortKey,
    pub sort_dir: SortDir,
    pub group_by: GroupMode,
    pub inspector_actions: Vec<QuickAction>,
    pub inspector_action_rows: Vec<Vec<QuickAction>>,
    pub inspector_overflow_actions: Vec<QuickAction>,
    pub selection_bar_actions: Vec<QuickAction>,
    pub selection_bar_overflow_actions: Vec<QuickAction>,
    pub when_inspector_open: InspectorActionBarMode,
    pub tile_corner_radius: u32,
    pub selection_style: SelectionIndicatorStyle,
    pub selection_corner: BadgeCorner,
    pub show_favorite_heart: bool,
    pub favorite_corner: BadgeCorner,
    pub show_tag_count: bool,
    pub tag_count_corner: BadgeCorner,
    pub show_format_badge: bool,
    pub format_badge_corner: BadgeCorner,
    pub show_duration_badge: bool,
    pub duration_badge_corner: BadgeCorner,
    pub show_lightbox_button: bool,
    pub lightbox_button_corner: BadgeCorner,
    pub gallery_topbar_accent: bool,
    pub inspector_preview_scale: InspectorPreviewScaleMode,
    pub inspector_preview_max_height: u32,
    pub inspector_preview_corner_radius: u32,
    pub inspector_edit_mode: bool,
    pub inspector_show_confidence_bars: bool,
    pub inspector_confidence_bar_style: TagConfidenceBarStyle,
    pub inspector_tag_sort: TagSortOrder,
    pub inspector_summary_fields: Vec<InspectorSummaryField>,
    pub inspector_tag_category_order: Vec<TagCategory>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub tag_category_colors: BTreeMap<TagCategory, String>,
    pub inspector_detail_fields: Vec<InspectorDetailField>,
    pub floating_bar_bg: FloatingBarBg,
    pub floating_bar_icon_bg: bool,
}

impl GallerySettings {
    /// Tile corner radius clamped to `0.0..=24.0` px.
    #[must_use]
    pub fn tile_corner_radius_px(&self) -> f32 {
        self.tile_corner_radius.min(24) as f32
    }

    /// Inspector preview max height clamped to `160..=520` px.
    #[must_use]
    pub fn inspector_preview_max_height_px(&self) -> f32 {
        self.inspector_preview_max_height.clamp(160, 520) as f32
    }

    /// Inspector preview corner radius clamped to `0.0..=24.0` px.
    #[must_use]
    pub fn inspector_preview_corner_radius_px(&self) -> f32 {
        self.inspector_preview_corner_radius.min(24) as f32
    }

    /// Keep legacy `inspector_actions` synchronized with flattened `inspector_action_rows`.
    pub fn sync_inspector_actions_flat(&mut self) {
        self.inspector_actions = self
            .inspector_action_rows
            .iter()
            .flat_map(|row| row.iter().copied())
            .collect();
    }
}

impl Default for GallerySettings {
    fn default() -> Self {
        Self {
            layout: GalleryLayoutMode::Grid,
            thumbnail_px: 180,
            preview_width_px: 320,
            sort_key: SortKey::DateTaken,
            sort_dir: SortDir::Desc,
            group_by: GroupMode::None,
            inspector_actions: QuickAction::default_inspector(),
            inspector_action_rows: vec![QuickAction::default_inspector()],
            inspector_overflow_actions: QuickAction::default_inspector_overflow(),
            selection_bar_actions: QuickAction::default_selection_bar(),
            selection_bar_overflow_actions: QuickAction::default_selection_bar_overflow(),
            when_inspector_open: InspectorActionBarMode::Both,
            tile_corner_radius: default_tile_corner_radius(),
            selection_style: SelectionIndicatorStyle::Both,
            selection_corner: BadgeCorner::TopLeft,
            show_favorite_heart: true,
            favorite_corner: default_favorite_corner(),
            show_tag_count: true,
            tag_count_corner: default_tag_count_corner(),
            show_format_badge: true,
            format_badge_corner: default_format_badge_corner(),
            show_duration_badge: true,
            duration_badge_corner: default_duration_badge_corner(),
            show_lightbox_button: true,
            lightbox_button_corner: default_lightbox_button_corner(),
            gallery_topbar_accent: false,
            inspector_preview_scale: InspectorPreviewScaleMode::Fit,
            inspector_preview_max_height: default_inspector_preview_max_height(),
            inspector_preview_corner_radius: default_inspector_preview_corner_radius(),
            inspector_edit_mode: true,
            inspector_show_confidence_bars: true,
            inspector_confidence_bar_style: TagConfidenceBarStyle::Fill,
            inspector_tag_sort: TagSortOrder::Alpha,
            inspector_summary_fields: InspectorSummaryField::defaults(),
            inspector_tag_category_order: TagCategory::default_inspector_order(),
            tag_category_colors: BTreeMap::new(),
            inspector_detail_fields: InspectorDetailField::defaults(),
            floating_bar_bg: FloatingBarBg::DefaultSurface,
            floating_bar_icon_bg: false,
        }
    }
}

#[derive(Deserialize)]
#[serde(default)]
struct RawGallerySettings {
    layout: GalleryLayoutMode,
    thumbnail_px: u32,
    preview_width_px: u32,
    sort_key: SortKey,
    sort_dir: SortDir,
    group_by: GroupMode,
    inspector_actions: Vec<QuickAction>,
    inspector_action_rows: Option<Vec<Vec<QuickAction>>>,
    inspector_overflow_actions: Option<Vec<QuickAction>>,
    selection_bar_actions: Vec<QuickAction>,
    selection_bar_overflow_actions: Option<Vec<QuickAction>>,
    when_inspector_open: InspectorActionBarMode,
    #[serde(deserialize_with = "deserialize_tile_corner_radius")]
    tile_corner_radius: u32,
    selection_style: SelectionIndicatorStyle,
    selection_corner: BadgeCorner,
    #[serde(default = "default_true")]
    show_favorite_heart: bool,
    #[serde(default = "default_favorite_corner")]
    favorite_corner: BadgeCorner,
    #[serde(default = "default_true")]
    show_tag_count: bool,
    #[serde(default = "default_tag_count_corner")]
    tag_count_corner: BadgeCorner,
    #[serde(default = "default_true")]
    show_format_badge: bool,
    #[serde(default = "default_format_badge_corner")]
    format_badge_corner: BadgeCorner,
    #[serde(default = "default_true")]
    show_duration_badge: bool,
    #[serde(default = "default_duration_badge_corner")]
    duration_badge_corner: BadgeCorner,
    #[serde(default = "default_true")]
    show_lightbox_button: bool,
    #[serde(default = "default_lightbox_button_corner")]
    lightbox_button_corner: BadgeCorner,
    gallery_topbar_accent: bool,
    inspector_preview_scale: InspectorPreviewScaleMode,
    #[serde(default = "default_inspector_preview_max_height")]
    inspector_preview_max_height: u32,
    #[serde(default = "default_inspector_preview_corner_radius")]
    inspector_preview_corner_radius: u32,
    #[serde(default = "default_true")]
    inspector_edit_mode: bool,
    #[serde(default = "default_true")]
    inspector_show_confidence_bars: bool,
    #[serde(default)]
    inspector_confidence_bar_style: TagConfidenceBarStyle,
    #[serde(default)]
    inspector_tag_sort: TagSortOrder,
    inspector_summary_fields: Vec<InspectorSummaryField>,
    inspector_tag_category_order: Vec<TagCategory>,
    tag_category_colors: BTreeMap<TagCategory, String>,
    inspector_detail_fields: Vec<InspectorDetailField>,
    floating_bar_bg: FloatingBarBg,
    floating_bar_icon_bg: bool,
}

impl Default for RawGallerySettings {
    fn default() -> Self {
        let d = GallerySettings::default();
        Self {
            layout: d.layout,
            thumbnail_px: d.thumbnail_px,
            preview_width_px: d.preview_width_px,
            sort_key: d.sort_key,
            sort_dir: d.sort_dir,
            group_by: d.group_by,
            inspector_actions: d.inspector_actions,
            inspector_action_rows: None,
            inspector_overflow_actions: None,
            selection_bar_actions: d.selection_bar_actions,
            selection_bar_overflow_actions: None,
            when_inspector_open: d.when_inspector_open,
            tile_corner_radius: d.tile_corner_radius,
            selection_style: d.selection_style,
            selection_corner: d.selection_corner,
            show_favorite_heart: d.show_favorite_heart,
            favorite_corner: d.favorite_corner,
            show_tag_count: d.show_tag_count,
            tag_count_corner: d.tag_count_corner,
            show_format_badge: d.show_format_badge,
            format_badge_corner: d.format_badge_corner,
            show_duration_badge: d.show_duration_badge,
            duration_badge_corner: d.duration_badge_corner,
            show_lightbox_button: d.show_lightbox_button,
            lightbox_button_corner: d.lightbox_button_corner,
            gallery_topbar_accent: d.gallery_topbar_accent,
            inspector_preview_scale: d.inspector_preview_scale,
            inspector_preview_max_height: d.inspector_preview_max_height,
            inspector_preview_corner_radius: d.inspector_preview_corner_radius,
            inspector_edit_mode: d.inspector_edit_mode,
            inspector_show_confidence_bars: d.inspector_show_confidence_bars,
            inspector_confidence_bar_style: d.inspector_confidence_bar_style,
            inspector_tag_sort: d.inspector_tag_sort,
            inspector_summary_fields: d.inspector_summary_fields,
            inspector_tag_category_order: d.inspector_tag_category_order,
            tag_category_colors: d.tag_category_colors,
            inspector_detail_fields: d.inspector_detail_fields,
            floating_bar_bg: d.floating_bar_bg,
            floating_bar_icon_bg: d.floating_bar_icon_bg,
        }
    }
}

impl<'de> Deserialize<'de> for GallerySettings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawGallerySettings::deserialize(deserializer)?;
        let inspector_action_rows = match raw.inspector_action_rows {
            Some(rows) => rows,
            None => vec![raw.inspector_actions.clone()],
        };
        let flat_inspector: Vec<QuickAction> = inspector_action_rows
            .iter()
            .flat_map(|row| row.iter().copied())
            .collect();
        let inspector_overflow_actions = match raw.inspector_overflow_actions {
            Some(list) => list,
            None => QuickAction::ALL
                .iter()
                .copied()
                .filter(|a| !flat_inspector.contains(a))
                .collect(),
        };
        let selection_bar_overflow_actions = match raw.selection_bar_overflow_actions {
            Some(list) => list,
            None => QuickAction::ALL
                .iter()
                .copied()
                .filter(|a| !raw.selection_bar_actions.contains(a))
                .collect(),
        };

        Ok(Self {
            layout: raw.layout,
            thumbnail_px: raw.thumbnail_px,
            preview_width_px: raw.preview_width_px,
            sort_key: raw.sort_key,
            sort_dir: raw.sort_dir,
            group_by: raw.group_by,
            inspector_actions: flat_inspector,
            inspector_action_rows,
            inspector_overflow_actions,
            selection_bar_actions: raw.selection_bar_actions,
            selection_bar_overflow_actions,
            when_inspector_open: raw.when_inspector_open,
            tile_corner_radius: raw.tile_corner_radius.min(24),
            selection_style: raw.selection_style,
            selection_corner: raw.selection_corner,
            show_favorite_heart: raw.show_favorite_heart,
            favorite_corner: raw.favorite_corner,
            show_tag_count: raw.show_tag_count,
            tag_count_corner: raw.tag_count_corner,
            show_format_badge: raw.show_format_badge,
            format_badge_corner: raw.format_badge_corner,
            show_duration_badge: raw.show_duration_badge,
            duration_badge_corner: raw.duration_badge_corner,
            show_lightbox_button: raw.show_lightbox_button,
            lightbox_button_corner: raw.lightbox_button_corner,
            gallery_topbar_accent: raw.gallery_topbar_accent,
            inspector_preview_scale: raw.inspector_preview_scale,
            inspector_preview_max_height: raw.inspector_preview_max_height.clamp(160, 520),
            inspector_preview_corner_radius: raw.inspector_preview_corner_radius.min(24),
            inspector_edit_mode: raw.inspector_edit_mode,
            inspector_show_confidence_bars: raw.inspector_show_confidence_bars,
            inspector_confidence_bar_style: raw.inspector_confidence_bar_style,
            inspector_tag_sort: raw.inspector_tag_sort,
            inspector_summary_fields: raw.inspector_summary_fields,
            inspector_tag_category_order: normalize_category_order(
                raw.inspector_tag_category_order,
            ),
            tag_category_colors: raw.tag_category_colors,
            inspector_detail_fields: raw.inspector_detail_fields,
            floating_bar_bg: raw.floating_bar_bg,
            floating_bar_icon_bg: raw.floating_bar_icon_bg,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    pub theme: String,
    /// `mica-alt` matches the M0 window backdrop.
    pub backdrop: String,
    /// Optional `#RRGGBB` accent override instead of Windows' accent color.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent_override: Option<String>,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme: "dark".to_string(),
            backdrop: "mica-alt".to_string(),
            accent_override: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheSettings {
    /// Disk thumbnail cache limit in MiB (matches `ThumbDisk::DEFAULT_LIMIT_BYTES`).
    pub disk_limit_mb: u64,
    /// In-memory GPU texture LRU limit in MiB.
    pub memory_limit_mb: u64,
}

impl Default for CacheSettings {
    fn default() -> Self {
        Self {
            disk_limit_mb: 512,
            memory_limit_mb: 128,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExecutionProvider {
    #[default]
    Auto,
    Cuda,
    #[serde(alias = "directml")]
    DirectMl,
    Cpu,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomModelSetting {
    pub id: String,
    pub display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    pub preprocess: String,
    pub size_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub onnx_rel: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub labels_rel: Option<String>,
}

impl Default for CustomModelSetting {
    fn default() -> Self {
        Self {
            id: String::new(),
            display_name: String::new(),
            repo: None,
            preprocess: "WdV3".to_string(),
            size_bytes: 0,
            onnx_rel: None,
            labels_rel: None,
        }
    }
}

/// User-saved confidence threshold preset persisted in `settings.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomThresholdPreset {
    pub name: String,
    pub general: f32,
    pub character: f32,
    pub franchise: f32,
    pub artist: f32,
    pub meta: f32,
}

impl Default for CustomThresholdPreset {
    fn default() -> Self {
        Self {
            name: String::new(),
            general: 0.35,
            character: 0.85,
            franchise: 0.35,
            artist: 0.35,
            meta: 0.35,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaggerSettings {
    pub execution_provider: ExecutionProvider,
    pub enabled_model_ids: Vec<String>,
    #[serde(default)]
    pub enabled_video_model_ids: Vec<String>,
    #[serde(default)]
    pub enabled_captioner_ids: Vec<String>,
    #[serde(default)]
    pub enabled_transcriber_ids: Vec<String>,
    pub custom_models: Vec<CustomModelSetting>,
    pub general_threshold: f32,
    pub character_threshold: f32,
    pub franchise_threshold: f32,
    pub artist_threshold: f32,
    pub meta_threshold: f32,
    /// Maximum AI tags kept per item (`0` = uncapped).
    pub max_tags: u32,
    pub overwrite_existing: bool,
    #[serde(default = "default_true")]
    pub write_sidecar: bool,
    #[serde(default = "default_true")]
    pub save_tag_confidences: bool,
    #[serde(default)]
    pub custom_presets: Vec<CustomThresholdPreset>,
    pub video_keyframes: u32,
    pub use_danbooru_aliases: bool,
}

impl Default for TaggerSettings {
    fn default() -> Self {
        Self {
            execution_provider: ExecutionProvider::Auto,
            enabled_model_ids: vec!["wd-swinv2-tagger-v3".to_string()],
            enabled_video_model_ids: Vec::new(),
            enabled_captioner_ids: Vec::new(),
            enabled_transcriber_ids: Vec::new(),
            custom_models: Vec::new(),
            general_threshold: 0.35,
            character_threshold: 0.85,
            franchise_threshold: 0.35,
            artist_threshold: 0.35,
            meta_threshold: 0.35,
            max_tags: 0,
            overwrite_existing: false,
            write_sidecar: true,
            save_tag_confidences: true,
            custom_presets: Vec::new(),
            video_keyframes: 8,
            use_danbooru_aliases: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BridgeSettings {
    pub enabled: bool,
    pub port: u16,
    pub allow_tailscale: bool,
    pub retag_policy: String,
    pub max_images_per_minute: u32,
    pub idle_unload_minutes: u32,
    pub backup_enabled: bool,
    pub backup_root: String,
    pub backup_min_free_gb: u32,
    pub delete_spool_after_ack: bool,
    pub expire_jobs_after_days: u32,
    pub result_cache_days: u32,
    pub spool_cap_gb: u32,
    pub spool_directory: String,
}

impl Default for BridgeSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 47821,
            allow_tailscale: false,
            retag_policy: "merge".to_string(),
            max_images_per_minute: 0,
            idle_unload_minutes: 2,
            backup_enabled: false,
            backup_root: String::new(),
            backup_min_free_gb: 5,
            delete_spool_after_ack: true,
            expire_jobs_after_days: 7,
            result_cache_days: 30,
            spool_cap_gb: 4,
            spool_directory: String::new(),
        }
    }
}

/// On-disk settings document.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub library: LibrarySettings,
    pub appearance: AppearanceSettings,
    pub gallery: GallerySettings,
    pub cache: CacheSettings,
    pub updates: UpdateSettings,
    pub tagger: TaggerSettings,
    pub bridge: BridgeSettings,
}

/// TOML parse or write failure.
#[derive(Debug)]
pub enum SettingsError {
    Parse(toml::de::Error),
    Write(toml::ser::Error),
}

impl std::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse(err) => write!(f, "parse settings: {err}"),
            Self::Write(err) => write!(f, "write settings: {err}"),
        }
    }
}

impl std::error::Error for SettingsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Parse(err) => Some(err),
            Self::Write(err) => Some(err),
        }
    }
}

impl Settings {
    pub fn to_toml(&self) -> Result<String, SettingsError> {
        toml::to_string_pretty(self).map_err(SettingsError::Write)
    }

    pub fn from_toml(text: &str) -> Result<Self, SettingsError> {
        toml::from_str(text).map_err(SettingsError::Parse)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_round_trip_through_toml() {
        let settings = Settings::default();
        let text = settings.to_toml().expect("serialize");
        let back = Settings::from_toml(&text).expect("parse");
        assert_eq!(back, settings);
    }

    #[test]
    fn updates_block_keeps_channel_check_timestamp_and_skip() {
        let text = r#"
            [updates]
            channel = "stable"
            check_on_startup = false
            last_checked = "2026-12-26T14:00:00Z"
            skipped_version = "0.1.0-alpha.6"
        "#;
        let settings = Settings::from_toml(text).expect("parse");
        assert_eq!(settings.updates.channel, UpdateChannel::Stable);
        assert!(!settings.updates.check_on_startup);
        assert_eq!(
            settings.updates.last_checked.as_deref(),
            Some("2026-12-26T14:00:00Z")
        );
        assert_eq!(
            settings.updates.skipped_version.as_deref(),
            Some("0.1.0-alpha.6")
        );
        let again = settings.to_toml().expect("serialize");
        assert!(again.contains("channel = \"stable\""));
        assert!(again.contains("check_on_startup = false"));
        assert!(again.contains("last_checked = \"2026-12-26T14:00:00Z\""));
        assert!(again.contains("skipped_version = \"0.1.0-alpha.6\""));
    }

    #[test]
    fn missing_updates_fields_use_pre_release_defaults_on_an_alpha_build() {
        let settings = Settings::from_toml("[library]\nroots = [\"D:/photos\"]\n").expect("parse");
        assert_eq!(settings.library.roots, vec!["D:/photos".to_string()]);
        assert_eq!(settings.updates.channel, UpdateChannel::PreRelease);
        assert!(settings.updates.check_on_startup);
        assert_eq!(settings.updates.last_checked, None);
        assert_eq!(settings.updates.skipped_version, None);
        assert_eq!(settings.appearance.backdrop, "mica-alt");
    }

    #[test]
    fn pre_release_channel_spelling_is_kebab_case() {
        let mut settings = Settings::default();
        settings.updates.channel = UpdateChannel::PreRelease;
        let text = settings.to_toml().expect("serialize");
        assert!(text.contains("channel = \"pre-release\""));
    }

    #[test]
    fn malformed_toml_is_an_error() {
        let err = Settings::from_toml("updates = [").expect_err("bad toml");
        assert!(err.to_string().contains("parse settings"));
    }

    #[test]
    fn execution_provider_parses_all_variants_and_legacy_directml() {
        for (raw, expected) in [
            ("auto", ExecutionProvider::Auto),
            ("cuda", ExecutionProvider::Cuda),
            ("direct-ml", ExecutionProvider::DirectMl),
            ("directml", ExecutionProvider::DirectMl),
            ("cpu", ExecutionProvider::Cpu),
        ] {
            let parsed =
                Settings::from_toml(&format!("[tagger]\nexecution_provider = \"{raw}\"\n"))
                    .expect(raw);
            assert_eq!(parsed.tagger.execution_provider, expected);
        }
        let mut settings = Settings::default();
        settings.tagger.execution_provider = ExecutionProvider::Cuda;
        let toml = settings.to_toml().unwrap();
        assert!(toml.contains("execution_provider = \"cuda\""));
    }

    #[test]
    fn gallery_appearance_defaults_are_backwards_compatible_and_round_trip() {
        let legacy = Settings::from_toml(
            r#"
            [gallery]
            thumbnail_px = 220
            tile_corner_radius = "large"
            inspector_actions = ["open", "copy"]
            selection_bar_actions = ["favorite"]
            "#,
        )
        .expect("parse");
        assert_eq!(legacy.gallery.thumbnail_px, 220);
        assert_eq!(legacy.gallery.tile_corner_radius, 14);
        assert_eq!(
            legacy.gallery.inspector_action_rows,
            vec![vec![QuickAction::Open, QuickAction::Copy]]
        );
        assert!(!legacy.gallery.inspector_overflow_actions.is_empty());
        assert!(
            !legacy
                .gallery
                .inspector_overflow_actions
                .contains(&QuickAction::Open)
        );
        assert!(
            legacy
                .gallery
                .inspector_overflow_actions
                .contains(&QuickAction::Lightbox)
        );
        assert_eq!(
            legacy.gallery.selection_bar_overflow_actions.len(),
            QuickAction::ALL.len() - 1
        );
        assert_eq!(
            legacy.gallery.selection_style,
            SelectionIndicatorStyle::Both
        );
        assert_eq!(legacy.gallery.selection_corner, BadgeCorner::TopLeft);
        assert!(legacy.gallery.show_favorite_heart);
        assert_eq!(legacy.gallery.favorite_corner, BadgeCorner::TopRight);
        assert!(legacy.gallery.show_tag_count);
        assert_eq!(legacy.gallery.tag_count_corner, BadgeCorner::BottomLeft);
        assert!(legacy.gallery.show_format_badge);
        assert_eq!(legacy.gallery.format_badge_corner, BadgeCorner::BottomLeft);
        assert!(legacy.gallery.show_duration_badge);
        assert_eq!(
            legacy.gallery.duration_badge_corner,
            BadgeCorner::BottomRight
        );
        assert!(legacy.gallery.show_lightbox_button);
        assert_eq!(
            legacy.gallery.lightbox_button_corner,
            BadgeCorner::BottomRight
        );
        assert_eq!(legacy.gallery.inspector_preview_corner_radius, 8);
        assert!(legacy.gallery.inspector_edit_mode);
        assert!(!legacy.gallery.gallery_topbar_accent);

        // Verify all legacy corner radius strings map to expected pixel values.
        for (raw, px) in [("none", 0), ("small", 6), ("medium", 10), ("large", 14)] {
            let s = Settings::from_toml(&format!("[gallery]\ntile_corner_radius = \"{raw}\"\n"))
                .expect(raw);
            assert_eq!(s.gallery.tile_corner_radius, px);
        }

        let mut custom = legacy;
        custom.gallery.tile_corner_radius = 20;
        custom.gallery.selection_style = SelectionIndicatorStyle::Tick;
        custom.gallery.selection_corner = BadgeCorner::BottomRight;
        custom.gallery.show_favorite_heart = false;
        custom.gallery.favorite_corner = BadgeCorner::TopLeft;
        custom.gallery.show_tag_count = true;
        custom.gallery.tag_count_corner = BadgeCorner::BottomRight;
        custom.gallery.show_format_badge = false;
        custom.gallery.format_badge_corner = BadgeCorner::TopRight;
        custom.gallery.show_duration_badge = true;
        custom.gallery.duration_badge_corner = BadgeCorner::TopLeft;
        custom.gallery.show_lightbox_button = false;
        custom.gallery.lightbox_button_corner = BadgeCorner::BottomLeft;
        custom.gallery.gallery_topbar_accent = true;
        custom.gallery.when_inspector_open = InspectorActionBarMode::HideFloatingBar;
        custom.gallery.inspector_preview_scale = InspectorPreviewScaleMode::Fill;
        custom.gallery.inspector_preview_max_height = 380;
        custom.gallery.inspector_preview_corner_radius = 16;
        custom.gallery.inspector_edit_mode = false;
        custom.gallery.inspector_summary_fields =
            vec![InspectorSummaryField::Format, InspectorSummaryField::Date];
        custom.gallery.inspector_action_rows = vec![
            vec![
                QuickAction::Lightbox,
                QuickAction::Open,
                QuickAction::Favorite,
            ],
            vec![QuickAction::Copy, QuickAction::Reveal],
        ];
        custom.gallery.sync_inspector_actions_flat();
        custom.gallery.inspector_overflow_actions.clear();
        custom.gallery.selection_bar_overflow_actions.clear();
        custom.gallery.inspector_tag_category_order = vec![
            TagCategory::Character,
            TagCategory::Artist,
            TagCategory::General,
            TagCategory::Franchise,
            TagCategory::Meta,
            TagCategory::Rating,
        ];
        custom
            .gallery
            .tag_category_colors
            .insert(TagCategory::Character, "#4ADE80".to_string());
        custom.gallery.inspector_detail_fields = vec![
            InspectorDetailField::Filename,
            InspectorDetailField::TagSource,
        ];
        custom.gallery.floating_bar_bg = FloatingBarBg::Custom("#1E293B".to_string());
        custom.gallery.floating_bar_icon_bg = true;

        let serialized = custom.to_toml().expect("serialize");
        let parsed = Settings::from_toml(&serialized).expect("reparse");
        assert_eq!(parsed.gallery, custom.gallery);
        assert!(parsed.gallery.inspector_overflow_actions.is_empty());
        assert!(parsed.gallery.selection_bar_overflow_actions.is_empty());
        assert!(parsed.tagger.write_sidecar);
        assert!(parsed.tagger.save_tag_confidences);
        assert!(parsed.tagger.custom_presets.is_empty());

        let mut with_preset = parsed;
        with_preset
            .tagger
            .custom_presets
            .push(CustomThresholdPreset {
                name: "Anime strict".to_string(),
                general: 0.42,
                character: 0.88,
                franchise: 0.50,
                artist: 0.30,
                meta: 0.45,
            });
        let p_toml = with_preset.to_toml().expect("serialize preset");
        let p_back = Settings::from_toml(&p_toml).expect("reparse preset");
        assert_eq!(p_back.tagger.custom_presets.len(), 1);
        assert_eq!(p_back.tagger.custom_presets[0].name, "Anime strict");
        assert!((p_back.tagger.custom_presets[0].franchise - 0.50).abs() < 1e-6);
    }

    #[test]
    fn partial_tag_category_order_normalizes_missing_categories() {
        let parsed = Settings::from_toml(
            r#"
            [gallery]
            inspector_tag_category_order = ["character", "artist", "character"]
            "#,
        )
        .expect("parse");
        assert_eq!(
            parsed.gallery.inspector_tag_category_order.len(),
            TagCategory::ALL.len()
        );
        assert_eq!(
            parsed.gallery.inspector_tag_category_order[0],
            TagCategory::Character
        );
        assert_eq!(
            parsed.gallery.inspector_tag_category_order[1],
            TagCategory::Artist
        );
    }
}
