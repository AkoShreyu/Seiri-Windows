//! Main Fluent GPUI shell (`M3-T03`), accent-tinted command bar + context menus (`M3-T04`),
//! and host for Settings (`M3-T05`).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable, ImageFrame,
    InteractiveElement, IntoElement, KeyBinding, MouseButton, ObjectFit, ParentElement, Pixels,
    Point, Render, RenderImage, Role, ScrollHandle, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled, StyledImage as _, Subscription, UniformListScrollHandle,
    Window, canvas, div, hsla, img, px, rgb, uniform_list,
};
use seiri_core::{
    BadgeCorner, GalleryLayoutMode, InspectorActionBarMode, MediaItem, MediaKind, QuickAction,
    Settings, TagCategory, TagSource,
};
use seiri_db::{
    CaptionKind, FolderDirectoryTree, FolderRecord, MediaCaptionRecord, SmartAlbumSummary,
    TagExplorerRow, TagLink, TagSuggestion,
};
use seiri_media::{ConfirmedPermanent, DeleteMode, ScanPhase, ScanProgress, decode_preview_frames};
use seiri_ui::input::{Input, InputEvent, InputState};
use seiri_ui::scrollbar::{Scrollbar, ScrollbarMode};
use seiri_ui::tokens::{BORDER, icon, radius, space, typography};
use seiri_ui::{BackdropMode, FluentBuilder as _, Icon, IconName, Palette, h_flex, themes, v_flex};

use crate::bridge_ui::BridgeUiState;
use crate::gpu_thumbs::GpuThumbCache;
use crate::lightbox::{self, LightboxState};
use crate::menu::{MenuItem, OpenMenu, render_menu_overlay};
use crate::organize_view::{self, OrganizeUiState};
use crate::preview_pane;
use crate::quick_actions;
use crate::settings_view;
use crate::tagging_view::{self, TaggerUiState};
use crate::tags_view;
use crate::updater_ui::{self, AppUpdateState};
use crate::video_host;
use seiri_app::gallery_layout::{
    GAP_PX, GalleryLayout, GallerySlice, PlacedTile, TileBadge, TileCornerOverlays, UNIT_PX,
    collect_corner_overlays, format_duration,
};
use seiri_app::library::{
    InspectorData, LibrarySnapshot, SnapshotReuse, WatcherPool, abs_path_for, add_manual_tags,
    apply_inspector_tag_edits, batch_remove_all_tags, batch_remove_manual_tags,
    check_media_embedding, clear_media_tags_and_seiri, copy_media_paths, copy_paths_as_text,
    delete_item_caption_or_transcript, delete_media_items, ensure_clip_embedding_for_item,
    load_common_tags, load_folder_trees, load_item_inspector, normalize_root_key, open_media_file,
    query_snapshot, read_media_seiri_json, reconcile_roots_with_folders, remove_folder_from_db,
    remove_item_tag, rescan_roots_with_progress, reuse_snapshot, reveal_media_file,
    save_item_caption_or_transcript, set_items_rating, set_media_favorite, share_smart_albums,
    suggest_query_tags, sync_manual_edit_to_seiri_for_ids,
};
use seiri_app::query_ux::{
    QueryValidation, SearchChipPolarity, SearchTagChip, extract_tag_draft, remove_search_chip,
    serialize_search_chips, set_search_chip_polarity, upsert_search_chip, validate_query,
};
use seiri_app::state::{
    FileTypeFilter, GalleryQueryKey, GroupMode, NavSection, QuickFilters, RatingFilter, SortDir,
    SortKey, TabState, TaggedFilter, format_count,
};
use seiri_app::thumb_cache::rgba_to_bgra;

pub(crate) fn category_color(category: TagCategory, p: &Palette) -> gpui::Hsla {
    match category {
        TagCategory::Artist => hsla(0.02, 0.78, 0.64, 1.0),
        TagCategory::Franchise => hsla(0.78, 0.66, 0.68, 1.0),
        TagCategory::Character => hsla(0.36, 0.62, 0.56, 1.0),
        TagCategory::Meta => hsla(0.11, 0.80, 0.62, 1.0),
        TagCategory::Rating => hsla(0.92, 0.70, 0.64, 1.0),
        TagCategory::General => p.accent,
    }
}

pub(crate) fn configured_category_color(
    category: TagCategory,
    gallery: &seiri_core::GallerySettings,
    p: &Palette,
) -> gpui::Hsla {
    if let Some(hex) = gallery.tag_category_colors.get(&category)
        && let Some(c) = themes::parse_hex(hex)
    {
        return c;
    }
    category_color(category, p)
}

pub(crate) fn floating_bar_bg_color(bg: &seiri_core::FloatingBarBg, p: &Palette) -> gpui::Hsla {
    match bg {
        seiri_core::FloatingBarBg::DefaultSurface => p.card_bg,
        seiri_core::FloatingBarBg::AccentTint => {
            seiri_ui::palette::wash(p.card_bg, p.accent, if p.dark { 0.22 } else { 0.14 })
        }
        seiri_core::FloatingBarBg::TranslucentDark => hsla(0.58, 0.25, 0.07, 0.88),
        seiri_core::FloatingBarBg::Custom(hex) => themes::parse_hex(hex).unwrap_or(p.card_bg),
    }
}

gpui::actions!(
    seiri_shell,
    [
        NewTab,
        CloseTab,
        NextTab,
        PrevTab,
        ToggleSidebar,
        TogglePreview,
        FocusSearch,
        OpenSettings,
        RescanLibrary,
        RecycleSelected,
        PermanentDeleteSelected,
        DismissOverlay,
        ToggleShortcuts,
        SelectAll,
        NavLeft,
        NavRight,
        NavUp,
        NavDown,
        ExtendLeft,
        ExtendRight,
        ExtendUp,
        ExtendDown,
        OpenLightboxAction,
    ]
);

pub fn register_keybindings(cx: &mut App) {
    let ctx = Some("SeiriShell");
    let gallery = Some("SeiriGallery");
    cx.bind_keys([
        KeyBinding::new("ctrl-t", NewTab, ctx),
        KeyBinding::new("ctrl-w", CloseTab, ctx),
        KeyBinding::new("ctrl-tab", NextTab, ctx),
        KeyBinding::new("ctrl-shift-tab", PrevTab, ctx),
        KeyBinding::new("ctrl-b", ToggleSidebar, ctx),
        KeyBinding::new("ctrl-p", TogglePreview, ctx),
        KeyBinding::new("ctrl-f", FocusSearch, ctx),
        KeyBinding::new("ctrl-,", OpenSettings, ctx),
        KeyBinding::new("f5", RescanLibrary, ctx),
        KeyBinding::new("delete", RecycleSelected, ctx),
        KeyBinding::new("shift-delete", PermanentDeleteSelected, ctx),
        KeyBinding::new("escape", DismissOverlay, ctx),
        KeyBinding::new("f1", ToggleShortcuts, ctx),
        KeyBinding::new("ctrl-/", ToggleShortcuts, ctx),
        KeyBinding::new("?", ToggleShortcuts, gallery),
        KeyBinding::new("?", ToggleShortcuts, Some("SeiriLightbox")),
        KeyBinding::new("ctrl-a", SelectAll, gallery),
        KeyBinding::new("space", OpenLightboxAction, gallery),
        KeyBinding::new("enter", OpenLightboxAction, gallery),
        KeyBinding::new("left", NavLeft, gallery),
        KeyBinding::new("right", NavRight, gallery),
        KeyBinding::new("up", NavUp, gallery),
        KeyBinding::new("down", NavDown, gallery),
        KeyBinding::new("shift-left", ExtendLeft, gallery),
        KeyBinding::new("shift-right", ExtendRight, gallery),
        KeyBinding::new("shift-up", ExtendUp, gallery),
        KeyBinding::new("shift-down", ExtendDown, gallery),
    ]);
    lightbox::register_keybindings(cx);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolbarPopover {
    Sort,
    Filter,
}

#[expect(
    unsafe_code,
    reason = "DwmSetWindowAttribute requires a Win32 HWND pointer"
)]
pub(crate) fn sync_dwm_frame(window: &Window, dark: bool) {
    let Some(hwnd) = video_host::owner_hwnd(window) else {
        return;
    };
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT,
        DwmSetWindowAttribute,
    };
    let h = HWND(hwnd as *mut _);
    let dark_val: i32 = i32::from(dark);
    let corner = DWMWCP_DEFAULT;
    unsafe {
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark_val).cast(),
            std::mem::size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const corner).cast(),
            std::mem::size_of_val(&corner) as u32,
        );
    }
}

pub(crate) struct ConfirmPermanentDelete {
    pub items: Vec<(i64, PathBuf)>,
}

pub(crate) struct ConfirmClearTags {
    pub items: Vec<(i64, PathBuf)>,
}

#[derive(Clone)]
pub(crate) struct MarqueeState {
    pub origin_local: Point<Pixels>,
    pub current_local: Point<Pixels>,
    pub start_scroll_y: f32,
    pub additive: bool,
    pub base_selected: HashSet<i64>,
}

fn input_context_menu(_: &Entity<InputState>, _: Point<Pixels>, _: &mut Window, _: &mut App) {}

struct TabGalleryCache {
    key: GalleryQueryKey,
    snapshot: Arc<LibrarySnapshot>,
}

fn visible_items_from(snapshot: &LibrarySnapshot) -> Vec<MediaItem> {
    snapshot
        .groups
        .iter()
        .flat_map(|group| group.items.iter().cloned())
        .collect()
}

pub struct SeiriShell {
    pub(crate) db_path: PathBuf,
    pub(crate) settings: Settings,
    pub(crate) gpu_adapter: String,
    pub(crate) tabs: Vec<TabState>,
    pub(crate) active_tab: usize,
    next_tab_id: u64,
    pub(crate) sidebar_collapsed: bool,
    pub(crate) folders_expanded: bool,
    pub(crate) smart_albums_expanded: bool,
    pub(crate) preview_open: bool,

    pub(crate) snapshot: Arc<LibrarySnapshot>,
    pub(crate) visible_items: Vec<MediaItem>,
    pub(crate) thumb_cache: Option<Entity<GpuThumbCache>>,
    pub(crate) scanning: bool,
    pub(crate) scan_progress: Option<ScanProgress>,
    pub(crate) folder_trees: HashMap<i64, FolderDirectoryTree>,
    pub(crate) folder_trees_dirty: bool,
    pub(crate) expanded_dirs: HashSet<(i64, String)>,
    pub(crate) status_notice: Option<String>,
    pub(crate) watchers: WatcherPool,

    pub(crate) search_input: Entity<InputState>,
    pub(crate) accent_input: Entity<InputState>,
    pub(crate) tag_search_input: Entity<InputState>,
    pub(crate) search_draft: String,
    pub(crate) search_suggestions: Vec<TagSuggestion>,
    pub(crate) search_highlighted: usize,
    pub(crate) search_popup_open: bool,
    pub(crate) query_validation: QueryValidation,
    pub(crate) recent_searches: Vec<Vec<SearchTagChip>>,
    pub(crate) tag_filter_text: String,
    pub(crate) tag_category_filter: Option<TagCategory>,
    pub(crate) tag_sort_alpha: bool,
    pub(crate) tag_directory: Vec<TagExplorerRow>,
    pub(crate) settings_section: crate::settings_view::SettingsSection,
    pub(crate) settings_cache_advanced_open: bool,
    pub(crate) settings_tagger_advanced_open: bool,
    pub(crate) settings_folder_info_root: Option<String>,
    pub(crate) settings_tagger_collapsed: HashSet<&'static str>,
    pub(crate) settings_runtime_notice_sections: HashSet<&'static str>,
    pub(crate) settings_bridge_jobs_open: bool,
    pub(crate) settings_pending_theme: Option<String>,
    pub(crate) settings_dark_themes_expanded: bool,
    pub(crate) settings_light_themes_expanded: bool,
    pub(crate) settings_corner_slider_dragging: bool,
    pub(crate) settings_corner_slider_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(crate) settings_height_slider_dragging: bool,
    pub(crate) settings_height_slider_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(crate) settings_preview_corner_slider_dragging: bool,
    pub(crate) settings_preview_corner_slider_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(crate) settings_tag_color_cat: Option<TagCategory>,
    pub(crate) settings_tag_color_input: Entity<InputState>,
    pub(crate) settings_floating_bg_input: Entity<InputState>,
    pub(crate) settings_preview_tags: Vec<TagLink>,
    pub(crate) settings_preview_rating: Option<String>,
    pub(crate) settings_preview_draft: Option<preview_pane::InspectorTagDraft>,
    pub(crate) settings_preview_add_tag_open: bool,
    pub(crate) settings_preview_tag_category: TagCategory,
    pub(crate) settings_preview_tag_input: Entity<InputState>,
    pub(crate) preview_doodle: Option<Arc<gpui::Image>>,
    pub(crate) tags_scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,

    pub(crate) sidebar_scroll: ScrollHandle,
    pub(crate) gallery_scroll: UniformListScrollHandle,
    pub(crate) gallery_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(crate) collapsed_groups: HashSet<String>,
    pub(crate) layout_epoch: u64,
    pub(crate) cached_layout: GalleryLayout,
    cached_layout_key: (u64, GalleryLayoutMode, u32, i32),
    pub(crate) pending_scroll_item: Option<i64>,
    pub(crate) marquee: Option<MarqueeState>,
    pub(crate) settings_scroll: ScrollHandle,
    pub(crate) preview_scroll: ScrollHandle,

    pub(crate) open_menu: Option<OpenMenu>,
    pub(crate) open_popover: Option<ToolbarPopover>,
    pub(crate) confirm_delete: Option<ConfirmPermanentDelete>,
    pub(crate) confirm_clear_tags: Option<ConfirmClearTags>,
    pub(crate) shortcuts_open: bool,
    applied_frame_dark: Option<(bool, gpui::WindowAppearance)>,
    pub(crate) preview_inspector: Option<(i64, InspectorData)>,
    pub(crate) preview_common_tags: Option<(Vec<i64>, Vec<TagLink>)>,
    pub(crate) preview_image: Option<(i64, Arc<RenderImage>)>,
    pub(crate) preview_details_open: bool,
    pub(crate) preview_exif_open: bool,
    pub(crate) preview_add_tag_open: bool,
    pub(crate) preview_resizing: bool,
    pub(crate) preview_video_bounds: std::rc::Rc<std::cell::Cell<video_host::VideoSlotBounds>>,
    pub(crate) preview_scroll_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(crate) preview_video_scroll_y: std::rc::Rc<std::cell::Cell<f32>>,
    pub(crate) similar_seed_items: HashMap<i64, MediaItem>,
    pub(crate) preview_tag_input: Entity<InputState>,
    pub(crate) preview_tag_category: TagCategory,
    pub(crate) preview_tag_suggestions: Vec<TagSuggestion>,
    pub(crate) preview_tag_draft: Option<preview_pane::InspectorTagDraft>,
    pub(crate) preview_caption_editing: Option<(i64, String, CaptionKind)>,
    pub(crate) preview_caption_lang: Option<String>,
    pub(crate) preview_caption_input: Entity<InputState>,
    pub(crate) preview_caption_picker_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(crate) lightbox: Option<LightboxState>,
    pub(crate) update_state: AppUpdateState,
    pub(crate) tagger_ui: TaggerUiState,
    pub(crate) organize_ui: OrganizeUiState,
    pub(crate) bridge_ui: BridgeUiState,
    video_poll_active: bool,
    tab_galleries: HashMap<u64, TabGalleryCache>,
    tab_load_token: HashMap<u64, u64>,
    next_load_token: u64,
    pub(crate) gallery_loading: bool,

    search_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    slider_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    slider_dragging: bool,
    sort_btn_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    filter_btn_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(crate) inspector_more_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(crate) batch_more_bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(crate) viewport: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,

    focus: FocusHandle,
    pub(crate) gallery_focus: FocusHandle,
}

