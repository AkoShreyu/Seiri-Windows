//! Core domain types, canonical Danbooru tag helpers, `MediaQuery` AST,
//! and pure-Rust layout/sorting algorithms for Seiri for Windows.

mod layout;
mod media;
mod query;
mod settings;
mod sort;
mod tag;

pub use layout::{
    GridLayout, LayoutRect, MasonryLayout, RIVER_GAP_PX, RIVER_UNIT_PX, RiverLayout, RiverRow,
    layout_grid, layout_masonry, layout_river, stored_aspect_ratio,
};
pub use media::{
    MediaItem, MediaKind, MediaUpsert, Rating, display_path, strip_verbatim_path,
    strip_verbatim_str,
};
pub use query::{QueryExpr, parse_query, pretty_query};
pub use settings::{
    AppearanceSettings, BadgeCorner, BridgeSettings, CacheSettings, CustomModelSetting,
    CustomThresholdPreset, ExecutionProvider, FloatingBarBg, GalleryLayoutMode, GallerySettings,
    GroupMode, InspectorActionBarMode, InspectorDetailField, InspectorPreviewScaleMode,
    InspectorSummaryField, LibrarySettings, QuickAction, SelectionIndicatorStyle, Settings,
    SettingsError, SortDir, SortKey, TagConfidenceBarStyle, TagSortOrder, TaggerSettings,
    TileCornerRadius, UpdateChannel, UpdateSettings,
};
pub use sort::{
    Group, GroupField, GroupInput, NaturalKey, group_label, group_stable, natural_cmp, natural_key,
    sort_natural,
};
pub use tag::{Tag, TagCategory, TagSource, normalize_tag_list, normalize_tag_name};

/// Application version sourced directly from the root Cargo workspace.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_non_empty_semver() {
        assert!(!VERSION.is_empty());
        let core = VERSION.split('-').next().unwrap_or("");
        let parts: Vec<&str> = core.split('.').collect();
        assert_eq!(parts.len(), 3, "expected MAJOR.MINOR.PATCH in {VERSION}");
        for part in parts {
            assert!(
                part.parse::<u64>().is_ok(),
                "non-numeric version segment in {VERSION}"
            );
        }
    }
}
