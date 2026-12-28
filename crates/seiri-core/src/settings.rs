//! Application settings persisted as TOML. The updater itself is `M5`; this schema
//! only stores the fields it will read (`updates.channel`, `check_on_startup`,
//! `last_checked`, `skipped_version`).

use serde::{Deserialize, Serialize};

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
    ExportSidecar,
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
        Self::ExportSidecar,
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
            Self::ExportSidecar => "Export .txt",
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
    pub fn default_selection_bar() -> Vec<Self> {
        vec![
            Self::Favorite,
            Self::Copy,
            Self::TagRetag,
            Self::ExportSidecar,
            Self::MoveToTrash,
        ]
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
                | Self::ExportSidecar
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
    pub const ALL: &[Self] = &[Self::Tick, Self::Outline, Self::Both];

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

const fn default_favorite_corner() -> BadgeCorner {
    BadgeCorner::TopRight
}

const fn default_tag_count_corner() -> BadgeCorner {
    BadgeCorner::BottomLeft
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GallerySettings {
    pub layout: GalleryLayoutMode,
    pub thumbnail_px: u32,
    pub preview_width_px: u32,
    pub sort_key: SortKey,
    pub sort_dir: SortDir,
    pub group_by: GroupMode,
    pub inspector_actions: Vec<QuickAction>,
    pub selection_bar_actions: Vec<QuickAction>,
    #[serde(default)]
    pub when_inspector_open: InspectorActionBarMode,
    #[serde(default)]
    pub tile_corner_radius: TileCornerRadius,
    #[serde(default)]
    pub selection_style: SelectionIndicatorStyle,
    #[serde(default)]
    pub selection_corner: BadgeCorner,
    #[serde(default = "default_true")]
    pub show_favorite_heart: bool,
    #[serde(default = "default_favorite_corner")]
    pub favorite_corner: BadgeCorner,
    #[serde(default = "default_true")]
    pub show_tag_count: bool,
    #[serde(default = "default_tag_count_corner")]
    pub tag_count_corner: BadgeCorner,
    #[serde(default)]
    pub gallery_topbar_accent: bool,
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
            selection_bar_actions: QuickAction::default_selection_bar(),
            when_inspector_open: InspectorActionBarMode::Both,
            tile_corner_radius: TileCornerRadius::Medium,
            selection_style: SelectionIndicatorStyle::Both,
            selection_corner: BadgeCorner::TopLeft,
            show_favorite_heart: true,
            favorite_corner: BadgeCorner::TopRight,
            show_tag_count: true,
            tag_count_corner: BadgeCorner::BottomLeft,
            gallery_topbar_accent: false,
        }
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
    pub copyright_threshold: f32,
    pub artist_threshold: f32,
    pub meta_threshold: f32,
    pub max_tags: u32,
    pub overwrite_existing: bool,
    #[serde(default = "default_true")]
    pub write_sidecar: bool,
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
            copyright_threshold: 0.35,
            artist_threshold: 0.35,
            meta_threshold: 0.35,
            max_tags: 128,
            overwrite_existing: false,
            write_sidecar: true,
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
        let legacy = Settings::from_toml("[gallery]\nthumbnail_px = 220\n").expect("parse");
        assert_eq!(legacy.gallery.thumbnail_px, 220);
        assert_eq!(legacy.gallery.tile_corner_radius, TileCornerRadius::Medium);
        assert_eq!(
            legacy.gallery.selection_style,
            SelectionIndicatorStyle::Both
        );
        assert_eq!(legacy.gallery.selection_corner, BadgeCorner::TopLeft);
        assert!(legacy.gallery.show_favorite_heart);
        assert_eq!(legacy.gallery.favorite_corner, BadgeCorner::TopRight);
        assert!(legacy.gallery.show_tag_count);
        assert_eq!(legacy.gallery.tag_count_corner, BadgeCorner::BottomLeft);
        assert!(!legacy.gallery.gallery_topbar_accent);

        let mut custom = legacy;
        custom.gallery.tile_corner_radius = TileCornerRadius::Large;
        custom.gallery.selection_style = SelectionIndicatorStyle::Tick;
        custom.gallery.selection_corner = BadgeCorner::BottomRight;
        custom.gallery.show_favorite_heart = false;
        custom.gallery.favorite_corner = BadgeCorner::TopLeft;
        custom.gallery.show_tag_count = true;
        custom.gallery.tag_count_corner = BadgeCorner::BottomRight;
        custom.gallery.gallery_topbar_accent = true;
        custom.gallery.when_inspector_open = InspectorActionBarMode::HideFloatingBar;

        let serialized = custom.to_toml().expect("serialize");
        let parsed = Settings::from_toml(&serialized).expect("reparse");
        assert_eq!(parsed.gallery, custom.gallery);
        assert!(parsed.tagger.write_sidecar);
    }
}