impl Focusable for SeiriShell {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SeiriShell {
    pub fn new(
        db_path: PathBuf,
        settings: Settings,
        gpu_adapter: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_tab =
            TabState::from_gallery_settings(1, NavSection::AllMedia, &settings.gallery);
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Add tag (-exclude, ~any of)…"));
        let accent_initial = settings
            .appearance
            .accent_override
            .clone()
            .unwrap_or_default();
        let accent_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("#60CDFF (leave blank for Windows accent)")
                .default_value(accent_initial)
        });
        let settings_tag_color_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("#RRGGBB (e.g. #4ADE80)"));
        let settings_preview_tag_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Add preview tag (Enter)…"));
        let floating_bg_initial = match &settings.gallery.floating_bar_bg {
            seiri_core::FloatingBarBg::Custom(hex) => hex.clone(),
            _ => String::new(),
        };
        let settings_floating_bg_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("#RRGGBB or #RRGGBBAA")
                .default_value(floating_bg_initial)
        });
        let tag_search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter tags…"));
        let preview_tag_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("+ Add tag (Enter)…"));
        let preview_caption_input = cx.new(|cx| {
            InputState::new(window, cx)
                .auto_grow(3, 8)
                .placeholder("Write caption or note…")
        });

        let sub_search = cx.subscribe_in(
            &search_input,
            window,
            |this, input, event, window, cx| match event {
                InputEvent::Focus => {
                    this.search_popup_open = true;
                    let value = input.read(cx).value().to_string();
                    this.search_draft = value.clone();
                    this.refresh_search_suggestions(&value, cx);
                    cx.notify();
                }
                InputEvent::Blur => {
                    this.search_popup_open = false;
                    cx.notify();
                }
                InputEvent::Change => {
                    let value = input.read(cx).value().to_string();
                    this.search_draft = value.clone();
                    this.search_highlighted = 0;
                    this.search_popup_open = true;
                    this.refresh_search_suggestions(&value, cx);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.commit_highlighted_search_suggestion(window, cx);
                }
            },
        );
        let sub_accent =
            cx.subscribe_in(&accent_input, window, |this, input, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let text = input.read(cx).value().to_string();
                    this.apply_accent_hex(&text, window, cx);
                }
            });
        let sub_tag_search =
            cx.subscribe_in(&tag_search_input, window, |this, input, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    if this.tag_filter_text != value {
                        this.tag_filter_text = value;
                        tags_view::reload_tags_directory(this, cx);
                    }
                }
            });
        let sub_pv_tag = cx.subscribe_in(
            &preview_tag_input,
            window,
            |this, input, event, window, cx| match event {
                InputEvent::Change => {
                    let value = input.read(cx).value().to_string();
                    this.refresh_preview_tag_suggestions(&value, cx);
                }
                InputEvent::PressEnter { .. } => {
                    let ids: Vec<i64> = this.current_tab().selected_ids.iter().copied().collect();
                    if !ids.is_empty() {
                        this.submit_manual_tag_input(ids, window, cx);
                    }
                }
                _ => {}
            },
        );
        let sub_pv_caption = cx.subscribe_in(
            &preview_caption_input,
            window,
            |this, _, event, window, cx| {
                if matches!(
                    event,
                    InputEvent::PressEnter {
                        secondary: true,
                        ..
                    }
                ) {
                    this.commit_preview_caption_edit(window, cx);
                }
            },
        );

        let _ = seiri_db::LibraryDb::open(&db_path);
        let cache_dir = seiri_app::data_directory().join("thumbs");
        let mem_mb = settings.cache.memory_limit_mb;
        let disk_mb = settings.cache.disk_limit_mb;
        let sub_settings_pv_tag = cx.subscribe_in(
            &settings_preview_tag_input,
            window,
            |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit_settings_preview_tag(window, cx);
                }
            },
        );
        let mut subscriptions = vec![
            sub_search,
            sub_accent,
            sub_tag_search,
            sub_pv_tag,
            sub_pv_caption,
            sub_settings_pv_tag,
        ];
        let mut thumb_error = None;
        let thumb_cache = match GpuThumbCache::new(db_path.clone(), cache_dir, mem_mb, disk_mb) {
            Ok(cache) => {
                let entity = cx.new(|cx| {
                    let mut cache = cache;
                    cache.start_pump(cx);
                    cache
                });
                subscriptions.push(cx.observe(&entity, |_, _, cx| cx.notify()));
                Some(entity)
            }
            Err(err) => {
                tracing::warn!(error = %err, "failed to start thumbnail pool");
                thumb_error = Some(err);
                None
            }
        };

        let bridge_ui = BridgeUiState::new(&settings, window, cx);
        let tagger_ui = TaggerUiState::new(window, cx);
        let organize_ui = OrganizeUiState::new(window, cx);
        let sub_queue_search = cx.subscribe_in(
            &tagger_ui.queue_search_input,
            window,
            |this, input, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    if this.tagger_ui.queue_search_text != value {
                        this.tagger_ui.queue_search_text = value;
                        this.refresh_tagging_dashboard(cx);
                    }
                }
            },
        );
        subscriptions.push(sub_queue_search);
        let sub_sa_tag = cx.subscribe_in(
            &organize_ui.sa_tag_input,
            window,
            |this, input, event, window, cx| match event {
                InputEvent::Change => {
                    let value = input.read(cx).value().to_string();
                    this.refresh_sa_tag_suggestions(&value, cx);
                }
                InputEvent::PressEnter { .. } => {
                    this.commit_first_sa_suggestion(window, cx);
                }
                _ => {}
            },
        );
        let sub_sa_name = cx.subscribe_in(
            &organize_ui.sa_name_input,
            window,
            |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_new_smart_album(window, cx);
                }
            },
        );
        let sub_sa_rename = cx.subscribe_in(
            &organize_ui.sa_rename_input,
            window,
            |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.commit_rename_smart_album(window, cx);
                }
            },
        );
        subscriptions.push(sub_sa_tag);
        subscriptions.push(sub_sa_name);
        subscriptions.push(sub_sa_rename);

        let initial_dark = cx.global::<Palette>().dark;
        sync_dwm_frame(window, initial_dark);

        let mut shell = Self {
            db_path,
            settings,
            gpu_adapter,
            tabs: vec![initial_tab],
            active_tab: 0,
            next_tab_id: 2,
            sidebar_collapsed: false,
            folders_expanded: true,
            smart_albums_expanded: true,
            preview_open: true,
            snapshot: Arc::new(LibrarySnapshot::empty()),
            visible_items: Vec::new(),
            thumb_cache,
            scanning: false,
            scan_progress: None,
            folder_trees: HashMap::new(),
            folder_trees_dirty: true,
            expanded_dirs: HashSet::new(),
            status_notice: thumb_error.map(|e| format!("Thumbnail cache unavailable: {e}")),
            watchers: WatcherPool::new(),
            search_input,
            accent_input,
            tag_search_input,
            search_draft: String::new(),
            search_suggestions: Vec::new(),
            search_highlighted: 0,
            search_popup_open: false,
            query_validation: validate_query(""),
            recent_searches: Vec::new(),
            tag_filter_text: String::new(),
            tag_category_filter: None,
            tag_sort_alpha: false,
            tag_directory: Vec::new(),
            settings_section: crate::settings_view::SettingsSection::Appearance,
            settings_cache_advanced_open: false,
            settings_tagger_advanced_open: false,
            settings_folder_info_root: None,
            settings_tagger_collapsed: HashSet::from([
                "image",
                "video",
                "caption",
                "transcribe",
                "similarity",
                "runtimes",
                "options",
            ]),
            settings_runtime_notice_sections: HashSet::new(),
            settings_bridge_jobs_open: false,
            settings_pending_theme: None,
            settings_dark_themes_expanded: false,
            settings_light_themes_expanded: false,
            settings_corner_slider_dragging: false,
            settings_corner_slider_bounds: std::rc::Rc::new(
                std::cell::Cell::new(Bounds::default()),
            ),
            settings_height_slider_dragging: false,
            settings_height_slider_bounds: std::rc::Rc::new(
                std::cell::Cell::new(Bounds::default()),
            ),
            settings_preview_corner_slider_dragging: false,
            settings_preview_corner_slider_bounds: std::rc::Rc::new(std::cell::Cell::new(
                Bounds::default(),
            )),
            settings_tag_color_cat: None,
            settings_tag_color_input,
            settings_floating_bg_input,
            settings_preview_tags: preview_pane::default_settings_preview_tags(),
            settings_preview_rating: Some("general".to_string()),
            settings_preview_draft: None,
            settings_preview_add_tag_open: false,
            settings_preview_tag_category: TagCategory::General,
            settings_preview_tag_input,
            preview_doodle: Some(Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::PNG,
                include_bytes!("../resources/preview_doodle.png").to_vec(),
            ))),
            tags_scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
            sidebar_scroll: ScrollHandle::new(),
            gallery_scroll: UniformListScrollHandle::new(),
            gallery_bounds: std::rc::Rc::new(std::cell::Cell::new(Bounds::default())),
            collapsed_groups: HashSet::new(),
            layout_epoch: 1,
            cached_layout: GalleryLayout::default(),
            cached_layout_key: (0, GalleryLayoutMode::Grid, 180, 0),
            pending_scroll_item: None,
            marquee: None,
            settings_scroll: ScrollHandle::new(),
            preview_scroll: ScrollHandle::new(),
            open_menu: None,
            open_popover: None,
            confirm_delete: None,
            confirm_clear_tags: None,
            shortcuts_open: false,
            applied_frame_dark: Some((initial_dark, window.appearance())),
            preview_inspector: None,
            preview_common_tags: None,
            preview_image: None,
            preview_details_open: false,
            preview_exif_open: false,
            preview_add_tag_open: false,
            preview_resizing: false,
            preview_video_bounds: std::rc::Rc::new(std::cell::Cell::new(
                video_host::VideoSlotBounds::default(),
            )),
            preview_scroll_bounds: std::rc::Rc::new(std::cell::Cell::new(Bounds::default())),
            preview_video_scroll_y: std::rc::Rc::new(std::cell::Cell::new(0.0)),
            similar_seed_items: HashMap::new(),
            preview_tag_input,
            preview_tag_category: TagCategory::General,
            preview_tag_suggestions: Vec::new(),
            preview_tag_draft: None,
            preview_caption_editing: None,
            preview_caption_lang: None,
            preview_caption_input,
            preview_caption_picker_bounds: std::rc::Rc::new(
                std::cell::Cell::new(Bounds::default()),
            ),
            lightbox: None,
            update_state: AppUpdateState::default(),
            tagger_ui,
            organize_ui,
            bridge_ui,
            video_poll_active: false,
            tab_galleries: HashMap::new(),
            tab_load_token: HashMap::new(),
            next_load_token: 0,
            gallery_loading: true,
            search_bounds: std::rc::Rc::new(std::cell::Cell::new(Bounds::default())),
            slider_bounds: std::rc::Rc::new(std::cell::Cell::new(Bounds::default())),
            slider_dragging: false,
            sort_btn_bounds: std::rc::Rc::new(std::cell::Cell::new(Bounds::default())),
            filter_btn_bounds: std::rc::Rc::new(std::cell::Cell::new(Bounds::default())),
            inspector_more_bounds: std::rc::Rc::new(std::cell::Cell::new(Bounds::default())),
            batch_more_bounds: std::rc::Rc::new(std::cell::Cell::new(Bounds::default())),
            viewport: std::rc::Rc::new(std::cell::Cell::new(Bounds::default())),
            focus: cx.focus_handle(),
            gallery_focus: cx.focus_handle(),
        };

        shell.focus.focus(window, cx);
        shell.reload_active_tab(cx);
        shell.refresh_danbooru_counts(cx);
        shell.refresh_tagging_dashboard(cx);
        shell.start_watcher_poll(cx);
        shell.start_bridge_poll(cx);
        if shell.settings.bridge.enabled {
            shell.start_bridge_server(cx);
        }
        if !shell.settings.library.roots.is_empty() {
            shell.trigger_rescan(None, cx);
        }
        if shell.settings.updates.check_on_startup {
            shell.check_for_updates(false, cx);
        }
        shell
    }

    pub(crate) fn current_tab(&self) -> &TabState {
        &self.tabs[self.active_tab]
    }

    pub(crate) fn current_tab_mut(&mut self) -> &mut TabState {
        &mut self.tabs[self.active_tab]
    }

    pub(crate) fn persist_settings(&mut self) {
        self.bridge_ui.sync_settings(&self.settings);
        if let Err(err) = seiri_app::save_settings(&self.settings) {
            self.status_notice = Some(format!("Failed to save settings: {err}"));
        }
    }

    fn start_watcher_poll(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let Ok(should_reload) =
                    this.update(cx, |shell, _| !shell.watchers.drain_changes().is_empty())
                else {
                    break;
                };
                if should_reload {
                    let _ = this.update(cx, |shell, cx| {
                        shell.folder_trees_dirty = true;
                        shell.tag_directory.clear();
                        shell.reload_active_tab(cx);
                    });
                }
            }
        })
        .detach();
    }

    /// Refresh smart albums on the visible gallery and every cached tab.
    ///
    /// Tabs that already share a snapshot are updated once. Media rows stay put.
    pub(crate) fn publish_smart_albums(&self, albums: &[SmartAlbumSummary]) {
        share_smart_albums(
            std::iter::once(&self.snapshot)
                .chain(self.tab_galleries.values().map(|cached| &cached.snapshot)),
            albums,
        );
    }

    fn publish_snapshot(&mut self, snap: Arc<LibrarySnapshot>) {
        if !self.gallery_loading && Arc::ptr_eq(&self.snapshot, &snap) {
            return;
        }
        self.visible_items = visible_items_from(&snap);
        self.snapshot = snap;
        self.layout_epoch = self.layout_epoch.wrapping_add(1).max(1);
    }

    fn begin_gallery_loading(&mut self) {
        self.gallery_loading = true;
        self.visible_items.clear();
        self.layout_epoch = self.layout_epoch.wrapping_add(1).max(1);
    }

    /// Show a tab's cached gallery immediately when the query still matches.
    ///
    /// Returns without copying when this tab is already showing that snapshot.
    fn restore_tab_gallery(&mut self, tab_id: u64, key: &GalleryQueryKey) -> bool {
        let snapshot = {
            let Some(cached) = self.tab_galleries.get(&tab_id) else {
                return false;
            };
            if &cached.key != key {
                return false;
            }
            if self.current_tab().id == tab_id
                && !self.gallery_loading
                && Arc::ptr_eq(&self.snapshot, &cached.snapshot)
            {
                return true;
            }
            Arc::clone(&cached.snapshot)
        };
        self.publish_snapshot(snapshot);
        self.gallery_loading = false;
        true
    }

    fn reuse_equivalent_gallery(&mut self, tab_id: u64, key: &GalleryQueryKey) -> bool {
        let Some(snapshot) = self
            .tab_galleries
            .values()
            .find(|cached| &cached.key == key)
            .map(|cached| Arc::clone(&cached.snapshot))
        else {
            return false;
        };
        self.tab_galleries.insert(
            tab_id,
            TabGalleryCache {
                key: key.clone(),
                snapshot: Arc::clone(&snapshot),
            },
        );
        self.publish_snapshot(snapshot);
        self.gallery_loading = false;
        true
    }

    fn load_token_is_current(&self, tab_id: u64, token: u64, key: &GalleryQueryKey) -> bool {
        self.tab_load_token.get(&tab_id) == Some(&token)
            && self
                .tabs
                .iter()
                .any(|tab| tab.id == tab_id && &GalleryQueryKey::from_tab(tab) == key)
    }

    pub(crate) fn reload_active_tab(&mut self, cx: &mut Context<Self>) {
        let db_path = self.db_path.clone();
        let settings = self.settings.clone();
        let tab = self.current_tab().clone();
        let tab_id = tab.id;
        let key = GalleryQueryKey::from_tab(&tab);
        self.next_load_token = self.next_load_token.wrapping_add(1).max(1);
        let token = self.next_load_token;
        self.tab_load_token.insert(tab_id, token);
        if key.section.is_gallery()
            && !self.restore_tab_gallery(tab_id, &key)
            && !self.reuse_equivalent_gallery(tab_id, &key)
        {
            self.begin_gallery_loading();
        }
        let previous = if key.section.is_gallery() {
            self.tab_galleries
                .get(&tab_id)
                .and_then(|cached| (cached.key == key).then(|| Arc::clone(&cached.snapshot)))
        } else {
            None
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    query_snapshot(&db_path, &settings, &tab)
                        .map(|snap| reuse_snapshot(previous, snap))
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                if !shell.load_token_is_current(tab_id, token, &key) {
                    return;
                }
                match result {
                    Ok(loaded) => {
                        let unchanged = matches!(loaded, SnapshotReuse::Unchanged(_));
                        let snap = match loaded {
                            SnapshotReuse::Unchanged(snap) | SnapshotReuse::Fresh(snap) => snap,
                        };
                        let is_active = shell.current_tab().id == tab_id;
                        if key.section.is_gallery() {
                            shell.tab_galleries.insert(
                                tab_id,
                                TabGalleryCache {
                                    key: key.clone(),
                                    snapshot: Arc::clone(&snap),
                                },
                            );
                        }
                        if !is_active {
                            return;
                        }
                        let already_showing = unchanged
                            && !shell.gallery_loading
                            && Arc::ptr_eq(&shell.snapshot, &snap);
                        if already_showing {
                            shell.gallery_loading = false;
                            shell.refresh_folder_trees_if_needed(&snap, cx);
                            tags_view::ensure_tags_loaded(shell, cx);
                            shell.refresh_preview_sidecar(cx);
                            if matches!(shell.current_tab().section, NavSection::Tagging) {
                                shell.refresh_tagging_dashboard(cx);
                            }
                            if matches!(shell.current_tab().section, NavSection::Organize) {
                                shell.refresh_organize_snapshot(cx);
                            }
                            return;
                        }
                        if reconcile_roots_with_folders(
                            &mut shell.settings.library.roots,
                            &snap.folders,
                        ) {
                            shell.persist_settings();
                        }
                        let watcher_errs = shell.watchers.sync_roots(&shell.db_path, &snap.folders);
                        if let Some(first_err) = watcher_errs.first() {
                            shell.status_notice = Some(format!("Watcher error: {first_err}"));
                        }
                        shell.refresh_folder_trees_if_needed(&snap, cx);
                        shell.publish_snapshot(snap);
                        shell.gallery_loading = false;
                        if let Some(ref cache) = shell.thumb_cache {
                            cache.update(cx, |c, cx| c.bump_generation(cx));
                        }
                        tags_view::ensure_tags_loaded(shell, cx);
                        shell.refresh_preview_sidecar(cx);
                        if matches!(shell.current_tab().section, NavSection::Tagging) {
                            shell.refresh_tagging_dashboard(cx);
                        }
                        if matches!(shell.current_tab().section, NavSection::Organize) {
                            shell.refresh_organize_snapshot(cx);
                        }
                    }
                    Err(err) => {
                        if shell.current_tab().id == tab_id {
                            shell.gallery_loading = false;
                            shell.status_notice = Some(format!("Database error: {err}"));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_folder_trees_if_needed(&mut self, snap: &LibrarySnapshot, cx: &mut Context<Self>) {
        let need_trees = self.folder_trees_dirty
            || snap
                .folders
                .iter()
                .any(|folder| !self.folder_trees.contains_key(&folder.id));
        if !need_trees {
            return;
        }
        self.folder_trees_dirty = false;
        let folders_for_tree = snap.folders.clone();
        let db_for_tree = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let trees = cx
                .background_spawn(async move { load_folder_trees(&db_for_tree, &folders_for_tree) })
                .await;
            if let Ok(trees) = trees {
                let _ = this.update(cx, |shell, cx| {
                    shell.folder_trees = trees;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn trigger_rescan(&mut self, single_root: Option<String>, cx: &mut Context<Self>) {
        if self.scanning {
            return;
        }
        let roots = match single_root {
            Some(root) => vec![root],
            None => {
                let mut combined = self.settings.library.roots.clone();
                let mut seen: HashSet<String> =
                    combined.iter().map(|r| normalize_root_key(r)).collect();
                for f in &self.snapshot.folders {
                    let key = normalize_root_key(&f.root_path);
                    if seen.insert(key) {
                        combined.push(seiri_core::strip_verbatim_str(&f.root_path));
                    }
                }
                combined
            }
        };
        if roots.is_empty() {
            return;
        }
        self.scanning = true;
        self.scan_progress = None;
        cx.notify();

        let (tx, rx) = std::sync::mpsc::channel::<ScanProgress>();
        let db_path = self.db_path.clone();
        let bg_task = cx.background_spawn(async move {
            rescan_roots_with_progress(&db_path, &roots, &mut |p| {
                let _ = tx.send(p.clone());
            })
        });

        cx.spawn(async move |this, cx| {
            let mut task = Some(bg_task);
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let mut latest = None;
                while let Ok(p) = rx.try_recv() {
                    latest = Some(p);
                }
                let mut done_res: Option<Result<seiri_media::ScanReport, String>> = None;
                if let Some(t) = task.as_mut()
                    && tagging_view::futures_poll_ready(t, &mut done_res)
                {
                    task = None;
                }
                let _ = this.update(cx, |shell, cx| {
                    if let Some(prog) = latest {
                        shell.scan_progress = Some(prog);
                    }
                    if let Some(result) = done_res.take() {
                        shell.scanning = false;
                        shell.scan_progress = None;
                        shell.folder_trees_dirty = true;
                        if let Err(err) = result {
                            shell.status_notice = Some(format!("Scan failed: {err}"));
                        }
                        shell.tag_directory.clear();
                        shell.reload_active_tab(cx);
                        return;
                    }
                    cx.notify();
                });
                if task.is_none() {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn add_folder_via_picker(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_spawn(async { crate::win_dialogs::pick_folder() })
                .await;
            let Some(path) = picked else {
                return;
            };
            let _ = this.update(cx, |shell, cx| {
                let canonical = path.canonicalize().unwrap_or(path);
                let text = seiri_core::display_path(&canonical);
                if !shell.settings.library.roots.iter().any(|existing| {
                    seiri_core::strip_verbatim_str(existing).eq_ignore_ascii_case(&text)
                }) {
                    shell.settings.library.roots.push(text.clone());
                    shell.persist_settings();
                    shell.trigger_rescan(Some(text), cx);
                } else {
                    shell.status_notice = Some(format!("Folder already added: {text}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn remove_library_folder(&mut self, root: &str, cx: &mut Context<Self>) {
        let target_key = normalize_root_key(root);
        self.settings
            .library
            .roots
            .retain(|r| normalize_root_key(r) != target_key);
        self.persist_settings();
        for tab in &mut self.tabs {
            let matches_tab = match &tab.section {
                NavSection::Folder(f) | NavSection::Subfolder { root: f, .. } => {
                    normalize_root_key(f) == target_key
                }
                _ => false,
            };
            if matches_tab {
                tab.section = NavSection::AllMedia;
            }
        }
        self.folder_trees_dirty = true;
        let db_path = self.db_path.clone();
        let root_owned = root.to_string();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { remove_folder_from_db(&db_path, &root_owned) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                if let Err(err) = res {
                    shell.status_notice = Some(format!("Remove folder error: {err}"));
                } else {
                    shell.status_notice = Some("Library folder removed".to_string());
                }
                shell.reload_active_tab(cx);
            });
        })
        .detach();
    }

    pub(crate) fn switch_theme(
        &mut self,
        theme_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.appearance.theme = theme_id;
        self.persist_settings();
        self.apply_appearance(window, cx);
    }

    pub(crate) fn switch_backdrop(
        &mut self,
        backdrop: BackdropMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.appearance.backdrop = backdrop.as_str().to_string();
        self.persist_settings();
        self.apply_appearance(window, cx);
    }

    pub(crate) fn apply_accent_hex(
        &mut self,
        raw: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            self.settings.appearance.accent_override = None;
            seiri_ui::accent::set_override(None);
            self.status_notice = Some("Following Windows accent color".to_string());
        } else if let Some(rgb24) = seiri_ui::accent::parse_hex_rgb(trimmed) {
            let normalized = seiri_ui::accent::to_hex_rgb(rgb24);
            self.settings.appearance.accent_override = Some(normalized.clone());
            seiri_ui::accent::set_override(Some(rgb24));
            self.status_notice = Some(format!("Applied accent {normalized}"));
        } else {
            self.status_notice = Some("Enter a valid #RRGGBB hex color".to_string());
            cx.notify();
            return;
        }
        self.persist_settings();
        self.apply_appearance(window, cx);
    }

    pub(crate) fn apply_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backdrop = BackdropMode::parse(&self.settings.appearance.backdrop);
        window.set_background_appearance(backdrop.window_background());
        let custom_dir = themes::default_themes_dir();
        themes::apply_live(
            &self.settings.appearance.theme,
            backdrop,
            custom_dir.as_deref(),
            cx,
        );
        let dark = cx.global::<Palette>().dark;
        sync_dwm_frame(window, dark);
        self.applied_frame_dark = Some((dark, window.appearance()));
        cx.notify();
    }

    pub(crate) fn navigate_section(
        &mut self,
        section: NavSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_menu = None;
        self.open_popover = None;
        self.search_popup_open = false;
        let idx = self.active_tab;
        self.tabs[idx].section = section.clone();
        self.tabs[idx].selected_ids.clear();
        self.tabs[idx].anchor_id = None;
        self.search_draft.clear();
        self.search_suggestions.clear();
        self.search_highlighted = 0;
        self.query_validation = validate_query("");
        self.search_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        if matches!(section, NavSection::Tags) {
            tags_view::reload_tags_directory(self, cx);
        }
        if matches!(section, NavSection::Tagging) {
            self.refresh_tagging_dashboard(cx);
        }
        if matches!(section, NavSection::Organize) {
            self.refresh_organize_snapshot(cx);
        }
        if section.is_gallery() {
            self.gallery_focus.focus(window, cx);
        }
        self.reload_active_tab(cx);
    }

    pub(crate) fn open_settings_section(
        &mut self,
        section: crate::settings_view::SettingsSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_section = section;
        self.settings_scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.navigate_section(NavSection::Settings, window, cx);
    }

    pub(crate) fn open_tag_in_gallery(
        &mut self,
        name: String,
        category: TagCategory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lightbox.is_some() {
            self.close_lightbox(window, cx);
        }
        let idx = self.active_tab;
        self.tabs[idx].section = NavSection::AllMedia;
        self.tabs[idx].selected_ids.clear();
        self.tabs[idx].anchor_id = None;
        self.tabs[idx].similar_to = None;
        self.gallery_focus.focus(window, cx);
        self.replace_search_chips_and_reload(
            vec![SearchTagChip {
                name,
                category: Some(category),
                polarity: SearchChipPolarity::Include,
            }],
            window,
            cx,
        );
    }

    pub(crate) fn open_rating_in_gallery(
        &mut self,
        rating: RatingFilter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lightbox.is_some() {
            self.close_lightbox(window, cx);
        }
        let idx = self.active_tab;
        self.tabs[idx].section = NavSection::AllMedia;
        self.tabs[idx].selected_ids.clear();
        self.tabs[idx].anchor_id = None;
        self.tabs[idx].similar_to = None;
        self.tabs[idx].filters.rating = rating;
        self.gallery_focus.focus(window, cx);
        self.replace_search_chips_and_reload(Vec::new(), window, cx);
    }

    pub(crate) fn open_similar_in_gallery(
        &mut self,
        media_id: i64,
        file_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lightbox.is_some() {
            self.close_lightbox(window, cx);
        }
        if !self.similar_seed_items.contains_key(&media_id) {
            if let Some(item) = self
                .visible_items
                .iter()
                .find(|i| i.id == media_id)
                .cloned()
            {
                self.similar_seed_items.insert(media_id, item);
            } else {
                let db_path = self.db_path.clone();
                cx.spawn(async move |this, cx| {
                    let loaded = cx
                        .background_spawn(async move {
                            seiri_db::LibraryDb::open(&db_path)
                                .ok()
                                .and_then(|db| db.media_by_id(media_id).ok().flatten())
                        })
                        .await;
                    if let Some(item) = loaded {
                        let _ = this.update(cx, |shell, cx| {
                            shell.similar_seed_items.insert(media_id, item);
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
        }
        let idx = self.active_tab;
        self.tabs[idx].section = NavSection::AllMedia;
        self.tabs[idx].selected_ids.clear();
        self.tabs[idx].selected_ids.insert(media_id);
        self.tabs[idx].anchor_id = Some(media_id);
        self.tabs[idx].similar_to = Some((media_id, file_name.clone()));
        self.tabs[idx].group_by = GroupMode::None;
        self.gallery_focus.focus(window, cx);
        self.status_notice = Some(format!("Filtering visually similar to {file_name}"));
        self.reload_active_tab(cx);
    }

    fn refresh_search_suggestions(&mut self, draft: &str, cx: &mut Context<Self>) {
        let Some(parsed) = extract_tag_draft(draft) else {
            self.search_suggestions.clear();
            self.search_highlighted = 0;
            return;
        };
        let db_path = self.db_path.clone();
        let prefix = parsed.prefix;
        let cat = parsed.category;
        let expected_draft = draft.to_string();
        cx.spawn(async move |this, cx| {
            let hits = cx
                .background_spawn(async move { suggest_query_tags(&db_path, &prefix, cat, 10) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                if shell.search_draft == expected_draft
                    && let Ok(list) = hits
                {
                    shell.search_suggestions = list;
                    shell.search_highlighted = 0;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn commit_highlighted_search_suggestion(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(parsed) = extract_tag_draft(&self.search_draft) else {
            return;
        };
        if self.search_suggestions.is_empty() {
            return;
        }
        let chosen = self
            .search_suggestions
            .iter()
            .find(|s| s.name == parsed.prefix)
            .cloned()
            .unwrap_or_else(|| {
                let ix = self
                    .search_highlighted
                    .min(self.search_suggestions.len().saturating_sub(1));
                self.search_suggestions[ix].clone()
            });
        self.commit_tag_chip(
            SearchTagChip {
                name: chosen.name,
                category: Some(chosen.category),
                polarity: parsed.polarity,
            },
            false,
            window,
            cx,
        );
    }

    pub(crate) fn commit_search_suggestion_at(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sug) = self.search_suggestions.get(ix).cloned() else {
            return;
        };
        let polarity = extract_tag_draft(&self.search_draft)
            .map_or(SearchChipPolarity::Include, |d| d.polarity);
        self.commit_tag_chip(
            SearchTagChip {
                name: sug.name,
                category: Some(sug.category),
                polarity,
            },
            false,
            window,
            cx,
        );
    }

    pub(crate) fn commit_tag_chip(
        &mut self,
        chip: SearchTagChip,
        switch_to_gallery: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_popup_open = false;
        self.search_suggestions.clear();
        self.search_highlighted = 0;
        self.search_draft.clear();
        self.search_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        if switch_to_gallery {
            if self.lightbox.is_some() {
                self.close_lightbox(window, cx);
            }
            if !self.current_tab().section.is_gallery() {
                self.current_tab_mut().section = NavSection::AllMedia;
            }
        }
        let tab = self.current_tab_mut();
        upsert_search_chip(&mut tab.search_chips, chip);
        tab.search_text = serialize_search_chips(&tab.search_chips);
        let chips_snapshot = tab.search_chips.clone();
        self.query_validation = validate_query("");
        if switch_to_gallery || self.current_tab().section.is_gallery() {
            self.record_recent_chip_search(chips_snapshot);
            self.reload_active_tab(cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn open_staged_search_in_gallery(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lightbox.is_some() {
            self.close_lightbox(window, cx);
        }
        if !self.current_tab().section.is_gallery() {
            self.current_tab_mut().section = NavSection::AllMedia;
        }
        let chips_snapshot = self.current_tab().search_chips.clone();
        self.record_recent_chip_search(chips_snapshot);
        self.reload_active_tab(cx);
    }

    pub(crate) fn replace_search_chips_and_reload(
        &mut self,
        chips: Vec<SearchTagChip>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_popup_open = false;
        self.search_suggestions.clear();
        self.search_highlighted = 0;
        self.search_draft.clear();
        self.search_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        let tab = self.current_tab_mut();
        tab.search_chips = chips;
        tab.search_text = serialize_search_chips(&tab.search_chips);
        self.reload_active_tab(cx);
    }

    pub(crate) fn remove_active_search_chip(&mut self, index: usize, cx: &mut Context<Self>) {
        let tab = self.current_tab_mut();
        remove_search_chip(&mut tab.search_chips, index);
        tab.search_text = serialize_search_chips(&tab.search_chips);
        if self.current_tab().section.is_gallery() {
            self.reload_active_tab(cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn set_active_search_chip_polarity(
        &mut self,
        index: usize,
        polarity: SearchChipPolarity,
        cx: &mut Context<Self>,
    ) {
        let tab = self.current_tab_mut();
        set_search_chip_polarity(&mut tab.search_chips, index, polarity);
        tab.search_text = serialize_search_chips(&tab.search_chips);
        if self.current_tab().section.is_gallery() {
            self.reload_active_tab(cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn clear_all_search_chips(&mut self, cx: &mut Context<Self>) {
        let tab = self.current_tab_mut();
        tab.search_chips.clear();
        tab.search_text.clear();
        if self.current_tab().section.is_gallery() {
            self.reload_active_tab(cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn append_search_chip_pills(
        &self,
        mut row: gpui::Div,
        id_prefix: &'static str,
        show_clear_if_single: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let chips_vec = self.current_tab().search_chips.clone();
        for (ix, chip) in chips_vec.iter().enumerate() {
            let (chip_bg, chip_border, chip_fg, prefix_badge) = match chip.polarity {
                SearchChipPolarity::Include => (p.selection, p.selection_border, p.accent, None),
                SearchChipPolarity::Exclude => (
                    p.danger.opacity(0.14),
                    p.danger.opacity(0.45),
                    p.danger,
                    Some("−"),
                ),
                SearchChipPolarity::AnyOf => (
                    hsla(0.76, 0.55, 0.62, 0.16),
                    hsla(0.76, 0.55, 0.62, 0.45),
                    hsla(0.76, 0.68, 0.72, 1.0),
                    Some("~"),
                ),
            };
            let chip_id = SharedString::from(format!("{id_prefix}-chip-{ix}"));
            let mode_id = SharedString::from(format!("{id_prefix}-mode-{ix}"));
            let rm_id = SharedString::from(format!("{id_prefix}-rm-{ix}"));
            row = row.child(
                h_flex()
                    .id(chip_id)
                    .h(px(24.))
                    .pl(px(8.))
                    .pr(px(4.))
                    .gap(px(4.))
                    .items_center()
                    .rounded(px(12.))
                    .bg(chip_bg)
                    .border(BORDER)
                    .border_color(chip_border)
                    .child(
                        h_flex()
                            .id(mode_id)
                            .gap(px(4.))
                            .items_center()
                            .cursor_pointer()
                            .tooltip(|_, cx| {
                                seiri_ui::tooltip::label(
                                    "Click to switch Include / Exclude / Any of",
                                    cx,
                                )
                            })
                            .when_some(prefix_badge, |d, badge| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(chip_fg)
                                        .child(badge),
                                )
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(p.text)
                                    .child(chip.name.clone()),
                            )
                            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                                this.open_search_chip_polarity_menu(ix, ev.position(), cx);
                            })),
                    )
                    .child(
                        div()
                            .id(rm_id)
                            .role(Role::Button)
                            .aria_label("Remove search tag")
                            .size(px(16.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(p.hover))
                            .tooltip(|_, cx| seiri_ui::tooltip::label("Remove tag", cx))
                            .child(
                                Icon::new(IconName::X)
                                    .size(px(10.))
                                    .text_color(p.text_secondary),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove_active_search_chip(ix, cx);
                            })),
                    ),
            );
        }

        if chips_vec.len() > 1 || (show_clear_if_single && !chips_vec.is_empty()) {
            let clear_id = SharedString::from(format!("{id_prefix}-clear-all"));
            row = row.child(
                div()
                    .id(clear_id)
                    .role(Role::Button)
                    .h(px(22.))
                    .px(px(8.))
                    .rounded(radius::SMALL)
                    .text_xs()
                    .text_color(p.text_secondary)
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover).text_color(p.text))
                    .child("Clear all")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clear_all_search_chips(cx);
                    })),
            );
        }

        row
    }

    pub(crate) fn open_search_chip_polarity_menu(
        &mut self,
        index: usize,
        pos: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(chip) = self.current_tab().search_chips.get(index).cloned() else {
            return;
        };
        let entity = cx.entity().downgrade();
        let modes = [
            SearchChipPolarity::Include,
            SearchChipPolarity::Exclude,
            SearchChipPolarity::AnyOf,
        ];
        let mut items = Vec::new();
        for mode in modes {
            let ent = entity.clone();
            let active = chip.polarity == mode;
            let icon = active.then_some(IconName::Check);
            items.push(MenuItem::action(mode.label(), icon, move |_, cx| {
                let _ = ent.update(cx, |shell, cx| {
                    shell.set_active_search_chip_polarity(index, mode, cx);
                });
            }));
        }
        items.push(MenuItem::Separator);
        let ent_rm = entity;
        items.push(
            MenuItem::action("Remove tag", Some(IconName::X), move |_, cx| {
                let _ = ent_rm.update(cx, |shell, cx| {
                    shell.remove_active_search_chip(index, cx);
                });
            })
            .danger(),
        );
        self.search_popup_open = false;
        self.open_popover = None;
        self.open_menu = Some(OpenMenu::new(pos, items).with_width(px(180.)));
        cx.notify();
    }

    fn record_recent_chip_search(&mut self, chips: Vec<SearchTagChip>) {
        if chips.is_empty() {
            return;
        }
        let key = serialize_search_chips(&chips);
        self.recent_searches
            .retain(|item| serialize_search_chips(item) != key);
        self.recent_searches.insert(0, chips);
        self.recent_searches.truncate(10);
    }

    pub(crate) fn trigger_find_similar(&mut self, item: &MediaItem, cx: &mut Context<Self>) {
        self.similar_seed_items.insert(item.id, item.clone());
        let db_path = self.db_path.clone();
        let data_dir = seiri_app::data_directory();
        let media_id = item.id;
        if self
            .preview_tag_draft
            .as_ref()
            .is_some_and(|d| d.target_ids != vec![media_id])
        {
            self.preview_tag_draft = None;
            self.preview_add_tag_open = false;
            self.preview_tag_suggestions.clear();
        }
        if self
            .preview_caption_editing
            .as_ref()
            .is_some_and(|(id, _, _)| *id != media_id)
        {
            self.preview_caption_editing = None;
            self.preview_caption_lang = None;
        }
        let file_name = item.file_name.clone();
        let abs = abs_path_for(item, &self.snapshot.folder_roots);
        let clip_id = "clip-vit-b32-openai".to_string();
        let clip_installed = seiri_tagger::catalog::built_in_catalog()
            .into_iter()
            .find(|m| m.id == clip_id)
            .is_some_and(|e| {
                seiri_tagger::catalog::is_model_installed(
                    &seiri_tagger::models_directory(&data_dir),
                    &e,
                )
            });

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(async move {
                    if check_media_embedding(&db_path, media_id)? {
                        return Ok::<_, String>(Some(1usize));
                    }
                    if !clip_installed {
                        return Ok(None);
                    }
                    let Some(path) = abs else {
                        return Err("cannot locate file path on disk".to_string());
                    };
                    let total = ensure_clip_embedding_for_item(
                        &db_path, &data_dir, media_id, &path, &clip_id,
                    )?;
                    Ok(Some(total))
                })
                .await;
            let _ = this.update(cx, |shell, cx| match outcome {
                Ok(Some(_count)) => {
                    let tab = shell.current_tab_mut();
                    tab.similar_to = Some((media_id, file_name.clone()));
                    tab.group_by = GroupMode::None;
                    shell.status_notice =
                        Some(format!("Filtering visually similar to {file_name}"));
                    shell.reload_active_tab(cx);
                }
                Ok(None) => {
                    shell.status_notice = Some(
                        "Install CLIP ViT-B/32 in Settings → Tagging & Models to enable Find Similar."
                            .to_string(),
                    );
                    cx.notify();
                }
                Err(err) => {
                    shell.status_notice = Some(format!("Similarity lookup failed: {err}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn open_new_tab(&mut self, section: NavSection, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let is_gallery = section.is_gallery();
        let tab = TabState::from_gallery_settings(id, section, &self.settings.gallery);
        self.tabs.push(tab);
        self.active_tab = self.tabs.len() - 1;
        self.search_popup_open = false;
        self.search_suggestions.clear();
        self.search_highlighted = 0;
        self.search_draft.clear();
        self.query_validation = validate_query("");
        self.search_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        if is_gallery {
            self.gallery_focus.focus(window, cx);
        }
        self.reload_active_tab(cx);
    }

    fn select_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx >= self.tabs.len() || idx == self.active_tab {
            return;
        }
        self.active_tab = idx;
        self.search_popup_open = false;
        self.search_suggestions.clear();
        self.search_highlighted = 0;
        self.search_draft.clear();
        self.query_validation = validate_query("");
        self.search_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        if self.tabs[idx].section.is_gallery() {
            self.gallery_focus.focus(window, cx);
        }
        self.reload_active_tab(cx);
    }

    fn close_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() <= 1 || idx >= self.tabs.len() {
            return;
        }
        let closed_id = self.tabs[idx].id;
        self.tabs.remove(idx);
        self.tab_galleries.remove(&closed_id);
        self.tab_load_token.remove(&closed_id);
        if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        } else if idx < self.active_tab {
            self.active_tab -= 1;
        }
        self.search_popup_open = false;
        self.search_suggestions.clear();
        self.search_highlighted = 0;
        self.search_draft.clear();
        self.query_validation = validate_query("");
        self.search_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        if self.tabs[self.active_tab].section.is_gallery() {
            self.gallery_focus.focus(window, cx);
        }
        self.reload_active_tab(cx);
    }

    fn set_layout_mode(&mut self, mode: GalleryLayoutMode, cx: &mut Context<Self>) {
        self.ensure_gallery_layout();
        let scroll_y = -f32::from(self.gallery_scroll.0.borrow().base_handle.offset().y);
        let top_unit = (scroll_y / UNIT_PX).max(0.0) as usize;
        let anchor = self
            .primary_selected_item()
            .map(|i| i.id)
            .filter(|id| self.cached_layout.unit_for_item(*id).is_some())
            .or_else(|| self.cached_layout.anchor_item_near_unit(top_unit));
        self.pending_scroll_item = anchor;
        self.current_tab_mut().layout = mode.clone();
        self.settings.gallery.layout = mode;
        self.layout_epoch = self.layout_epoch.wrapping_add(1).max(1);
        self.persist_settings();
        cx.notify();
    }

    fn ensure_gallery_layout(&mut self) {
        let bounds_w = f32::from(self.gallery_bounds.get().size.width);
        let fallback_w = {
            let vp_w = f32::from(self.viewport.get().size.width);
            if vp_w > 120.0 {
                let side = if self.sidebar_collapsed { 0.0 } else { 220.0 };
                let insp = if self.preview_open {
                    self.settings.gallery.preview_width_px as f32
                } else {
                    0.0
                };
                (vp_w - side - insp).max(240.0)
            } else {
                860.0
            }
        };
        let viewport_w = if bounds_w > 120.0 {
            bounds_w
        } else {
            fallback_w
        };
        let mode = self.current_tab().layout.clone();
        let thumb_px = self.settings.gallery.thumbnail_px;
        let key = (
            self.layout_epoch,
            mode.clone(),
            thumb_px,
            viewport_w.round() as i32,
        );
        if self.cached_layout_key != key {
            self.cached_layout = GalleryLayout::build(
                &self.snapshot.groups,
                &self.collapsed_groups,
                mode,
                viewport_w,
                thumb_px as f32,
            );
            self.cached_layout_key = key;
        }
        if let Some(anchor_id) = self.pending_scroll_item.take()
            && let Some(unit) = self.cached_layout.unit_for_item(anchor_id)
        {
            self.gallery_scroll
                .scroll_to_item(unit, ScrollStrategy::Top);
        }
    }

    fn toggle_group_collapse(&mut self, group_key: String, cx: &mut Context<Self>) {
        if !self.collapsed_groups.remove(&group_key) {
            self.collapsed_groups.insert(group_key);
        }
        self.layout_epoch = self.layout_epoch.wrapping_add(1).max(1);
        cx.notify();
    }

    fn navigate_gallery(&mut self, dx: i32, dy: i32, extend: bool, cx: &mut Context<Self>) {
        self.ensure_gallery_layout();
        let cur = self.current_tab().anchor_id;
        let Some(next_id) = self.cached_layout.spatial_move(cur, dx, dy) else {
            return;
        };
        self.select_item(next_id, false, extend, cx);
        if let Some(unit) = self.cached_layout.unit_for_item(next_id) {
            self.gallery_scroll
                .scroll_to_item(unit, ScrollStrategy::Nearest);
        }
    }

    fn select_all_visible(&mut self, cx: &mut Context<Self>) {
        self.ensure_gallery_layout();
        let ids: Vec<i64> = self.cached_layout.ordered_ids.clone();
        let tab = self.current_tab_mut();
        tab.selected_ids.clear();
        for id in &ids {
            tab.selected_ids.insert(*id);
        }
        if tab.anchor_id.is_none() {
            tab.anchor_id = ids.first().copied();
        }
        self.refresh_preview_sidecar(cx);
        cx.notify();
    }

    pub(crate) fn toggle_item_selection(&mut self, id: i64, cx: &mut Context<Self>) {
        let tab = self.current_tab_mut();
        if !tab.selected_ids.remove(&id) {
            tab.selected_ids.insert(id);
            tab.anchor_id = Some(id);
        }
        self.refresh_preview_sidecar(cx);
        cx.notify();
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        let tab = self.current_tab_mut();
        if !tab.selected_ids.is_empty() || tab.anchor_id.is_some() {
            tab.selected_ids.clear();
            tab.anchor_id = None;
            self.refresh_preview_sidecar(cx);
            cx.notify();
        }
    }

    fn set_thumbnail_px(&mut self, value: u32, persist: bool, cx: &mut Context<Self>) {
        let clamped = value.clamp(100, 360);
        if self.settings.gallery.thumbnail_px != clamped {
            self.settings.gallery.thumbnail_px = clamped;
            if persist {
                self.persist_settings();
            }
            cx.notify();
        } else if persist {
            self.persist_settings();
        }
    }

    pub(crate) fn selected_items_with_paths(&self) -> Vec<(i64, PathBuf)> {
        let selected = &self.current_tab().selected_ids;
        self.visible_items
            .iter()
            .filter(|item| selected.contains(&item.id))
            .filter_map(|item| {
                abs_path_for(item, &self.snapshot.folder_roots).map(|path| (item.id, path))
            })
            .collect()
    }

    pub(crate) fn primary_selected_item(&self) -> Option<&MediaItem> {
        let tab = self.current_tab();
        tab.anchor_id
            .and_then(|id| self.visible_items.iter().find(|item| item.id == id))
            .or_else(|| {
                self.visible_items
                    .iter()
                    .find(|item| tab.selected_ids.contains(&item.id))
            })
    }

    fn drop_preview_image(&mut self, cx: &mut Context<Self>) {
        if let Some((_, old)) = self.preview_image.take() {
            cx.defer(move |cx| cx.drop_image(old, None));
        }
    }

    pub(crate) fn refresh_preview_sidecar(&mut self, cx: &mut Context<Self>) {
        let sel_count = self.current_tab().selected_ids.len();
        if sel_count == 0 {
            self.preview_inspector = None;
            self.preview_common_tags = None;
            self.preview_add_tag_open = false;
            self.preview_tag_draft = None;
            self.preview_tag_suggestions.clear();
            self.preview_caption_editing = None;
            self.preview_caption_lang = None;
            self.drop_preview_image(cx);
            video_host::hide_immediate();
            video_host::cancel_fallback();
            return;
        }
        if sel_count > 1 {
            self.preview_inspector = None;
            self.preview_caption_editing = None;
            self.preview_caption_lang = None;
            self.drop_preview_image(cx);
            video_host::hide_immediate();
            video_host::cancel_fallback();
            let mut ids: Vec<i64> = self.current_tab().selected_ids.iter().copied().collect();
            ids.sort_unstable();
            if self
                .preview_tag_draft
                .as_ref()
                .is_some_and(|d| d.target_ids != ids)
            {
                self.preview_tag_draft = None;
                self.preview_add_tag_open = false;
                self.preview_tag_suggestions.clear();
            }
            let expected_ids = ids.clone();
            let db_path = self.db_path.clone();
            cx.spawn(async move |this, cx| {
                let res = cx
                    .background_spawn(async move { load_common_tags(&db_path, &ids) })
                    .await;
                let _ = this.update(cx, |shell, cx| {
                    let mut cur: Vec<i64> =
                        shell.current_tab().selected_ids.iter().copied().collect();
                    cur.sort_unstable();
                    if cur == expected_ids
                        && let Ok(tags) = res
                    {
                        shell.preview_common_tags = Some((expected_ids, tags));
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }
        self.preview_common_tags = None;
        let Some(item) = self.primary_selected_item().cloned() else {
            self.preview_inspector = None;
            self.drop_preview_image(cx);
            video_host::hide_immediate();
            video_host::cancel_fallback();
            return;
        };
        let Some(path) = abs_path_for(&item, &self.snapshot.folder_roots) else {
            self.preview_inspector = None;
            self.drop_preview_image(cx);
            video_host::hide_immediate();
            video_host::cancel_fallback();
            return;
        };
        let media_id = item.id;
        if self
            .preview_tag_draft
            .as_ref()
            .is_some_and(|d| d.target_ids != vec![media_id])
        {
            self.preview_tag_draft = None;
            self.preview_add_tag_open = false;
            self.preview_tag_suggestions.clear();
        }
        if self
            .preview_caption_editing
            .as_ref()
            .is_some_and(|(id, _, _)| *id != media_id)
        {
            self.preview_caption_editing = None;
            self.preview_caption_lang = None;
        }
        let is_video = item.kind == MediaKind::Video;
        if is_video {
            self.drop_preview_image(cx);
        }
        let need_image = !is_video
            && self
                .preview_image
                .as_ref()
                .is_none_or(|(id, _)| *id != media_id);

        let db_path = self.db_path.clone();
        let path_for_img = path.clone();
        cx.spawn(async move |this, cx| {
            let insp = cx
                .background_spawn(
                    async move { load_item_inspector(&db_path, media_id, Some(&path)) },
                )
                .await;
            let _ = this.update(cx, |shell, cx| {
                if let Ok(data) = insp {
                    shell.preview_inspector = Some((media_id, data));
                    cx.notify();
                }
            });

            if need_image {
                let decoded = cx
                    .background_spawn(async move { decode_preview_frames(&path_for_img, 1600) })
                    .await;
                if let Ok(frames) = decoded {
                    let render_frames: Vec<ImageFrame> = frames
                        .into_iter()
                        .filter_map(|f| {
                            ImageFrame::from_bgra(
                                f.width,
                                f.height,
                                rgba_to_bgra(&f.rgba),
                                Duration::from_millis(u64::from(f.delay_ms)),
                            )
                            .ok()
                        })
                        .collect();
                    if !render_frames.is_empty() {
                        let render_img = Arc::new(RenderImage::from_frames(render_frames));
                        let _ = this.update(cx, |shell, cx| {
                            if shell
                                .primary_selected_item()
                                .is_some_and(|i| i.id == media_id)
                            {
                                shell.drop_preview_image(cx);
                                shell.preview_image = Some((media_id, render_img));
                                cx.notify();
                            } else {
                                cx.defer(move |cx| cx.drop_image(render_img, None));
                            }
                        });
                    }
                }
            }
        })
        .detach();
    }

    pub(crate) fn begin_preview_caption_edit(
        &mut self,
        record: MediaCaptionRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preview_caption_editing = Some((record.media_id, record.model_id, record.kind));
        self.preview_caption_lang = record.lang;
        self.preview_caption_input.update(cx, |s, cx| {
            s.set_value(record.text, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn cancel_preview_caption_edit(&mut self, cx: &mut Context<Self>) {
        self.preview_caption_editing = None;
        self.preview_caption_lang = None;
        cx.notify();
    }

    pub(crate) fn commit_preview_caption_edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((media_id, model_id, kind)) = self.preview_caption_editing.take() else {
            return;
        };
        let lang = self.preview_caption_lang.take();
        let text = self.preview_caption_input.read(cx).value().to_string();
        self.preview_caption_input
            .update(cx, |s, cx| s.set_value("", window, cx));

        let Some(item) = self
            .visible_items
            .iter()
            .find(|it| it.id == media_id)
            .cloned()
        else {
            cx.notify();
            return;
        };
        let Some(media_abs) = abs_path_for(&item, &self.snapshot.folder_roots) else {
            cx.notify();
            return;
        };

        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    save_item_caption_or_transcript(
                        &db_path,
                        &media_abs,
                        &MediaCaptionRecord {
                            media_id,
                            model_id,
                            kind,
                            text,
                            lang,
                            updated_at: String::new(),
                        },
                    )
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(caps) => {
                        if let Some((cur_id, insp)) = shell.preview_inspector.as_mut()
                            && *cur_id == media_id
                        {
                            insp.captions = caps;
                        }
                        shell.status_notice = Some(match kind {
                            CaptionKind::Caption => "Saved caption to .seiri.json".to_string(),
                            CaptionKind::Transcript => {
                                "Saved transcript to .seiri.json".to_string()
                            }
                        });
                    }
                    Err(err) => {
                        shell.status_notice = Some(format!("Failed saving sidecar: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn delete_preview_caption_entry(
        &mut self,
        media_id: i64,
        model_id: String,
        kind: CaptionKind,
        cx: &mut Context<Self>,
    ) {
        if self
            .preview_caption_editing
            .as_ref()
            .is_some_and(|(id, mid, k)| *id == media_id && *mid == model_id && *k == kind)
        {
            self.preview_caption_editing = None;
            self.preview_caption_lang = None;
        }
        let Some(item) = self
            .visible_items
            .iter()
            .find(|it| it.id == media_id)
            .cloned()
        else {
            return;
        };
        let Some(media_abs) = abs_path_for(&item, &self.snapshot.folder_roots) else {
            return;
        };
        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    delete_item_caption_or_transcript(
                        &db_path, &media_abs, media_id, &model_id, kind,
                    )
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(caps) => {
                        if let Some((cur_id, insp)) = shell.preview_inspector.as_mut()
                            && *cur_id == media_id
                        {
                            insp.captions = caps;
                        }
                        shell.status_notice = Some("Removed entry from .seiri.json".to_string());
                    }
                    Err(err) => {
                        shell.status_notice = Some(format!("Delete failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn is_ui_occluded(&self) -> bool {
        self.open_menu.is_some()
            || self.open_popover.is_some()
            || self.confirm_delete.is_some()
            || self.confirm_clear_tags.is_some()
            || self.shortcuts_open
    }

    pub(crate) fn ensure_video_poll(&mut self, cx: &mut Context<Self>) {
        if self.video_poll_active {
            return;
        }
        self.video_poll_active = true;
        cx.spawn(async move |this, cx| {
            #[derive(PartialEq, Eq)]
            struct VideoPollKey {
                playing: bool,
                converting: bool,
                pos_tenth: i64,
                dur_tenth: i64,
                error: Option<String>,
                active_path: Option<PathBuf>,
            }
            let mut last_state: Option<VideoPollKey> = None;
            let mut idle_reads = 0u8;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(60))
                    .await;
                let snap = video_host::snapshot();
                let cur_state = VideoPollKey {
                    playing: snap.playing,
                    converting: snap.converting,
                    pos_tenth: (snap.position * 10.0).round() as i64,
                    dur_tenth: (snap.duration * 10.0).round() as i64,
                    error: snap.error.clone(),
                    active_path: snap.active_path.clone(),
                };
                let changed = last_state.as_ref() != Some(&cur_state);
                if changed {
                    last_state = Some(cur_state);
                }
                let keep_going = if snap.playing || snap.converting {
                    idle_reads = 0;
                    true
                } else if snap.error.is_some() {
                    false
                } else {
                    idle_reads = idle_reads.saturating_add(1);
                    idle_reads < 3
                };
                let Ok(keep_going) = this.update(cx, |shell, cx| {
                    if changed {
                        cx.notify();
                    }
                    if !keep_going {
                        shell.video_poll_active = false;
                    }
                    keep_going
                }) else {
                    break;
                };
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn sync_video_overlay(&mut self, window: &Window, cx: &mut Context<Self>) {
        let occluded = self.is_ui_occluded();
        let owner = video_host::owner_hwnd(window).unwrap_or(0);
        if occluded || owner == 0 {
            video_host::hide_immediate();
            return;
        }

        if let Some(ref lb) = self.lightbox {
            let lb_item = self
                .visible_items
                .iter()
                .find(|i| i.id == lb.item_id)
                .unwrap_or(&lb.item);
            if lb_item.kind == MediaKind::Video
                && let Some(ref path) = lb.path
            {
                let geom = lb.video_bounds.get();
                if let Some((rect, clip)) = video_host::clipped_screen_rects(geom, window) {
                    let snap = video_host::snapshot();
                    if snap.active_path.as_ref() != Some(path) {
                        video_host::play_or_attach(owner, path, rect, clip);
                        self.ensure_video_poll(cx);
                    } else {
                        video_host::reposition(owner, rect, clip);
                    }
                } else if f32::from(geom.slot.size.width) >= 8.0 {
                    video_host::hide_immediate();
                }
                return;
            }
            video_host::hide_immediate();
            video_host::cancel_fallback();
            return;
        }

        if self.preview_open
            && self.current_tab().section.is_gallery()
            && self.current_tab().selected_ids.len() == 1
            && let Some(item) = self.primary_selected_item()
            && item.kind == MediaKind::Video
            && let Some(path) = abs_path_for(item, &self.snapshot.folder_roots)
        {
            let mut geom = self.preview_video_bounds.get();
            let cur_scroll_y = f32::from(self.preview_scroll.offset().y);
            geom.slot.origin.y += px(cur_scroll_y - self.preview_video_scroll_y.get());
            let sb = self.preview_scroll_bounds.get();
            if f32::from(sb.size.width) > 0.0 && f32::from(sb.size.height) > 0.0 {
                geom.mask = geom.mask.intersect(&sb);
            }
            if let Some((rect, clip)) = video_host::clipped_screen_rects(geom, window) {
                let snap = video_host::snapshot();
                if snap.active_path.as_ref() == Some(&path) {
                    video_host::reposition(owner, rect, clip);
                } else {
                    video_host::hide_immediate();
                    video_host::cancel_fallback();
                }
            } else if f32::from(geom.slot.size.width) >= 8.0 {
                video_host::hide_immediate();
            }
            return;
        }

        video_host::hide_immediate();
        video_host::cancel_fallback();
    }

    fn refresh_preview_tag_suggestions(&mut self, query: &str, cx: &mut Context<Self>) {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            self.preview_tag_suggestions.clear();
            cx.notify();
            return;
        }
        let (cat, prefix) = if let Some((cat_raw, body)) = trimmed.split_once(':') {
            let c = TagCategory::parse(&cat_raw.to_ascii_lowercase());
            (c, body.trim().to_string())
        } else {
            (None, trimmed.to_string())
        };
        if prefix.is_empty() {
            self.preview_tag_suggestions.clear();
            cx.notify();
            return;
        }
        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { suggest_query_tags(&db_path, &prefix, cat, 8) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                if let Ok(hits) = res {
                    shell.preview_tag_suggestions = hits;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn submit_manual_tag_input(
        &mut self,
        media_ids: Vec<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = self.preview_tag_input.read(cx).value().to_string();
        let trimmed = raw.trim();
        if trimmed.is_empty() || media_ids.is_empty() {
            return;
        }
        let (cat, name) = if let Some((cat_raw, body)) = trimmed.split_once(':') {
            if let Some(parsed) = TagCategory::parse(&cat_raw.to_ascii_lowercase()) {
                (parsed, body.trim().to_string())
            } else {
                (self.preview_tag_category, trimmed.to_string())
            }
        } else {
            (self.preview_tag_category, trimmed.to_string())
        };
        if name.is_empty() {
            return;
        }
        self.add_manual_tag_direct(media_ids, &name, cat, window, cx);
    }

    pub(crate) fn add_manual_tag_direct(
        &mut self,
        media_ids: Vec<i64>,
        name: &str,
        category: TagCategory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut sorted_ids = media_ids.clone();
        sorted_ids.sort_unstable();
        sorted_ids.dedup();
        if self.settings.gallery.inspector_edit_mode
            && let Some(draft) = self
                .preview_tag_draft
                .as_mut()
                .filter(|d| d.target_ids == sorted_ids)
        {
            let added = draft.add_tag(name, category);
            self.preview_tag_suggestions.clear();
            self.preview_tag_input
                .update(cx, |state, cx| state.set_value("", window, cx));
            if !added {
                self.status_notice = Some("Tag already present".to_string());
            }
            cx.notify();
            return;
        }

        let db_path = self.db_path.clone();
        let tag_name = name.to_string();
        let count = media_ids.len();
        self.preview_tag_suggestions.clear();
        self.preview_add_tag_open = false;
        self.preview_tag_input
            .update(cx, |state, cx| state.set_value("", window, cx));

        let write_sidecar = self.settings.tagger.write_sidecar;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    add_manual_tags(&db_path, &media_ids, &tag_name, category)?;
                    if write_sidecar {
                        let _ = sync_manual_edit_to_seiri_for_ids(
                            &db_path,
                            &media_ids,
                            &[(tag_name, category)],
                            &[],
                            None,
                        );
                    }
                    Ok::<(), String>(())
                })
                .await;
            let _ = this.update(cx, |shell, cx| match res {
                Ok(()) => {
                    shell.status_notice = Some(format!("Added manual tag across {count} item(s)"));
                    shell.reload_active_tab(cx);
                }
                Err(err) => {
                    shell.status_notice = Some(format!("Failed to add tag: {err}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn begin_inspector_tag_edit(
        &mut self,
        target_ids: Vec<i64>,
        current_rating: Option<Option<&str>>,
        tags: &[TagLink],
        cx: &mut Context<Self>,
    ) {
        self.preview_tag_draft = Some(preview_pane::InspectorTagDraft::new(
            target_ids,
            current_rating,
            tags,
        ));
        self.preview_add_tag_open = false;
        self.preview_tag_suggestions.clear();
        cx.notify();
    }

    pub(crate) fn cancel_inspector_tag_edit(&mut self, cx: &mut Context<Self>) {
        self.preview_tag_draft = None;
        self.preview_add_tag_open = false;
        self.preview_tag_suggestions.clear();
        cx.notify();
    }

    pub(crate) fn reset_inspector_tag_edit(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = self.preview_tag_draft.as_mut() {
            draft.reset();
        }
        self.preview_add_tag_open = false;
        self.preview_tag_suggestions.clear();
        cx.notify();
    }

    pub(crate) fn save_inspector_tag_edits(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.preview_tag_draft.take() else {
            return;
        };
        self.preview_add_tag_open = false;
        self.preview_tag_suggestions.clear();
        let diff = draft.diff();
        if diff.is_empty() {
            cx.notify();
            return;
        }
        let target_ids = draft.target_ids;
        let db_path = self.db_path.clone();
        let write_sidecar = self.settings.tagger.write_sidecar;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let rating_ref = diff.rating_change.as_ref().map(|r| r.as_deref());
                    apply_inspector_tag_edits(
                        &db_path,
                        &target_ids,
                        &diff.added,
                        &diff.removed,
                        rating_ref,
                        write_sidecar,
                    )
                })
                .await;
            let _ = this.update(cx, |shell, cx| match res {
                Ok(()) => {
                    shell.status_notice = Some("Saved tag changes".to_string());
                    shell.reload_active_tab(cx);
                }
                Err(err) => {
                    shell.status_notice = Some(format!("Failed to save tag changes: {err}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn submit_settings_preview_tag(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = self.settings_preview_tag_input.read(cx).value().to_string();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        let (cat, name) = if let Some((cat_raw, body)) = trimmed.split_once(':') {
            if let Some(parsed) = TagCategory::parse(&cat_raw.to_ascii_lowercase()) {
                (parsed, body.trim().to_string())
            } else {
                (self.settings_preview_tag_category, trimmed.to_string())
            }
        } else {
            (self.settings_preview_tag_category, trimmed.to_string())
        };
        if name.is_empty() {
            return;
        }
        if self.settings.gallery.inspector_edit_mode {
            if let Some(draft) = self.settings_preview_draft.as_mut() {
                draft.add_tag(&name, cat);
            }
        } else {
            let canon = seiri_core::normalize_tag_name(&name);
            if !canon.is_empty()
                && !self
                    .settings_preview_tags
                    .iter()
                    .any(|t| t.name.eq_ignore_ascii_case(&canon))
            {
                self.settings_preview_tags.push(TagLink {
                    name: canon,
                    category: cat,
                    source: TagSource::Manual,
                    model_id: None,
                    confidence: None,
                });
            }
        }
        self.settings_preview_tag_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
    }

    pub(crate) fn remove_manual_tag_from_input(
        &mut self,
        media_ids: Vec<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = self.preview_tag_input.read(cx).value().to_string();
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() || media_ids.is_empty() {
            return;
        }
        self.preview_tag_suggestions.clear();
        self.preview_tag_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        let db_path = self.db_path.clone();
        let write_sidecar = self.settings.tagger.write_sidecar;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let removed = batch_remove_manual_tags(&db_path, &media_ids, &trimmed)?;
                    if write_sidecar && removed > 0 {
                        let _ = sync_manual_edit_to_seiri_for_ids(
                            &db_path,
                            &media_ids,
                            &[],
                            &[trimmed],
                            None,
                        );
                    }
                    Ok::<usize, String>(removed)
                })
                .await;
            let _ = this.update(cx, |shell, cx| match res {
                Ok(n) => {
                    shell.status_notice = Some(format!("Removed manual tag from {n} item(s)"));
                    shell.reload_active_tab(cx);
                }
                Err(err) => {
                    shell.status_notice = Some(format!("Failed to remove tag: {err}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn batch_remove_common_tag(
        &mut self,
        media_ids: Vec<i64>,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let db_path = self.db_path.clone();
        let write_sidecar = self.settings.tagger.write_sidecar;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let removed = batch_remove_all_tags(&db_path, &media_ids, &name)?;
                    if write_sidecar && removed > 0 {
                        let _ = sync_manual_edit_to_seiri_for_ids(
                            &db_path,
                            &media_ids,
                            &[],
                            &[name],
                            None,
                        );
                    }
                    Ok::<usize, String>(removed)
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                if let Err(err) = res {
                    shell.status_notice = Some(format!("Failed to remove tag: {err}"));
                    cx.notify();
                } else {
                    shell.reload_active_tab(cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn remove_single_tag(
        &mut self,
        media_id: i64,
        name: String,
        source: Option<TagSource>,
        cx: &mut Context<Self>,
    ) {
        let db_path = self.db_path.clone();
        let write_sidecar = self.settings.tagger.write_sidecar;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let removed = remove_item_tag(&db_path, media_id, &name, source)?;
                    if write_sidecar && removed {
                        let _ = sync_manual_edit_to_seiri_for_ids(
                            &db_path,
                            &[media_id],
                            &[],
                            &[name],
                            None,
                        );
                    }
                    Ok::<bool, String>(removed)
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                if let Err(err) = res {
                    shell.status_notice = Some(format!("Failed to remove tag: {err}"));
                    cx.notify();
                } else {
                    shell.reload_active_tab(cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn apply_rating_edit(
        &mut self,
        media_ids: Vec<i64>,
        rating: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let db_path = self.db_path.clone();
        let write_sidecar = self.settings.tagger.write_sidecar;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    set_items_rating(&db_path, &media_ids, rating.as_deref())?;
                    if write_sidecar {
                        let _ = sync_manual_edit_to_seiri_for_ids(
                            &db_path,
                            &media_ids,
                            &[],
                            &[],
                            Some(rating.as_deref()),
                        );
                    }
                    Ok::<(), String>(())
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                if let Err(err) = res {
                    shell.status_notice = Some(format!("Rating update failed: {err}"));
                    cx.notify();
                } else {
                    shell.reload_active_tab(cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn open_lightbox_for(
        &mut self,
        item_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let in_visible = self.visible_items.iter().find(|i| i.id == item_id).cloned();
        let Some(item) = in_visible
            .clone()
            .or_else(|| self.similar_seed_items.get(&item_id).cloned())
        else {
            return;
        };
        let mut prev_stage_bounds = None;
        let mut prev_drawer_open = None;
        if let Some(old_lb) = self.lightbox.take() {
            prev_stage_bounds = Some(old_lb.stage_bounds.get());
            prev_drawer_open = Some(old_lb.drawer_open);
            if let Some(old_img) = old_lb.image {
                cx.defer(move |cx| cx.drop_image(old_img, None));
            }
        }
        let abs = abs_path_for(&item, &self.snapshot.folder_roots);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let had_known_dims =
            item.width.is_some_and(|w| w > 0) && item.height.is_some_and(|h| h > 0);
        self.lightbox = Some(LightboxState::new(
            &item,
            abs.clone(),
            focus,
            prev_stage_bounds,
            prev_drawer_open,
        ));
        if in_visible.is_some() {
            self.select_item(item_id, false, false, cx);
        }

        if item.kind != MediaKind::Video
            && let Some(path) = abs
        {
            cx.spawn(async move |this, cx| {
                let decoded = cx
                    .background_spawn(async move { decode_preview_frames(&path, 2560) })
                    .await;
                if let Ok(frames) = decoded {
                    let render_frames: Vec<ImageFrame> = frames
                        .into_iter()
                        .filter_map(|f| {
                            ImageFrame::from_bgra(
                                f.width,
                                f.height,
                                rgba_to_bgra(&f.rgba),
                                Duration::from_millis(u64::from(f.delay_ms)),
                            )
                            .ok()
                        })
                        .collect();
                    if !render_frames.is_empty() {
                        let first_size = render_frames[0].size();
                        let render_img = Arc::new(RenderImage::from_frames(render_frames));
                        let _ = this.update(cx, |shell, cx| {
                            if let Some(ref mut lb) = shell.lightbox
                                && lb.item_id == item_id
                            {
                                if let Some(old) = lb.image.replace(render_img) {
                                    cx.defer(move |cx| cx.drop_image(old, None));
                                }
                                let old_dims = lb.dims;
                                let new_dims =
                                    (first_size.width.0 as f32, first_size.height.0 as f32);
                                let old_aspect = old_dims.0 / old_dims.1.max(1.0);
                                let new_aspect = new_dims.0 / new_dims.1.max(1.0);
                                let aspect_changed = (old_aspect - new_aspect).abs() > 0.02;
                                lb.dims = new_dims;
                                if lb.zoom_initialized && had_known_dims && !aspect_changed {
                                    // Preserve the rendered pixel box size when swapping to the
                                    // decoded (possibly 2560-capped) texture so there is no flash.
                                    let scale_keep = (old_dims.0 / new_dims.0.max(1.0)).max(0.01);
                                    lb.zoom *= scale_keep;
                                    lb.recompute_fit();
                                } else {
                                    lb.zoom_initialized = false;
                                    lb.recompute_fit();
                                }
                                cx.notify();
                            } else {
                                cx.defer(move |cx| cx.drop_image(render_img, None));
                            }
                        });
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    pub(crate) fn step_lightbox(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(current_id) = self.lightbox.as_ref().map(|lb| lb.item_id) else {
            return;
        };
        if self.visible_items.is_empty() {
            return;
        }
        let len = self.visible_items.len() as isize;
        let next_ix = match self.visible_items.iter().position(|i| i.id == current_id) {
            Some(cur_ix) => ((cur_ix as isize + delta).rem_euclid(len)) as usize,
            None => {
                if delta >= 0 {
                    0
                } else {
                    (len - 1) as usize
                }
            }
        };
        let next_id = self.visible_items[next_ix].id;
        self.open_lightbox_for(next_id, window, cx);
    }

    pub(crate) fn close_lightbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(old_lb) = self.lightbox.take()
            && let Some(old_img) = old_lb.image
        {
            cx.defer(move |cx| cx.drop_image(old_img, None));
        }
        video_host::hide_immediate();
        self.gallery_focus.focus(window, cx);
        cx.notify();
    }

    fn select_item(&mut self, id: i64, ctrl: bool, shift: bool, cx: &mut Context<Self>) {
        self.ensure_gallery_layout();
        let range = if shift && let Some(anchor) = self.current_tab().anchor_id {
            Some(self.cached_layout.range_selection(anchor, id))
        } else {
            None
        };
        let tab = self.current_tab_mut();
        if let Some(items) = range {
            if !ctrl {
                tab.selected_ids.clear();
            }
            for item_id in items {
                tab.selected_ids.insert(item_id);
            }
        } else if ctrl {
            if !tab.selected_ids.remove(&id) {
                tab.selected_ids.insert(id);
            }
            tab.anchor_id = Some(id);
        } else {
            tab.selected_ids.clear();
            tab.selected_ids.insert(id);
            tab.anchor_id = Some(id);
        }
        self.refresh_preview_sidecar(cx);
        cx.notify();
    }

    fn open_item_context_menu(
        &mut self,
        item: &MediaItem,
        pos: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if !self.current_tab().selected_ids.contains(&item.id) {
            self.current_tab_mut().selected_ids.clear();
            self.current_tab_mut().selected_ids.insert(item.id);
            self.current_tab_mut().anchor_id = Some(item.id);
            self.refresh_preview_sidecar(cx);
        }
        let pairs = self.selected_items_with_paths();
        if pairs.is_empty() {
            return;
        }
        let single_path = (pairs.len() == 1).then(|| pairs[0].1.clone());
        let single_id = (pairs.len() == 1).then_some(pairs[0].0);
        let is_fav = item.is_favorite;
        let entity = cx.entity().downgrade();
        let all_paths: Vec<PathBuf> = pairs.iter().map(|(_, p)| p.clone()).collect();

        let mut items = Vec::new();
        if let Some(path) = single_path.clone() {
            let e1 = entity.clone();
            let p1 = path.clone();
            items.push(
                MenuItem::action("Open", Some(IconName::ExternalLink), move |_, cx| {
                    let _ = e1.update(cx, |shell, cx| shell.run_open_path(p1.clone(), cx));
                })
                .hint("Enter"),
            );
            let e2 = entity.clone();
            let p2 = path;
            items.push(MenuItem::action(
                "Reveal in Explorer",
                Some(IconName::FolderOpen),
                move |_, cx| {
                    let _ = e2.update(cx, |shell, cx| shell.run_reveal_path(p2.clone(), cx));
                },
            ));
        }

        let e_copy = entity.clone();
        let paths_copy = all_paths;
        items.push(
            MenuItem::action(
                if pairs.len() > 1 {
                    format!("Copy {} Files", pairs.len())
                } else {
                    "Copy File".to_string()
                },
                Some(IconName::Copy),
                move |_, cx| {
                    let _ =
                        e_copy.update(cx, |shell, cx| shell.run_copy_paths(paths_copy.clone(), cx));
                },
            )
            .hint("Ctrl+C"),
        );

        items.push(MenuItem::Separator);

        if let Some(id) = single_id {
            let e_fav = entity.clone();
            items.push(MenuItem::action(
                if is_fav {
                    "Remove from Favorites"
                } else {
                    "Add to Favorites"
                },
                Some(IconName::Heart),
                move |_, cx| {
                    let _ = e_fav.update(cx, |shell, cx| shell.toggle_favorite(id, !is_fav, cx));
                },
            ));
            let e_sim = entity.clone();
            let item_for_sim = item.clone();
            items.push(MenuItem::action(
                "Find Similar (CLIP)",
                Some(IconName::Sparkles),
                move |_, cx| {
                    let _ = e_sim.update(cx, |shell, cx| {
                        shell.trigger_find_similar(&item_for_sim, cx);
                    });
                },
            ));
        }

        if let Some(path) = single_path {
            let e_copy = entity.clone();
            let p_copy = path.clone();
            items.push(MenuItem::action(
                "Copy JSON",
                Some(IconName::ClipboardCopy),
                move |_, cx| {
                    let _ = e_copy.update(cx, |shell, cx| {
                        shell.run_copy_json_sidecar(p_copy.clone(), cx);
                    });
                },
            ));
            let e_open = entity.clone();
            items.push(MenuItem::action(
                "Open JSON",
                Some(IconName::FileCode),
                move |_, cx| {
                    let _ = e_open.update(cx, |shell, cx| {
                        shell.run_open_json_sidecar(path.clone(), cx);
                    });
                },
            ));
        }

        let e_clear = entity.clone();
        let clear_items = pairs.clone();
        items.push(
            MenuItem::action(
                format!("Clear tags ({})", clear_items.len()),
                Some(IconName::Eraser),
                move |_, cx| {
                    let _ = e_clear.update(cx, |shell, cx| {
                        shell.confirm_clear_tags = Some(ConfirmClearTags {
                            items: clear_items.clone(),
                        });
                        cx.notify();
                    });
                },
            )
            .danger(),
        );

        let e_tag = entity.clone();
        let tag_ids: Vec<i64> = pairs.iter().map(|(id, _)| *id).collect();
        items.push(MenuItem::action(
            format!("AI Tag Selected ({})", tag_ids.len()),
            Some(IconName::Sparkles),
            move |_, cx| {
                let _ = e_tag.update(cx, |shell, cx| {
                    shell.start_tag_selection(tag_ids.clone(), cx);
                });
            },
        ));

        items.push(MenuItem::Separator);

        let e_recycle = entity.clone();
        let pairs_recycle = pairs.clone();
        items.push(
            MenuItem::action(
                "Move to Recycle Bin",
                Some(IconName::Trash),
                move |_, cx| {
                    let _ = e_recycle.update(cx, |shell, cx| {
                        shell.run_delete(pairs_recycle.clone(), DeleteMode::Recycle, None, cx);
                    });
                },
            )
            .hint("Del"),
        );

        let e_perm = entity;
        items.push(
            MenuItem::action(
                "Delete Permanently…",
                Some(IconName::TrashOff),
                move |_, cx| {
                    let _ = e_perm.update(cx, |shell, cx| {
                        shell.confirm_delete = Some(ConfirmPermanentDelete {
                            items: pairs.clone(),
                        });
                        cx.notify();
                    });
                },
            )
            .hint("Shift+Del")
            .danger(),
        );

        self.open_menu = Some(OpenMenu::new(pos, items).with_width(px(240.)));
        cx.notify();
    }

    pub(crate) fn run_open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { open_media_file(&path) })
                .await;
            if let Err(err) = res {
                let _ = this.update(cx, |shell, cx| {
                    shell.status_notice = Some(format!("Open failed: {err}"));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn run_reveal_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { reveal_media_file(&path) })
                .await;
            if let Err(err) = res {
                let _ = this.update(cx, |shell, cx| {
                    shell.status_notice = Some(format!("Reveal failed: {err}"));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn run_copy_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let count = paths.len();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { copy_media_paths(&paths) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                shell.status_notice = Some(match res {
                    Ok(true) => "Copied image to clipboard".to_string(),
                    Ok(false) => format!("Copied {count} file(s) to clipboard"),
                    Err(err) => format!("Clipboard failed: {err}"),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn run_copy_path_text(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let count = paths.len();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { copy_paths_as_text(&paths) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                shell.status_notice = Some(match res {
                    Ok(()) => format!("Copied {count} file path(s) to clipboard"),
                    Err(err) => format!("Clipboard failed: {err}"),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn toggle_favorite(&mut self, id: i64, favorite: bool, cx: &mut Context<Self>) {
        self.batch_set_favorite(vec![id], favorite, cx);
    }

    pub(crate) fn batch_set_favorite(
        &mut self,
        ids: Vec<i64>,
        favorite: bool,
        cx: &mut Context<Self>,
    ) {
        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    for id in ids {
                        set_media_favorite(&db_path, id, favorite)?;
                    }
                    Ok::<(), String>(())
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                if let Err(err) = res {
                    shell.status_notice = Some(format!("Favorite update failed: {err}"));
                    cx.notify();
                } else {
                    shell.reload_active_tab(cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn run_copy_json_sidecar(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { read_media_seiri_json(&path) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok((_, Some(text))) => {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                        shell.status_notice = Some("Copied .seiri.json to clipboard".to_string());
                    }
                    Ok((sidecar, None)) => {
                        shell.status_notice = Some(format!(
                            "No JSON sidecar yet: {}",
                            seiri_core::display_path(&sidecar)
                        ));
                    }
                    Err(err) => {
                        shell.status_notice = Some(format!("Copy JSON failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn run_open_json_sidecar(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let json_path = seiri_media::seiri_sidecar_path_for(&path);
        if !json_path.is_file() {
            self.status_notice = Some(format!(
                "No JSON sidecar yet: {}",
                seiri_core::display_path(&json_path)
            ));
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { open_media_file(&json_path) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                if let Err(err) = res {
                    shell.status_notice = Some(format!("Open JSON failed: {err}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn run_clear_tags(&mut self, items: Vec<(i64, PathBuf)>, cx: &mut Context<Self>) {
        let db_path = self.db_path.clone();
        self.preview_tag_draft = None;
        self.preview_add_tag_open = false;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { clear_media_tags_and_seiri(&db_path, &items) })
                .await;
            let _ = this.update(cx, |shell, cx| match res {
                Ok(n) => {
                    shell.status_notice = Some(format!("Cleared tags for {n} item(s)"));
                    shell.reload_active_tab(cx);
                }
                Err(err) => {
                    shell.status_notice = Some(format!("Clear tags failed: {err}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn run_delete(
        &mut self,
        items: Vec<(i64, PathBuf)>,
        mode: DeleteMode,
        confirm: Option<ConfirmedPermanent>,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() {
            return;
        }
        let paths: Vec<PathBuf> = items.iter().map(|(_, p)| p.clone()).collect();
        video_host::release_paths(&paths);
        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(
                    async move { delete_media_items(&db_path, &items, mode, confirm) },
                )
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(report) => {
                        shell.status_notice = Some(if report.recycled > 0 {
                            format!("Moved {} file(s) to Recycle Bin", report.recycled)
                        } else {
                            format!("Permanently deleted {} file(s)", report.deleted)
                        });
                        shell.current_tab_mut().selected_ids.clear();
                        shell.current_tab_mut().anchor_id = None;
                    }
                    Err(err) => {
                        shell.status_notice = Some(format!("Delete failed: {err}"));
                    }
                }
                shell.reload_active_tab(cx);
            });
        })
        .detach();
    }

    fn toggle_toolbar_popover(&mut self, which: ToolbarPopover, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.search_popup_open = false;
        self.open_popover = if self.open_popover == Some(which) {
            None
        } else {
            Some(which)
        };
        cx.notify();
    }

    fn render_toolbar_popover(&self, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let which = self.open_popover?;
        let vp = self.viewport.get();
        let vp_w = f32::from(vp.size.width).max(360.0);
        let vp_h = f32::from(vp.size.height).max(320.0);
        let (btn_bounds, card_w, est_h) = match which {
            ToolbarPopover::Sort => (self.sort_btn_bounds.get(), 308.0_f32, 340.0_f32),
            ToolbarPopover::Filter => (self.filter_btn_bounds.get(), 348.0_f32, 390.0_f32),
        };
        let anchor_right = f32::from(btn_bounds.right());
        let left = (anchor_right - card_w).clamp(10.0, (vp_w - card_w - 10.0).max(10.0));
        let top =
            (f32::from(btn_bounds.bottom()) + 6.0).clamp(10.0, (vp_h - est_h - 10.0).max(10.0));

        let tab = self.current_tab();
        let card: gpui::Div = match which {
            ToolbarPopover::Sort => {
                let cur_key = tab.sort_key;
                let cur_dir = tab.sort_dir;
                let cur_group = tab.group_by;

                let mut sort_grid = h_flex().flex_wrap().gap(px(4.));
                for (ix, &key) in SortKey::ALL.iter().enumerate() {
                    let active = key == cur_key;
                    sort_grid = sort_grid.child(
                        h_flex()
                            .id(("pop-sort-key", ix))
                            .w(px(136.))
                            .h(px(28.))
                            .px(px(8.))
                            .gap(px(6.))
                            .items_center()
                            .rounded(radius::SMALL)
                            .border(BORDER)
                            .border_color(if active {
                                p.selection_border
                            } else {
                                gpui::transparent_black()
                            })
                            .bg(if active { p.selection } else { p.hover })
                            .text_xs()
                            .text_color(if active { p.accent } else { p.text })
                            .cursor_pointer()
                            .hover(|s| s.bg(if active { p.selection } else { p.pressed }))
                            .child(
                                div()
                                    .w(px(12.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(active, |d| {
                                        d.child(
                                            Icon::new(IconName::Check)
                                                .size(icon::XS)
                                                .text_color(p.accent),
                                        )
                                    }),
                            )
                            .child(div().truncate().child(key.label()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let tab = this.current_tab_mut();
                                if key == SortKey::Random {
                                    tab.random_seed = tab
                                        .random_seed
                                        .wrapping_mul(6_364_136_223_846_793_005)
                                        .wrapping_add(1);
                                }
                                tab.sort_key = key;
                                this.settings.gallery.sort_key = key;
                                this.persist_settings();
                                this.reload_active_tab(cx);
                            })),
                    );
                }

                let dir_seg = h_flex()
                    .p(px(2.))
                    .gap(px(2.))
                    .rounded(radius::SMALL)
                    .bg(p.hover)
                    .children([SortDir::Desc, SortDir::Asc].into_iter().enumerate().map(
                        |(ix, dir)| {
                            let active = dir == cur_dir;
                            h_flex()
                                .id(("pop-sort-dir", ix))
                                .h(px(22.))
                                .px(px(8.))
                                .gap(px(3.))
                                .items_center()
                                .rounded(px(4.))
                                .when(active, |d| d.bg(p.accent).text_color(p.accent_text))
                                .when(!active, |d| {
                                    d.text_color(p.text_secondary)
                                        .hover(|s| s.bg(p.pressed).text_color(p.text))
                                })
                                .text_xs()
                                .cursor_pointer()
                                .child(format!("{} {}", dir.label(), dir.arrow()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.current_tab_mut().sort_dir = dir;
                                    this.settings.gallery.sort_dir = dir;
                                    this.persist_settings();
                                    this.reload_active_tab(cx);
                                }))
                        },
                    ));

                let mut group_grid = h_flex().flex_wrap().gap(px(4.));
                for (ix, &mode) in GroupMode::ALL.iter().enumerate() {
                    let active = mode == cur_group;
                    group_grid = group_grid.child(
                        h_flex()
                            .id(("pop-group-mode", ix))
                            .w(px(136.))
                            .h(px(28.))
                            .px(px(8.))
                            .gap(px(6.))
                            .items_center()
                            .rounded(radius::SMALL)
                            .border(BORDER)
                            .border_color(if active {
                                p.selection_border
                            } else {
                                gpui::transparent_black()
                            })
                            .bg(if active { p.selection } else { p.hover })
                            .text_xs()
                            .text_color(if active { p.accent } else { p.text })
                            .cursor_pointer()
                            .hover(|s| s.bg(if active { p.selection } else { p.pressed }))
                            .child(
                                div()
                                    .w(px(12.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(active, |d| {
                                        d.child(
                                            Icon::new(IconName::Check)
                                                .size(icon::XS)
                                                .text_color(p.accent),
                                        )
                                    }),
                            )
                            .child(div().truncate().child(mode.label()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.current_tab_mut().group_by = mode;
                                this.settings.gallery.group_by = mode;
                                this.collapsed_groups.clear();
                                this.persist_settings();
                                this.reload_active_tab(cx);
                            })),
                    );
                }

                v_flex()
                    .w(px(card_w))
                    .p(px(14.))
                    .gap(px(10.))
                    .rounded(radius::MEDIUM)
                    .bg(p.card_bg)
                    .border(BORDER)
                    .border_color(p.border)
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(p.text_secondary)
                                    .child("Sort by"),
                            )
                            .child(dir_seg),
                    )
                    .child(sort_grid)
                    .child(div().h(px(1.)).bg(p.divider))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(p.text_secondary)
                            .child("Group by"),
                    )
                    .child(group_grid)
            }
            ToolbarPopover::Filter => {
                let layout_tile = |id: &'static str,
                                   icon_name: IconName,
                                   label: &'static str,
                                   mode: GalleryLayoutMode| {
                    let active = tab.layout == mode;
                    v_flex()
                        .id(id)
                        .flex_1()
                        .h(px(62.))
                        .gap(px(4.))
                        .items_center()
                        .justify_center()
                        .rounded(radius::MEDIUM)
                        .text_xs()
                        .cursor_pointer()
                        .when(active, |d| d.bg(p.accent).text_color(p.accent_text))
                        .when(!active, |d| {
                            d.bg(p.hover).text_color(p.text).hover(|s| s.bg(p.pressed))
                        })
                        .child(Icon::new(icon_name).size(icon::LG))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_layout_mode(mode.clone(), cx);
                        }))
                };

                let thumb_px = self.settings.gallery.thumbnail_px;
                let thumb_ratio = ((thumb_px.clamp(100, 360) - 100) as f32) / 260.0;
                let slider_bounds = self.slider_bounds.clone();
                let slider_bounds_paint = self.slider_bounds.clone();

                let slider = div()
                    .id("pop-thumb-slider")
                    .relative()
                    .w_full()
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.slider_dragging = true;
                            let b = slider_bounds.get();
                            if f32::from(b.size.width) > 1.0 {
                                let t = ((f32::from(ev.position.x - b.left()))
                                    / f32::from(b.size.width))
                                .clamp(0.0, 1.0);
                                let next = (100.0 + t * 260.0).round() as u32;
                                this.set_thumbnail_px(next, true, cx);
                            }
                        }),
                    )
                    .child(
                        div()
                            .mx(px(8.))
                            .w_full()
                            .h(px(4.))
                            .rounded_full()
                            .bg(p.pressed)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(thumb_ratio))
                                    .rounded_full()
                                    .bg(p.accent),
                            ),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .right(px(16.))
                            .top(px(4.))
                            .h(px(16.))
                            .child(
                                div()
                                    .absolute()
                                    .left(gpui::relative(thumb_ratio))
                                    .size(px(16.))
                                    .rounded_full()
                                    .bg(p.card_bg)
                                    .border(BORDER)
                                    .border_color(p.border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(div().size(px(8.)).rounded_full().bg(p.accent)),
                            ),
                    )
                    .child(
                        canvas(move |b, _, _| slider_bounds_paint.set(b), |_, _, _, _| {})
                            .absolute()
                            .inset_0(),
                    );

                let filters = tab.filters;
                let any_filter = filters.is_active();

                let tagged_row =
                    h_flex()
                        .gap(px(4.))
                        .children(TaggedFilter::ALL.iter().enumerate().map(|(ix, &mode)| {
                            let active = filters.tagged == mode;
                            h_flex()
                                .id(("pop-tagged", ix))
                                .flex_1()
                                .h(px(26.))
                                .justify_center()
                                .items_center()
                                .rounded(radius::SMALL)
                                .border(BORDER)
                                .border_color(if active {
                                    p.selection_border
                                } else {
                                    gpui::transparent_black()
                                })
                                .bg(if active { p.selection } else { p.hover })
                                .text_xs()
                                .text_color(if active { p.accent } else { p.text })
                                .cursor_pointer()
                                .hover(|s| s.bg(if active { p.selection } else { p.pressed }))
                                .child(mode.label())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.current_tab_mut().filters.tagged = mode;
                                    this.reload_active_tab(cx);
                                }))
                        }));

                let rating_row =
                    h_flex()
                        .gap(px(4.))
                        .children(RatingFilter::ALL.iter().enumerate().map(|(ix, &rating)| {
                            let active = filters.rating == rating;
                            let tip = if rating == RatingFilter::All {
                                "All ratings"
                            } else {
                                rating.label()
                            };
                            h_flex()
                                .id(("pop-rating", ix))
                                .flex_1()
                                .h(px(26.))
                                .justify_center()
                                .items_center()
                                .rounded(radius::SMALL)
                                .border(BORDER)
                                .border_color(if active {
                                    p.selection_border
                                } else {
                                    gpui::transparent_black()
                                })
                                .bg(if active { p.selection } else { p.hover })
                                .text_xs()
                                .text_color(if active { p.accent } else { p.text })
                                .cursor_pointer()
                                .hover(|s| s.bg(if active { p.selection } else { p.pressed }))
                                .tooltip(move |_, cx| seiri_ui::tooltip::label(tip, cx))
                                .child(rating.short_label())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.current_tab_mut().filters.rating = rating;
                                    this.reload_active_tab(cx);
                                }))
                        }));

                let type_row =
                    h_flex()
                        .gap(px(4.))
                        .children(FileTypeFilter::ALL.iter().enumerate().map(|(ix, &kind)| {
                            let active = filters.file_type == kind;
                            h_flex()
                                .id(("pop-ftype", ix))
                                .flex_1()
                                .h(px(26.))
                                .justify_center()
                                .items_center()
                                .rounded(radius::SMALL)
                                .border(BORDER)
                                .border_color(if active {
                                    p.selection_border
                                } else {
                                    gpui::transparent_black()
                                })
                                .bg(if active { p.selection } else { p.hover })
                                .text_xs()
                                .text_color(if active { p.accent } else { p.text })
                                .cursor_pointer()
                                .hover(|s| s.bg(if active { p.selection } else { p.pressed }))
                                .child(kind.label())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.current_tab_mut().filters.file_type = kind;
                                    this.reload_active_tab(cx);
                                }))
                        }));

                v_flex()
                    .w(px(card_w))
                    .p(px(14.))
                    .gap(px(10.))
                    .rounded(radius::MEDIUM)
                    .bg(p.card_bg)
                    .border(BORDER)
                    .border_color(p.border)
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(p.text_secondary)
                            .child("Layout"),
                    )
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(layout_tile(
                                "pop-layout-grid",
                                IconName::Grid2x2,
                                "Grid",
                                GalleryLayoutMode::Grid,
                            ))
                            .child(layout_tile(
                                "pop-layout-river",
                                IconName::Rows3,
                                "River",
                                GalleryLayoutMode::River,
                            ))
                            .child(layout_tile(
                                "pop-layout-masonry",
                                IconName::Columns3,
                                "Masonry",
                                GalleryLayoutMode::Masonry,
                            )),
                    )
                    .child(div().h(px(1.)).bg(p.divider))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(p.text_secondary)
                                    .child("Thumbnail Size"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.text_tertiary)
                                    .child(format!("{thumb_px}px")),
                            ),
                    )
                    .child(slider)
                    .child(div().h(px(1.)).bg(p.divider))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(p.text_secondary)
                                    .child("Filters"),
                            )
                            .when(any_filter, |d| {
                                d.child(
                                    div()
                                        .id("pop-filter-reset")
                                        .text_xs()
                                        .text_color(p.accent)
                                        .cursor_pointer()
                                        .hover(|s| s.underline())
                                        .child("Reset")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.current_tab_mut().filters =
                                                QuickFilters::default();
                                            this.reload_active_tab(cx);
                                        })),
                                )
                            }),
                    )
                    .child(
                        v_flex()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.text_tertiary)
                                    .child("Tagged status"),
                            )
                            .child(tagged_row),
                    )
                    .child(
                        v_flex()
                            .gap(px(4.))
                            .child(div().text_xs().text_color(p.text_tertiary).child("Rating"))
                            .child(rating_row),
                    )
                    .child(
                        v_flex()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.text_tertiary)
                                    .child("File type"),
                            )
                            .child(type_row),
                    )
            }
        };

        Some(
            div()
                .id("toolbar-popover-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_popover = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_popover = None;
                        cx.notify();
                    }),
                )
                .child(div().absolute().left(px(left)).top(px(top)).child(card))
                .into_any_element(),
        )
    }

    fn render_titlebar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let collapsed = self.sidebar_collapsed;
        let sidebar_btn = h_flex()
            .id("titlebar-sidebar-toggle")
            .role(Role::Button)
            .aria_label("Toggle sidebar")
            .size(px(28.))
            .items_center()
            .justify_center()
            .rounded(radius::SMALL)
            .text_color(p.text_secondary)
            .cursor_pointer()
            .hover(|s| s.bg(p.hover).text_color(p.text))
            .active(|s| s.bg(p.pressed))
            .tooltip(|_, cx| seiri_ui::tooltip::label("Toggle sidebar (Ctrl+B)", cx))
            .child(
                Icon::new(if collapsed {
                    IconName::PanelLeftOpen
                } else {
                    IconName::PanelLeftClose
                })
                .size(icon::MD),
            )
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                this.sidebar_collapsed = !this.sidebar_collapsed;
                cx.notify();
            }));

        let tab_count = self.tabs.len();
        let active_idx = self.active_tab;
        let tabs_row = h_flex()
            .id("titlebar-tabs")
            .role(Role::TabList)
            .h_full()
            .items_center()
            .gap(px(4.))
            .pl(if collapsed { px(16.) } else { px(6.) })
            .min_w_0()
            .flex_shrink(1.)
            .occlude()
            .children(self.tabs.iter().enumerate().map(|(idx, tab)| {
                let is_active = idx == active_idx;
                let title: SharedString = tab.section.title().into();
                let tab_icon = match &tab.section {
                    NavSection::AllMedia => IconName::Images,
                    NavSection::Favorites => IconName::Heart,
                    NavSection::Folder(_) | NavSection::Subfolder { .. } => IconName::Folder,
                    NavSection::Tags => IconName::Tag,
                    NavSection::Tagging => IconName::Sparkles,
                    NavSection::Organize => IconName::Layers,
                    NavSection::Settings => IconName::Settings,
                };
                h_flex()
                    .id(("shell-tab", tab.id))
                    .role(Role::Tab)
                    .aria_selected(is_active)
                    .h(px(28.))
                    .min_w(px(108.))
                    .max_w(px(200.))
                    .pl(px(10.))
                    .pr(px(6.))
                    .items_center()
                    .gap(px(7.))
                    .rounded(radius::MEDIUM)
                    .text_sm()
                    .cursor_pointer()
                    .when(is_active, |d| {
                        d.bg(p.tab_active)
                            .text_color(p.text)
                            .border(BORDER)
                            .border_color(p.border)
                    })
                    .when(!is_active, |d| {
                        let hover_bg = p.hover;
                        d.text_color(p.text_secondary)
                            .hover(move |s| s.bg(hover_bg))
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_tab(idx, window, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_tab(idx, window, cx);
                        }),
                    )
                    .child(Icon::new(tab_icon).size(icon::SM).text_color(if is_active {
                        p.accent
                    } else {
                        p.text_secondary
                    }))
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .when(tab_count > 1, |d| {
                        let hover_bg = p.pressed;
                        d.child(
                            h_flex()
                                .id(("tab-close", tab.id))
                                .role(Role::Button)
                                .aria_label("Close tab")
                                .size(px(18.))
                                .justify_center()
                                .rounded(radius::SMALL)
                                .text_color(p.text_tertiary)
                                .hover(move |s| s.bg(hover_bg).text_color(p.text))
                                .tooltip(|_, cx| seiri_ui::tooltip::label("Close tab (Ctrl+W)", cx))
                                .child(Icon::new(IconName::X).size(icon::XS))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close_tab(idx, window, cx);
                                })),
                        )
                    })
            }));

        let new_tab_btn = h_flex()
            .id("new-tab-btn")
            .role(Role::Button)
            .aria_label("New tab")
            .size(px(28.))
            .ml(px(2.))
            .items_center()
            .justify_center()
            .rounded(radius::SMALL)
            .text_color(p.text_secondary)
            .cursor_pointer()
            .hover(|s| s.bg(p.hover).text_color(p.text))
            .tooltip(|_, cx| seiri_ui::tooltip::label("New tab (Ctrl+T)", cx))
            .child(Icon::new(IconName::Plus).size(icon::SM))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_new_tab(NavSection::AllMedia, window, cx);
            }));

        p.title_bar(
            seiri_ui::tokens::caption::HEIGHT,
            h_flex()
                .size_full()
                .min_w_0()
                .items_center()
                .gap(px(4.))
                .child(sidebar_btn)
                .child(tabs_row)
                .child(new_tab_btn)
                .into_any_element(),
        )
    }

    fn sidebar_nav_row(
        &self,
        id: impl Into<gpui::ElementId>,
        icon_name: IconName,
        label: impl Into<SharedString>,
        count: Option<usize>,
        target: NavSection,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *cx.global::<Palette>();
        let active = self.current_tab().section == target;
        let collapsed = self.sidebar_collapsed;
        let label_s: SharedString = label.into();
        let hover_bg = p.hover;
        let pressed_bg = p.pressed;
        h_flex()
            .id(id)
            .role(Role::Button)
            .aria_label(label_s.clone())
            .relative()
            .h(px(34.))
            .px(if collapsed { px(0.) } else { px(10.) })
            .gap(px(10.))
            .when(collapsed, |d| d.justify_center())
            .rounded(radius::SMALL)
            .cursor_pointer()
            .text_sm()
            .text_color(if active { p.text } else { p.text_secondary })
            .when(active, |d| d.bg(p.selection))
            .hover(move |s| s.bg(if active { p.selection } else { hover_bg }))
            .active(move |s| s.bg(pressed_bg))
            .when(active, |d| d.child(p.selection_pill()))
            .child(Icon::new(icon_name).size(icon::MD).text_color(if active {
                p.accent
            } else {
                p.text_secondary
            }))
            .when(!collapsed, |d| {
                d.child(div().flex_1().min_w_0().truncate().child(label_s))
                    .when_some(count, |d, n| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(p.text_tertiary)
                                .child(n.to_string()),
                        )
                    })
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.navigate_section(target.clone(), window, cx);
            }))
            .into_any_element()
    }

    fn render_sidebar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let collapsed = self.sidebar_collapsed;
        let width = if collapsed { px(52.) } else { px(224.) };
        let counts = self.snapshot.counts;

        let mut list = v_flex()
            .id("sidebar-scroll-area")
            .flex_1()
            .min_h_0()
            .gap(px(2.))
            .overflow_y_scroll()
            .track_scroll(&self.sidebar_scroll)
            .child(self.sidebar_nav_row(
                "nav-all-media",
                IconName::Images,
                "All Media",
                Some(counts.total),
                NavSection::AllMedia,
                cx,
            ))
            .child(self.sidebar_nav_row(
                "nav-favorites",
                IconName::Heart,
                "Favorites",
                Some(counts.favorites),
                NavSection::Favorites,
                cx,
            ))
            .child(self.sidebar_nav_row(
                "nav-tags",
                IconName::Tag,
                "Tags",
                Some(counts.tag_count),
                NavSection::Tags,
                cx,
            ))
            .child(self.sidebar_nav_row(
                "nav-tagging",
                IconName::Sparkles,
                "Tagging",
                Some(counts.untagged),
                NavSection::Tagging,
                cx,
            ))
            .child(self.sidebar_nav_row(
                "nav-organize",
                IconName::Layers,
                "Organize",
                None,
                NavSection::Organize,
                cx,
            ));

        list = list.child(div().h(px(1.)).my(px(6.)).mx(px(4.)).bg(p.divider));

        if !collapsed {
            let expanded = self.folders_expanded;
            list = list.child(
                h_flex()
                    .px(px(8.))
                    .py(px(4.))
                    .justify_between()
                    .child(
                        h_flex()
                            .id("folders-fold-toggle")
                            .gap(px(4.))
                            .cursor_pointer()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(p.text_tertiary)
                            .hover(|s| s.text_color(p.text_secondary))
                            .child(
                                Icon::new(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(icon::XS),
                            )
                            .child("FOLDERS")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.folders_expanded = !this.folders_expanded;
                                cx.notify();
                            })),
                    )
                    .child(
                        h_flex()
                            .id("sidebar-add-folder")
                            .role(Role::Button)
                            .size(px(22.))
                            .justify_center()
                            .rounded(radius::SMALL)
                            .text_color(p.text_secondary)
                            .cursor_pointer()
                            .hover(|s| s.bg(p.hover).text_color(p.text))
                            .tooltip(|_, cx| seiri_ui::tooltip::label("Add library folder", cx))
                            .child(Icon::new(IconName::FolderPlus).size(icon::XS))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.add_folder_via_picker(cx);
                            })),
                    ),
            );
        }

        if self.folders_expanded || collapsed {
            if self.snapshot.folders.is_empty() && !collapsed {
                list = list.child(
                    div()
                        .px(px(10.))
                        .py(px(6.))
                        .text_xs()
                        .text_color(p.text_tertiary)
                        .child("No library folders added"),
                );
            } else {
                for folder in &self.snapshot.folders {
                    let root = folder.root_path.clone();
                    let title = folder_display_name(folder);
                    let tree = self.folder_trees.get(&folder.id);
                    let has_subdirs = tree.is_some_and(|t| !t.is_empty());
                    let root_expanded =
                        !collapsed && self.expanded_dirs.contains(&(folder.id, String::new()));

                    if collapsed || !has_subdirs {
                        list = list.child(self.sidebar_nav_row(
                            ("nav-folder", folder.id as u64),
                            IconName::Folder,
                            title,
                            Some(folder.item_count),
                            NavSection::Folder(root),
                            cx,
                        ));
                    } else {
                        let active = self.current_tab().section == NavSection::Folder(root.clone());
                        let folder_id = folder.id;
                        let target_root = root.clone();
                        let label_s: SharedString = title.into();
                        let hover_bg = p.hover;
                        let pressed_bg = p.pressed;
                        list = list.child(
                            h_flex()
                                .id(("nav-folder", folder_id as u64))
                                .role(Role::Button)
                                .aria_label(label_s.clone())
                                .relative()
                                .h(px(34.))
                                .pl(px(4.))
                                .pr(px(10.))
                                .gap(px(4.))
                                .rounded(radius::SMALL)
                                .cursor_pointer()
                                .text_sm()
                                .text_color(if active { p.text } else { p.text_secondary })
                                .when(active, |d| d.bg(p.selection))
                                .hover(move |s| s.bg(if active { p.selection } else { hover_bg }))
                                .active(move |s| s.bg(pressed_bg))
                                .when(active, |d| d.child(p.selection_pill()))
                                .child(
                                    h_flex()
                                        .id(("nav-folder-tog", folder_id as u64))
                                        .size(px(20.))
                                        .items_center()
                                        .justify_center()
                                        .rounded(radius::SMALL)
                                        .text_color(p.text_tertiary)
                                        .hover(|s| s.bg(p.pressed).text_color(p.text))
                                        .child(
                                            Icon::new(if root_expanded {
                                                IconName::ChevronDown
                                            } else {
                                                IconName::ChevronRight
                                            })
                                            .size(icon::XS),
                                        )
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            let key = (folder_id, String::new());
                                            if !this.expanded_dirs.remove(&key) {
                                                this.expanded_dirs.insert(key);
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(8.))
                                        .items_center()
                                        .child(
                                            Icon::new(IconName::Folder).size(icon::MD).text_color(
                                                if active { p.accent } else { p.text_secondary },
                                            ),
                                        )
                                        .child(div().flex_1().min_w_0().truncate().child(label_s))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(p.text_tertiary)
                                                .child(folder.item_count.to_string()),
                                        ),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.navigate_section(
                                        NavSection::Folder(target_root.clone()),
                                        window,
                                        cx,
                                    );
                                })),
                        );

                        if root_expanded && let Some(tree) = tree {
                            let mut child_rows = Vec::new();
                            let tree_ctx = DirTreeCtx {
                                folder_id,
                                root: &root,
                                root_key: normalize_root_key(&root),
                                tree,
                                p,
                            };
                            self.collect_dir_tree_rows(&tree_ctx, None, 1, cx, &mut child_rows);
                            list = list.children(child_rows);
                        }
                    }
                }
            }
        }

        let smart_albums = self.snapshot.smart_albums();
        if !smart_albums.is_empty() {
            list = list.child(div().h(px(1.)).my(px(6.)).mx(px(4.)).bg(p.divider));
            if !collapsed {
                let expanded = self.smart_albums_expanded;
                list = list.child(
                    h_flex().px(px(8.)).py(px(4.)).justify_between().child(
                        h_flex()
                            .id("smart-albums-fold-toggle")
                            .gap(px(4.))
                            .cursor_pointer()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(p.text_tertiary)
                            .hover(|s| s.text_color(p.text_secondary))
                            .child(
                                Icon::new(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(icon::XS),
                            )
                            .child("SMART ALBUMS")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.smart_albums_expanded = !this.smart_albums_expanded;
                                cx.notify();
                            })),
                    ),
                );
            }
            if self.smart_albums_expanded || collapsed {
                let hover_bg = p.hover;
                let pressed_bg = p.pressed;
                for summary in &smart_albums {
                    let summary_click = summary.clone();
                    let name_s: SharedString = summary.album.name.clone().into();
                    let count_n = summary.item_count;
                    list = list.child(
                        h_flex()
                            .id(("nav-smart-album", summary.album.id as u64))
                            .role(Role::Button)
                            .aria_label(name_s.clone())
                            .relative()
                            .h(px(34.))
                            .px(if collapsed { px(0.) } else { px(10.) })
                            .gap(px(10.))
                            .when(collapsed, |d| d.justify_center())
                            .rounded(radius::SMALL)
                            .cursor_pointer()
                            .text_sm()
                            .text_color(p.text_secondary)
                            .hover(move |s| s.bg(hover_bg).text_color(p.text))
                            .active(move |s| s.bg(pressed_bg))
                            .child(
                                Icon::new(IconName::Bookmark)
                                    .size(icon::MD)
                                    .text_color(p.text_secondary),
                            )
                            .when(!collapsed, |d| {
                                d.child(div().flex_1().min_w_0().truncate().child(name_s))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(p.text_tertiary)
                                            .child(count_n.to_string()),
                                    )
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_smart_album_in_gallery(&summary_click, window, cx);
                            })),
                    );
                }
            }
        }

        let solid = BackdropMode::parse(&self.settings.appearance.backdrop).is_solid();
        v_flex()
            .id("seiri-sidebar")
            .w(width)
            .flex_shrink_0()
            .h_full()
            .px(px(6.))
            .py(px(8.))
            .bg(p.sidebar_bg)
            .when(solid, |d| d.border_r(BORDER).border_color(p.divider))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(list)
                    .child(Scrollbar::vertical(
                        "sidebar-bar",
                        &self.sidebar_scroll,
                        ScrollbarMode::Hover,
                    )),
            )
            .child(div().h(px(1.)).my(px(6.)).mx(px(4.)).bg(p.divider))
            .child(self.sidebar_nav_row(
                "nav-settings-bottom",
                IconName::Settings,
                "Settings",
                None,
                NavSection::Settings,
                cx,
            ))
    }

    fn render_commandbar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.current_tab();
        let toggles = p.toggle_colors(p.text);
        let sort_bounds = self.sort_btn_bounds.clone();
        let filter_bounds = self.filter_btn_bounds.clone();
        let search_bounds = self.search_bounds.clone();
        let query_bad = !self.query_validation.valid;
        let query_warn = self.query_validation.warnings.join(" · ");
        let similar_chip = tab.similar_to.clone();
        let sort_active = self.open_popover == Some(ToolbarPopover::Sort);
        let filter_open = self.open_popover == Some(ToolbarPopover::Filter);
        let filter_dot = tab.filters.is_active();

        let popover_open = self.open_popover.is_some();
        let popover_btn = |id: &'static str,
                           label: &'static str,
                           icon_name: IconName,
                           active: bool,
                           bounds_cell: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
                           which: ToolbarPopover| {
            h_flex()
                .id(id)
                .relative()
                .role(Role::Button)
                .aria_label(label)
                .flex_shrink_0()
                .size(px(32.))
                .justify_center()
                .items_center()
                .rounded(radius::SMALL)
                .border(BORDER)
                .border_color(if active {
                    p.selection_border
                } else {
                    gpui::transparent_black()
                })
                .when(active, |d| d.bg(p.selection))
                .text_color(if active { p.accent } else { p.text_secondary })
                .cursor_pointer()
                .hover(|s| s.bg(p.hover).text_color(p.text))
                .active(|s| s.bg(p.pressed))
                .when(!popover_open, |d| {
                    d.tooltip(move |_, cx| seiri_ui::tooltip::label(label, cx))
                })
                .child(Icon::new(icon_name).size(icon::MD))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_toolbar_popover(which, cx);
                }))
                .child(
                    canvas(move |b, _, _| bounds_cell.set(b), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                )
        };

        let sort_btn = popover_btn(
            "cb-sort",
            "Sort & group",
            IconName::ArrowUpDown,
            sort_active,
            sort_bounds,
            ToolbarPopover::Sort,
        );

        let filter_btn = popover_btn(
            "cb-filter",
            "Layout & filters",
            IconName::ListFilter,
            filter_open || filter_dot,
            filter_bounds,
            ToolbarPopover::Filter,
        )
        .when(filter_dot, |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(5.))
                    .right(px(5.))
                    .size(px(6.))
                    .rounded_full()
                    .bg(p.accent),
            )
        });

        let preview_btn = toggles
            .button(
                "cb-preview-toggle",
                "Toggle Inspector (Ctrl+P)",
                self.preview_open,
                true,
                Some(
                    Icon::new(IconName::PanelRight)
                        .size(icon::MD)
                        .into_any_element(),
                ),
                cx.listener(|this, _, _, cx| {
                    this.preview_open = !this.preview_open;
                    cx.notify();
                }),
            )
            .flex_shrink_0()
            .size(px(32.))
            .tooltip(|_, cx| seiri_ui::tooltip::label("Toggle Inspector (Ctrl+P)", cx));

        let has_chips = !tab.search_chips.is_empty();
        let topbar_accent = self.settings.gallery.gallery_topbar_accent;
        let bar_bg = if topbar_accent {
            seiri_ui::palette::wash(p.content_bg, p.accent, if p.dark { 0.18 } else { 0.12 })
        } else {
            p.content_bg
        };
        let bar_border = if topbar_accent {
            p.selection_border.opacity(0.55)
        } else {
            p.divider
        };

        v_flex()
            .flex_shrink_0()
            .child(
                h_flex()
                    .id("seiri-commandbar")
                    .h(px(50.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .gap(px(8.))
                    .items_center()
                    .bg(bar_bg)
                    .border_b(BORDER)
                    .border_color(bar_border)
                    .child(
                        div()
                            .id("search-box-wrap")
                            .relative()
                            .w(gpui::relative(0.50))
                            .min_w(px(200.))
                            .max_w(px(640.))
                            .rounded(radius::SMALL)
                            .when(query_bad, |d| d.border(BORDER).border_color(p.danger))
                            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                                if !this.search_popup_open {
                                    return;
                                }
                                match ev.keystroke.key.as_str() {
                                    "down" if !this.search_suggestions.is_empty() => {
                                        this.search_highlighted = (this.search_highlighted + 1)
                                            % this.search_suggestions.len();
                                        cx.notify();
                                    }
                                    "up" if !this.search_suggestions.is_empty() => {
                                        let len = this.search_suggestions.len();
                                        this.search_highlighted =
                                            (this.search_highlighted + len - 1) % len;
                                        cx.notify();
                                    }
                                    "escape" => {
                                        this.search_popup_open = false;
                                        cx.notify();
                                    }
                                    _ => {}
                                }
                            }))
                            .child(
                                Input::new(&self.search_input, input_context_menu)
                                    .filled(px(32.), p.hover)
                                    .prefix(Icon::new(IconName::Search).size(icon::SM).text_color(
                                        if query_bad {
                                            p.danger
                                        } else {
                                            p.text_secondary
                                        },
                                    ))
                                    .clear_button("Clear input"),
                            )
                            .child(
                                canvas(move |b, _, _| search_bounds.set(b), |_, _, _, _| {})
                                    .absolute()
                                    .inset_0(),
                            ),
                    )
                    .child(div().flex_1())
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap(px(4.))
                            .items_center()
                            .child(sort_btn)
                            .child(filter_btn)
                            .child(preview_btn),
                    ),
            )
            .when(has_chips || query_bad || similar_chip.is_some(), |d| {
                let mut row = h_flex()
                    .px(px(12.))
                    .py(px(6.))
                    .gap(px(6.))
                    .items_center()
                    .flex_wrap()
                    .bg(bar_bg.opacity(0.85))
                    .border_b(BORDER)
                    .border_color(bar_border)
                    .when_some(similar_chip, |d, (seed_id, name)| {
                        let seed_item =
                            self.similar_seed_items.get(&seed_id).cloned().or_else(|| {
                                self.visible_items.iter().find(|i| i.id == seed_id).cloned()
                            });
                        let seed_thumb = seed_item.as_ref().and_then(|item| {
                            let abs = abs_path_for(item, &self.snapshot.folder_roots);
                            self.thumb_cache.as_ref().and_then(|cache| {
                                cache.update(cx, |c, cx| {
                                    c.get_or_request(item, abs.as_deref(), 128, cx)
                                })
                            })
                        });
                        let can_open = seed_item.is_some();
                        d.child(
                            h_flex()
                                .id("chip-similar")
                                .h(px(28.))
                                .pl(px(3.))
                                .pr(px(6.))
                                .gap(px(6.))
                                .items_center()
                                .rounded(radius::SMALL)
                                .bg(p.selection)
                                .border(BORDER)
                                .border_color(p.selection_border)
                                .text_xs()
                                .text_color(p.accent)
                                .child(
                                    div()
                                        .id("chip-similar-thumb")
                                        .size(px(22.))
                                        .flex_shrink_0()
                                        .rounded(px(3.))
                                        .overflow_hidden()
                                        .bg(p.tile_bg)
                                        .border(BORDER)
                                        .border_color(p.selection_border.opacity(0.65))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(can_open, |d| {
                                            d.role(Role::Button)
                                                .aria_label("Open reference image in Lightbox")
                                                .cursor_pointer()
                                                .hover(|s| s.border_color(p.accent))
                                                .tooltip(|_, cx| {
                                                    seiri_ui::tooltip::label(
                                                        "Open reference image in Lightbox",
                                                        cx,
                                                    )
                                                })
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        cx.stop_propagation();
                                                        this.open_lightbox_for(seed_id, window, cx);
                                                    },
                                                ))
                                        })
                                        .child(match seed_thumb {
                                            Some(im) => img(im)
                                                .size_full()
                                                .rounded(px(2.))
                                                .object_fit(ObjectFit::Cover)
                                                .into_any_element(),
                                            None => Icon::new(IconName::Sparkles)
                                                .size(icon::XS)
                                                .text_color(p.accent)
                                                .into_any_element(),
                                        }),
                                )
                                .child(
                                    div()
                                        .max_w(px(260.))
                                        .truncate()
                                        .child(format!("Similar to {name}")),
                                )
                                .child(
                                    div()
                                        .id("chip-similar-clear")
                                        .role(Role::Button)
                                        .aria_label("Clear similarity filter")
                                        .size(px(18.))
                                        .flex_shrink_0()
                                        .rounded(px(3.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(p.hover))
                                        .tooltip(|_, cx| {
                                            seiri_ui::tooltip::label("Clear similarity filter", cx)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.current_tab_mut().similar_to = None;
                                            this.reload_active_tab(cx);
                                        }))
                                        .child(Icon::new(IconName::X).size(icon::XS)),
                                ),
                        )
                    });

                row = self.append_search_chip_pills(row, "active-search", false, p, cx);

                if query_bad {
                    row = row.child(
                        h_flex()
                            .gap(px(5.))
                            .items_center()
                            .text_xs()
                            .text_color(p.danger)
                            .child(Icon::new(IconName::CircleAlert).size(icon::XS))
                            .child(query_warn),
                    );
                }
                d.child(row)
            })
    }

    fn render_search_popup(&self, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.search_popup_open {
            return None;
        }
        let draft_trimmed = self.search_draft.trim();
        let has_draft = !draft_trimmed.is_empty();
        let has_suggestions = !self.search_suggestions.is_empty();
        let show_recent = !has_draft && !self.recent_searches.is_empty();
        if !has_draft && !show_recent {
            return None;
        }

        let sb = self.search_bounds.get();
        let top = f32::from(sb.bottom()) + 4.0;
        let left = f32::from(sb.left()).max(8.0);
        let width = f32::from(sb.size.width).max(280.0);

        let mut panel = v_flex()
            .id("search-autocomplete-popup")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width.min(460.0)))
            .p(px(6.))
            .gap(px(2.))
            .rounded(radius::MEDIUM)
            .bg(p.card_bg)
            .border(BORDER)
            .border_color(p.border)
            .shadow_md()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        if has_draft && has_suggestions {
            let draft_polarity = extract_tag_draft(draft_trimmed)
                .map_or(SearchChipPolarity::Include, |d| d.polarity);
            let mode_badge = match draft_polarity {
                SearchChipPolarity::Include => None,
                SearchChipPolarity::Exclude => Some(("−", p.danger)),
                SearchChipPolarity::AnyOf => Some(("~", hsla(0.76, 0.68, 0.72, 1.0))),
            };
            let hi = self
                .search_highlighted
                .min(self.search_suggestions.len().saturating_sub(1));
            for (ix, sug) in self.search_suggestions.iter().enumerate() {
                let dot = configured_category_color(sug.category, &self.settings.gallery, p);
                let is_hi = ix == hi;
                panel = panel.child(
                    h_flex()
                        .id(("sug-row", ix as u64))
                        .h(px(28.))
                        .px(px(8.))
                        .gap(px(6.))
                        .items_center()
                        .rounded(radius::SMALL)
                        .when(is_hi, |d| d.bg(p.hover))
                        .cursor_pointer()
                        .hover(|s| s.bg(p.hover))
                        .when_some(mode_badge, |d, (prefix, color)| {
                            d.child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(color)
                                    .child(prefix),
                            )
                        })
                        .child(div().size(px(7.)).rounded_full().bg(dot))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(p.text)
                                .child(sug.name.clone()),
                        )
                        .when_some(sug.alias_match.as_ref(), |d, alias| {
                            d.child(
                                div()
                                    .text_xs()
                                    .text_color(p.text_tertiary)
                                    .child(format!("← {alias}")),
                            )
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_tertiary)
                                .child(sug.use_count.to_string()),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.commit_search_suggestion_at(ix, window, cx);
                            }),
                        ),
                );
            }
        } else if has_draft {
            panel = panel.child(
                h_flex()
                    .h(px(28.))
                    .px(px(8.))
                    .gap(px(6.))
                    .items_center()
                    .text_xs()
                    .text_color(p.text_tertiary)
                    .child(Icon::new(IconName::SearchX).size(icon::XS))
                    .child("No matching tags"),
            );
        } else if show_recent {
            panel = panel.child(
                div()
                    .px(px(8.))
                    .py(px(2.))
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(p.text_tertiary)
                    .child("Recent searches"),
            );
            for (ix, chips) in self.recent_searches.iter().enumerate() {
                let label = serialize_search_chips(chips);
                let chips_restore = chips.clone();
                panel = panel.child(
                    h_flex()
                        .id(("recent-row", ix as u64))
                        .h(px(26.))
                        .px(px(8.))
                        .gap(px(6.))
                        .items_center()
                        .rounded(radius::SMALL)
                        .cursor_pointer()
                        .hover(|s| s.bg(p.hover))
                        .child(
                            Icon::new(IconName::Clock)
                                .size(icon::XS)
                                .text_color(p.text_tertiary),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(p.text)
                                .child(label),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.replace_search_chips_and_reload(
                                    chips_restore.clone(),
                                    window,
                                    cx,
                                );
                            }),
                        ),
                );
            }
        }

        Some(panel.into_any_element())
    }

    fn render_gallery_tile(
        &mut self,
        tile: &PlacedTile,
        target_edge_px: u32,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(item) = self.visible_items.get(tile.item_index).cloned() else {
            return div()
                .w(px(tile.width))
                .h(px(tile.height))
                .into_any_element();
        };
        let item_id = item.id;
        let selected = self.current_tab().selected_ids.contains(&item_id);
        let abs_path = abs_path_for(&item, &self.snapshot.folder_roots);
        let thumb_img = self.thumb_cache.as_ref().and_then(|cache| {
            cache.update(cx, |c, cx| {
                c.get_or_request(&item, abs_path.as_deref(), target_edge_px, cx)
            })
        });
        let kind_icon = if item.kind == MediaKind::Video {
            IconName::FileVideoCamera
        } else {
            IconName::FileImage
        };
        let item_for_ctx = item.clone();
        let gallery_focus = self.gallery_focus.clone();

        let gallery_cfg = &self.settings.gallery;
        let corner_px = gallery_cfg.tile_corner_radius_px();
        let corner_r = px(corner_px);
        let show_outline = selected && gallery_cfg.selection_style.shows_outline();
        let border_px = if show_outline { 2.0 } else { 1.0 };
        let inner_r = px((corner_px - border_px).max(0.0));

        let body: AnyElement = match thumb_img {
            Some(im) => img(im)
                .size_full()
                .object_fit(ObjectFit::Cover)
                .rounded(inner_r)
                .into_any_element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(kind_icon)
                        .size(px(24.))
                        .text_color(p.text_tertiary),
                )
                .into_any_element(),
        };

        let any_selected = !self.current_tab().selected_ids.is_empty();
        let format_badge = item.ext.trim_start_matches('.').trim().to_ascii_uppercase();
        let format_opt = (!format_badge.is_empty()).then_some(format_badge.as_str());
        let duration_badge = (item.kind == MediaKind::Video).then(|| {
            item.duration_ms
                .map(format_duration)
                .unwrap_or_else(|| "VID".to_string())
        });
        let overlays = collect_corner_overlays(
            gallery_cfg,
            selected,
            item.is_favorite,
            i64::from(item.tag_count),
            format_opt,
            duration_badge.as_deref(),
        );

        let tile_el = div()
            .id(("media-tile", item_id as u64))
            .group("gallery-tile")
            .relative()
            .w(px(tile.width))
            .h(px(tile.height))
            .rounded(corner_r)
            .overflow_hidden()
            .bg(p.tile_bg)
            .border(if show_outline { px(2.) } else { BORDER })
            .border_color(if show_outline { p.accent } else { p.border })
            .cursor_pointer()
            .hover(|s| {
                if show_outline {
                    s.border_color(p.accent)
                } else {
                    s.border_color(p.selection_border).bg(p.tile_hover)
                }
            })
            .child(body)
            .when(show_outline, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(inner_r)
                        .bg(p.selection.opacity(0.45)),
                )
            });

        append_tile_corner_overlays(
            tile_el,
            &overlays,
            Some(item_id),
            any_selected,
            false,
            p,
            cx,
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                cx.stop_propagation();
                gallery_focus.focus(window, cx);
                this.select_item(item_id, ev.modifiers.control, ev.modifiers.shift, cx);
                if ev.click_count == 2 {
                    quick_actions::execute_quick_action(this, QuickAction::Open, window, cx);
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.gallery_focus.focus(window, cx);
                this.open_item_context_menu(&item_for_ctx, ev.position, cx);
            }),
        )
        .into_any_element()
    }

    fn render_batch_bar(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let count = self.current_tab().selected_ids.len();
        let pairs = self.selected_items_with_paths();
        let has_paths = !pairs.is_empty();
        let any_unfavorited = quick_actions::selection_any_unfavorited(self);
        let is_single_image = self
            .primary_selected_item()
            .is_some_and(|i| i.kind == MediaKind::Image);
        let visible_actions = self.settings.gallery.selection_bar_actions.clone();
        let overflow_actions = self.settings.gallery.selection_bar_overflow_actions.clone();
        let show_more = !overflow_actions.is_empty();
        let icon_bg = self.settings.gallery.floating_bar_icon_bg;
        let bar_bg = floating_bar_bg_color(&self.settings.gallery.floating_bar_bg, p);

        let mut bar = h_flex()
            .id("batch-action-bar")
            .px(px(10.))
            .py(px(5.))
            .gap(px(4.))
            .items_center()
            .rounded(radius::MEDIUM)
            .bg(bar_bg)
            .border(BORDER)
            .border_color(p.border)
            .shadow_md()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(p.accent)
                    .px(px(4.))
                    .child(format!("{} selected", format_count(count))),
            )
            .child(div().w(px(1.)).h(px(18.)).mx(px(2.)).bg(p.divider));

        for (ix, &action) in visible_actions.iter().enumerate() {
            let available = quick_actions::is_action_available(action, count, has_paths);
            let label =
                quick_actions::action_label(action, count, any_unfavorited, is_single_image);
            let icon_name = quick_actions::action_icon(action);
            let danger = matches!(
                action,
                QuickAction::MoveToTrash | QuickAction::DeletePermanently
            );
            let favorited_active = action == QuickAction::Favorite && !any_unfavorited;
            let icon_color = if !available {
                p.text_tertiary
            } else if danger {
                p.danger
            } else if favorited_active {
                p.accent
            } else {
                p.text
            };
            bar = bar.child(
                h_flex()
                    .id(("batch-qa", ix))
                    .role(Role::Button)
                    .aria_label(label)
                    .size(px(30.))
                    .justify_center()
                    .items_center()
                    .rounded(radius::SMALL)
                    .when(icon_bg, |d| {
                        d.border(BORDER)
                            .border_color(if favorited_active && available {
                                p.selection_border
                            } else {
                                p.border
                            })
                            .bg(if favorited_active && available {
                                p.selection
                            } else {
                                p.tile_bg
                            })
                    })
                    .tooltip(move |_, cx| seiri_ui::tooltip::label(label, cx))
                    .when(!available, |d| d.opacity(0.4))
                    .when(available, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(p.hover))
                            .active(|s| s.bg(p.pressed))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                quick_actions::execute_quick_action(this, action, window, cx);
                            }))
                    })
                    .child(Icon::new(icon_name).size(icon::SM).text_color(icon_color)),
            );
        }

        let batch_more_cell = self.batch_more_bounds.clone();
        bar = bar
            .when(show_more, |d| {
                d.child(
                    h_flex()
                        .id("batch-more")
                        .relative()
                        .role(Role::Button)
                        .aria_label("More actions")
                        .size(px(30.))
                        .justify_center()
                        .items_center()
                        .rounded(radius::SMALL)
                        .when(icon_bg, |b| {
                            b.border(BORDER).border_color(p.border).bg(p.tile_bg)
                        })
                        .cursor_pointer()
                        .hover(|s| s.bg(p.hover))
                        .active(|s| s.bg(p.pressed))
                        .tooltip(|_, cx| seiri_ui::tooltip::label("More actions", cx))
                        .child(
                            Icon::new(IconName::Ellipsis)
                                .size(icon::SM)
                                .text_color(p.text_secondary),
                        )
                        .child(
                            canvas(
                                move |bounds, _, _| batch_more_cell.set(bounds),
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                        .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                            quick_actions::open_overflow_menu(
                                this,
                                &overflow_actions,
                                quick_actions::OverflowPlacement::AboveBar {
                                    bounds: this.batch_more_bounds.get(),
                                    fallback: ev.position(),
                                },
                                cx,
                            );
                        })),
                )
            })
            .child(div().w(px(1.)).h(px(18.)).mx(px(2.)).bg(p.divider))
            .child(
                h_flex()
                    .id("batch-clear")
                    .role(Role::Button)
                    .aria_label("Clear selection")
                    .size(px(28.))
                    .justify_center()
                    .items_center()
                    .rounded(radius::SMALL)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover))
                    .active(|s| s.bg(p.pressed))
                    .tooltip(|_, cx| seiri_ui::tooltip::label("Clear selection (Esc)", cx))
                    .child(
                        Icon::new(IconName::X)
                            .size(icon::XS)
                            .text_color(p.text_secondary),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clear_selection(cx);
                    })),
            );

        div()
            .absolute()
            .bottom(px(14.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(bar)
            .into_any_element()
    }

    fn render_gallery_body(
        &mut self,
        p: &Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.gallery_loading {
            return v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(space::SM)
                .p(px(32.))
                .child(
                    div()
                        .text_sm()
                        .text_color(p.text_secondary)
                        .child("Loading library…"),
                )
                .into_any_element();
        }
        self.ensure_gallery_layout();
        let body = if self.visible_items.is_empty() {
            let has_roots = !self.settings.library.roots.is_empty();
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(space::MD)
                .p(px(32.))
                .child(
                    Icon::new(if has_roots {
                        IconName::Image
                    } else {
                        IconName::FolderOpen
                    })
                    .size(px(40.))
                    .text_color(p.text_tertiary),
                )
                .child(
                    typography::TITLE.apply(div()).text_color(p.text).child(
                        if has_roots {
                            "No media matches the current filters"
                        } else {
                            "Add a library folder to begin"
                        },
                    ),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(p.text_secondary)
                        .child(if has_roots {
                            "Try clearing search or quick filters, or rescan your library folders in Settings."
                        } else {
                            "Seiri indexes photos and videos incrementally into SQLite v6 without moving your files."
                        }),
                )
                .child(
                    h_flex()
                        .gap(space::SM)
                        .child(
                            h_flex()
                                .id("empty-add-folder")
                                .h(px(34.))
                                .px(px(14.))
                                .gap(px(8.))
                                .rounded(radius::SMALL)
                                .bg(p.accent)
                                .text_color(p.accent_text)
                                .text_sm()
                                .cursor_pointer()
                                .child(Icon::new(IconName::FolderPlus).size(icon::SM))
                                .child("Add folder")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.add_folder_via_picker(cx);
                                })),
                        )
                        .child(
                            h_flex()
                                .id("empty-open-settings")
                                .h(px(34.))
                                .px(px(14.))
                                .gap(px(8.))
                                .rounded(radius::SMALL)
                                .bg(p.hover)
                                .border(BORDER)
                                .border_color(p.border)
                                .text_color(p.text)
                                .text_sm()
                                .cursor_pointer()
                                .child(Icon::new(IconName::Settings).size(icon::SM))
                                .child("Open Settings")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.navigate_section(NavSection::Settings, window, cx);
                                })),
                        ),
                )
                .into_any_element()
        } else {
            let total_units = self.cached_layout.total_units.max(1);
            let p_copy = *p;
            let list = uniform_list(
                "gallery-canvas",
                total_units,
                cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                    this.ensure_gallery_layout();
                    let layout = this.cached_layout.clone();
                    let p = p_copy;
                    let unit = px(UNIT_PX);
                    let mut out = Vec::with_capacity(range.len());
                    let mut drawn: Option<usize> = None;

                    for u in range.clone() {
                        if u >= layout.total_units {
                            break;
                        }
                        let si = layout.slice_at(u);
                        if drawn == Some(si) {
                            out.push(div().w_full().h(unit).into_any_element());
                            continue;
                        }
                        drawn = Some(si);
                        let slice = &layout.slices[si];
                        let above = UNIT_PX * (u - slice.first_unit()) as f32;

                        let el: AnyElement = match slice {
                            GallerySlice::Spacer { .. } => {
                                div().w_full().h(unit).into_any_element()
                            }
                            GallerySlice::Header {
                                group_key,
                                count,
                                collapsed,
                                units,
                                ..
                            } => {
                                let key_for_click = group_key.clone();
                                let chevron = if *collapsed {
                                    IconName::ChevronRight
                                } else {
                                    IconName::ChevronDown
                                };
                                let header = h_flex()
                                    .id(("group-header", si as u64))
                                    .w_full()
                                    .h(px(*units as f32 * UNIT_PX))
                                    .px(px(12.))
                                    .gap(px(6.))
                                    .items_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(p.hover.opacity(0.4)))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_group_collapse(key_for_click.clone(), cx);
                                    }))
                                    .child(
                                        Icon::new(chevron)
                                            .size(icon::XS)
                                            .text_color(p.text_secondary),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(p.text)
                                            .child(group_key.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(p.text_tertiary)
                                            .child(format!("({count})")),
                                    );
                                div()
                                    .w_full()
                                    .h(unit)
                                    .child(div().relative().top(px(-above)).w_full().child(header))
                                    .into_any_element()
                            }
                            GallerySlice::Row { height, items, .. } => {
                                let target_edge = (height.max(100.0)).round() as u32;
                                let mut row_div = div().relative().w_full().h(px(*height + GAP_PX));
                                for tile in items {
                                    let tile_el =
                                        this.render_gallery_tile(tile, target_edge, &p, cx);
                                    row_div = row_div.child(
                                        div().absolute().left(px(tile.x)).top_0().child(tile_el),
                                    );
                                }
                                div()
                                    .w_full()
                                    .h(unit)
                                    .child(div().relative().top(px(-above)).w_full().child(row_div))
                                    .into_any_element()
                            }
                            GallerySlice::MasonryGroup {
                                first_unit,
                                units,
                                origin_y,
                                tiles,
                                bands,
                            } => {
                                let range_top_px = u as f32 * UNIT_PX;
                                let range_bot_px =
                                    range.end.min(*first_unit + *units) as f32 * UNIT_PX;
                                let visible_indices = GalleryLayout::visible_masonry_indices(
                                    *origin_y,
                                    tiles,
                                    bands,
                                    range_top_px,
                                    range_bot_px,
                                );
                                let mut band_div = div().relative().w_full().h(unit);
                                for ix in visible_indices {
                                    let tile = &tiles[ix];
                                    let target_edge =
                                        tile.width.max(tile.height).max(100.0).round() as u32;
                                    let tile_el =
                                        this.render_gallery_tile(tile, target_edge, &p, cx);
                                    band_div = band_div.child(
                                        div()
                                            .absolute()
                                            .left(px(tile.x))
                                            .top(px(tile.y - range_top_px))
                                            .child(tile_el),
                                    );
                                }
                                band_div.into_any_element()
                            }
                        };
                        out.push(el);
                    }
                    out
                }),
            )
            .flex_1()
            .w_full()
            .track_scroll(&self.gallery_scroll);

            let gallery_bounds_cell = self.gallery_bounds.clone();
            let weak_self = cx.entity().downgrade();
            let has_selection = !self.current_tab().selected_ids.is_empty();
            let show_floating_bar = has_selection
                && !(self.preview_open
                    && self.settings.gallery.when_inspector_open
                        == InspectorActionBarMode::HideFloatingBar);
            let marquee_rect = self.marquee.as_ref().and_then(|m| {
                let dx = (f32::from(m.current_local.x) - f32::from(m.origin_local.x)).abs();
                let dy = (f32::from(m.current_local.y) - f32::from(m.origin_local.y)).abs();
                if dx < 4.0 && dy < 4.0 {
                    return None;
                }
                let x = f32::from(m.origin_local.x).min(f32::from(m.current_local.x));
                let y = f32::from(m.origin_local.y).min(f32::from(m.current_local.y));
                Some((x, y, dx, dy))
            });

            div()
                .id("gallery-viewport")
                .relative()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .overflow_hidden()
                .key_context("SeiriGallery")
                .track_focus(&self.gallery_focus)
                .focus_visible(|s| s.border(BORDER).border_color(p.accent))
                .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                    if this.confirm_delete.is_none()
                        && this.lightbox.is_none()
                        && !this.shortcuts_open
                    {
                        this.select_all_visible(cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &OpenLightboxAction, window, cx| {
                    if this.confirm_delete.is_none()
                        && this.lightbox.is_none()
                        && !this.shortcuts_open
                        && let Some(id) = this.primary_selected_item().map(|i| i.id)
                    {
                        this.open_lightbox_for(id, window, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &NavLeft, _, cx| {
                    if this.confirm_delete.is_none()
                        && this.lightbox.is_none()
                        && !this.shortcuts_open
                    {
                        this.navigate_gallery(-1, 0, false, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &NavRight, _, cx| {
                    if this.confirm_delete.is_none()
                        && this.lightbox.is_none()
                        && !this.shortcuts_open
                    {
                        this.navigate_gallery(1, 0, false, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &NavUp, _, cx| {
                    if this.confirm_delete.is_none()
                        && this.lightbox.is_none()
                        && !this.shortcuts_open
                    {
                        this.navigate_gallery(0, -1, false, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &NavDown, _, cx| {
                    if this.confirm_delete.is_none()
                        && this.lightbox.is_none()
                        && !this.shortcuts_open
                    {
                        this.navigate_gallery(0, 1, false, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &ExtendLeft, _, cx| {
                    if this.confirm_delete.is_none()
                        && this.lightbox.is_none()
                        && !this.shortcuts_open
                    {
                        this.navigate_gallery(-1, 0, true, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &ExtendRight, _, cx| {
                    if this.confirm_delete.is_none()
                        && this.lightbox.is_none()
                        && !this.shortcuts_open
                    {
                        this.navigate_gallery(1, 0, true, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &ExtendUp, _, cx| {
                    if this.confirm_delete.is_none()
                        && this.lightbox.is_none()
                        && !this.shortcuts_open
                    {
                        this.navigate_gallery(0, -1, true, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &ExtendDown, _, cx| {
                    if this.confirm_delete.is_none()
                        && this.lightbox.is_none()
                        && !this.shortcuts_open
                    {
                        this.navigate_gallery(0, 1, true, cx);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &gpui::MouseDownEvent, window, cx| {
                        this.gallery_focus.focus(window, cx);
                        let bounds = this.gallery_bounds.get();
                        let local = gpui::point(
                            ev.position.x - bounds.origin.x,
                            ev.position.y - bounds.origin.y,
                        );
                        let scroll_y =
                            -f32::from(this.gallery_scroll.0.borrow().base_handle.offset().y);
                        let additive = ev.modifiers.control || ev.modifiers.shift;
                        if !additive {
                            this.clear_selection(cx);
                        }
                        let base_selected = this.current_tab().selected_ids.clone();
                        this.marquee = Some(MarqueeState {
                            origin_local: local,
                            current_local: local,
                            start_scroll_y: scroll_y,
                            additive,
                            base_selected,
                        });
                    }),
                )
                .child(list)
                .child(Scrollbar::list(
                    "gallery-bar",
                    &self.gallery_scroll,
                    ScrollbarMode::Hover,
                ))
                .when_some(marquee_rect, |d, (x, y, w, h)| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(x))
                            .top(px(y))
                            .w(px(w))
                            .h(px(h))
                            .rounded(px(2.))
                            .bg(p.selection.opacity(0.35))
                            .border(BORDER)
                            .border_color(p.accent),
                    )
                })
                .when(show_floating_bar, |d| d.child(self.render_batch_bar(p, cx)))
                .child(
                    canvas(
                        move |bounds, window, _cx| {
                            let prev = gallery_bounds_cell.replace(bounds);
                            if (f32::from(prev.size.width) - f32::from(bounds.size.width)).abs()
                                > 1.5
                            {
                                let weak = weak_self.clone();
                                window.on_next_frame(move |_, cx| {
                                    let _ = weak.update(cx, |_, cx| cx.notify());
                                });
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .into_any_element()
        };

        if self.preview_open {
            h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .child(div().flex_1().min_w_0().flex().flex_col().child(body))
                .child(preview_pane::render_preview_pane(self, p, window, cx))
                .into_any_element()
        } else {
            body
        }
    }

    fn collect_dir_tree_rows(
        &self,
        tctx: &DirTreeCtx<'_>,
        parent: Option<&str>,
        depth: usize,
        cx: &mut Context<Self>,
        out: &mut Vec<AnyElement>,
    ) {
        let folder_id = tctx.folder_id;
        let p = tctx.p;
        let children = tctx.tree.children_of(parent);
        for node in children {
            let rel_dir = node.rel_dir.clone();
            let expanded = self.expanded_dirs.contains(&(folder_id, rel_dir.clone()));
            let active = matches!(
                &self.current_tab().section,
                NavSection::Subfolder { root: r, rel_dir: d }
                    if normalize_root_key(r) == tctx.root_key && d == &rel_dir
            );
            let row_hash = dir_row_id(folder_id, &rel_dir);
            let indent = px(14. * (depth as f32).min(6.0));
            let label_s: SharedString = node.name.clone().into();
            let hover_bg = p.hover;
            let pressed_bg = p.pressed;
            let target_root = tctx.root.to_string();
            let target_rel = rel_dir.clone();
            let tog_rel = rel_dir.clone();
            let has_children = node.has_children;

            out.push(
                h_flex()
                    .id(("nav-dir", row_hash))
                    .role(Role::Button)
                    .aria_label(label_s.clone())
                    .relative()
                    .h(px(28.))
                    .pl(px(4.) + indent)
                    .pr(px(10.))
                    .gap(px(4.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .cursor_pointer()
                    .text_xs()
                    .text_color(if active { p.text } else { p.text_secondary })
                    .when(active, |d| d.bg(p.selection))
                    .hover(move |s| s.bg(if active { p.selection } else { hover_bg }))
                    .active(move |s| s.bg(pressed_bg))
                    .when(active, |d| d.child(p.selection_pill()))
                    .child(if has_children {
                        h_flex()
                            .id(("nav-dir-tog", row_hash))
                            .size(px(18.))
                            .items_center()
                            .justify_center()
                            .rounded(radius::SMALL)
                            .text_color(p.text_tertiary)
                            .hover(|s| s.bg(p.pressed).text_color(p.text))
                            .child(
                                Icon::new(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(icon::XS),
                            )
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let key = (folder_id, tog_rel.clone());
                                if !this.expanded_dirs.remove(&key) {
                                    this.expanded_dirs.insert(key);
                                }
                                cx.notify();
                            }))
                            .into_any_element()
                    } else {
                        div().w(px(18.)).flex_shrink_0().into_any_element()
                    })
                    .child(
                        Icon::new(IconName::Folder)
                            .size(icon::SM)
                            .text_color(if active { p.accent } else { p.text_secondary }),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(label_s))
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.text_tertiary)
                            .child(node.recursive_count.to_string()),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.navigate_section(
                            NavSection::Subfolder {
                                root: target_root.clone(),
                                rel_dir: target_rel.clone(),
                            },
                            window,
                            cx,
                        );
                    }))
                    .into_any_element(),
            );

            if expanded && has_children {
                self.collect_dir_tree_rows(tctx, Some(&rel_dir), depth + 1, cx, out);
            }
        }
    }

    fn collect_active_activities(&self) -> Vec<(String, Option<f32>)> {
        let mut activities = Vec::new();
        if self.scanning {
            if let Some(ref prog) = self.scan_progress {
                match prog.phase {
                    ScanPhase::Discovering => {
                        let label = if prog.discovered > 0 {
                            format!(
                                "Discovering {} · {} found",
                                prog.root_label,
                                format_count(prog.discovered)
                            )
                        } else {
                            format!("Discovering {}…", prog.root_label)
                        };
                        activities.push((label, None));
                    }
                    ScanPhase::Indexing => {
                        let frac = if prog.total > 0 {
                            (prog.processed as f32 / prog.total as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        activities.push((
                            format!(
                                "Indexing {} · {} / {}",
                                prog.root_label,
                                format_count(prog.processed),
                                format_count(prog.total)
                            ),
                            Some(frac),
                        ));
                    }
                    ScanPhase::Finalizing => {
                        activities.push((format!("Finalizing {}…", prog.root_label), Some(1.0)));
                    }
                }
            } else {
                activities.push(("Scanning library…".to_string(), None));
            }
        }
        if let Some(job) = self.tagger_ui.running_job {
            let verb = match job {
                crate::tagging_view::ActiveTaggerJob::Tagging => "Tagging",
                crate::tagging_view::ActiveTaggerJob::ClipEmbedding => "CLIP embeddings",
            };
            if let Some(ref prog) = self.tagger_ui.progress {
                if prog.total > 0 {
                    let frac = (prog.done as f32 / prog.total as f32).clamp(0.0, 1.0);
                    let rate_txt = if prog.items_per_sec >= 0.05 {
                        format!(" · {:.1}/s", prog.items_per_sec)
                    } else {
                        String::new()
                    };
                    activities.push((
                        format!(
                            "{verb} · {} / {}{rate_txt}",
                            format_count(prog.done),
                            format_count(prog.total),
                        ),
                        Some(frac),
                    ));
                } else {
                    activities.push((format!("{verb}…"), None));
                }
            } else {
                activities.push((format!("Starting {verb}…"), None));
            }
        }
        if let Some((model_id, dl)) = self.tagger_ui.downloads.iter().next() {
            let frac = dl
                .total
                .filter(|&t| t > 0)
                .map(|t| (dl.received as f32 / t as f32).clamp(0.0, 1.0));
            let label = match frac {
                Some(f) => format!("Downloading {model_id} · {:.0}%", f * 100.0),
                None => format!("Downloading {model_id}…"),
            };
            activities.push((label, frac));
        }
        if self.tagger_ui.cuda_installing {
            let (label, frac) = if let Some(ref prog) = self.tagger_ui.cuda_progress {
                let frac = ((prog.package_index.saturating_sub(1)) as f32
                    / (prog.package_total.max(1) as f32))
                    .clamp(0.02, 0.99);
                (
                    format!(
                        "Installing CUDA Runtime ({}/{})",
                        prog.package_index, prog.package_total
                    ),
                    Some(frac),
                )
            } else {
                ("Installing CUDA Runtime…".to_string(), None)
            };
            activities.push((label, frac));
        }
        if self.tagger_ui.ffmpeg_installing {
            let frac = self.tagger_ui.ffmpeg_progress.as_ref().and_then(|prog| {
                prog.total_bytes
                    .filter(|&t| t > 0)
                    .map(|t| (prog.bytes_received as f32 / t as f32).clamp(0.02, 0.99))
            });
            let label = match frac {
                Some(f) => format!("Installing ffmpeg · {:.0}%", f * 100.0),
                None => "Installing ffmpeg…".to_string(),
            };
            activities.push((label, frac));
        }
        if self.tagger_ui.llama_installing {
            let frac = self.tagger_ui.llama_progress.as_ref().and_then(|prog| {
                prog.total_bytes
                    .filter(|&t| t > 0)
                    .map(|t| (prog.bytes_received as f32 / t as f32).clamp(0.02, 0.99))
            });
            let label = match frac {
                Some(f) => format!("Installing llama.cpp · {:.0}%", f * 100.0),
                None => "Installing llama.cpp…".to_string(),
            };
            activities.push((label, frac));
        }
        if self.tagger_ui.whisper_installing {
            let frac = self.tagger_ui.whisper_progress.as_ref().and_then(|prog| {
                prog.total_bytes
                    .filter(|&t| t > 0)
                    .map(|t| (prog.bytes_received as f32 / t as f32).clamp(0.02, 0.99))
            });
            let label = match frac {
                Some(f) => format!("Installing whisper.cpp · {:.0}%", f * 100.0),
                None => "Installing whisper.cpp…".to_string(),
            };
            activities.push((label, frac));
        }
        if let Some(ref label) = self.tagger_ui.active_vlm_whisper_label {
            activities.push((label.clone(), None));
        }
        if self.organize_ui.phash_scanning {
            if let Some(ref prog) = self.organize_ui.phash_progress {
                let frac = if prog.total > 0 {
                    Some((prog.done as f32 / prog.total as f32).clamp(0.0, 1.0))
                } else {
                    None
                };
                activities.push((
                    format!(
                        "Perceptual hashing · {} / {}",
                        format_count(prog.done),
                        format_count(prog.total)
                    ),
                    frac,
                ));
            } else {
                activities.push(("Scanning perceptual hashes…".to_string(), None));
            }
        }
        if self.organize_ui.cleanup_scanning {
            activities.push(("Scanning for cleanup…".to_string(), None));
        }
        if self.organize_ui.similar_loading {
            activities.push(("Clustering similar images…".to_string(), None));
        }
        if self.organize_ui.recycling {
            activities.push(("Moving duplicates to Recycle Bin…".to_string(), None));
        }
        activities
    }

    fn render_statusbar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let left_text = if self.gallery_loading && self.current_tab().section.is_gallery() {
            "Loading library…".to_string()
        } else if self.current_tab().section.is_gallery() {
            let total = self.snapshot.total_matching;
            let selected_count = self.current_tab().selected_ids.len();
            if selected_count > 0 {
                format!(
                    "{} of {} selected",
                    format_count(selected_count),
                    format_count(total)
                )
            } else if total == 1 {
                "1 item".to_string()
            } else {
                format!("{} items", format_count(total))
            }
        } else {
            let lib_total = self.snapshot.counts.total;
            if lib_total == 1 {
                "1 item in library".to_string()
            } else {
                format!("{} items in library", format_count(lib_total))
            }
        };

        let activities = self.collect_active_activities();
        let extra = activities.len().saturating_sub(1);
        let right_strip: AnyElement = if let Some((label, frac)) = activities.into_iter().next() {
            let bar_frac = frac.unwrap_or(0.35).clamp(0.03, 1.0);
            h_flex()
                .gap(px(8.))
                .items_center()
                .child(
                    Icon::new(IconName::RefreshCw)
                        .size(icon::XS)
                        .text_color(p.accent),
                )
                .child(div().text_color(p.text_secondary).child(label))
                .child(
                    div()
                        .w(px(88.))
                        .h(px(3.))
                        .rounded_full()
                        .bg(p.hover)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(bar_frac))
                                .rounded_full()
                                .bg(p.accent.opacity(if frac.is_some() { 1.0 } else { 0.55 })),
                        ),
                )
                .when(extra > 0, |d| {
                    d.child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(8.))
                            .bg(p.selection)
                            .text_color(p.accent)
                            .child(format!("+{extra}")),
                    )
                })
                .into_any_element()
        } else if let Some(notice) = self.status_notice.as_ref() {
            h_flex()
                .id("statusbar-notice")
                .gap(px(6.))
                .items_center()
                .cursor_pointer()
                .tooltip(|_, cx| seiri_ui::tooltip::label("Dismiss notice", cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.status_notice = None;
                    cx.notify();
                }))
                .child(div().text_color(p.accent).child(notice.clone()))
                .child(
                    Icon::new(IconName::X)
                        .size(icon::XS)
                        .text_color(p.text_tertiary),
                )
                .into_any_element()
        } else {
            div().into_any_element()
        };

        h_flex()
            .id("seiri-statusbar")
            .h(px(30.))
            .flex_shrink_0()
            .px(px(12.))
            .gap(px(12.))
            .items_center()
            .justify_between()
            .bg(p.bar_bg)
            .border_t(BORDER)
            .border_color(p.divider)
            .text_xs()
            .text_color(p.text_secondary)
            .child(div().child(left_text))
            .child(right_strip)
    }

    fn render_delete_confirm(
        &self,
        confirm: &ConfirmPermanentDelete,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = confirm.items.len();
        let items = confirm.items.clone();
        let first_name = items
            .first()
            .and_then(|(_, path)| path.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "selected file".to_string());
        let body = if count == 1 {
            format!(
                "Permanently delete \"{first_name}\"? This bypasses the Recycle Bin and cannot be undone."
            )
        } else {
            format!(
                "Permanently delete {count} files? This bypasses the Recycle Bin and cannot be undone."
            )
        };

        div()
            .id("perm-delete-veil")
            .role(Role::Dialog)
            .aria_label("Confirm permanent delete")
            .absolute()
            .inset_0()
            .occlude()
            .bg(hsla(0., 0., 0., 0.45))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                v_flex()
                    .w(px(440.))
                    .p(px(20.))
                    .gap(px(14.))
                    .rounded(radius::LARGE)
                    .bg(p.card_bg)
                    .border(BORDER)
                    .border_color(p.border)
                    .shadow_lg()
                    .child(
                        h_flex()
                            .gap(px(10.))
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .size(icon::LG)
                                    .text_color(p.danger),
                            )
                            .child(
                                typography::TITLE
                                    .apply(div())
                                    .text_color(p.text)
                                    .child("Delete Permanently?"),
                            ),
                    )
                    .child(div().text_sm().text_color(p.text_secondary).child(body))
                    .child(
                        h_flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                h_flex()
                                    .id("confirm-del-cancel")
                                    .h(px(32.))
                                    .px(px(14.))
                                    .rounded(radius::SMALL)
                                    .bg(p.hover)
                                    .border(BORDER)
                                    .border_color(p.border)
                                    .text_sm()
                                    .text_color(p.text)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(p.pressed))
                                    .child("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_delete = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                h_flex()
                                    .id("confirm-del-ok")
                                    .h(px(32.))
                                    .px(px(14.))
                                    .rounded(radius::SMALL)
                                    .bg(p.danger)
                                    .text_sm()
                                    .text_color(gpui::white())
                                    .cursor_pointer()
                                    .child("Delete Permanently")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.confirm_delete = None;
                                        this.run_delete(
                                            items.clone(),
                                            DeleteMode::Permanent,
                                            Some(ConfirmedPermanent::after_explicit_confirm()),
                                            cx,
                                        );
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
    fn render_clear_tags_confirm(
        &self,
        confirm: &ConfirmClearTags,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = confirm.items.len();
        let items = confirm.items.clone();
        let body = if count == 1 {
            "Remove all model and manual tags (and rating) for this item from library.db and its .seiri.json sidecar? Captions and transcripts are preserved.".to_string()
        } else {
            format!(
                "Remove all model and manual tags (and ratings) for {count} items from library.db and their .seiri.json sidecars? Captions and transcripts are preserved."
            )
        };
        div()
            .id("confirm-clear-tags-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .bg(hsla(0., 0., 0., 0.55))
            .flex()
            .items_center()
            .justify_center()
            .child(
                v_flex()
                    .w(px(420.))
                    .p(px(20.))
                    .gap(px(14.))
                    .rounded(radius::LARGE)
                    .bg(p.card_bg)
                    .border(BORDER)
                    .border_color(p.border)
                    .shadow_lg()
                    .child(
                        h_flex()
                            .gap(px(10.))
                            .child(
                                Icon::new(IconName::Eraser)
                                    .size(icon::LG)
                                    .text_color(p.danger),
                            )
                            .child(
                                typography::TITLE
                                    .apply(div())
                                    .text_color(p.text)
                                    .child("Clear All Tags?"),
                            ),
                    )
                    .child(div().text_sm().text_color(p.text_secondary).child(body))
                    .child(
                        h_flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                h_flex()
                                    .id("confirm-clear-tags-cancel")
                                    .h(px(32.))
                                    .px(px(14.))
                                    .rounded(radius::SMALL)
                                    .bg(p.hover)
                                    .border(BORDER)
                                    .border_color(p.border)
                                    .text_sm()
                                    .text_color(p.text)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(p.pressed))
                                    .child("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_clear_tags = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                h_flex()
                                    .id("confirm-clear-tags-ok")
                                    .h(px(32.))
                                    .px(px(14.))
                                    .rounded(radius::SMALL)
                                    .bg(p.danger)
                                    .text_sm()
                                    .text_color(gpui::white())
                                    .cursor_pointer()
                                    .child("Clear tags")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.confirm_clear_tags = None;
                                        this.run_clear_tags(items.clone(), cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

struct DirTreeCtx<'a> {
    folder_id: i64,
    root: &'a str,
    root_key: String,
    tree: &'a FolderDirectoryTree,
    p: &'a Palette,
}

fn dir_row_id(folder_id: i64, rel_dir: &str) -> u64 {
    let mut h = (folder_id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xcbf2_9ce4_8422_2325;
    for b in rel_dir.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

fn folder_display_name(folder: &FolderRecord) -> String {
    folder
        .label
        .clone()
        .or_else(|| {
            std::path::Path::new(&folder.root_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| seiri_core::strip_verbatim_str(&folder.root_path))
}

impl Render for SeiriShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_video_overlay(window, cx);
        let p = *cx.global::<Palette>();
        let frame_key = (p.dark, window.appearance());
        if self.applied_frame_dark != Some(frame_key) {
            self.applied_frame_dark = Some(frame_key);
            sync_dwm_frame(window, p.dark);
        }
        let viewport_cell = self.viewport.clone();
        let section = self.current_tab().section.clone();

        let main_content = match section {
            NavSection::Settings => settings_view::render_settings(self, &p, cx),
            NavSection::Tags => tags_view::render_tags_explorer(self, &p, cx),
            NavSection::Tagging => tagging_view::render_tagging_view(self, &p, cx),
            NavSection::Organize => organize_view::render_organize_view(self, &p, cx),
            _ => self.render_gallery_body(&p, window, cx),
        };

        let show_commandbar = section.is_gallery();

        v_flex()
            .id("seiri-shell")
            .size_full()
            .relative()
            .key_context("SeiriShell")
            .track_focus(&self.focus)
            .bg(p.window_bg)
            .text_color(p.text)
            .on_action(cx.listener(|this, _: &NewTab, window, cx| {
                this.open_new_tab(NavSection::AllMedia, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                let idx = this.active_tab;
                this.close_tab(idx, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| {
                if !this.tabs.is_empty() {
                    let next = (this.active_tab + 1) % this.tabs.len();
                    this.select_tab(next, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PrevTab, window, cx| {
                if !this.tabs.is_empty() {
                    let prev = (this.active_tab + this.tabs.len() - 1) % this.tabs.len();
                    this.select_tab(prev, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.sidebar_collapsed = !this.sidebar_collapsed;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &TogglePreview, _, cx| {
                this.preview_open = !this.preview_open;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.search_input
                    .update(cx, |state, cx| state.focus(window, cx));
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                this.navigate_section(NavSection::Settings, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RescanLibrary, _, cx| {
                this.trigger_rescan(None, cx);
            }))
            .on_action(cx.listener(|this, _: &RecycleSelected, _, cx| {
                if this.confirm_delete.is_some() || this.shortcuts_open {
                    return;
                }
                let items = this.selected_items_with_paths();
                if !items.is_empty() {
                    this.run_delete(items, DeleteMode::Recycle, None, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PermanentDeleteSelected, _, cx| {
                if this.confirm_delete.is_some() || this.shortcuts_open {
                    return;
                }
                let items = this.selected_items_with_paths();
                if !items.is_empty() {
                    this.confirm_delete = Some(ConfirmPermanentDelete { items });
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleShortcuts, _, cx| {
                this.shortcuts_open = !this.shortcuts_open;
                if this.shortcuts_open {
                    this.open_menu = None;
                    this.open_popover = None;
                    this.search_popup_open = false;
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &DismissOverlay, _, cx| {
                if this.shortcuts_open {
                    this.shortcuts_open = false;
                    cx.notify();
                } else if this.organize_ui.confirm_recycle.take().is_some()
                    || this.confirm_delete.take().is_some()
                    || this.confirm_clear_tags.take().is_some()
                    || this.open_menu.take().is_some()
                    || this.open_popover.take().is_some()
                    || this.search_popup_open
                {
                    this.search_popup_open = false;
                    cx.notify();
                } else if matches!(this.current_tab().section, NavSection::Organize)
                    && (this.organize_ui.review_target.is_some()
                        || this.organize_ui.sa_renaming_id.is_some())
                {
                    if this.organize_ui.sa_renaming_id.take().is_some() {
                        cx.notify();
                    } else {
                        this.close_review(cx);
                    }
                } else {
                    this.clear_selection(cx);
                }
            }))
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                if this.preview_resizing {
                    let vp_right = f32::from(this.viewport.get().right());
                    let next_w = (vp_right - f32::from(ev.position.x))
                        .clamp(240.0, 560.0)
                        .round() as u32;
                    if this.settings.gallery.preview_width_px != next_w {
                        this.settings.gallery.preview_width_px = next_w;
                        this.layout_epoch = this.layout_epoch.wrapping_add(1);
                        cx.notify();
                    }
                } else if let Some(ref mut lb) = this.lightbox
                    && let Some((origin, start_off)) = lb.panning
                {
                    let b = lb.stage_bounds.get();
                    let area = (
                        f32::from(b.size.width).max(320.0),
                        f32::from(b.size.height).max(240.0),
                    );
                    let raw = (
                        start_off.0 + f32::from(ev.position.x - origin.x),
                        start_off.1 + f32::from(ev.position.y - origin.y),
                    );
                    let img_sz = (lb.dims.0 * lb.zoom, lb.dims.1 * lb.zoom);
                    lb.offset = seiri_app::zoom::clamp_offset(raw, img_sz, area);
                    cx.notify();
                } else if this.slider_dragging {
                    let b = this.slider_bounds.get();
                    if f32::from(b.size.width) > 1.0 {
                        let t = ((f32::from(ev.position.x - b.left())) / f32::from(b.size.width))
                            .clamp(0.0, 1.0);
                        let next = (100.0 + t * 260.0).round() as u32;
                        this.set_thumbnail_px(next, false, cx);
                    }
                } else if this.settings_corner_slider_dragging {
                    let b = this.settings_corner_slider_bounds.get();
                    if f32::from(b.size.width) > 1.0 {
                        let t = ((f32::from(ev.position.x - b.left())) / f32::from(b.size.width))
                            .clamp(0.0, 1.0);
                        let next = (t * 24.0).round() as u32;
                        if this.settings.gallery.tile_corner_radius != next {
                            this.settings.gallery.tile_corner_radius = next;
                            cx.notify();
                        }
                    }
                } else if this.settings_height_slider_dragging {
                    let b = this.settings_height_slider_bounds.get();
                    if f32::from(b.size.width) > 1.0 {
                        let t = ((f32::from(ev.position.x - b.left())) / f32::from(b.size.width))
                            .clamp(0.0, 1.0);
                        let next = (160.0 + t * 360.0).round() as u32;
                        if this.settings.gallery.inspector_preview_max_height != next {
                            this.settings.gallery.inspector_preview_max_height = next;
                            cx.notify();
                        }
                    }
                } else if this.settings_preview_corner_slider_dragging {
                    let b = this.settings_preview_corner_slider_bounds.get();
                    if f32::from(b.size.width) > 1.0 {
                        let t = ((f32::from(ev.position.x - b.left())) / f32::from(b.size.width))
                            .clamp(0.0, 1.0);
                        let next = (t * 24.0).round() as u32;
                        if this.settings.gallery.inspector_preview_corner_radius != next {
                            this.settings.gallery.inspector_preview_corner_radius = next;
                            cx.notify();
                        }
                    }
                } else if let Some(ref mut marquee) = this.marquee {
                    let bounds = this.gallery_bounds.get();
                    let cur = gpui::point(
                        (ev.position.x - bounds.origin.x).clamp(px(0.), bounds.size.width),
                        (ev.position.y - bounds.origin.y).clamp(px(0.), bounds.size.height),
                    );
                    marquee.current_local = cur;
                    let origin = marquee.origin_local;
                    let y0 = f32::from(origin.y) + marquee.start_scroll_y;
                    let scroll_y =
                        -f32::from(this.gallery_scroll.0.borrow().base_handle.offset().y);
                    let y1 = f32::from(cur.y) + scroll_y;
                    let x0 = f32::from(origin.x);
                    let x1 = f32::from(cur.x);
                    let additive = marquee.additive;
                    let base = marquee.base_selected.clone();
                    if (x1 - x0).abs() >= 4.0
                        || (f32::from(cur.y) - f32::from(origin.y)).abs() >= 4.0
                    {
                        this.ensure_gallery_layout();
                        let hits = this.cached_layout.hit_marquee(x0, y0, x1, y1);
                        let tab = this.current_tab_mut();
                        if additive {
                            tab.selected_ids = base;
                        } else {
                            tab.selected_ids.clear();
                        }
                        for id in &hits {
                            tab.selected_ids.insert(*id);
                        }
                        if tab.anchor_id.is_none() {
                            tab.anchor_id = hits.first().copied();
                        }
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.preview_resizing {
                        this.preview_resizing = false;
                        this.persist_settings();
                        cx.notify();
                    }
                    if let Some(ref mut lb) = this.lightbox
                        && lb.panning.take().is_some()
                    {
                        cx.notify();
                    }
                    if this.slider_dragging {
                        this.slider_dragging = false;
                        this.persist_settings();
                        cx.notify();
                    }
                    if this.settings_corner_slider_dragging {
                        this.settings_corner_slider_dragging = false;
                        this.persist_settings();
                        cx.notify();
                    }
                    if this.settings_height_slider_dragging {
                        this.settings_height_slider_dragging = false;
                        this.persist_settings();
                        cx.notify();
                    }
                    if this.settings_preview_corner_slider_dragging {
                        this.settings_preview_corner_slider_dragging = false;
                        this.persist_settings();
                        cx.notify();
                    }
                    if this.marquee.take().is_some() {
                        this.refresh_preview_sidecar(cx);
                        cx.notify();
                    }
                }),
            )
            .child(self.render_titlebar(&p, cx))
            .when_some(
                updater_ui::render_update_banner(self, &p, cx),
                |d, banner| d.child(banner),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(self.render_sidebar(&p, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .mr(px(8.))
                            .mb(px(8.))
                            .when(self.sidebar_collapsed, |d| d.ml(px(8.)))
                            .rounded(radius::MEDIUM)
                            .border(BORDER)
                            .border_color(p.border)
                            .bg(p.content_bg)
                            .overflow_hidden()
                            .when(show_commandbar, |d| d.child(self.render_commandbar(&p, cx)))
                            .child(main_content)
                            .child(self.render_statusbar(&p, cx)),
                    ),
            )
            .child(
                canvas(move |b, _, _| viewport_cell.set(b), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .when_some(self.render_search_popup(&p, cx), |d, popup| d.child(popup))
            .when_some(self.render_toolbar_popover(&p, cx), |d, pop| d.child(pop))
            .when_some(lightbox::render_lightbox(self, &p, window, cx), |d, lb| {
                d.child(lb)
            })
            .when_some(self.open_menu.as_ref(), |d, menu| {
                let entity = cx.entity().downgrade();
                let vp = self.viewport.get();
                d.child(render_menu_overlay(menu, vp, &p, move |_, cx| {
                    let _ = entity.update(cx, |shell, cx| {
                        shell.open_menu = None;
                        cx.notify();
                    });
                }))
            })
            .when_some(self.confirm_delete.as_ref(), |d, confirm| {
                d.child(self.render_delete_confirm(confirm, &p, cx))
            })
            .when_some(self.confirm_clear_tags.as_ref(), |d, confirm| {
                d.child(self.render_clear_tags_confirm(confirm, &p, cx))
            })
            .when(self.shortcuts_open, |d| {
                d.child(crate::shortcuts::render_shortcuts_modal(self, &p, cx))
            })
    }
}

pub(crate) fn append_tile_corner_overlays<E: Styled + ParentElement>(
    mut container: E,
    overlays: &TileCornerOverlays,
    toggle_item_id: Option<i64>,
    any_selected: bool,
    compact: bool,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> E {
    let inset = px(if compact { 4. } else { 5. });
    let circle_sz = px(if compact { 16. } else { 20. });
    let check_sz = if compact { px(10.) } else { icon::XS };
    let heart_sz = if compact { px(9.5) } else { icon::XS };
    let tag_icon_sz = px(if compact { 8.5 } else { 10. });

    for (corner, badges) in overlays.by_corner() {
        if badges.is_empty() {
            continue;
        }
        let mut group = h_flex()
            .gap(px(if compact { 3. } else { 4. }))
            .items_center();
        for badge in badges {
            let el: AnyElement = match badge {
                TileBadge::SelectionTick { selected } => {
                    let is_sel = *selected;
                    let mut btn = div()
                        .size(circle_sz)
                        .rounded_full()
                        .border(BORDER)
                        .border_color(if is_sel {
                            hsla(0., 0., 1., 0.35)
                        } else {
                            hsla(0., 0., 1., 0.72)
                        })
                        .bg(if is_sel {
                            p.accent
                        } else {
                            hsla(0., 0., 0., 0.42)
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(!is_sel, |d| d.opacity(if any_selected { 0.7 } else { 0.0 }))
                        .when(is_sel, |d| {
                            d.child(
                                Icon::new(IconName::Check)
                                    .size(check_sz)
                                    .text_color(rgb(0xFFFFFF)),
                            )
                        });
                    if toggle_item_id.is_some() && !is_sel {
                        btn = btn.group_hover("gallery-tile", |s| s.opacity(1.0));
                    }
                    if let Some(tid) = toggle_item_id {
                        btn.id(("tile-tick", tid as u64))
                            .role(Role::Button)
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_item_selection(tid, cx);
                                }),
                            )
                            .into_any_element()
                    } else {
                        btn.into_any_element()
                    }
                }
                TileBadge::FavoriteHeart => div()
                    .size(circle_sz)
                    .rounded_full()
                    .bg(hsla(0., 0., 0., 0.62))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::new(IconName::HeartFilled)
                            .size(heart_sz)
                            .text_color(rgb(0xEF4444)),
                    )
                    .into_any_element(),
                TileBadge::TagCount(count) => h_flex()
                    .px(px(if compact { 4. } else { 5. }))
                    .py(px(if compact { 0.5 } else { 1. }))
                    .gap(px(if compact { 2. } else { 3. }))
                    .items_center()
                    .rounded(px(4.))
                    .bg(hsla(0., 0., 0., 0.68))
                    .text_color(hsla(0., 0., 1., 0.94))
                    .when(compact, |d| d.text_size(px(9.5)))
                    .when(!compact, |d| d.text_xs())
                    .child(
                        Icon::new(IconName::Tag)
                            .size(tag_icon_sz)
                            .text_color(hsla(0., 0., 1., 0.86)),
                    )
                    .child(count.to_string())
                    .into_any_element(),
                TileBadge::FormatBadge(fmt) => div()
                    .px(px(if compact { 4. } else { 5. }))
                    .py(px(if compact { 0.5 } else { 1. }))
                    .rounded(px(4.))
                    .bg(hsla(0., 0., 0., 0.72))
                    .text_color(hsla(0., 0., 1., 0.95))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .when(compact, |d| d.text_size(px(9.5)))
                    .when(!compact, |d| d.text_xs())
                    .child(fmt.clone())
                    .into_any_element(),
                TileBadge::VideoDuration(dur) => div()
                    .px(px(if compact { 4. } else { 5. }))
                    .py(px(if compact { 0.5 } else { 1. }))
                    .rounded(px(4.))
                    .bg(hsla(0., 0., 0., 0.72))
                    .text_color(hsla(0., 0., 1., 0.95))
                    .when(compact, |d| d.text_size(px(9.5)))
                    .when(!compact, |d| d.text_xs())
                    .child(dur.clone())
                    .into_any_element(),
                TileBadge::OpenLightbox => {
                    let icon_sz = if compact { px(9.5) } else { px(11.) };
                    let btn_sz = px(if compact { 16. } else { 20. });
                    let btn = div()
                        .size(btn_sz)
                        .rounded(px(4.))
                        .bg(hsla(0., 0., 0., 0.72))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(IconName::SquareArrowOutUpRight)
                                .size(icon_sz)
                                .text_color(hsla(0., 0., 1., 0.95)),
                        );
                    if let Some(tid) = toggle_item_id {
                        btn.id(("tile-lightbox", tid as u64))
                            .role(Role::Button)
                            .aria_label("Open in Lightbox")
                            .cursor_pointer()
                            .hover(|s| s.bg(p.accent))
                            .tooltip(|_, cx| seiri_ui::tooltip::label("Open in Lightbox", cx))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_lightbox_for(tid, window, cx);
                                }),
                            )
                            .into_any_element()
                    } else {
                        btn.into_any_element()
                    }
                }
            };
            group = group.child(el);
        }

        let positioned = match corner {
            BadgeCorner::TopLeft => group.absolute().top(inset).left(inset),
            BadgeCorner::TopRight => group.absolute().top(inset).right(inset),
            BadgeCorner::BottomLeft => group.absolute().bottom(inset).left(inset),
            BadgeCorner::BottomRight => group.absolute().bottom(inset).right(inset),
        };
        container = container.child(positioned);
    }

    container
}
