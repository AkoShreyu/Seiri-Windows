//! Sectioned Settings view (`M3-T05`, polished for Feedback #9).

use std::sync::atomic::Ordering;

use gpui::{
    AnyElement, AppContext, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ObjectFit, ParentElement, Role, StatefulInteractiveElement, Styled, StyledImage as _, canvas,
    div, img, px, rgb,
};
use seiri_core::{
    BadgeCorner, CustomThresholdPreset, ExecutionProvider, FloatingBarBg, GallerySettings,
    InspectorActionBarMode, InspectorDetailField, InspectorPreviewScaleMode, InspectorSummaryField,
    QuickAction, SelectionIndicatorStyle, TagCategory, TagConfidenceBarStyle, TagSortOrder,
    UpdateChannel,
};
use seiri_tagger::catalog::{
    ModelCatalogEntry, ModelRole, PreprocessKind, ThresholdPreset, is_model_installed,
    merged_catalog,
};
use seiri_tagger::cuda_runtime::CudaInstallPhase;
use seiri_tagger::ffmpeg_runtime::FfmpegInstallPhase;
use seiri_tagger::labels::TagThresholdConfig;
use seiri_tagger::llama_runtime::LlamaInstallPhase;
use seiri_tagger::models_directory;
use seiri_tagger::whisper_runtime::WhisperInstallPhase;
use seiri_ui::input::Input;
use seiri_ui::palette::wash;
use seiri_ui::scrollbar::{Scrollbar, ScrollbarMode};
use seiri_ui::tokens::{BORDER, icon, radius, typography};
use seiri_ui::{BackdropMode, FluentBuilder as _, Icon, IconName, Palette, h_flex, themes, v_flex};

use crate::menu::{MenuItem, OpenMenu};
use crate::preview_pane::chip_tint;
use crate::shell::{
    SeiriShell, append_tile_corner_overlays, configured_category_color, floating_bar_bg_color,
};
use seiri_app::gallery_layout::collect_corner_overlays;
use seiri_app::state::{format_bytes, format_count};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SettingsSection {
    #[default]
    Appearance,
    Sidebar,
    FloatingBar,
    Library,
    Tagging,
    Bridge,
    Updates,
}

impl SettingsSection {
    const ALL: &[(Self, IconName, &'static str)] = &[
        (Self::Appearance, IconName::Palette, "Appearance"),
        (Self::Sidebar, IconName::PanelRight, "Sidebar"),
        (Self::FloatingBar, IconName::PanelBottom, "Floating Bar"),
        (Self::Library, IconName::Folder, "Library & Cache"),
        (Self::Tagging, IconName::Sparkles, "Tagging & Models"),
        (Self::Bridge, IconName::Wifi, "Companion Bridge"),
        (Self::Updates, IconName::Download, "Updates & About"),
    ];

    const fn title(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Sidebar => "Sidebar",
            Self::FloatingBar => "Floating Bar",
            Self::Library => "Library & Cache",
            Self::Tagging => "Tagging & Models",
            Self::Bridge => "Companion Bridge",
            Self::Updates => "Updates & About",
        }
    }
}

fn accent_input_menu(
    _: &gpui::Entity<seiri_ui::input::InputState>,
    _: gpui::Point<gpui::Pixels>,
    _: &mut gpui::Window,
    _: &mut gpui::App,
) {
}

pub(crate) fn fluent_switch(
    id: impl Into<gpui::ElementId>,
    on: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .role(Role::Switch)
        .w(px(36.))
        .h(px(20.))
        .p(px(2.))
        .rounded_full()
        .border(BORDER)
        .border_color(if on { p.accent } else { p.border })
        .bg(if on { p.accent } else { p.hover })
        .items_center()
        .justify_end()
        .when(!on, |d| d.justify_start())
        .cursor_pointer()
        .child(div().size(px(14.)).rounded_full().bg(if on {
            p.accent_text
        } else {
            p.text_secondary
        }))
        .on_click(on_click)
}

pub fn render_settings(
    shell: &mut SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let active = shell.settings_section;

    let mut nav = v_flex()
        .w(px(198.))
        .flex_shrink_0()
        .h_full()
        .p(px(12.))
        .gap(px(4.))
        .border_r(BORDER)
        .border_color(p.divider)
        .child(
            div()
                .px(px(10.))
                .pb(px(8.))
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(p.text_tertiary)
                .child("SETTINGS"),
        );

    for &(section, icon_name, label) in SettingsSection::ALL {
        let selected = section == active;
        nav = nav.child(
            h_flex()
                .id(("settings-nav", section as u64))
                .role(Role::Tab)
                .h(px(32.))
                .px(px(10.))
                .gap(px(9.))
                .items_center()
                .rounded(radius::SMALL)
                .bg(if selected {
                    p.selection
                } else {
                    gpui::transparent_black()
                })
                .border(BORDER)
                .border_color(if selected {
                    p.selection_border
                } else {
                    gpui::transparent_black()
                })
                .text_xs()
                .when(selected, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                .text_color(if selected { p.text } else { p.text_secondary })
                .cursor_pointer()
                .hover(|s| s.bg(p.hover).text_color(p.text))
                .child(Icon::new(icon_name).size(icon::SM).text_color(if selected {
                    p.accent
                } else {
                    p.text_secondary
                }))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings_section = section;
                    this.settings_scroll.set_offset(gpui::point(px(0.), px(0.)));
                    cx.notify();
                })),
        );
    }

    let body_section = match active {
        SettingsSection::Appearance => render_appearance_section(shell, p, cx),
        SettingsSection::Sidebar => render_sidebar_section(shell, p, cx),
        SettingsSection::FloatingBar => render_floating_bar_section(shell, p, cx),
        SettingsSection::Library => render_library_section(shell, p, cx),
        SettingsSection::Tagging => render_tagging_section(shell, p, cx),
        SettingsSection::Bridge => render_bridge_section(shell, p, cx),
        SettingsSection::Updates => render_updates_section(shell, p, cx),
    };

    let page_max_w = if active == SettingsSection::Sidebar {
        px(880.)
    } else {
        px(760.)
    };

    let page = v_flex()
        .id("settings-scroll")
        .flex_1()
        .min_h_0()
        .px(px(28.))
        .py(px(22.))
        .gap(px(16.))
        .overflow_y_scroll()
        .track_scroll(&shell.settings_scroll)
        .child(
            typography::TITLE
                .apply(div())
                .max_w(page_max_w)
                .text_color(p.text)
                .child(active.title()),
        )
        .child(body_section);

    h_flex()
        .flex_1()
        .min_h_0()
        .child(nav)
        .child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .child(page)
                .child(Scrollbar::vertical(
                    "settings-bar",
                    &shell.settings_scroll,
                    ScrollbarMode::Hover,
                )),
        )
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TileOverlayItem {
    SelectionTick,
    FavoriteHeart,
    TagCount,
    FormatBadge,
    DurationBadge,
    OpenLightbox,
}

impl TileOverlayItem {
    const ALL: &[Self] = &[
        Self::SelectionTick,
        Self::FavoriteHeart,
        Self::TagCount,
        Self::FormatBadge,
        Self::DurationBadge,
        Self::OpenLightbox,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::SelectionTick => "Selection Tick",
            Self::FavoriteHeart => "Heart",
            Self::TagCount => "Tag Count",
            Self::FormatBadge => "Format",
            Self::DurationBadge => "Duration",
            Self::OpenLightbox => "Open in Lightbox",
        }
    }

    const fn is_visible(self, g: &GallerySettings) -> bool {
        match self {
            Self::SelectionTick => g.selection_style.shows_tick(),
            Self::FavoriteHeart => g.show_favorite_heart,
            Self::TagCount => g.show_tag_count,
            Self::FormatBadge => g.show_format_badge,
            Self::DurationBadge => g.show_duration_badge,
            Self::OpenLightbox => g.show_lightbox_button,
        }
    }

    const fn corner(self, g: &GallerySettings) -> BadgeCorner {
        match self {
            Self::SelectionTick => g.selection_corner,
            Self::FavoriteHeart => g.favorite_corner,
            Self::TagCount => g.tag_count_corner,
            Self::FormatBadge => g.format_badge_corner,
            Self::DurationBadge => g.duration_badge_corner,
            Self::OpenLightbox => g.lightbox_button_corner,
        }
    }

    fn set_corner(self, g: &mut GallerySettings, corner: BadgeCorner) {
        match self {
            Self::SelectionTick => g.selection_corner = corner,
            Self::FavoriteHeart => g.favorite_corner = corner,
            Self::TagCount => g.tag_count_corner = corner,
            Self::FormatBadge => g.format_badge_corner = corner,
            Self::DurationBadge => g.duration_badge_corner = corner,
            Self::OpenLightbox => g.lightbox_button_corner = corner,
        }
    }

    fn set_visible(self, g: &mut GallerySettings, visible: bool) {
        match self {
            Self::SelectionTick => {
                g.selection_style = match (g.selection_style, visible) {
                    (SelectionIndicatorStyle::Off, true) => SelectionIndicatorStyle::Tick,
                    (SelectionIndicatorStyle::Outline, true) => SelectionIndicatorStyle::Both,
                    (SelectionIndicatorStyle::Both, false) => SelectionIndicatorStyle::Outline,
                    (SelectionIndicatorStyle::Tick, false) => SelectionIndicatorStyle::Off,
                    (other, _) => other,
                };
            }
            Self::FavoriteHeart => g.show_favorite_heart = visible,
            Self::TagCount => g.show_tag_count = visible,
            Self::FormatBadge => g.show_format_badge = visible,
            Self::DurationBadge => g.show_duration_badge = visible,
            Self::OpenLightbox => g.show_lightbox_button = visible,
        }
    }
}

fn adjacent_corner_moves(corner: BadgeCorner) -> [(IconName, BadgeCorner, &'static str); 2] {
    match corner {
        BadgeCorner::TopLeft => [
            (
                IconName::ArrowDown,
                BadgeCorner::BottomLeft,
                "Move to Bottom-Left",
            ),
            (
                IconName::ArrowRight,
                BadgeCorner::TopRight,
                "Move to Top-Right",
            ),
        ],
        BadgeCorner::TopRight => [
            (
                IconName::ArrowDown,
                BadgeCorner::BottomRight,
                "Move to Bottom-Right",
            ),
            (
                IconName::ArrowLeft,
                BadgeCorner::TopLeft,
                "Move to Top-Left",
            ),
        ],
        BadgeCorner::BottomLeft => [
            (IconName::ArrowUp, BadgeCorner::TopLeft, "Move to Top-Left"),
            (
                IconName::ArrowRight,
                BadgeCorner::BottomRight,
                "Move to Bottom-Right",
            ),
        ],
        BadgeCorner::BottomRight => [
            (
                IconName::ArrowUp,
                BadgeCorner::TopRight,
                "Move to Top-Right",
            ),
            (
                IconName::ArrowLeft,
                BadgeCorner::BottomLeft,
                "Move to Bottom-Left",
            ),
        ],
    }
}

fn render_appearance_section(
    shell: &SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let custom_dir = themes::default_themes_dir();
    let all_themes = themes::all_themes(custom_dir.as_deref());
    let active_theme = shell.settings.appearance.theme.clone();
    let preview_theme = shell
        .settings_pending_theme
        .clone()
        .unwrap_or_else(|| active_theme.clone());
    let has_pending_theme = shell
        .settings_pending_theme
        .as_ref()
        .is_some_and(|pending| !pending.eq_ignore_ascii_case(&active_theme));
    let active_backdrop = BackdropMode::parse(&shell.settings.appearance.backdrop);

    let (mut preview_palette, _) =
        themes::resolve_palette(&preview_theme, BackdropMode::Solid, custom_dir.as_deref());
    if let Some(ref hex) = shell.settings.appearance.accent_override
        && let Some(rgb24) = seiri_ui::accent::parse_hex_rgb(hex)
    {
        let r = ((rgb24 >> 16) & 0xFF) as f32 / 255.0;
        let g = ((rgb24 >> 8) & 0xFF) as f32 / 255.0;
        let b = (rgb24 & 0xFF) as f32 / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let l = (max + min) * 0.5;
        let (h, s) = if (max - min).abs() < f32::EPSILON {
            (0.0, 0.0)
        } else {
            let d = max - min;
            let s = if l > 0.5 {
                d / (2.0 - max - min)
            } else {
                d / (max + min)
            };
            let h = if (max - r).abs() < f32::EPSILON {
                (g - b) / d + if g < b { 6.0 } else { 0.0 }
            } else if (max - g).abs() < f32::EPSILON {
                (b - r) / d + 2.0
            } else {
                (r - g) / d + 4.0
            };
            (h / 6.0, s)
        };
        let accent_hsla = gpui::hsla(h, s, l, 1.0);
        preview_palette.accent = accent_hsla;
        preview_palette.selection = accent_hsla.opacity(0.18);
        preview_palette.selection_border = accent_hsla.opacity(0.55);
    }

    let preview_theme_name = if preview_theme.eq_ignore_ascii_case("system") {
        "Follow System".to_string()
    } else {
        all_themes
            .iter()
            .find(|t| t.id.eq_ignore_ascii_case(&preview_theme))
            .map(|t| t.name.clone())
            .unwrap_or_else(|| preview_theme.clone())
    };

    let mut dark_cards = Vec::new();
    let mut light_cards = Vec::new();
    for summary in &all_themes {
        let tid = summary.id.clone();
        let committed = active_theme.eq_ignore_ascii_case(&tid);
        let previewed = preview_theme.eq_ignore_ascii_case(&tid);
        let (swatch_palette, _) =
            themes::resolve_palette(&tid, BackdropMode::Solid, custom_dir.as_deref());
        let card = theme_swatch_card(
            ("theme-card", seahash_str(&tid)),
            summary.name.clone(),
            &swatch_palette,
            committed,
            previewed,
            p,
            cx.listener(move |this, _, _, cx| {
                this.settings_pending_theme = Some(tid.clone());
                cx.notify();
            }),
        );
        if summary.dark {
            dark_cards.push(card);
        } else {
            light_cards.push(card);
        }
    }

    let dark_total = dark_cards.len();
    let dark_expanded = shell.settings_dark_themes_expanded;
    let visible_dark: Vec<AnyElement> = if dark_expanded || dark_total <= 4 {
        dark_cards
    } else {
        dark_cards.into_iter().take(4).collect()
    };

    let light_total = light_cards.len();
    let light_expanded = shell.settings_light_themes_expanded;
    let visible_light: Vec<AnyElement> = if light_expanded || light_total <= 4 {
        light_cards
    } else {
        light_cards.into_iter().take(4).collect()
    };

    let render_4col_grid = |cards: Vec<AnyElement>| {
        let mut grid = v_flex().gap(px(8.));
        let mut iter = cards.into_iter().peekable();
        while iter.peek().is_some() {
            let mut row = h_flex().gap(px(8.)).items_stretch();
            let mut count = 0;
            while count < 4 {
                if let Some(card) = iter.next() {
                    row = row.child(card);
                } else {
                    row = row.child(div().flex_1().min_w_0());
                }
                count += 1;
            }
            grid = grid.child(row);
        }
        grid
    };

    let gallery = shell.settings.gallery.clone();
    let unified_preview = render_unified_theme_preview(
        &preview_palette,
        active_backdrop,
        &gallery,
        &preview_theme_name,
        p,
    );

    let system_selected = active_theme.eq_ignore_ascii_case("system");

    let themes_header = h_flex()
        .justify_between()
        .items_center()
        .gap(px(10.))
        .flex_wrap()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text)
                .child("Themes"),
        )
        .child(
            h_flex()
                .gap(px(8.))
                .items_center()
                .when(has_pending_theme, |d| {
                    let pending_apply = preview_theme.clone();
                    let label = format!("Previewing {preview_theme_name}");
                    d.child(div().text_xs().text_color(p.text_secondary).child(label))
                        .child(
                            h_flex()
                                .id("theme-discard-preview")
                                .role(Role::Button)
                                .h(px(28.))
                                .px(px(9.))
                                .gap(px(4.))
                                .items_center()
                                .rounded(radius::SMALL)
                                .text_xs()
                                .text_color(p.text_secondary)
                                .cursor_pointer()
                                .hover(|s| s.bg(p.hover).text_color(p.text))
                                .child(Icon::new(IconName::X).size(icon::XS))
                                .child("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings_pending_theme = None;
                                    cx.notify();
                                })),
                        )
                        .child(primary_btn_owned(
                            "theme-apply-preview",
                            "Apply Theme",
                            IconName::Check,
                            p,
                            cx.listener(move |this, _, window, cx| {
                                this.settings_pending_theme = None;
                                this.switch_theme(pending_apply.clone(), window, cx);
                            }),
                        ))
                })
                .when_some(custom_dir.clone(), |d, dir| {
                    d.child(icon_action_btn(
                        "open-themes-dir",
                        IconName::FolderOpen,
                        "Open custom themes folder",
                        false,
                        false,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            let _ = std::fs::create_dir_all(&dir);
                            this.open_or_reveal_dir(dir.clone(), cx);
                        }),
                    ))
                }),
        );

    let backdrop_cards: Vec<AnyElement> = BackdropMode::ALL
        .iter()
        .map(|&mode| {
            let selected = mode == active_backdrop;
            let (mat_palette, _) =
                themes::resolve_palette(&preview_theme, mode, custom_dir.as_deref());
            backdrop_swatch_card(
                ("backdrop", mode as u64),
                mode,
                &mat_palette,
                selected,
                p,
                cx.listener(move |this, _, window, cx| this.switch_backdrop(mode, window, cx)),
            )
        })
        .collect();

    let accent_is_system = shell
        .settings
        .appearance
        .accent_override
        .as_deref()
        .is_none_or(|s| s.trim().is_empty());

    let accent_block = v_flex()
        .gap(px(8.))
        .child(
            h_flex()
                .gap(px(8.))
                .flex_wrap()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_secondary)
                        .w(px(120.))
                        .child("Accent Color"),
                )
                .child(
                    div()
                        .w(px(250.))
                        .child(Input::new(&shell.accent_input, accent_input_menu)),
                )
                .child(action_chip(
                    "apply-accent",
                    "Apply",
                    IconName::Check,
                    false,
                    p,
                    cx.listener(|this, _, window, cx| {
                        let text = this.accent_input.read(cx).value().to_string();
                        this.apply_accent_hex(&text, window, cx);
                    }),
                )),
        )
        .child(
            h_flex()
                .gap(px(8.))
                .flex_wrap()
                .items_center()
                .child(div().w(px(120.)))
                .child(choice_pill(
                    "theme-follow-system",
                    if system_selected {
                        "Follow System for theme ✓"
                    } else {
                        "Follow System for theme"
                    },
                    system_selected,
                    p,
                    cx.listener(|this, _, window, cx| {
                        this.settings_pending_theme = None;
                        this.switch_theme("system".to_string(), window, cx);
                    }),
                ))
                .child(choice_pill(
                    "accent-follow-system",
                    if accent_is_system {
                        "Follow system accent ✓"
                    } else {
                        "Follow system accent"
                    },
                    accent_is_system,
                    p,
                    cx.listener(|this, _, window, cx| {
                        this.accent_input
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        this.apply_accent_hex("", window, cx);
                    }),
                )),
        );

    let topbar_accent_row = h_flex()
        .gap(px(10.))
        .items_center()
        .justify_between()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text)
                .child("Gallery top bar uses accent color"),
        )
        .child(fluent_switch(
            "topbar-accent-toggle",
            gallery.gallery_topbar_accent,
            p,
            cx.listener(|this, _, _, cx| {
                this.settings.gallery.gallery_topbar_accent =
                    !this.settings.gallery.gallery_topbar_accent;
                this.persist_settings();
                cx.notify();
            }),
        ));

    let themes_card = v_flex()
        .p(px(18.))
        .gap(px(14.))
        .rounded(radius::MEDIUM)
        .bg(p.card_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(themes_header)
        .child(
            h_flex()
                .w_full()
                .justify_center()
                .py(px(2.))
                .child(unified_preview),
        )
        .child(theme_subsection_label("Dark", p))
        .child(render_4col_grid(visible_dark))
        .when(dark_total > 4, |d| {
            let hidden_n = dark_total - 4;
            d.child(
                h_flex().w_full().justify_center().child(
                    h_flex()
                        .id("themes-dark-expand")
                        .role(Role::Button)
                        .h(px(26.))
                        .px(px(10.))
                        .gap(px(5.))
                        .items_center()
                        .rounded(radius::SMALL)
                        .text_xs()
                        .text_color(p.text_secondary)
                        .cursor_pointer()
                        .hover(|s| s.bg(p.hover).text_color(p.text))
                        .child(
                            Icon::new(if dark_expanded {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            })
                            .size(icon::XS),
                        )
                        .child(if dark_expanded {
                            "Show less".to_string()
                        } else {
                            format!("Show {hidden_n} more")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings_dark_themes_expanded =
                                !this.settings_dark_themes_expanded;
                            cx.notify();
                        })),
                ),
            )
        })
        .child(theme_subsection_label("Light", p))
        .child(render_4col_grid(visible_light))
        .when(light_total > 4, |d| {
            let hidden_n = light_total - 4;
            d.child(
                h_flex().w_full().justify_center().child(
                    h_flex()
                        .id("themes-light-expand")
                        .role(Role::Button)
                        .h(px(26.))
                        .px(px(10.))
                        .gap(px(5.))
                        .items_center()
                        .rounded(radius::SMALL)
                        .text_xs()
                        .text_color(p.text_secondary)
                        .cursor_pointer()
                        .hover(|s| s.bg(p.hover).text_color(p.text))
                        .child(
                            Icon::new(if light_expanded {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            })
                            .size(icon::XS),
                        )
                        .child(if light_expanded {
                            "Show less".to_string()
                        } else {
                            format!("Show {hidden_n} more")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings_light_themes_expanded =
                                !this.settings_light_themes_expanded;
                            cx.notify();
                        })),
                ),
            )
        })
        .child(theme_subsection_label("Window Backdrop", p))
        .child(render_4col_grid(backdrop_cards))
        .child(div().w_full().h(px(1.)).bg(p.divider))
        .child(accent_block)
        .child(topbar_accent_row);

    let gallery_card_interactive = render_gallery_card_designer(&gallery, shell, p, cx);
    let hidden_overlays: Vec<TileOverlayItem> = TileOverlayItem::ALL
        .iter()
        .copied()
        .filter(|ov| !ov.is_visible(&gallery))
        .collect();

    let radius_px = gallery.tile_corner_radius.min(24);
    let radius_slider = h_flex()
        .gap(px(10.))
        .items_center()
        .flex_wrap()
        .child(
            div()
                .w(px(120.))
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text)
                .child("Corner Roundness"),
        )
        .child(numeric_slider_control(
            "corner-roundness",
            radius_px,
            0,
            24,
            1,
            false,
            shell.settings_corner_slider_bounds.clone(),
            p,
            cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                this.settings_corner_slider_dragging = true;
                let b = this.settings_corner_slider_bounds.get();
                if f32::from(b.size.width) > 1.0 {
                    let t = ((f32::from(ev.position.x - b.left())) / f32::from(b.size.width))
                        .clamp(0.0, 1.0);
                    this.settings.gallery.tile_corner_radius = (t * 24.0).round() as u32;
                    cx.notify();
                }
            }),
            cx.listener(move |this, _, _, cx| {
                this.settings.gallery.tile_corner_radius =
                    this.settings.gallery.tile_corner_radius.saturating_sub(1);
                this.persist_settings();
                cx.notify();
            }),
            cx.listener(move |this, _, _, cx| {
                this.settings.gallery.tile_corner_radius =
                    (this.settings.gallery.tile_corner_radius + 1).min(24);
                this.persist_settings();
                cx.notify();
            }),
        ))
        .child(
            div()
                .px(px(8.))
                .py(px(3.))
                .rounded(radius::SMALL)
                .bg(p.tile_bg)
                .border(BORDER)
                .border_color(p.border)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text)
                .child(format!("{radius_px} px")),
        );

    let tick_style_row = h_flex()
        .gap(px(8.))
        .items_center()
        .flex_wrap()
        .child(
            div()
                .w(px(120.))
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text)
                .child("Tick style"),
        )
        .children(SelectionIndicatorStyle::ALL.iter().map(|&style| {
            choice_pill(
                ("sel-style", style as u64),
                style.label(),
                gallery.selection_style == style,
                p,
                cx.listener(move |this, _, _, cx| {
                    this.settings.gallery.selection_style = style;
                    this.persist_settings();
                    cx.notify();
                }),
            )
        }));

    let gallery_card = section_card(
        "Gallery Card",
        Some("Arrange corner overlays around the card, toggle visibility, and adjust corner roundness".to_string()),
        p,
    )
    .child(gallery_card_interactive)
    .when(!hidden_overlays.is_empty(), |d| {
        d.child(
            h_flex()
                .w_full()
                .p(px(8.))
                .gap(px(6.))
                .flex_wrap()
                .items_center()
                .rounded(radius::SMALL)
                .bg(p.tile_bg)
                .border(BORDER)
                .border_color(p.divider)
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_secondary)
                        .pr(px(4.))
                        .child("Hidden:"),
                )
                .children(hidden_overlays.into_iter().map(|ov| {
                    h_flex()
                        .id(("ov-restore", ov as u64))
                        .role(Role::Button)
                        .h(px(24.))
                        .px(px(8.))
                        .gap(px(4.))
                        .items_center()
                        .rounded(radius::SMALL)
                        .bg(p.card_bg)
                        .border(BORDER)
                        .border_color(p.border)
                        .text_xs()
                        .text_color(p.text)
                        .cursor_pointer()
                        .hover(|s| s.bg(p.hover).border_color(p.selection_border))
                        .child(Icon::new(IconName::Plus).size(px(11.)).text_color(p.accent))
                        .child(ov.label())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            ov.set_visible(&mut this.settings.gallery, true);
                            this.persist_settings();
                            cx.notify();
                        }))
                })),
        )
    })
    .child(div().w_full().h(px(1.)).bg(p.divider))
    .child(
        v_flex()
            .gap(px(10.))
            .child(radius_slider)
            .child(tick_style_row),
    );

    v_flex()
        .max_w(px(760.))
        .gap(px(16.))
        .child(themes_card)
        .child(gallery_card)
        .into_any_element()
}

fn render_library_section(
    shell: &SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let mut merged_roots: Vec<(Option<i64>, String, String, usize)> = Vec::new();
    let mut seen_keys = std::collections::HashSet::new();
    for root in &shell.settings.library.roots {
        let key = seiri_app::library::normalize_root_key(root);
        if !seen_keys.insert(key.clone()) {
            continue;
        }
        let matching_folder = shell
            .snapshot
            .folders
            .iter()
            .find(|f| seiri_app::library::normalize_root_key(&f.root_path) == key);
        let fid = matching_folder.map(|f| f.id);
        let count = matching_folder.map(|f| f.item_count).unwrap_or(0);
        let display = seiri_core::strip_verbatim_str(root);
        merged_roots.push((fid, root.clone(), display, count));
    }
    for folder in &shell.snapshot.folders {
        let key = seiri_app::library::normalize_root_key(&folder.root_path);
        if seen_keys.insert(key) {
            let clean = seiri_core::strip_verbatim_str(&folder.root_path);
            merged_roots.push((
                Some(folder.id),
                folder.root_path.clone(),
                clean,
                folder.item_count,
            ));
        }
    }

    let mut folder_grid = h_flex().flex_wrap().gap(px(10.)).items_stretch();
    for (fid_opt, root, clean_display, count) in &merged_roots {
        let key_hash = seahash_str(root);
        let root_key = seiri_app::library::normalize_root_key(root);
        let info_open = shell.settings_folder_info_root.as_deref() == Some(root_key.as_str());
        let folder_name = std::path::Path::new(clean_display)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| clean_display.clone());

        let stats_opt = fid_opt.and_then(|fid| shell.snapshot.folder_stats.get(&fid));
        let info_line = if let Some(stats) = stats_opt {
            let last_scan = stats
                .last_rescanned_at
                .as_deref()
                .map(seiri_app::format_utc_as_local)
                .unwrap_or_else(|| "Not scanned yet".to_string());
            format!(
                "{} images · {} videos · {} tagged · {} · Last rescanned {}",
                format_count(stats.image_count),
                format_count(stats.video_count),
                format_count(stats.tagged_count),
                format_bytes(i64::try_from(stats.total_bytes).unwrap_or(i64::MAX)),
                last_scan
            )
        } else {
            format!("{} items · Not scanned yet", format_count(*count))
        };
        let tooltip_info = info_line.clone();
        let root_info = root_key.clone();
        let root_rescan = root.clone();
        let root_remove = root.clone();

        let card = v_flex()
            .w(px(344.))
            .p(px(12.))
            .gap(px(8.))
            .rounded(radius::MEDIUM)
            .bg(p.tile_bg)
            .border(BORDER)
            .border_color(if info_open {
                p.selection_border
            } else {
                p.border
            })
            .child(
                h_flex()
                    .gap(px(10.))
                    .items_center()
                    .child(
                        div()
                            .size(px(34.))
                            .flex_shrink_0()
                            .rounded(radius::SMALL)
                            .bg(p.selection)
                            .border(BORDER)
                            .border_color(p.selection_border)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(IconName::Folder)
                                    .size(icon::MD)
                                    .text_color(p.accent),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.))
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .items_center()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.text)
                                            .child(folder_name),
                                    )
                                    .child(small_badge(
                                        format!("{} items", format_count(*count)),
                                        false,
                                        p,
                                    )),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.text_tertiary)
                                    .truncate()
                                    .child(clean_display.clone()),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .flex_shrink_0()
                            .child(icon_action_btn(
                                ("folder-info", key_hash),
                                IconName::Info,
                                tooltip_info,
                                info_open,
                                false,
                                p,
                                cx.listener(move |this, _, _, cx| {
                                    if this.settings_folder_info_root.as_deref()
                                        == Some(root_info.as_str())
                                    {
                                        this.settings_folder_info_root = None;
                                    } else {
                                        this.settings_folder_info_root = Some(root_info.clone());
                                    }
                                    cx.notify();
                                }),
                            ))
                            .child(icon_action_btn(
                                ("rescan-root", key_hash),
                                IconName::RefreshCw,
                                "Rescan folder",
                                false,
                                false,
                                p,
                                cx.listener(move |this, _, _, cx| {
                                    this.trigger_rescan(Some(root_rescan.clone()), cx);
                                }),
                            ))
                            .child(icon_action_btn(
                                ("remove-root", key_hash),
                                IconName::Trash,
                                "Remove folder from library",
                                false,
                                true,
                                p,
                                cx.listener(move |this, _, _, cx| {
                                    this.remove_library_folder(&root_remove, cx);
                                }),
                            )),
                    ),
            )
            .when(info_open, |d| {
                d.child(
                    div()
                        .px(px(8.))
                        .py(px(6.))
                        .rounded(radius::SMALL)
                        .bg(p.card_bg)
                        .border(BORDER)
                        .border_color(p.divider)
                        .text_xs()
                        .text_color(p.text_secondary)
                        .child(info_line),
                )
            });

        folder_grid = folder_grid.child(card);
    }

    // Matching dashed-outline Add Folder card alongside watched folders.
    folder_grid = folder_grid.child(
        h_flex()
            .id("settings-add-folder")
            .role(Role::Button)
            .relative()
            .w(px(344.))
            .min_h(px(60.))
            .p(px(12.))
            .gap(px(10.))
            .items_center()
            .rounded(radius::MEDIUM)
            .bg(p.tile_bg.opacity(0.45))
            .cursor_pointer()
            .hover(|s| s.bg(p.hover.opacity(0.55)))
            .child(dashed_border_overlay(p.border.opacity(0.95)))
            .child(
                div()
                    .size(px(34.))
                    .flex_shrink_0()
                    .rounded(radius::SMALL)
                    .bg(p.hover)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::new(IconName::FolderPlus)
                            .size(icon::MD)
                            .text_color(p.accent),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(1.))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text)
                            .child("Add Folder"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.text_tertiary)
                            .child("Choose a folder to watch and index"),
                    ),
            )
            .on_click(cx.listener(|this, _, _, cx| this.add_folder_via_picker(cx))),
    );

    let folders_card = v_flex()
        .p(px(16.))
        .gap(px(12.))
        .rounded(radius::MEDIUM)
        .bg(p.card_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .gap(px(10.))
                .child(
                    v_flex()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child("Folders"),
                        )
                        .child(div().text_xs().text_color(p.text_secondary).child(format!(
                            "{} watched folder{}",
                            merged_roots.len(),
                            if merged_roots.len() == 1 { "" } else { "s" }
                        ))),
                )
                .child(
                    h_flex()
                        .id("settings-rescan-all")
                        .role(Role::Button)
                        .h(px(30.))
                        .px(px(11.))
                        .gap(px(6.))
                        .items_center()
                        .rounded(radius::SMALL)
                        .bg(p.hover)
                        .border(BORDER)
                        .border_color(p.border)
                        .text_xs()
                        .text_color(p.text)
                        .when(shell.scanning || merged_roots.is_empty(), |d| {
                            d.opacity(0.45)
                        })
                        .when(!shell.scanning && !merged_roots.is_empty(), |d| {
                            d.cursor_pointer().hover(|s| s.bg(p.pressed)).on_click(
                                cx.listener(|this, _, _, cx| this.trigger_rescan(None, cx)),
                            )
                        })
                        .child(Icon::new(IconName::RefreshCw).size(icon::XS))
                        .child(if shell.scanning {
                            "Scanning…"
                        } else {
                            "Rescan All"
                        }),
                ),
        )
        .child(folder_grid);

    let disk_cap = shell.settings.cache.disk_limit_mb;
    let mem_cap = shell.settings.cache.memory_limit_mb;
    let thumbs_dir = seiri_app::data_directory().join("thumbs");
    let cache_desc = match shell.thumb_cache.as_ref() {
        Some(cache) => {
            let stats = cache.read(cx).stats();
            format!(
                "Disk cap: {} MB • GPU memory: {} / {} ({} thumbnails cached)",
                format_count(disk_cap as usize),
                format_bytes(stats.used_bytes as i64),
                format_bytes(stats.budget_bytes as i64),
                format_count(stats.ready_count),
            )
        }
        None => format!(
            "Disk cap: {} MB • GPU budget: {} MB",
            format_count(disk_cap as usize),
            format_count(mem_cap as usize),
        ),
    };
    let adv_open = shell.settings_cache_advanced_open;

    let tier_cards = h_flex().gap(px(8.)).children(
        [
            (256u64, "Compact"),
            (512, "Balanced"),
            (1024, "Large"),
            (2048, "Extra Large"),
        ]
        .into_iter()
        .map(|(mb, hint)| {
            let selected = disk_cap == mb;
            let hover = p.tile_hover;
            v_flex()
                .id(("disk-cap", mb))
                .role(Role::Button)
                .flex_1()
                .p(px(10.))
                .gap(px(3.))
                .rounded(radius::SMALL)
                .border(if selected { px(1.5) } else { BORDER })
                .border_color(if selected { p.accent } else { p.border })
                .bg(if selected { p.selection } else { p.tile_bg })
                .cursor_pointer()
                .hover(move |s| s.bg(if selected { p.selection } else { hover }))
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if selected { p.accent } else { p.text })
                                .child(format!("{mb} MB")),
                        )
                        .when(selected, |d| {
                            d.child(
                                Icon::new(IconName::Check)
                                    .size(icon::XS)
                                    .text_color(p.accent),
                            )
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_tertiary)
                        .child(if selected { "Active limit" } else { hint }),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.cache.disk_limit_mb = mb;
                    this.persist_settings();
                    cx.notify();
                }))
        }),
    );

    let mut cache_card = v_flex()
        .p(px(16.))
        .gap(px(12.))
        .rounded(radius::MEDIUM)
        .bg(p.card_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .gap(px(10.))
                .child(
                    v_flex()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child("Thumbnail Cache"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .child(cache_desc),
                        ),
                )
                .child(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .child(icon_action_btn(
                            "open-thumbs-dir",
                            IconName::FolderOpen,
                            "Open thumbnail cache folder",
                            false,
                            false,
                            p,
                            cx.listener(move |this, _, _, cx| {
                                let _ = std::fs::create_dir_all(&thumbs_dir);
                                this.open_or_reveal_dir(thumbs_dir.clone(), cx);
                            }),
                        ))
                        .child(action_chip(
                            "clear-disk-cache",
                            "Clear Cache",
                            IconName::Trash,
                            false,
                            p,
                            cx.listener(|this, _, _, cx| {
                                let removed = this
                                    .thumb_cache
                                    .as_ref()
                                    .map(|cache| cache.update(cx, |c, cx| c.clear_disk_and_gpu(cx)))
                                    .unwrap_or(0);
                                this.status_notice = Some(format!(
                                    "Cleared {} cached thumbnail file(s)",
                                    format_count(removed)
                                ));
                                cx.notify();
                            }),
                        )),
                ),
        )
        .child(tier_cards)
        .child(div().h(px(1.)).bg(p.divider))
        .child(
            h_flex()
                .id("cache-advanced-toggle")
                .role(Role::Button)
                .justify_between()
                .items_center()
                .py(px(2.))
                .cursor_pointer()
                .child(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .child(
                            Icon::new(if adv_open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(icon::XS)
                            .text_color(p.text_tertiary),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_secondary)
                                .child("Advanced"),
                        ),
                )
                .when(!adv_open, |d| {
                    d.child(div().text_xs().text_color(p.text_tertiary).child(format!(
                        "GPU texture budget: {} MB",
                        format_count(mem_cap as usize)
                    )))
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.settings_cache_advanced_open = !this.settings_cache_advanced_open;
                    cx.notify();
                })),
        );

    if adv_open {
        cache_card = cache_card.child(
            h_flex()
                .gap(px(10.))
                .flex_wrap()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_secondary)
                        .w(px(140.))
                        .child("GPU texture budget"),
                )
                .children([64u64, 128, 256, 512].into_iter().map(|mb| {
                    choice_pill(
                        ("mem-cap", mb),
                        format!("{mb} MB"),
                        mem_cap == mb,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            this.settings.cache.memory_limit_mb = mb;
                            if let Some(ref cache) = this.thumb_cache {
                                cache.update(cx, |c, cx| c.set_memory_limit_mb(mb, cx));
                            }
                            this.persist_settings();
                            cx.notify();
                        }),
                    )
                }))
                .child(action_chip(
                    "clear-gpu-cache",
                    "Flush",
                    IconName::RotateCcw,
                    false,
                    p,
                    cx.listener(|this, _, _, cx| {
                        if let Some(ref cache) = this.thumb_cache {
                            cache.update(cx, |c, cx| c.clear(cx));
                        }
                        this.status_notice = Some("Flushed GPU thumbnail cache".to_string());
                        cx.notify();
                    }),
                )),
        );
    }

    v_flex()
        .max_w(px(740.))
        .gap(px(14.))
        .child(folders_card)
        .child(cache_card)
        .into_any_element()
}

const TAG_COLOR_SWATCHES: &[&str] = &[
    "#F87171", "#FB923C", "#FACC15", "#4ADE80", "#38BDF8", "#60A5FA", "#A78BFA", "#F472B6",
];

const FLOATING_BG_SWATCHES: &[&str] = &[
    "#141A21", "#182635", "#1F2937", "#231F2D", "#162421", "#0F172A",
];

fn small_icon_step_btn(
    id: impl Into<gpui::ElementId>,
    icon_name: IconName,
    tip: &'static str,
    danger: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(tip)
        .size(px(20.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(p.hover))
        .tooltip(move |_, cx| seiri_ui::tooltip::label(tip, cx))
        .child(Icon::new(icon_name).size(px(11.)).text_color(if danger {
            p.danger
        } else {
            p.text_secondary
        }))
        .on_click(on_click)
        .into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SidebarQaZone {
    Row(usize),
    Overflow,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SidebarQaDrag {
    action: QuickAction,
    from: SidebarQaZone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FloatingBarQaZone {
    Main,
    Overflow,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FloatingBarQaDrag {
    action: QuickAction,
    from: FloatingBarQaZone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TagCategoryDrag {
    category: TagCategory,
    from_index: usize,
}

struct QaDragPreview {
    action: QuickAction,
    bg: gpui::Hsla,
    border: gpui::Hsla,
    fg: gpui::Hsla,
    accent: gpui::Hsla,
}

impl gpui::Render for QaDragPreview {
    fn render(&mut self, _window: &mut gpui::Window, _cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .h(px(28.))
            .px(px(9.))
            .gap(px(5.))
            .items_center()
            .rounded(radius::SMALL)
            .bg(self.bg)
            .border(BORDER)
            .border_color(self.border)
            .shadow_md()
            .opacity(0.94)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(self.fg)
            .child(
                Icon::new(crate::quick_actions::action_icon(self.action))
                    .size(px(12.))
                    .text_color(self.accent),
            )
            .child(self.action.label())
    }
}

struct CatDragPreview {
    label: &'static str,
    color: gpui::Hsla,
    bg: gpui::Hsla,
    border: gpui::Hsla,
    fg: gpui::Hsla,
}

impl gpui::Render for CatDragPreview {
    fn render(&mut self, _window: &mut gpui::Window, _cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .h(px(30.))
            .px(px(10.))
            .gap(px(8.))
            .items_center()
            .rounded(radius::SMALL)
            .bg(self.bg)
            .border(BORDER)
            .border_color(self.border)
            .shadow_md()
            .opacity(0.94)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(self.fg)
            .child(div().size(px(12.)).rounded_full().bg(self.color))
            .child(self.label)
    }
}

fn drag_handle_dots(color: gpui::Hsla) -> AnyElement {
    let dot = move || div().size(px(2.5)).rounded_full().bg(color);
    h_flex()
        .gap(px(2.))
        .flex_shrink_0()
        .child(v_flex().gap(px(2.)).child(dot()).child(dot()).child(dot()))
        .child(v_flex().gap(px(2.)).child(dot()).child(dot()).child(dot()))
        .into_any_element()
}

fn move_sidebar_action(
    gallery: &mut GallerySettings,
    action: QuickAction,
    from: SidebarQaZone,
    to: SidebarQaZone,
    insert_at: Option<usize>,
) {
    let mut prev_ix_in_target = None;
    match from {
        SidebarQaZone::Row(r) => {
            if let Some(row) = gallery.inspector_action_rows.get(r) {
                prev_ix_in_target = row.iter().position(|a| *a == action);
            }
        }
        SidebarQaZone::Overflow => {
            prev_ix_in_target = gallery
                .inspector_overflow_actions
                .iter()
                .position(|a| *a == action);
        }
        SidebarQaZone::Hidden => {}
    }

    for row in &mut gallery.inspector_action_rows {
        row.retain(|a| *a != action);
    }
    gallery.inspector_overflow_actions.retain(|a| *a != action);

    let same_zone = from == to;
    match to {
        SidebarQaZone::Row(r) => {
            while gallery.inspector_action_rows.len() <= r {
                gallery.inspector_action_rows.push(Vec::new());
            }
            let dest = &mut gallery.inspector_action_rows[r];
            match insert_at {
                Some(mut idx) => {
                    if same_zone
                        && let Some(prev) = prev_ix_in_target
                        && prev < idx
                    {
                        idx = idx.saturating_sub(1);
                    }
                    dest.insert(idx.min(dest.len()), action);
                }
                None => dest.push(action),
            }
        }
        SidebarQaZone::Overflow => {
            let dest = &mut gallery.inspector_overflow_actions;
            match insert_at {
                Some(mut idx) => {
                    if same_zone
                        && let Some(prev) = prev_ix_in_target
                        && prev < idx
                    {
                        idx = idx.saturating_sub(1);
                    }
                    dest.insert(idx.min(dest.len()), action);
                }
                None => dest.push(action),
            }
        }
        SidebarQaZone::Hidden => {}
    }
    gallery.sync_inspector_actions_flat();
}

fn move_floating_action(
    gallery: &mut GallerySettings,
    action: QuickAction,
    from: FloatingBarQaZone,
    to: FloatingBarQaZone,
    insert_at: Option<usize>,
) {
    let prev_ix_in_target = match from {
        FloatingBarQaZone::Main => gallery
            .selection_bar_actions
            .iter()
            .position(|a| *a == action),
        FloatingBarQaZone::Overflow => gallery
            .selection_bar_overflow_actions
            .iter()
            .position(|a| *a == action),
        FloatingBarQaZone::Hidden => None,
    };

    gallery.selection_bar_actions.retain(|a| *a != action);
    gallery
        .selection_bar_overflow_actions
        .retain(|a| *a != action);

    let same_zone = from == to;
    let dest = match to {
        FloatingBarQaZone::Main => &mut gallery.selection_bar_actions,
        FloatingBarQaZone::Overflow => &mut gallery.selection_bar_overflow_actions,
        FloatingBarQaZone::Hidden => return,
    };
    match insert_at {
        Some(mut idx) => {
            if same_zone
                && let Some(prev) = prev_ix_in_target
                && prev < idx
            {
                idx = idx.saturating_sub(1);
            }
            dest.insert(idx.min(dest.len()), action);
        }
        None => dest.push(action),
    }
}

fn reorder_tag_category(order: &mut Vec<TagCategory>, from_index: usize, to_index: usize) {
    if from_index >= order.len() || to_index >= order.len() || from_index == to_index {
        return;
    }
    let cat = order.remove(from_index);
    order.insert(to_index, cat);
}

fn render_inspector_live_preview(
    shell: &SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let gallery = &shell.settings.gallery;
    let doodle = shell.preview_doodle.clone();
    let is_fill = gallery.inspector_preview_scale == InspectorPreviewScaleMode::Fill;
    let max_h = gallery.inspector_preview_max_height_px();
    let preview_h = if is_fill {
        166.0
    } else {
        (max_h * 0.52).clamp(96.0, 210.0)
    };
    let corner_px = gallery.inspector_preview_corner_radius_px();
    let corner_r = px(corner_px);
    let inner_r = px((corner_px - 1.0).max(0.0));

    let media_frame = div()
        .w_full()
        .h(px(preview_h))
        .rounded(corner_r)
        .overflow_hidden()
        .border(BORDER)
        .border_color(p.border)
        .bg(if is_fill {
            p.tile_bg
        } else {
            rgb(0x0B0D10).into()
        })
        .flex()
        .items_center()
        .justify_center()
        .child(match doodle {
            Some(im) => img(im)
                .size_full()
                .rounded(inner_r)
                .object_fit(if is_fill {
                    ObjectFit::Cover
                } else {
                    ObjectFit::Contain
                })
                .into_any_element(),
            None => div().size_full().bg(rgb(0x6E737B)).into_any_element(),
        });

    let mut summary_parts = Vec::new();
    for &field in &gallery.inspector_summary_fields {
        summary_parts.push(match field {
            InspectorSummaryField::Format => "MP4",
            InspectorSummaryField::Resolution => "1920×1080",
            InspectorSummaryField::Size => "12.4 MB",
            InspectorSummaryField::Duration => "0:32",
            InspectorSummaryField::Date => "Dec 29, 2026",
        });
    }

    let rows: Vec<Vec<QuickAction>> = gallery
        .inspector_action_rows
        .iter()
        .filter(|r| !r.is_empty())
        .cloned()
        .collect();
    let show_more = !gallery.inspector_overflow_actions.is_empty();

    let mut qa_preview = v_flex().gap(px(4.));
    if rows.is_empty() && show_more {
        qa_preview = qa_preview.child(
            h_flex().w_full().justify_end().child(
                div()
                    .w(px(28.))
                    .h(px(26.))
                    .rounded(radius::SMALL)
                    .bg(p.tile_bg)
                    .border(BORDER)
                    .border_color(p.border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::new(IconName::Ellipsis)
                            .size(px(12.))
                            .text_color(p.text_secondary),
                    ),
            ),
        );
    } else {
        for (row_ix, actions) in rows.iter().enumerate() {
            let mut row = h_flex().w_full().gap(px(4.)).items_center();
            for &action in actions {
                let danger = matches!(
                    action,
                    QuickAction::MoveToTrash | QuickAction::DeletePermanently
                );
                row = row.child(
                    h_flex()
                        .flex_1()
                        .min_w(px(22.))
                        .h(px(26.))
                        .justify_center()
                        .items_center()
                        .rounded(radius::SMALL)
                        .bg(p.tile_bg)
                        .border(BORDER)
                        .border_color(p.border)
                        .child(
                            Icon::new(crate::quick_actions::action_icon(action))
                                .size(px(12.))
                                .text_color(if danger { p.danger } else { p.text }),
                        ),
                );
            }
            if row_ix == 0 && show_more {
                row = row.child(
                    div()
                        .w(px(26.))
                        .h(px(26.))
                        .flex_shrink_0()
                        .rounded(radius::SMALL)
                        .bg(p.tile_bg)
                        .border(BORDER)
                        .border_color(p.border)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(IconName::Ellipsis)
                                .size(px(12.))
                                .text_color(p.text_secondary),
                        ),
                );
            }
            qa_preview = qa_preview.child(row);
        }
    }

    let edit_mode_enabled = gallery.inspector_edit_mode;
    let active_draft = edit_mode_enabled
        .then_some(shell.settings_preview_draft.as_ref())
        .flatten();
    let is_editing = active_draft.is_some();
    let is_dirty = active_draft.is_some_and(crate::preview_pane::InspectorTagDraft::is_dirty);
    let read_only = edit_mode_enabled && !is_editing;

    let display_tags = active_draft.map_or(shell.settings_preview_tags.as_slice(), |d| {
        d.tags.as_slice()
    });
    let display_rating: Option<&str> = active_draft
        .map_or(shell.settings_preview_rating.as_deref(), |d| {
            d.rating.as_ref().and_then(|r| r.as_deref())
        });

    let header_action: AnyElement = if !edit_mode_enabled {
        if shell.settings_preview_add_tag_open {
            div().into_any_element()
        } else {
            h_flex()
                .id("sb-pv-add-tag-btn")
                .role(Role::Button)
                .px(px(7.))
                .py(px(2.))
                .gap(px(3.))
                .items_center()
                .rounded(radius::SMALL)
                .bg(p.hover.opacity(0.65))
                .border(BORDER)
                .border_color(p.border)
                .text_size(px(10.))
                .text_color(p.text)
                .cursor_pointer()
                .hover(|s| s.bg(p.hover))
                .child(Icon::new(IconName::Plus).size(px(10.)).text_color(p.accent))
                .child("Add tag")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.settings_preview_add_tag_open = true;
                    this.settings_preview_tag_input
                        .update(cx, |s, cx| s.focus(window, cx));
                    cx.notify();
                }))
                .into_any_element()
        }
    } else if !is_editing {
        h_flex()
            .id("sb-pv-edit-btn")
            .role(Role::Button)
            .px(px(7.))
            .py(px(2.))
            .gap(px(3.))
            .items_center()
            .rounded(radius::SMALL)
            .bg(p.hover.opacity(0.65))
            .border(BORDER)
            .border_color(p.border)
            .text_size(px(10.))
            .text_color(p.text)
            .cursor_pointer()
            .hover(|s| s.bg(p.hover))
            .child(
                Icon::new(IconName::Pencil)
                    .size(px(10.))
                    .text_color(p.accent),
            )
            .child("Edit")
            .on_click(cx.listener(|this, _, _, cx| {
                let rating = this.settings_preview_rating.as_deref();
                this.settings_preview_draft = Some(crate::preview_pane::InspectorTagDraft::new(
                    vec![-1],
                    Some(rating),
                    &this.settings_preview_tags,
                ));
                this.settings_preview_add_tag_open = false;
                cx.notify();
            }))
            .into_any_element()
    } else if !is_dirty {
        h_flex()
            .gap(px(6.))
            .items_center()
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(p.text_tertiary)
                    .child("no changes"),
            )
            .child(
                h_flex()
                    .id("sb-pv-cancel-btn")
                    .role(Role::Button)
                    .px(px(7.))
                    .py(px(2.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .bg(p.hover.opacity(0.65))
                    .border(BORDER)
                    .border_color(p.border)
                    .text_size(px(10.))
                    .text_color(p.text)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover))
                    .child("Cancel")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings_preview_draft = None;
                        this.settings_preview_add_tag_open = false;
                        cx.notify();
                    })),
            )
            .into_any_element()
    } else {
        h_flex()
            .gap(px(5.))
            .items_center()
            .child(
                h_flex()
                    .id("sb-pv-reset-btn")
                    .role(Role::Button)
                    .px(px(6.))
                    .py(px(2.))
                    .gap(px(3.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .bg(p.hover.opacity(0.65))
                    .border(BORDER)
                    .border_color(p.border)
                    .text_size(px(10.))
                    .text_color(p.text)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover))
                    .child(
                        Icon::new(IconName::RotateCcw)
                            .size(px(9.5))
                            .text_color(p.text_secondary),
                    )
                    .child("Reset")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(d) = this.settings_preview_draft.as_mut() {
                            d.reset();
                        }
                        this.settings_preview_add_tag_open = false;
                        cx.notify();
                    })),
            )
            .child(
                h_flex()
                    .id("sb-pv-save-btn")
                    .role(Role::Button)
                    .px(px(7.))
                    .py(px(2.))
                    .gap(px(3.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .bg(p.accent)
                    .text_size(px(10.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.accent_text)
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.92))
                    .child(
                        Icon::new(IconName::Save)
                            .size(px(9.5))
                            .text_color(p.accent_text),
                    )
                    .child("Save")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(d) = this.settings_preview_draft.take() {
                            this.settings_preview_tags = d.tags;
                            if d.rating_touched
                                && let Some(r) = d.rating
                            {
                                this.settings_preview_rating = r;
                            }
                        }
                        this.settings_preview_add_tag_open = false;
                        cx.notify();
                    })),
            )
            .into_any_element()
    };

    let render_preview_tag_input =
        |shell: &SeiriShell, p: &Palette, cx: &mut Context<SeiriShell>| {
            let cat_cycle = [
                TagCategory::General,
                TagCategory::Character,
                TagCategory::Franchise,
                TagCategory::Artist,
                TagCategory::Meta,
            ];
            let active_cat = shell.settings_preview_tag_category;
            let next_cat = cat_cycle
                .iter()
                .position(|&c| c == active_cat)
                .map_or(TagCategory::General, |ix| {
                    cat_cycle[(ix + 1) % cat_cycle.len()]
                });
            h_flex()
                .gap(px(4.))
                .items_center()
                .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                    if ev.keystroke.key == "escape" {
                        this.settings_preview_add_tag_open = false;
                        cx.notify();
                    }
                }))
                .child(
                    h_flex()
                        .id("sb-pv-cat-btn")
                        .h(px(24.))
                        .px(px(6.))
                        .items_center()
                        .rounded(radius::SMALL)
                        .border(BORDER)
                        .border_color(p.border)
                        .bg(p.hover)
                        .cursor_pointer()
                        .text_size(px(10.))
                        .text_color(p.text)
                        .child(match active_cat {
                            TagCategory::General => "gen",
                            TagCategory::Artist => "art",
                            TagCategory::Franchise => "fran",
                            TagCategory::Character => "char",
                            TagCategory::Meta => "meta",
                            TagCategory::Rating => "rate",
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.settings_preview_tag_category = next_cat;
                            cx.notify();
                        })),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(&shell.settings_preview_tag_input, accent_input_menu)
                            .filled(px(24.), p.hover),
                    ),
                )
                .child(
                    div()
                        .id("sb-pv-tag-submit")
                        .h(px(24.))
                        .px(px(7.))
                        .rounded(radius::SMALL)
                        .bg(p.accent)
                        .text_size(px(10.))
                        .text_color(p.accent_text)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .child("Add")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.submit_settings_preview_tag(window, cx);
                        })),
                )
                .child(
                    div()
                        .id("sb-pv-tag-close")
                        .role(Role::Button)
                        .size(px(20.))
                        .rounded(radius::SMALL)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(p.hover))
                        .child(
                            Icon::new(IconName::X)
                                .size(px(10.))
                                .text_color(p.text_tertiary),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings_preview_add_tag_open = false;
                            cx.notify();
                        })),
                )
                .into_any_element()
        };

    let rating_label_for = |val: Option<&str>| match val.and_then(seiri_core::Rating::parse) {
        Some(seiri_core::Rating::General) => "General",
        Some(seiri_core::Rating::Sensitive) => "Sensitive",
        Some(seiri_core::Rating::Questionable) => "Questionable",
        Some(seiri_core::Rating::Explicit) => "Explicit",
        None => "None",
    };

    let mut rating_row = h_flex().gap(px(4.)).items_center().flex_wrap().child(
        div()
            .text_size(px(10.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text_secondary)
            .pr(px(3.))
            .child("Rating"),
    );

    if read_only {
        rating_row = rating_row.child(
            div()
                .h(px(20.))
                .px(px(7.))
                .rounded(radius::SMALL)
                .border(BORDER)
                .border_color(p.selection_border)
                .bg(p.selection)
                .text_size(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.accent)
                .flex()
                .items_center()
                .child(rating_label_for(display_rating)),
        );
    } else {
        let rating_opts: &[(Option<&'static str>, &'static str, &'static str)] = &[
            (Some("general"), "G", "General"),
            (Some("sensitive"), "S", "Sensitive"),
            (Some("questionable"), "Q", "Questionable"),
            (Some("explicit"), "E", "Explicit"),
            (None, "None", "None"),
        ];
        for (ix, &(val, short, full)) in rating_opts.iter().enumerate() {
            let active = display_rating == val;
            rating_row = rating_row.child(
                div()
                    .id(("sb-pv-rate", ix as u64))
                    .role(Role::Button)
                    .h(px(20.))
                    .px(px(6.))
                    .rounded(radius::SMALL)
                    .border(BORDER)
                    .border_color(if active { p.selection_border } else { p.border })
                    .bg(if active { p.selection } else { p.card_bg })
                    .text_size(px(10.))
                    .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .text_color(if active { p.accent } else { p.text })
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover))
                    .child(if active { full } else { short })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let next = val.map(str::to_string);
                        if this.settings.gallery.inspector_edit_mode {
                            if let Some(d) = this.settings_preview_draft.as_mut() {
                                d.set_rating(next);
                            }
                        } else {
                            this.settings_preview_rating = next;
                        }
                        cx.notify();
                    })),
            );
        }
    }

    let mut tags_preview = v_flex()
        .p(px(9.))
        .gap(px(7.))
        .rounded(radius::MEDIUM)
        .bg(p.tile_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child(format!("Tags ({})", display_tags.len())),
                )
                .child(
                    h_flex()
                        .gap(px(4.))
                        .items_center()
                        .child({
                            let pct_on = shell.preview_show_confidence_pct;
                            h_flex()
                                .id("sb-pv-toggle-pct")
                                .role(Role::Button)
                                .px(px(6.))
                                .py(px(2.))
                                .items_center()
                                .rounded(radius::SMALL)
                                .border(BORDER)
                                .border_color(if pct_on { p.accent } else { p.border })
                                .bg(if pct_on {
                                    p.selection
                                } else {
                                    p.hover.opacity(0.65)
                                })
                                .text_size(px(10.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if pct_on { p.accent } else { p.text_secondary })
                                .cursor_pointer()
                                .hover(|s| s.bg(if pct_on { p.selection } else { p.hover }))
                                .child("%")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.preview_show_confidence_pct =
                                        !this.preview_show_confidence_pct;
                                    cx.notify();
                                }))
                        })
                        .child(header_action),
                ),
        )
        .when(
            !edit_mode_enabled && shell.settings_preview_add_tag_open,
            |d| d.child(render_preview_tag_input(shell, p, cx)),
        )
        .child(div().h(px(1.)).bg(p.divider));

    if edit_mode_enabled && is_editing {
        if shell.settings_preview_add_tag_open {
            tags_preview = tags_preview.child(render_preview_tag_input(shell, p, cx));
        } else {
            tags_preview = tags_preview.child(
                h_flex()
                    .id("sb-pv-dashed-tag")
                    .role(Role::Button)
                    .w_full()
                    .h(px(24.))
                    .gap(px(4.))
                    .items_center()
                    .justify_center()
                    .rounded(radius::SMALL)
                    .border(BORDER)
                    .border_dashed()
                    .border_color(p.border)
                    .text_size(px(10.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_secondary)
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(p.hover)
                            .border_color(p.accent.opacity(0.7))
                            .text_color(p.text)
                    })
                    .child(Icon::new(IconName::Plus).size(px(10.)).text_color(p.accent))
                    .child("Tag")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.settings_preview_add_tag_open = true;
                        this.settings_preview_tag_input
                            .update(cx, |s, cx| s.focus(window, cx));
                        cx.notify();
                    })),
            );
        }
    }

    tags_preview = tags_preview
        .child(rating_row)
        .child(div().h(px(1.)).bg(p.divider));

    for &cat in &gallery.inspector_tag_category_order {
        if cat == TagCategory::Rating {
            continue;
        }
        let mut group: Vec<&seiri_db::TagLink> =
            display_tags.iter().filter(|t| t.category == cat).collect();
        if group.is_empty() {
            continue;
        }
        crate::preview_pane::sort_tag_group(&mut group, gallery.inspector_tag_sort);
        let (tbg, tbd, tfg) = chip_tint(cat, gallery, p);
        let base_color = configured_category_color(cat, gallery, p);
        let show_bars = gallery.inspector_show_confidence_bars;
        let bar_style = gallery.inspector_confidence_bar_style;
        let show_pct_btn = shell.preview_show_confidence_pct;
        let mut chips = h_flex().gap(px(4.)).flex_wrap();
        for (ix, tag) in group.into_iter().enumerate() {
            let rm_name = tag.name.clone();
            let conf = tag.confidence.map(|c| c.clamp(0.0, 1.0));
            let show_fill = show_bars
                && conf.is_some()
                && matches!(
                    bar_style,
                    TagConfidenceBarStyle::Fill | TagConfidenceBarStyle::FillWithPercent
                );
            let show_bottom_bar = show_bars
                && conf.is_some()
                && matches!(bar_style, TagConfidenceBarStyle::BottomBar);
            let show_pct_text = conf.is_some()
                && (show_pct_btn
                    || (show_bars && matches!(bar_style, TagConfidenceBarStyle::FillWithPercent)));
            let conf_pct_label = conf.map(|c| format!("{:.0}%", (c * 100.0).round()));
            chips = chips.child(
                h_flex()
                    .relative()
                    .overflow_hidden()
                    .h(px(21.))
                    .pl(px(8.))
                    .pr(if read_only { px(8.) } else { px(4.) })
                    .gap(px(3.))
                    .items_center()
                    .rounded(px(11.))
                    .bg(if show_fill {
                        base_color.opacity(if p.dark { 0.08 } else { 0.07 })
                    } else {
                        tbg
                    })
                    .border(BORDER)
                    .border_color(tbd)
                    .text_size(px(10.))
                    .text_color(tfg)
                    .when(show_fill, |d| {
                        let frac = conf.unwrap_or(0.0);
                        d.child(
                            div().absolute().inset(px(1.)).rounded(px(9.5)).child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(frac))
                                    .rounded(px(9.5))
                                    .bg(base_color.opacity(if p.dark { 0.28 } else { 0.24 })),
                            ),
                        )
                    })
                    .when(show_bottom_bar, |d| {
                        let frac = conf.unwrap_or(0.0);
                        d.child(
                            div()
                                .absolute()
                                .bottom(px(2.))
                                .left(px(8.))
                                .right(px(8.))
                                .h(px(2.))
                                .rounded_full()
                                .bg(base_color.opacity(0.18))
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative(frac))
                                        .rounded_full()
                                        .bg(base_color.opacity(0.90)),
                                ),
                        )
                    })
                    .child(div().relative().child(tag.name.clone()))
                    .when(show_pct_text, |d| {
                        d.child(
                            div()
                                .relative()
                                .text_size(px(9.))
                                .text_color(p.text_secondary)
                                .child(conf_pct_label.unwrap_or_default()),
                        )
                    })
                    .when(!read_only, |d| {
                        d.child(
                            div()
                                .id(("sb-pv-chip-x", (cat as u64) * 1000 + ix as u64))
                                .relative()
                                .role(Role::Button)
                                .size(px(14.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.bg(p.pressed))
                                .child(
                                    Icon::new(IconName::X)
                                        .size(px(8.5))
                                        .text_color(p.text_secondary),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.settings.gallery.inspector_edit_mode {
                                        if let Some(d) = this.settings_preview_draft.as_mut() {
                                            d.remove_tag(&rm_name);
                                        }
                                    } else {
                                        this.settings_preview_tags.retain(|t| t.name != rm_name);
                                    }
                                    cx.notify();
                                })),
                        )
                    }),
            );
        }
        tags_preview = tags_preview.child(
            v_flex()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(p.text_tertiary)
                        .child(cat.label()),
                )
                .child(chips),
        );
    }

    tags_preview = tags_preview.child(
        div()
            .pt(px(2.))
            .text_size(px(9.5))
            .text_color(p.text_tertiary)
            .child("Demo preview — edits stay in this session only."),
    );

    let sample_detail_value = |field: InspectorDetailField| -> (&'static str, &'static str) {
        match field {
            InspectorDetailField::Filename => ("Filename", "sunset_walk.mp4"),
            InspectorDetailField::Path => ("Folder / Path", "D:\\Media\\Clips\\sunset_walk.mp4"),
            InspectorDetailField::Dimensions => ("Dimensions", "1920 × 1080"),
            InspectorDetailField::FileSize => ("File Size", "12.4 MB"),
            InspectorDetailField::Format => ("Format", "MP4"),
            InspectorDetailField::Duration => ("Duration", "0:32"),
            InspectorDetailField::DateModified => ("Date Modified", "Dec 29, 2026 14:20"),
            InspectorDetailField::DateTaken => ("Date Taken", "Dec 28, 2026 18:05"),
            InspectorDetailField::TagSource => ("Tag Source", "Manual, Model"),
            InspectorDetailField::ModelUsed => ("Model Used", "PixAI Tagger v1.0"),
            InspectorDetailField::LastTagged => ("Last Tagged", "Dec 31, 2026 15:10"),
        }
    };

    let mut details_preview = v_flex()
        .p(px(9.))
        .gap(px(4.))
        .rounded(radius::MEDIUM)
        .bg(p.tile_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_secondary)
                .child("Details"),
        );
    if gallery.inspector_detail_fields.is_empty() {
        details_preview = details_preview.child(
            div()
                .text_size(px(10.5))
                .text_color(p.text_tertiary)
                .child("No detail fields selected"),
        );
    } else {
        for &field in &gallery.inspector_detail_fields {
            let (k, v) = sample_detail_value(field);
            details_preview = details_preview.child(
                h_flex()
                    .gap(px(6.))
                    .text_size(px(10.5))
                    .child(
                        div()
                            .w(px(76.))
                            .flex_shrink_0()
                            .text_color(p.text_tertiary)
                            .child(k),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(p.text)
                            .child(v),
                    ),
            );
        }
    }

    v_flex()
        .w(px(292.))
        .flex_shrink_0()
        .p(px(12.))
        .gap(px(9.))
        .rounded(radius::MEDIUM)
        .bg(p.sidebar_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_secondary)
                .child("INSPECTOR"),
        )
        .child(media_frame)
        .child(if summary_parts.is_empty() {
            div()
                .text_xs()
                .text_color(p.text_tertiary)
                .child("Summary metadata hidden")
                .into_any_element()
        } else {
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_secondary)
                .child(summary_parts.join(" • "))
                .into_any_element()
        })
        .when(!rows.is_empty() || show_more, |d| d.child(qa_preview))
        .child(tags_preview)
        .child(
            h_flex()
                .p(px(9.))
                .justify_between()
                .items_center()
                .rounded(radius::MEDIUM)
                .bg(p.tile_bg)
                .border(BORDER)
                .border_color(p.border)
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child("Captions"),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(p.text_tertiary)
                        .child("+ Add"),
                ),
        )
        .child(details_preview)
        .into_any_element()
}

fn render_sidebar_section(
    shell: &SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let gallery = &shell.settings.gallery;
    let is_fill = gallery.inspector_preview_scale == InspectorPreviewScaleMode::Fill;
    let max_h = gallery.inspector_preview_max_height.clamp(160, 520);
    let preview_corner_px = gallery.inspector_preview_corner_radius.min(24);

    let preview_card = section_card(
        "Media Preview",
        Some("Control image & video framing and corner roundness inside the Inspector".to_string()),
        p,
    )
    .child(
        h_flex()
            .gap(px(8.))
            .items_center()
            .flex_wrap()
            .child(
                div()
                    .w(px(104.))
                    .text_xs()
                    .text_color(p.text_secondary)
                    .child("Scale mode"),
            )
            .children(InspectorPreviewScaleMode::ALL.iter().map(|&mode| {
                choice_pill(
                    ("sb-scale", mode as u64),
                    mode.label(),
                    gallery.inspector_preview_scale == mode,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        this.settings.gallery.inspector_preview_scale = mode;
                        this.persist_settings();
                        cx.notify();
                    }),
                )
            })),
    )
    .child(
        h_flex()
            .gap(px(8.))
            .items_center()
            .flex_wrap()
            .when(is_fill, |d| d.opacity(0.42))
            .child(
                div()
                    .w(px(104.))
                    .text_xs()
                    .text_color(p.text_secondary)
                    .child("Max height"),
            )
            .child(numeric_slider_control(
                "sb-max-height",
                max_h,
                160,
                520,
                10,
                is_fill,
                shell.settings_height_slider_bounds.clone(),
                p,
                cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                    this.settings_height_slider_dragging = true;
                    let b = this.settings_height_slider_bounds.get();
                    if f32::from(b.size.width) > 1.0 {
                        let t = ((f32::from(ev.position.x - b.left())) / f32::from(b.size.width))
                            .clamp(0.0, 1.0);
                        this.settings.gallery.inspector_preview_max_height =
                            (160.0 + t * 360.0).round() as u32;
                        cx.notify();
                    }
                }),
                cx.listener(|this, _, _, cx| {
                    let cur = this.settings.gallery.inspector_preview_max_height;
                    this.settings.gallery.inspector_preview_max_height =
                        cur.saturating_sub(10).max(160);
                    this.persist_settings();
                    cx.notify();
                }),
                cx.listener(|this, _, _, cx| {
                    let cur = this.settings.gallery.inspector_preview_max_height;
                    this.settings.gallery.inspector_preview_max_height = (cur + 10).min(520);
                    this.persist_settings();
                    cx.notify();
                }),
            ))
            .child(
                div()
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(radius::SMALL)
                    .bg(p.tile_bg)
                    .border(BORDER)
                    .border_color(p.border)
                    .text_xs()
                    .text_color(p.text)
                    .child(if is_fill {
                        "Fill".to_string()
                    } else {
                        format!("{max_h} px")
                    }),
            ),
    )
    .child(
        h_flex()
            .gap(px(8.))
            .items_center()
            .flex_wrap()
            .child(
                div()
                    .w(px(104.))
                    .text_xs()
                    .text_color(p.text_secondary)
                    .child("Corner roundness"),
            )
            .child(numeric_slider_control(
                "sb-preview-corner",
                preview_corner_px,
                0,
                24,
                1,
                false,
                shell.settings_preview_corner_slider_bounds.clone(),
                p,
                cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                    this.settings_preview_corner_slider_dragging = true;
                    let b = this.settings_preview_corner_slider_bounds.get();
                    if f32::from(b.size.width) > 1.0 {
                        let t = ((f32::from(ev.position.x - b.left())) / f32::from(b.size.width))
                            .clamp(0.0, 1.0);
                        this.settings.gallery.inspector_preview_corner_radius =
                            (t * 24.0).round() as u32;
                        cx.notify();
                    }
                }),
                cx.listener(|this, _, _, cx| {
                    let cur = this.settings.gallery.inspector_preview_corner_radius;
                    this.settings.gallery.inspector_preview_corner_radius = cur.saturating_sub(1);
                    this.persist_settings();
                    cx.notify();
                }),
                cx.listener(|this, _, _, cx| {
                    let cur = this.settings.gallery.inspector_preview_corner_radius;
                    this.settings.gallery.inspector_preview_corner_radius = (cur + 1).min(24);
                    this.persist_settings();
                    cx.notify();
                }),
            ))
            .child(
                div()
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(radius::SMALL)
                    .bg(p.tile_bg)
                    .border(BORDER)
                    .border_color(p.border)
                    .text_xs()
                    .text_color(p.text)
                    .child(format!("{preview_corner_px} px")),
            ),
    );

    let summary_card =
        section_card(
            "Summary Metadata Line",
            Some("Choose which fields appear in the compact line below the preview".to_string()),
            p,
        )
        .child(h_flex().gap(px(6.)).flex_wrap().children(
            InspectorSummaryField::ALL.iter().map(|&field| {
                let active = gallery.inspector_summary_fields.contains(&field);
                h_flex()
                    .id(("sb-sum", field as u64))
                    .role(Role::CheckBox)
                    .h(px(28.))
                    .px(px(10.))
                    .gap(px(6.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .border(BORDER)
                    .border_color(if active { p.selection_border } else { p.border })
                    .bg(if active { p.selection } else { p.tile_bg })
                    .text_xs()
                    .text_color(if active { p.accent } else { p.text_secondary })
                    .cursor_pointer()
                    .hover(|s| s.bg(if active { p.selection } else { p.hover }))
                    .child(
                        Icon::new(if active {
                            IconName::SquareCheck
                        } else {
                            IconName::Square
                        })
                        .size(px(13.)),
                    )
                    .child(field.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let list = &mut this.settings.gallery.inspector_summary_fields;
                        if let Some(pos) = list.iter().position(|f| *f == field) {
                            list.remove(pos);
                        } else {
                            let existing = list.clone();
                            let mut next = Vec::new();
                            for &f in InspectorSummaryField::ALL {
                                if f == field || existing.contains(&f) {
                                    next.push(f);
                                }
                            }
                            *list = next;
                        }
                        this.persist_settings();
                        cx.notify();
                    }))
            }),
        ));

    // Quick Actions multi-row + overflow + hidden editor
    let rows = &gallery.inspector_action_rows;
    let row_count = rows.len();
    let overflow = &gallery.inspector_overflow_actions;
    let hidden_actions: Vec<QuickAction> = QuickAction::ALL
        .iter()
        .copied()
        .filter(|a| !rows.iter().any(|r| r.contains(a)) && !overflow.contains(a))
        .collect();

    let mut qa_card = v_flex()
        .p(px(16.))
        .gap(px(10.))
        .rounded(radius::MEDIUM)
        .bg(p.card_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .gap(px(8.))
                .child(
                    v_flex()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child("Quick Actions"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .child("Drag actions between rows, ⋯ menu, and Hidden actions. Empty ⋯ menu hides automatically."),
                        ),
                )
                .child(
                    h_flex()
                        .gap(px(6.))
                        .child(action_chip(
                            "sb-qa-add-row",
                            "Add Row",
                            IconName::Plus,
                            false,
                            p,
                            cx.listener(|this, _, _, cx| {
                                this.settings.gallery.inspector_action_rows.push(Vec::new());
                                this.settings.gallery.sync_inspector_actions_flat();
                                this.persist_settings();
                                cx.notify();
                            }),
                        ))
                        .child(icon_action_btn(
                            "sb-qa-reset",
                            IconName::RotateCcw,
                            "Reset Quick Actions to defaults",
                            false,
                            false,
                            p,
                            cx.listener(|this, _, _, cx| {
                                this.settings.gallery.inspector_action_rows =
                                    vec![QuickAction::default_inspector()];
                                this.settings.gallery.inspector_overflow_actions =
                                    QuickAction::default_inspector_overflow();
                                this.settings.gallery.sync_inspector_actions_flat();
                                this.persist_settings();
                                cx.notify();
                            }),
                        )),
                ),
        );

    let drag_accent = p.accent;
    let drag_sel_bg = p.selection;
    let drag_sel_border = p.selection_border;
    let drag_card_bg = p.card_bg;
    let drag_border = p.border;
    let drag_fg = p.text;
    let drag_handle_color = p.text_tertiary;

    for (row_ix, actions) in rows.iter().enumerate() {
        let zone = SidebarQaZone::Row(row_ix);
        let mut chips = h_flex().flex_wrap().gap(px(6.));
        for (col_ix, &action) in actions.iter().enumerate() {
            let key_base = (row_ix * 100 + col_ix) as u64;
            let payload = SidebarQaDrag { action, from: zone };
            chips = chips.child(
                h_flex()
                    .id(("sb-qa-chip", key_base))
                    .h(px(28.))
                    .px(px(8.))
                    .gap(px(5.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .bg(p.selection)
                    .border(BORDER)
                    .border_color(p.selection_border)
                    .text_xs()
                    .text_color(p.text)
                    .cursor_grab()
                    .hover(|s| s.bg(p.hover))
                    .on_drag(payload, move |drag, _, _, cx| {
                        cx.new(|_| QaDragPreview {
                            action: drag.action,
                            bg: drag_sel_bg,
                            border: drag_sel_border,
                            fg: drag_fg,
                            accent: drag_accent,
                        })
                    })
                    .drag_over::<SidebarQaDrag>(move |style, _, _, _| {
                        style.border_l_2().border_color(drag_accent)
                    })
                    .on_drop(cx.listener(move |this, drag: &SidebarQaDrag, _, cx| {
                        move_sidebar_action(
                            &mut this.settings.gallery,
                            drag.action,
                            drag.from,
                            zone,
                            Some(col_ix),
                        );
                        this.persist_settings();
                        cx.notify();
                    }))
                    .child(drag_handle_dots(drag_handle_color))
                    .child(
                        Icon::new(crate::quick_actions::action_icon(action))
                            .size(px(12.))
                            .text_color(p.accent),
                    )
                    .child(action.label()),
            );
        }

        qa_card = qa_card.child(
            v_flex()
                .id(("sb-qa-zone-row", row_ix as u64))
                .p(px(9.))
                .gap(px(6.))
                .rounded(radius::SMALL)
                .bg(p.tile_bg)
                .border(BORDER)
                .border_color(p.border)
                .drag_over::<SidebarQaDrag>(move |style, _, _, _| {
                    style
                        .border_color(drag_accent)
                        .bg(drag_sel_bg.opacity(0.45))
                })
                .on_drop(cx.listener(move |this, drag: &SidebarQaDrag, _, cx| {
                    move_sidebar_action(
                        &mut this.settings.gallery,
                        drag.action,
                        drag.from,
                        zone,
                        None,
                    );
                    this.persist_settings();
                    cx.notify();
                }))
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_secondary)
                                .child(format!("Row {}", row_ix + 1)),
                        )
                        .when(row_count > 1, |d| {
                            d.child(
                                div()
                                    .id(("sb-qa-rm-row", row_ix as u64))
                                    .role(Role::Button)
                                    .px(px(6.))
                                    .py(px(2.))
                                    .rounded(radius::SMALL)
                                    .text_xs()
                                    .text_color(p.text_tertiary)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(p.hover).text_color(p.danger))
                                    .child("Remove row")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.settings.gallery.inspector_action_rows.len() > 1
                                            && row_ix
                                                < this.settings.gallery.inspector_action_rows.len()
                                        {
                                            let removed = this
                                                .settings
                                                .gallery
                                                .inspector_action_rows
                                                .remove(row_ix);
                                            for item in removed {
                                                if let Some(first) = this
                                                    .settings
                                                    .gallery
                                                    .inspector_action_rows
                                                    .first_mut()
                                                    && !first.contains(&item)
                                                {
                                                    first.push(item);
                                                }
                                            }
                                            this.settings.gallery.sync_inspector_actions_flat();
                                            this.persist_settings();
                                            cx.notify();
                                        }
                                    })),
                            )
                        }),
                )
                .child(if actions.is_empty() {
                    div()
                        .py(px(4.))
                        .text_xs()
                        .text_color(p.text_tertiary)
                        .child("Empty row — drag actions here")
                        .into_any_element()
                } else {
                    chips.into_any_element()
                }),
        );
    }

    let mut ov_chips = h_flex().flex_wrap().gap(px(6.));
    for (ix, &action) in overflow.iter().enumerate() {
        let payload = SidebarQaDrag {
            action,
            from: SidebarQaZone::Overflow,
        };
        ov_chips = ov_chips.child(
            h_flex()
                .id(("sb-ov-chip", ix as u64))
                .h(px(28.))
                .px(px(8.))
                .gap(px(5.))
                .items_center()
                .rounded(radius::SMALL)
                .bg(p.card_bg)
                .border(BORDER)
                .border_color(p.border)
                .text_xs()
                .text_color(p.text)
                .cursor_grab()
                .hover(|s| s.bg(p.hover))
                .on_drag(payload, move |drag, _, _, cx| {
                    cx.new(|_| QaDragPreview {
                        action: drag.action,
                        bg: drag_card_bg,
                        border: drag_sel_border,
                        fg: drag_fg,
                        accent: drag_accent,
                    })
                })
                .drag_over::<SidebarQaDrag>(move |style, _, _, _| {
                    style.border_l_2().border_color(drag_accent)
                })
                .on_drop(cx.listener(move |this, drag: &SidebarQaDrag, _, cx| {
                    move_sidebar_action(
                        &mut this.settings.gallery,
                        drag.action,
                        drag.from,
                        SidebarQaZone::Overflow,
                        Some(ix),
                    );
                    this.persist_settings();
                    cx.notify();
                }))
                .child(drag_handle_dots(drag_handle_color))
                .child(
                    Icon::new(crate::quick_actions::action_icon(action))
                        .size(px(12.))
                        .text_color(p.text_secondary),
                )
                .child(action.label()),
        );
    }

    qa_card = qa_card.child(
        v_flex()
            .id("sb-qa-zone-overflow")
            .p(px(9.))
            .gap(px(6.))
            .rounded(radius::SMALL)
            .bg(p.tile_bg)
            .border(BORDER)
            .border_color(p.border)
            .drag_over::<SidebarQaDrag>(move |style, _, _, _| {
                style
                    .border_color(drag_accent)
                    .bg(drag_sel_bg.opacity(0.45))
            })
            .on_drop(cx.listener(|this, drag: &SidebarQaDrag, _, cx| {
                move_sidebar_action(
                    &mut this.settings.gallery,
                    drag.action,
                    drag.from,
                    SidebarQaZone::Overflow,
                    None,
                );
                this.persist_settings();
                cx.notify();
            }))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_secondary)
                    .child("⋯ Overflow Menu"),
            )
            .child(if overflow.is_empty() {
                div()
                    .py(px(4.))
                    .text_xs()
                    .text_color(p.text_tertiary)
                    .child("Empty — drag actions here (⋯ button stays hidden when empty)")
                    .into_any_element()
            } else {
                ov_chips.into_any_element()
            }),
    );

    let mut hidden_chips = h_flex().flex_wrap().gap(px(6.));
    for action in &hidden_actions {
        let action = *action;
        let payload = SidebarQaDrag {
            action,
            from: SidebarQaZone::Hidden,
        };
        hidden_chips = hidden_chips.child(
            h_flex()
                .id(("sb-hid-chip", action as u64))
                .h(px(28.))
                .px(px(8.))
                .gap(px(5.))
                .items_center()
                .rounded(radius::SMALL)
                .bg(p.card_bg)
                .border(BORDER)
                .border_color(p.border)
                .text_xs()
                .text_color(p.text_secondary)
                .cursor_grab()
                .hover(|s| s.bg(p.hover).text_color(p.text))
                .on_drag(payload, move |drag, _, _, cx| {
                    cx.new(|_| QaDragPreview {
                        action: drag.action,
                        bg: drag_card_bg,
                        border: drag_border,
                        fg: drag_fg,
                        accent: drag_accent,
                    })
                })
                .child(drag_handle_dots(drag_handle_color))
                .child(Icon::new(crate::quick_actions::action_icon(action)).size(px(12.)))
                .child(action.label()),
        );
    }

    qa_card = qa_card.child(
        v_flex()
            .id("sb-qa-zone-hidden")
            .p(px(9.))
            .gap(px(6.))
            .rounded(radius::SMALL)
            .bg(p.tile_bg.opacity(0.65))
            .border(BORDER)
            .border_dashed()
            .border_color(p.border)
            .drag_over::<SidebarQaDrag>(move |style, _, _, _| {
                style
                    .border_color(drag_accent)
                    .bg(drag_sel_bg.opacity(0.45))
            })
            .on_drop(cx.listener(|this, drag: &SidebarQaDrag, _, cx| {
                move_sidebar_action(
                    &mut this.settings.gallery,
                    drag.action,
                    drag.from,
                    SidebarQaZone::Hidden,
                    None,
                );
                this.persist_settings();
                cx.notify();
            }))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_secondary)
                    .child("Hidden actions"),
            )
            .child(if hidden_actions.is_empty() {
                div()
                    .py(px(4.))
                    .text_xs()
                    .text_color(p.text_tertiary)
                    .child("Drop actions here to hide them")
                    .into_any_element()
            } else {
                hidden_chips.into_any_element()
            }),
    );

    // Tags section: Edit Mode toggle + drag-and-drop category order + category colors
    let order = &gallery.inspector_tag_category_order;
    let editing_cat = shell.settings_tag_color_cat;
    let mut tags_card = section_card(
        "Tags Section",
        Some("Toggle Edit Mode, drag to reorder tag categories, and customize badge colors".to_string()),
        p,
    )
    .child(
        h_flex()
            .p(px(10.))
            .justify_between()
            .items_center()
            .gap(px(12.))
            .rounded(radius::SMALL)
            .bg(p.tile_bg)
            .border(BORDER)
            .border_color(p.border)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("Edit Mode"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.text_secondary)
                            .child("Keep tags and rating read-only until you click Edit. Save writes changes to the .seiri.json sidecar."),
                    ),
            )
            .child(fluent_switch(
                "sb-edit-mode-toggle",
                gallery.inspector_edit_mode,
                p,
                cx.listener(|this, _, _, cx| {
                    this.settings.gallery.inspector_edit_mode =
                        !this.settings.gallery.inspector_edit_mode;
                    this.preview_tag_draft = None;
                    this.preview_add_tag_open = false;
                    this.settings_preview_draft = None;
                    this.settings_preview_add_tag_open = false;
                    this.persist_settings();
                    cx.notify();
                }),
            )),
    );

    let conf_dropdown_bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
    let conf_dropdown_paint = conf_dropdown_bounds.clone();
    tags_card = tags_card.child(
        h_flex()
            .p(px(10.))
            .justify_between()
            .items_center()
            .gap(px(12.))
            .rounded(radius::SMALL)
            .bg(p.tile_bg)
            .border(BORDER)
            .border_color(p.border)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("Confidence Bars"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.text_secondary)
                            .child("Show AI confidence scores as a bar on single-image tag chips. Use the % button beside Edit to toggle percentages."),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .flex_shrink_0()
                    .child(
                        h_flex()
                            .id("sb-conf-style-select")
                            .role(Role::Button)
                            .relative()
                            .h(px(28.))
                            .px(px(10.))
                            .gap(px(6.))
                            .items_center()
                            .rounded(radius::SMALL)
                            .bg(p.hover)
                            .border(BORDER)
                            .border_color(p.border)
                            .text_xs()
                            .text_color(if gallery.inspector_show_confidence_bars {
                                p.text
                            } else {
                                p.text_tertiary
                            })
                            .when(gallery.inspector_show_confidence_bars, |d| {
                                d.cursor_pointer().hover(|s| s.bg(p.pressed)).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        let b = conf_dropdown_bounds.get();
                                        let pos = gpui::point(b.left(), b.bottom() + px(4.));
                                        let entity = cx.entity().downgrade();
                                        let current =
                                            this.settings.gallery.inspector_confidence_bar_style;
                                        let items = TagConfidenceBarStyle::ALL
                                            .iter()
                                            .copied()
                                            .map(|style| {
                                                let ent = entity.clone();
                                                let mut item = MenuItem::action(
                                                    style.label(),
                                                    None,
                                                    move |_, cx| {
                                                        let _ = ent.update(cx, |shell, cx| {
                                                            shell
                                                                .settings
                                                                .gallery
                                                                .inspector_confidence_bar_style =
                                                                style;
                                                            shell.persist_settings();
                                                            cx.notify();
                                                        });
                                                    },
                                                );
                                                if let MenuItem::Action { checked, .. } = &mut item
                                                {
                                                    *checked = style == current;
                                                }
                                                item
                                            })
                                            .collect();
                                        this.open_popover = None;
                                        this.open_menu =
                                            Some(OpenMenu::new(pos, items).with_width(px(140.)));
                                        cx.notify();
                                    }),
                                )
                            })
                            .child(gallery.inspector_confidence_bar_style.label())
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(icon::XS)
                                    .text_color(p.text_secondary),
                            )
                            .child(
                                canvas(
                                    move |b, _, _| conf_dropdown_paint.set(b),
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            ),
                    )
                    .child(fluent_switch(
                        "sb-conf-bars-toggle",
                        gallery.inspector_show_confidence_bars,
                        p,
                        cx.listener(|this, _, _, cx| {
                            this.settings.gallery.inspector_show_confidence_bars =
                                !this.settings.gallery.inspector_show_confidence_bars;
                            this.persist_settings();
                            cx.notify();
                        }),
                    )),
            ),
    );

    tags_card = tags_card.child(
        h_flex()
            .p(px(10.))
            .justify_between()
            .items_center()
            .gap(px(12.))
            .rounded(radius::SMALL)
            .bg(p.tile_bg)
            .border(BORDER)
            .border_color(p.border)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("Tag Sort Order"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.text_secondary)
                            .child("Sort chips inside each category alphabetically or by highest AI confidence."),
                    ),
            )
            .child(h_flex().gap(px(6.)).flex_shrink_0().children(
                TagSortOrder::ALL.iter().copied().map(|order| {
                    choice_pill(
                        ("sb-tag-sort", order as u64),
                        order.label(),
                        gallery.inspector_tag_sort == order,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            this.settings.gallery.inspector_tag_sort = order;
                            this.persist_settings();
                            cx.notify();
                        }),
                    )
                }),
            )),
    );

    for (ix, &cat) in order.iter().enumerate() {
        let cat_color = configured_category_color(cat, gallery, p);
        let has_custom = gallery.tag_category_colors.contains_key(&cat);
        let is_picking = editing_cat == Some(cat);
        let cat_drag = TagCategoryDrag {
            category: cat,
            from_index: ix,
        };
        let cat_label = cat.label();

        tags_card = tags_card.child(
            v_flex()
                .id(("sb-tag-row", cat as u64))
                .p(px(8.))
                .gap(px(6.))
                .rounded(radius::SMALL)
                .bg(p.tile_bg)
                .border(BORDER)
                .border_color(if is_picking {
                    p.selection_border
                } else {
                    p.border
                })
                .cursor_grab()
                .on_drag(cat_drag, move |_, _, _, cx| {
                    cx.new(|_| CatDragPreview {
                        label: cat_label,
                        color: cat_color,
                        bg: drag_card_bg,
                        border: drag_sel_border,
                        fg: drag_fg,
                    })
                })
                .drag_over::<TagCategoryDrag>(move |style, _, _, _| {
                    style.border_t_2().border_color(drag_accent)
                })
                .on_drop(cx.listener(move |this, drag: &TagCategoryDrag, _, cx| {
                    reorder_tag_category(
                        &mut this.settings.gallery.inspector_tag_category_order,
                        drag.from_index,
                        ix,
                    );
                    this.persist_settings();
                    cx.notify();
                }))
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .items_center()
                                .child(drag_handle_dots(drag_handle_color))
                                .child(
                                    div()
                                        .size(px(14.))
                                        .rounded_full()
                                        .bg(cat_color)
                                        .border(BORDER)
                                        .border_color(p.border),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.text)
                                        .child(cat_label),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap(px(4.))
                                .items_center()
                                .child(
                                    h_flex()
                                        .id(("sb-tag-col", cat as u64))
                                        .role(Role::Button)
                                        .h(px(22.))
                                        .px(px(7.))
                                        .gap(px(4.))
                                        .items_center()
                                        .rounded(radius::SMALL)
                                        .bg(if is_picking { p.selection } else { p.card_bg })
                                        .border(BORDER)
                                        .border_color(if is_picking {
                                            p.selection_border
                                        } else {
                                            p.border
                                        })
                                        .text_xs()
                                        .text_color(p.text_secondary)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(p.hover).text_color(p.text))
                                        .child(Icon::new(IconName::Palette).size(px(11.)))
                                        .child("Color")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if this.settings_tag_color_cat == Some(cat) {
                                                this.settings_tag_color_cat = None;
                                            } else {
                                                this.settings_tag_color_cat = Some(cat);
                                                let cur = this
                                                    .settings
                                                    .gallery
                                                    .tag_category_colors
                                                    .get(&cat)
                                                    .cloned()
                                                    .unwrap_or_default();
                                                this.settings_tag_color_input.update(
                                                    cx,
                                                    |s, cx| {
                                                        s.set_value(&cur, window, cx);
                                                    },
                                                );
                                            }
                                            cx.notify();
                                        })),
                                )
                                .when(has_custom, |d| {
                                    d.child(small_icon_step_btn(
                                        ("sb-tag-rst", cat as u64),
                                        IconName::RotateCcw,
                                        "Reset category color",
                                        false,
                                        p,
                                        cx.listener(move |this, _, _, cx| {
                                            this.settings.gallery.tag_category_colors.remove(&cat);
                                            this.persist_settings();
                                            cx.notify();
                                        }),
                                    ))
                                }),
                        ),
                )
                .when(is_picking, |d| {
                    d.child(
                        v_flex()
                            .pt(px(4.))
                            .gap(px(6.))
                            .child(h_flex().gap(px(6.)).flex_wrap().items_center().children(
                                TAG_COLOR_SWATCHES.iter().enumerate().map(|(s_ix, &hex)| {
                                    let swatch_c = themes::parse_hex(hex).unwrap_or(p.accent);
                                    div()
                                        .id(("sb-tag-sw", (cat as u64) * 20 + s_ix as u64))
                                        .role(Role::Button)
                                        .size(px(20.))
                                        .rounded_full()
                                        .bg(swatch_c)
                                        .border(BORDER)
                                        .border_color(p.border)
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.settings
                                                .gallery
                                                .tag_category_colors
                                                .insert(cat, hex.to_string());
                                            this.settings_tag_color_input
                                                .update(cx, |s, cx| s.set_value(hex, window, cx));
                                            this.persist_settings();
                                            cx.notify();
                                        }))
                                }),
                            ))
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .items_center()
                                    .child(div().w(px(140.)).child(Input::new(
                                        &shell.settings_tag_color_input,
                                        accent_input_menu,
                                    )))
                                    .child(action_chip(
                                        ("sb-tag-hex-apply", cat as u64),
                                        "Apply",
                                        IconName::Check,
                                        false,
                                        p,
                                        cx.listener(move |this, _, _, cx| {
                                            let val = this
                                                .settings_tag_color_input
                                                .read(cx)
                                                .value()
                                                .trim()
                                                .to_string();
                                            if let Some(rgb24) =
                                                seiri_ui::accent::parse_hex_rgb(&val)
                                            {
                                                let norm = seiri_ui::accent::to_hex_rgb(rgb24);
                                                this.settings
                                                    .gallery
                                                    .tag_category_colors
                                                    .insert(cat, norm);
                                                this.persist_settings();
                                                cx.notify();
                                            } else {
                                                this.status_notice = Some(
                                                    "Enter a valid #RRGGBB hex color".to_string(),
                                                );
                                                cx.notify();
                                            }
                                        }),
                                    )),
                            ),
                    )
                }),
        );
    }

    let details_card = section_card(
        "Details Section",
        Some("Choose which information fields appear in the Inspector's Details card".to_string()),
        p,
    )
    .child(
        h_flex()
            .gap(px(6.))
            .flex_wrap()
            .children(InspectorDetailField::ALL.iter().map(|&field| {
                let active = gallery.inspector_detail_fields.contains(&field);
                h_flex()
                    .id(("sb-det", field as u64))
                    .role(Role::CheckBox)
                    .h(px(28.))
                    .px(px(10.))
                    .gap(px(6.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .border(BORDER)
                    .border_color(if active { p.selection_border } else { p.border })
                    .bg(if active { p.selection } else { p.tile_bg })
                    .text_xs()
                    .text_color(if active { p.accent } else { p.text_secondary })
                    .cursor_pointer()
                    .hover(|s| s.bg(if active { p.selection } else { p.hover }))
                    .child(
                        Icon::new(if active {
                            IconName::SquareCheck
                        } else {
                            IconName::Square
                        })
                        .size(px(13.)),
                    )
                    .child(field.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let list = &mut this.settings.gallery.inspector_detail_fields;
                        if let Some(pos) = list.iter().position(|f| *f == field) {
                            list.remove(pos);
                        } else {
                            let existing = list.clone();
                            let mut next = Vec::new();
                            for &f in InspectorDetailField::ALL {
                                if f == field || existing.contains(&f) {
                                    next.push(f);
                                }
                            }
                            *list = next;
                        }
                        this.persist_settings();
                        cx.notify();
                    }))
            })),
    );

    h_flex()
        .max_w(px(880.))
        .gap(px(18.))
        .items_start()
        .child(render_inspector_live_preview(shell, p, cx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(12.))
                .child(preview_card)
                .child(summary_card)
                .child(qa_card)
                .child(tags_card)
                .child(details_card),
        )
        .into_any_element()
}

fn render_floating_bar_preview(gallery: &GallerySettings, p: &Palette) -> AnyElement {
    let bar_bg = floating_bar_bg_color(&gallery.floating_bar_bg, p);
    let icon_bg = gallery.floating_bar_icon_bg;
    let show_more = !gallery.selection_bar_overflow_actions.is_empty();
    let hidden_by_policy = gallery.when_inspector_open == InspectorActionBarMode::HideFloatingBar;

    let tile_block = |h: f32| {
        div()
            .w_full()
            .h(px(h))
            .rounded(radius::SMALL)
            .bg(p.hover.opacity(0.6))
            .border(BORDER)
            .border_color(p.divider.opacity(0.6))
    };

    let backdrop_grid = h_flex()
        .size_full()
        .p(px(10.))
        .gap(px(8.))
        .items_start()
        .child(
            v_flex()
                .flex_1()
                .gap(px(8.))
                .child(tile_block(56.))
                .child(tile_block(82.)),
        )
        .child(
            v_flex()
                .flex_1()
                .gap(px(8.))
                .child(tile_block(78.))
                .child(tile_block(64.)),
        )
        .child(
            v_flex()
                .flex_1()
                .gap(px(8.))
                .child(tile_block(48.))
                .child(tile_block(92.)),
        )
        .child(
            v_flex()
                .flex_1()
                .gap(px(8.))
                .child(tile_block(72.))
                .child(tile_block(68.)),
        );

    let mut bar = h_flex()
        .px(px(10.))
        .py(px(5.))
        .gap(px(4.))
        .items_center()
        .rounded(radius::MEDIUM)
        .bg(bar_bg)
        .border(BORDER)
        .border_color(p.border)
        .shadow_md()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.accent)
                .px(px(4.))
                .child("1 selected"),
        )
        .child(div().w(px(1.)).h(px(18.)).mx(px(2.)).bg(p.divider));

    for &action in &gallery.selection_bar_actions {
        let danger = matches!(
            action,
            QuickAction::MoveToTrash | QuickAction::DeletePermanently
        );
        bar = bar.child(
            h_flex()
                .size(px(30.))
                .justify_center()
                .items_center()
                .rounded(radius::SMALL)
                .when(icon_bg, |d| {
                    d.border(BORDER).border_color(p.border).bg(p.tile_bg)
                })
                .child(
                    Icon::new(crate::quick_actions::action_icon(action))
                        .size(icon::SM)
                        .text_color(if danger { p.danger } else { p.text }),
                ),
        );
    }

    if show_more {
        bar = bar.child(
            h_flex()
                .size(px(30.))
                .justify_center()
                .items_center()
                .rounded(radius::SMALL)
                .when(icon_bg, |d| {
                    d.border(BORDER).border_color(p.border).bg(p.tile_bg)
                })
                .child(
                    Icon::new(IconName::Ellipsis)
                        .size(icon::SM)
                        .text_color(p.text_secondary),
                ),
        );
    }

    bar = bar
        .child(div().w(px(1.)).h(px(18.)).mx(px(2.)).bg(p.divider))
        .child(
            h_flex()
                .size(px(28.))
                .justify_center()
                .items_center()
                .rounded(radius::SMALL)
                .child(
                    Icon::new(IconName::X)
                        .size(icon::XS)
                        .text_color(p.text_secondary),
                ),
        );

    div()
        .relative()
        .w_full()
        .h(px(188.))
        .rounded(radius::MEDIUM)
        .overflow_hidden()
        .bg(p.content_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(backdrop_grid)
        .when(hidden_by_policy, |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(10.))
                    .right(px(10.))
                    .child(small_badge("Hidden when Inspector open", false, p)),
            )
        })
        .child(
            div()
                .absolute()
                .bottom(px(22.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(bar),
        )
        .into_any_element()
}

fn render_floating_bar_section(
    shell: &SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let gallery = &shell.settings.gallery;
    let mode = gallery.when_inspector_open;
    let main_actions = &gallery.selection_bar_actions;
    let overflow_actions = &gallery.selection_bar_overflow_actions;
    let hidden_actions: Vec<QuickAction> = QuickAction::ALL
        .iter()
        .copied()
        .filter(|a| !main_actions.contains(a) && !overflow_actions.contains(a))
        .collect();

    let preview_card = section_card(
        "Floating Action Bar Preview",
        Some("Live preview of the selection bar centered over the gallery".to_string()),
        p,
    )
    .child(render_floating_bar_preview(gallery, p));

    let policy_card = section_card(
        "When Sidebar is Open",
        Some("Avoid duplicate action rows while both an item is selected and the Inspector is visible".to_string()),
        p,
    )
    .child(h_flex().gap(px(8.)).flex_wrap().children(
        InspectorActionBarMode::ALL.iter().map(|&opt| {
            choice_pill(
                ("fb-when-insp", opt as u64),
                opt.label(),
                mode == opt,
                p,
                cx.listener(move |this, _, _, cx| {
                    this.settings.gallery.when_inspector_open = opt;
                    this.persist_settings();
                    cx.notify();
                }),
            )
        }),
    ));

    let fb_accent = p.accent;
    let fb_sel_bg = p.selection;
    let fb_sel_border = p.selection_border;
    let fb_card_bg = p.card_bg;
    let fb_border = p.border;
    let fb_fg = p.text;
    let fb_handle_color = p.text_tertiary;

    let mut main_chips = h_flex().flex_wrap().gap(px(6.));
    for (ix, &action) in main_actions.iter().enumerate() {
        let payload = FloatingBarQaDrag {
            action,
            from: FloatingBarQaZone::Main,
        };
        main_chips = main_chips.child(
            h_flex()
                .id(("fb-main-chip", ix as u64))
                .h(px(28.))
                .px(px(8.))
                .gap(px(5.))
                .items_center()
                .rounded(radius::SMALL)
                .bg(p.selection)
                .border(BORDER)
                .border_color(p.selection_border)
                .text_xs()
                .text_color(p.text)
                .cursor_grab()
                .hover(|s| s.bg(p.hover))
                .on_drag(payload, move |drag, _, _, cx| {
                    cx.new(|_| QaDragPreview {
                        action: drag.action,
                        bg: fb_sel_bg,
                        border: fb_sel_border,
                        fg: fb_fg,
                        accent: fb_accent,
                    })
                })
                .drag_over::<FloatingBarQaDrag>(move |style, _, _, _| {
                    style.border_l_2().border_color(fb_accent)
                })
                .on_drop(cx.listener(move |this, drag: &FloatingBarQaDrag, _, cx| {
                    move_floating_action(
                        &mut this.settings.gallery,
                        drag.action,
                        drag.from,
                        FloatingBarQaZone::Main,
                        Some(ix),
                    );
                    this.persist_settings();
                    cx.notify();
                }))
                .child(drag_handle_dots(fb_handle_color))
                .child(
                    Icon::new(crate::quick_actions::action_icon(action))
                        .size(px(12.))
                        .text_color(p.accent),
                )
                .child(action.label()),
        );
    }

    let mut ov_chips = h_flex().flex_wrap().gap(px(6.));
    for (ix, &action) in overflow_actions.iter().enumerate() {
        let payload = FloatingBarQaDrag {
            action,
            from: FloatingBarQaZone::Overflow,
        };
        ov_chips = ov_chips.child(
            h_flex()
                .id(("fb-ov-chip", ix as u64))
                .h(px(28.))
                .px(px(8.))
                .gap(px(5.))
                .items_center()
                .rounded(radius::SMALL)
                .bg(p.card_bg)
                .border(BORDER)
                .border_color(p.border)
                .text_xs()
                .text_color(p.text)
                .cursor_grab()
                .hover(|s| s.bg(p.hover))
                .on_drag(payload, move |drag, _, _, cx| {
                    cx.new(|_| QaDragPreview {
                        action: drag.action,
                        bg: fb_card_bg,
                        border: fb_sel_border,
                        fg: fb_fg,
                        accent: fb_accent,
                    })
                })
                .drag_over::<FloatingBarQaDrag>(move |style, _, _, _| {
                    style.border_l_2().border_color(fb_accent)
                })
                .on_drop(cx.listener(move |this, drag: &FloatingBarQaDrag, _, cx| {
                    move_floating_action(
                        &mut this.settings.gallery,
                        drag.action,
                        drag.from,
                        FloatingBarQaZone::Overflow,
                        Some(ix),
                    );
                    this.persist_settings();
                    cx.notify();
                }))
                .child(drag_handle_dots(fb_handle_color))
                .child(
                    Icon::new(crate::quick_actions::action_icon(action))
                        .size(px(12.))
                        .text_color(p.text_secondary),
                )
                .child(action.label()),
        );
    }

    let mut hidden_chips = h_flex().flex_wrap().gap(px(6.));
    for action in &hidden_actions {
        let action = *action;
        let payload = FloatingBarQaDrag {
            action,
            from: FloatingBarQaZone::Hidden,
        };
        hidden_chips = hidden_chips.child(
            h_flex()
                .id(("fb-hid-chip", action as u64))
                .h(px(28.))
                .px(px(8.))
                .gap(px(5.))
                .items_center()
                .rounded(radius::SMALL)
                .bg(p.card_bg)
                .border(BORDER)
                .border_color(p.border)
                .text_xs()
                .text_color(p.text_secondary)
                .cursor_grab()
                .hover(|s| s.bg(p.hover).text_color(p.text))
                .on_drag(payload, move |drag, _, _, cx| {
                    cx.new(|_| QaDragPreview {
                        action: drag.action,
                        bg: fb_card_bg,
                        border: fb_border,
                        fg: fb_fg,
                        accent: fb_accent,
                    })
                })
                .child(drag_handle_dots(fb_handle_color))
                .child(Icon::new(crate::quick_actions::action_icon(action)).size(px(12.)))
                .child(action.label()),
        );
    }

    let actions_card = v_flex()
        .p(px(16.))
        .gap(px(10.))
        .rounded(radius::MEDIUM)
        .bg(p.card_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .child(
                    v_flex()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child("Actions & Order"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .child("Drag actions between Main Bar, ⋯ menu, and Hidden actions. Empty ⋯ menu hides automatically."),
                        ),
                )
                .child(icon_action_btn(
                    "fb-qa-reset",
                    IconName::RotateCcw,
                    "Reset Floating Bar actions to defaults",
                    false,
                    false,
                    p,
                    cx.listener(|this, _, _, cx| {
                        this.settings.gallery.selection_bar_actions =
                            QuickAction::default_selection_bar();
                        this.settings.gallery.selection_bar_overflow_actions =
                            QuickAction::default_selection_bar_overflow();
                        this.persist_settings();
                        cx.notify();
                    }),
                )),
        )
        .child(
            v_flex()
                .id("fb-qa-zone-main")
                .p(px(10.))
                .gap(px(6.))
                .rounded(radius::SMALL)
                .bg(p.tile_bg)
                .border(BORDER)
                .border_color(p.border)
                .drag_over::<FloatingBarQaDrag>(move |style, _, _, _| {
                    style.border_color(fb_accent).bg(fb_sel_bg.opacity(0.45))
                })
                .on_drop(cx.listener(|this, drag: &FloatingBarQaDrag, _, cx| {
                    move_floating_action(
                        &mut this.settings.gallery,
                        drag.action,
                        drag.from,
                        FloatingBarQaZone::Main,
                        None,
                    );
                    this.persist_settings();
                    cx.notify();
                }))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child("Main Bar"),
                )
                .child(if main_actions.is_empty() {
                    div()
                        .py(px(4.))
                        .text_xs()
                        .text_color(p.text_tertiary)
                        .child("Empty — drag actions here")
                        .into_any_element()
                } else {
                    main_chips.into_any_element()
                }),
        )
        .child(
            v_flex()
                .id("fb-qa-zone-overflow")
                .p(px(10.))
                .gap(px(6.))
                .rounded(radius::SMALL)
                .bg(p.tile_bg)
                .border(BORDER)
                .border_color(p.border)
                .drag_over::<FloatingBarQaDrag>(move |style, _, _, _| {
                    style.border_color(fb_accent).bg(fb_sel_bg.opacity(0.45))
                })
                .on_drop(cx.listener(|this, drag: &FloatingBarQaDrag, _, cx| {
                    move_floating_action(
                        &mut this.settings.gallery,
                        drag.action,
                        drag.from,
                        FloatingBarQaZone::Overflow,
                        None,
                    );
                    this.persist_settings();
                    cx.notify();
                }))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child("⋯ Overflow Menu"),
                )
                .child(if overflow_actions.is_empty() {
                    div()
                        .py(px(4.))
                        .text_xs()
                        .text_color(p.text_tertiary)
                        .child("Empty — drag actions here (⋯ button stays hidden when empty)")
                        .into_any_element()
                } else {
                    ov_chips.into_any_element()
                }),
        )
        .child(
            v_flex()
                .id("fb-qa-zone-hidden")
                .p(px(10.))
                .gap(px(6.))
                .rounded(radius::SMALL)
                .bg(p.tile_bg.opacity(0.65))
                .border(BORDER)
                .border_dashed()
                .border_color(p.border)
                .drag_over::<FloatingBarQaDrag>(move |style, _, _, _| {
                    style.border_color(fb_accent).bg(fb_sel_bg.opacity(0.45))
                })
                .on_drop(cx.listener(|this, drag: &FloatingBarQaDrag, _, cx| {
                    move_floating_action(
                        &mut this.settings.gallery,
                        drag.action,
                        drag.from,
                        FloatingBarQaZone::Hidden,
                        None,
                    );
                    this.persist_settings();
                    cx.notify();
                }))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_secondary)
                        .child("Hidden actions"),
                )
                .child(if hidden_actions.is_empty() {
                    div()
                        .py(px(4.))
                        .text_xs()
                        .text_color(p.text_tertiary)
                        .child("Drop actions here to hide them")
                        .into_any_element()
                } else {
                    hidden_chips.into_any_element()
                }),
        );

    let bg_card = section_card(
        "Bar Background & Icon Style",
        Some(
            "Customize the floating bar's background color and whether icons show a button box"
                .to_string(),
        ),
        p,
    )
    .child(
        h_flex()
            .gap(px(8.))
            .flex_wrap()
            .items_center()
            .child(
                div()
                    .w(px(120.))
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_secondary)
                    .child("Bar background"),
            )
            .children(
                FloatingBarBg::PRESETS
                    .iter()
                    .enumerate()
                    .map(|(ix, preset)| {
                        let selected = gallery.floating_bar_bg == *preset;
                        let preset_clone = preset.clone();
                        choice_pill(
                            ("fb-bg-preset", ix as u64),
                            preset.label(),
                            selected,
                            p,
                            cx.listener(move |this, _, window, cx| {
                                this.settings.gallery.floating_bar_bg = preset_clone.clone();
                                this.settings_floating_bg_input
                                    .update(cx, |s, cx| s.set_value("", window, cx));
                                this.persist_settings();
                                cx.notify();
                            }),
                        )
                    }),
            ),
    )
    .child(
        h_flex()
            .gap(px(8.))
            .flex_wrap()
            .items_center()
            .child(div().w(px(120.)))
            .children(FLOATING_BG_SWATCHES.iter().enumerate().map(|(ix, &hex)| {
                let swatch_c = themes::parse_hex(hex).unwrap_or(p.card_bg);
                let active = matches!(
                    &gallery.floating_bar_bg,
                    FloatingBarBg::Custom(cur) if cur.eq_ignore_ascii_case(hex)
                );
                div()
                    .id(("fb-bg-sw", ix as u64))
                    .role(Role::Button)
                    .size(px(22.))
                    .rounded_full()
                    .bg(swatch_c)
                    .border(if active { px(2.) } else { BORDER })
                    .border_color(if active { p.accent } else { p.border })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.settings.gallery.floating_bar_bg =
                            FloatingBarBg::Custom(hex.to_string());
                        this.settings_floating_bg_input
                            .update(cx, |s, cx| s.set_value(hex, window, cx));
                        this.persist_settings();
                        cx.notify();
                    }))
            }))
            .child(div().w(px(150.)).child(Input::new(
                &shell.settings_floating_bg_input,
                accent_input_menu,
            )))
            .child(action_chip(
                "fb-bg-apply",
                "Apply",
                IconName::Check,
                false,
                p,
                cx.listener(|this, _, _, cx| {
                    let val = this
                        .settings_floating_bg_input
                        .read(cx)
                        .value()
                        .trim()
                        .to_string();
                    if themes::parse_hex(&val).is_some() {
                        this.settings.gallery.floating_bar_bg = FloatingBarBg::Custom(val);
                        this.persist_settings();
                        cx.notify();
                    } else {
                        this.status_notice =
                            Some("Enter a valid #RRGGBB or #RRGGBBAA hex color".to_string());
                        cx.notify();
                    }
                }),
            ))
            .child(action_chip(
                "fb-bg-reset",
                "Reset",
                IconName::RotateCcw,
                false,
                p,
                cx.listener(|this, _, window, cx| {
                    this.settings.gallery.floating_bar_bg = FloatingBarBg::DefaultSurface;
                    this.settings_floating_bg_input
                        .update(cx, |s, cx| s.set_value("", window, cx));
                    this.persist_settings();
                    cx.notify();
                }),
            )),
    )
    .child(div().w_full().h(px(1.)).bg(p.divider))
    .child(
        h_flex()
            .gap(px(8.))
            .flex_wrap()
            .items_center()
            .child(
                div()
                    .w(px(120.))
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_secondary)
                    .child("Icon background"),
            )
            .child(choice_pill(
                "fb-icon-bg-none",
                "None (Default)",
                !gallery.floating_bar_icon_bg,
                p,
                cx.listener(|this, _, _, cx| {
                    this.settings.gallery.floating_bar_icon_bg = false;
                    this.persist_settings();
                    cx.notify();
                }),
            ))
            .child(choice_pill(
                "fb-icon-bg-box",
                "Button Box",
                gallery.floating_bar_icon_bg,
                p,
                cx.listener(|this, _, _, cx| {
                    this.settings.gallery.floating_bar_icon_bg = true;
                    this.persist_settings();
                    cx.notify();
                }),
            )),
    );

    v_flex()
        .max_w(px(760.))
        .gap(px(14.))
        .child(preview_card)
        .child(policy_card)
        .child(actions_card)
        .child(bg_card)
        .into_any_element()
}

#[derive(Clone, Copy)]
enum ToggleTarget {
    Image,
    Video,
    Captioner,
    Transcriber,
    None,
}

fn target_list_for_mut(
    tagger: &mut seiri_core::TaggerSettings,
    target: ToggleTarget,
) -> Option<&mut Vec<String>> {
    match target {
        ToggleTarget::Image => Some(&mut tagger.enabled_model_ids),
        ToggleTarget::Video => Some(&mut tagger.enabled_video_model_ids),
        ToggleTarget::Captioner => Some(&mut tagger.enabled_captioner_ids),
        ToggleTarget::Transcriber => Some(&mut tagger.enabled_transcriber_ids),
        ToggleTarget::None => None,
    }
}

fn is_enabled_in_target(
    tagger: &seiri_core::TaggerSettings,
    target: ToggleTarget,
    id: &str,
) -> bool {
    let list: &[String] = match target {
        ToggleTarget::Image => &tagger.enabled_model_ids,
        ToggleTarget::Video => &tagger.enabled_video_model_ids,
        ToggleTarget::Captioner => &tagger.enabled_captioner_ids,
        ToggleTarget::Transcriber => &tagger.enabled_transcriber_ids,
        ToggleTarget::None => &[],
    };
    list.iter().any(|x| x.eq_ignore_ascii_case(id))
}

fn small_badge(label: impl Into<gpui::SharedString>, accent: bool, p: &Palette) -> AnyElement {
    div()
        .px(px(6.))
        .py(px(1.))
        .rounded(radius::SMALL)
        .bg(if accent { p.selection } else { p.hover })
        .border(BORDER)
        .border_color(if accent {
            p.selection_border
        } else {
            p.divider
        })
        .text_xs()
        .text_color(if accent { p.accent } else { p.text_secondary })
        .child(label.into())
        .into_any_element()
}

fn model_source_url(entry: &ModelCatalogEntry) -> Option<String> {
    let repo = entry.repo.trim();
    if repo.is_empty() {
        return None;
    }
    if repo.starts_with("https://") || repo.starts_with("http://") {
        return Some(repo.to_string());
    }
    if repo.contains('/') {
        return Some(format!("https://huggingface.co/{repo}"));
    }
    None
}

fn model_recommended_mode(entry: &ModelCatalogEntry) -> &'static str {
    match entry.preprocess {
        PreprocessKind::WhisperGgml | PreprocessKind::NudeNet320 | PreprocessKind::Clip224 => {
            "GPU / CPU"
        }
        _ => "GPU",
    }
}

fn clean_model_description(desc: &str) -> String {
    if let Some(idx) = desc.rfind(" (~")
        && desc.ends_with(").")
    {
        return format!("{}.", desc[..idx].trim_end());
    }
    desc.to_string()
}

fn render_model_grid(cards: Vec<AnyElement>) -> AnyElement {
    let mut rows = v_flex().gap(px(8.));
    let mut iter = cards.into_iter();
    while let Some(first) = iter.next() {
        let second = iter.next();
        rows = rows.child(
            h_flex()
                .gap(px(8.))
                .items_stretch()
                .child(div().flex_1().min_w_0().child(first))
                .child(if let Some(second_card) = second {
                    div().flex_1().min_w_0().child(second_card)
                } else {
                    div().flex_1().min_w_0()
                }),
        );
    }
    rows.into_any_element()
}

fn render_model_row(
    entry: &ModelCatalogEntry,
    id_ns: &str,
    toggle_target: ToggleTarget,
    shell: &SeiriShell,
    models_dir: &std::path::Path,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let ts = &shell.settings.tagger;
    let st = &shell.tagger_ui;
    let is_busy = st.running_job.is_some() || st.active_vlm_whisper_label.is_some();
    let installed = is_model_installed(models_dir, entry);
    let dl_state = st.downloads.get(&entry.id);
    let enabled = is_enabled_in_target(ts, toggle_target, &entry.id);
    let key_hash = seahash_str(&format!("{id_ns}:{}", entry.id));

    let size_txt = if entry.size_bytes > 0 {
        format_bytes(i64::try_from(entry.size_bytes).unwrap_or(i64::MAX))
    } else {
        "Custom".to_string()
    };
    let vram_txt = if entry.approx_vram.trim().is_empty() {
        "Low VRAM".to_string()
    } else {
        entry.approx_vram.clone()
    };
    let mode_txt = model_recommended_mode(entry);

    let dl_frac = dl_state.and_then(|dl| {
        dl.total
            .filter(|&t| t > 0)
            .map(|t| (dl.received as f32 / t as f32).clamp(0.0, 1.0))
    });
    let status_badge = if let Some(dl) = dl_state {
        let label = match dl.total {
            Some(t) if t > 0 => {
                let pct = ((dl.received as f64 / t as f64) * 100.0).clamp(0.0, 100.0);
                format!("Downloading {pct:.0}%")
            }
            _ => "Downloading…".to_string(),
        };
        small_badge(label, true, p)
    } else if installed && enabled {
        small_badge("Active", true, p)
    } else if installed {
        status_pill_green("Installed")
    } else {
        small_badge("Not installed", false, p)
    };

    let entry_dl = entry.clone();
    let entry_del = entry.clone();
    let id_enable = entry.id.clone();
    let src_url = model_source_url(entry);

    let mut target_badges: Vec<AnyElement> = Vec::new();
    if entry.role == ModelRole::Transcriber {
        target_badges.push(small_badge("Video Audio", false, p));
    } else if entry.role == ModelRole::Captioner {
        if entry.targets.image {
            target_badges.push(small_badge("Image", false, p));
        }
        if entry.targets.video {
            target_badges.push(small_badge("Video", false, p));
        }
    }
    if entry.is_custom() {
        target_badges.push(small_badge(entry.preprocess.as_str(), false, p));
    }

    let title_row = h_flex()
        .gap(px(5.))
        .items_center()
        .min_w_0()
        .flex_1()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text)
                .truncate()
                .child(entry.display_name.clone()),
        )
        .child(div().flex_shrink_0().child(status_badge));

    let mut meta_row = h_flex()
        .gap(px(5.))
        .items_center()
        .flex_wrap()
        .min_w_0()
        .text_xs()
        .text_color(p.text_tertiary)
        .child(format!("{size_txt} • {vram_txt} • {mode_txt}"));
    for b in target_badges {
        meta_row = meta_row.child(b);
    }

    let mut row = v_flex()
        .h_full()
        .p(px(9.))
        .gap(px(4.))
        .rounded(radius::SMALL)
        .bg(p.tile_bg)
        .border(BORDER)
        .border_color(if enabled && installed {
            p.accent
        } else {
            p.border
        })
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .gap(px(6.))
                .child(title_row)
                .child(
                    h_flex()
                        .gap(px(4.))
                        .items_center()
                        .flex_shrink_0()
                        .when_some(src_url, |d, url| {
                            d.child(icon_action_btn(
                                ("st-mdl-src", key_hash),
                                IconName::ExternalLink,
                                "Open model page",
                                false,
                                false,
                                p,
                                cx.listener(move |this, _, _, cx| {
                                    if let Err(err) = seiri_app::open_external_url(&url) {
                                        this.status_notice = Some(err);
                                        cx.notify();
                                    }
                                }),
                            ))
                        })
                        .when(
                            !matches!(toggle_target, ToggleTarget::None) && installed,
                            |d| {
                                let id_en = id_enable.clone();
                                d.child(fluent_switch(
                                    ("st-mdl-en", key_hash),
                                    enabled,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        if let Some(list) = target_list_for_mut(
                                            &mut this.settings.tagger,
                                            toggle_target,
                                        ) {
                                            if let Some(pos) = list
                                                .iter()
                                                .position(|x| x.eq_ignore_ascii_case(&id_en))
                                            {
                                                list.remove(pos);
                                            } else {
                                                list.push(id_en.clone());
                                            }
                                            this.persist_settings();
                                            this.refresh_tagging_dashboard(cx);
                                            cx.notify();
                                        }
                                    }),
                                ))
                            },
                        )
                        .when(dl_state.is_some(), |d| {
                            let id_c = entry.id.clone();
                            d.child(icon_action_btn(
                                ("st-mdl-cancel", key_hash),
                                IconName::X,
                                "Cancel download",
                                false,
                                false,
                                p,
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(dl) = this.tagger_ui.downloads.get(&id_c) {
                                        dl.cancel.store(true, Ordering::SeqCst);
                                    }
                                    cx.notify();
                                }),
                            ))
                        })
                        .when(
                            dl_state.is_none() && !installed && !entry.repo.is_empty(),
                            |d| {
                                d.child(icon_action_btn(
                                    ("st-mdl-dl", key_hash),
                                    IconName::Download,
                                    "Download model",
                                    true,
                                    false,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        this.start_model_download(entry_dl.clone(), cx);
                                    }),
                                ))
                            },
                        )
                        .when(installed, |d| {
                            d.child(icon_action_btn(
                                ("st-mdl-del", key_hash),
                                IconName::Trash,
                                if is_busy {
                                    "Wait for active job before deleting"
                                } else {
                                    "Delete model files"
                                },
                                false,
                                !is_busy,
                                p,
                                cx.listener(move |this, _, _, cx| {
                                    if !is_busy {
                                        this.delete_installed_model(&entry_del, cx);
                                    }
                                }),
                            ))
                        }),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(p.text_secondary)
                .truncate()
                .child(clean_model_description(&entry.description)),
        )
        .child(meta_row);

    if let Some(dl) = dl_state {
        let bytes = format_bytes(i64::try_from(dl.received).unwrap_or(i64::MAX));
        row = row.child(
            div()
                .text_xs()
                .text_color(p.accent)
                .truncate()
                .child(format!("{}: {bytes}", dl.file_name)),
        );
    }

    if let Some(frac) = dl_frac {
        row = row.child(
            div()
                .w_full()
                .h(px(3.))
                .mt(px(1.))
                .rounded_full()
                .bg(p.hover)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(gpui::relative(frac))
                        .rounded_full()
                        .bg(p.accent),
                ),
        );
    }
    row.into_any_element()
}

fn status_pill_green(label: impl Into<gpui::SharedString>) -> AnyElement {
    div()
        .px(px(7.))
        .py(px(1.))
        .rounded(px(8.))
        .bg(gpui::hsla(0.36, 0.55, 0.45, 0.18))
        .border(BORDER)
        .border_color(gpui::hsla(0.36, 0.55, 0.55, 0.45))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(gpui::hsla(0.36, 0.65, 0.68, 1.0))
        .child(label.into())
        .into_any_element()
}

fn render_runtime_card_progress(
    id: &'static str,
    title: &'static str,
    detail: String,
    frac: f32,
    p: &Palette,
    on_cancel: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    v_flex()
        .p(px(12.))
        .gap(px(6.))
        .rounded(radius::SMALL)
        .bg(p.tile_bg)
        .border(BORDER)
        .border_color(p.selection_border)
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .gap(px(8.))
                .child(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(title),
                        )
                        .child(small_badge("Installing", true, p)),
                )
                .child(icon_action_btn(
                    id,
                    IconName::X,
                    "Cancel install",
                    false,
                    false,
                    p,
                    on_cancel,
                )),
        )
        .child(div().text_xs().text_color(p.text_secondary).child(detail))
        .child(
            div()
                .w_full()
                .h(px(4.))
                .rounded_full()
                .bg(p.hover)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(gpui::relative(frac.clamp(0.02, 1.0)))
                        .rounded_full()
                        .bg(p.accent),
                ),
        )
        .into_any_element()
}

struct RuntimeCardSpec {
    install_id: &'static str,
    remove_id: Option<&'static str>,
    title: &'static str,
    description: &'static str,
    installed: bool,
    status_label: String,
    meta_detail: String,
    can_remove: bool,
}

fn render_runtime_card(
    spec: RuntimeCardSpec,
    p: &Palette,
    on_install: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_remove: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let RuntimeCardSpec {
        install_id,
        remove_id,
        title,
        description,
        installed,
        status_label,
        meta_detail,
        can_remove,
    } = spec;
    v_flex()
        .p(px(12.))
        .gap(px(4.))
        .rounded(radius::SMALL)
        .bg(p.tile_bg)
        .border(BORDER)
        .border_color(if installed {
            p.selection_border
        } else {
            p.border
        })
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .gap(px(8.))
                .child(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .flex_wrap()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(title),
                        )
                        .child(if installed {
                            status_pill_green(status_label)
                        } else {
                            small_badge(status_label, false, p)
                        }),
                )
                .child(if !installed {
                    icon_action_btn(
                        install_id,
                        IconName::Download,
                        format!("Install {title}"),
                        true,
                        false,
                        p,
                        on_install,
                    )
                } else if let Some(rem_id) = remove_id {
                    icon_action_btn(
                        rem_id,
                        IconName::Trash,
                        if can_remove {
                            format!("Remove {title}")
                        } else {
                            "Wait for active job before removing".to_string()
                        },
                        false,
                        can_remove,
                        p,
                        move |ev, window, cx| {
                            if can_remove {
                                on_remove(ev, window, cx);
                            }
                        },
                    )
                } else {
                    div().into_any_element()
                }),
        )
        .child(
            div()
                .text_xs()
                .text_color(p.text_secondary)
                .child(description),
        )
        .when(!meta_detail.is_empty(), |d| {
            d.child(
                div()
                    .text_xs()
                    .text_color(p.text_tertiary)
                    .child(meta_detail),
            )
        })
        .into_any_element()
}

struct CollapsibleHeader {
    key: &'static str,
    title: &'static str,
    count_badge: String,
    subtitle: Option<String>,
    notice_chip: Option<String>,
}

fn collapsible_tagger_card(
    hdr: CollapsibleHeader,
    shell: &SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> (bool, gpui::Div) {
    let CollapsibleHeader {
        key,
        title,
        count_badge,
        subtitle,
        notice_chip,
    } = hdr;
    let collapsed = shell.settings_tagger_collapsed.contains(key);
    let mut card = v_flex()
        .p(px(16.))
        .gap(px(10.))
        .rounded(radius::MEDIUM)
        .bg(p.card_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            h_flex()
                .id(("tagger-sec-hdr", seahash_str(key)))
                .role(Role::Button)
                .justify_between()
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .flex_wrap()
                        .child(
                            Icon::new(if collapsed {
                                IconName::ChevronRight
                            } else {
                                IconName::ChevronDown
                            })
                            .size(icon::XS)
                            .text_color(p.text_tertiary),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(title),
                        )
                        .child(small_badge(count_badge, false, p)),
                )
                .when_some(subtitle, |d, sub| {
                    d.child(div().text_xs().text_color(p.text_tertiary).child(sub))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.settings_tagger_collapsed.remove(key) {
                        this.settings_tagger_collapsed.insert(key);
                    }
                    cx.notify();
                })),
        );

    if let Some(chip) = notice_chip {
        card = card.child(
            h_flex()
                .px(px(8.))
                .py(px(4.))
                .gap(px(6.))
                .items_center()
                .rounded(radius::SMALL)
                .bg(gpui::hsla(0.11, 0.85, 0.50, 0.14))
                .border(BORDER)
                .border_color(gpui::hsla(0.11, 0.85, 0.55, 0.45))
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(icon::XS)
                        .text_color(gpui::hsla(0.11, 0.90, 0.65, 1.0)),
                )
                .child(div().text_xs().text_color(p.text).child(chip)),
        );
    }

    (!collapsed, card)
}

fn render_tagging_section(
    shell: &SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let ts = &shell.settings.tagger;
    let st = &shell.tagger_ui;
    let is_busy = st.running_job.is_some() || st.active_vlm_whisper_label.is_some();
    let models_dir = models_directory(&seiri_app::data_directory());
    let catalog = merged_catalog(&ts.custom_models);

    let clip_entry = catalog.iter().find(|m| m.id == "clip-vit-b32-openai");
    let clip_installed = clip_entry.is_some_and(|e| is_model_installed(&models_dir, e));

    // 1. Image Taggers
    let image_taggers: Vec<&ModelCatalogEntry> = catalog
        .iter()
        .filter(|m| m.is_tagger() && m.targets.image)
        .collect();
    let installed_img_count = image_taggers
        .iter()
        .filter(|m| is_model_installed(&models_dir, m))
        .count();
    let active_img_count = image_taggers
        .iter()
        .filter(|m| {
            is_model_installed(&models_dir, m)
                && is_enabled_in_target(ts, ToggleTarget::Image, &m.id)
        })
        .count();
    let (img_open, mut image_card) = collapsible_tagger_card(
        CollapsibleHeader {
            key: "image",
            title: "Image Taggers",
            count_badge: format!(
                "{} models • {} installed",
                image_taggers.len(),
                installed_img_count
            ),
            subtitle: Some(format!("{active_img_count} active")),
            notice_chip: None,
        },
        shell,
        p,
        cx,
    );
    if img_open {
        let cards: Vec<AnyElement> = image_taggers
            .iter()
            .map(|entry| {
                render_model_row(entry, "img", ToggleTarget::Image, shell, &models_dir, p, cx)
            })
            .collect();
        image_card = image_card.child(render_model_grid(cards));
    }

    // 2. Video Taggers
    let video_taggers: Vec<&ModelCatalogEntry> = catalog
        .iter()
        .filter(|m| m.is_tagger() && m.targets.video)
        .collect();
    let installed_vid_count = video_taggers
        .iter()
        .filter(|m| is_model_installed(&models_dir, m))
        .count();
    let active_vid_count = video_taggers
        .iter()
        .filter(|m| {
            is_model_installed(&models_dir, m)
                && is_enabled_in_target(ts, ToggleTarget::Video, &m.id)
        })
        .count();
    let (vid_open, mut video_card) = collapsible_tagger_card(
        CollapsibleHeader {
            key: "video",
            title: "Video Taggers",
            count_badge: format!(
                "{} models • {} installed",
                video_taggers.len(),
                installed_vid_count
            ),
            subtitle: Some(format!("{active_vid_count} active")),
            notice_chip: None,
        },
        shell,
        p,
        cx,
    );
    if vid_open {
        let cards: Vec<AnyElement> = video_taggers
            .iter()
            .map(|entry| {
                render_model_row(entry, "vid", ToggleTarget::Video, shell, &models_dir, p, cx)
            })
            .collect();
        video_card = video_card
            .child(render_model_grid(cards))
            .child(div().h(px(1.)).my(px(2.)).bg(p.divider))
            .child(keyframes_slider_row(ts.video_keyframes, p, cx));
    }

    // 3. Captioning
    let captioners: Vec<&ModelCatalogEntry> = catalog.iter().filter(|m| m.is_captioner()).collect();
    let installed_cap_count = captioners
        .iter()
        .filter(|m| is_model_installed(&models_dir, m))
        .count();
    let caption_notice = (!st.llama_status.installed
        && (shell.settings_runtime_notice_sections.contains("caption") || installed_cap_count > 0))
        .then(|| "Requires llama.cpp runtime — install in Runtimes below".to_string());
    let (cap_open, mut caption_card) = collapsible_tagger_card(
        CollapsibleHeader {
            key: "caption",
            title: "Captioning",
            count_badge: format!(
                "{} models • {} installed",
                captioners.len(),
                installed_cap_count
            ),
            subtitle: Some("Writes to <stem>.seiri.json".to_string()),
            notice_chip: caption_notice,
        },
        shell,
        p,
        cx,
    );
    if cap_open {
        let cards: Vec<AnyElement> = captioners
            .iter()
            .map(|entry| {
                render_model_row(
                    entry,
                    "cap",
                    ToggleTarget::Captioner,
                    shell,
                    &models_dir,
                    p,
                    cx,
                )
            })
            .collect();
        caption_card = caption_card.child(render_model_grid(cards));
    }

    // 4. Audio Transcription
    let transcribers: Vec<&ModelCatalogEntry> =
        catalog.iter().filter(|m| m.is_transcriber()).collect();
    let installed_asr_count = transcribers
        .iter()
        .filter(|m| is_model_installed(&models_dir, m))
        .count();
    let asr_notice = (!st.whisper_status.installed
        && (shell
            .settings_runtime_notice_sections
            .contains("transcribe")
            || installed_asr_count > 0))
        .then(|| "Requires whisper.cpp + ffmpeg — install in Runtimes below".to_string());
    let (asr_open, mut transcribe_card) = collapsible_tagger_card(
        CollapsibleHeader {
            key: "transcribe",
            title: "Audio Transcription",
            count_badge: format!(
                "{} model • {} installed",
                transcribers.len(),
                installed_asr_count
            ),
            subtitle: Some("Writes to <stem>.seiri.json".to_string()),
            notice_chip: asr_notice,
        },
        shell,
        p,
        cx,
    );
    if asr_open {
        let cards: Vec<AnyElement> = transcribers
            .iter()
            .map(|entry| {
                render_model_row(
                    entry,
                    "asr",
                    ToggleTarget::Transcriber,
                    shell,
                    &models_dir,
                    p,
                    cx,
                )
            })
            .collect();
        transcribe_card = transcribe_card.child(render_model_grid(cards));
    }

    // 5. Similarity
    let (sim_open, mut similarity_card) = collapsible_tagger_card(
        CollapsibleHeader {
            key: "similarity",
            title: "Similarity",
            count_badge: if clip_installed {
                "1 / 1 installed".to_string()
            } else {
                "0 / 1 installed".to_string()
            },
            subtitle: Some("Powers Organize → Similar and Find Similar".to_string()),
            notice_chip: None,
        },
        shell,
        p,
        cx,
    );
    if sim_open {
        if let Some(clip) = clip_entry {
            similarity_card = similarity_card.child(render_model_row(
                clip,
                "emb",
                ToggleTarget::None,
                shell,
                &models_dir,
                p,
                cx,
            ));
        }
        similarity_card = similarity_card.child(
            h_flex()
                .justify_between()
                .items_center()
                .pt(px(2.))
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_secondary)
                        .child(if clip_installed {
                            "Compute missing CLIP visual embeddings for your library."
                        } else {
                            "Download CLIP ViT-B/32 above to index visual similarity."
                        }),
                )
                .child(
                    h_flex()
                        .id("st-compute-clip")
                        .role(Role::Button)
                        .h(px(28.))
                        .px(px(10.))
                        .gap(px(6.))
                        .items_center()
                        .rounded(radius::SMALL)
                        .bg(p.hover)
                        .border(BORDER)
                        .border_color(p.border)
                        .text_xs()
                        .text_color(if is_busy || !clip_installed {
                            p.text_tertiary
                        } else {
                            p.text
                        })
                        .when(!is_busy && clip_installed, |d| {
                            d.cursor_pointer().hover(|s| s.bg(p.pressed)).on_click(
                                cx.listener(|this, _, _, cx| this.start_clip_embeddings(cx)),
                            )
                        })
                        .child(Icon::new(IconName::Images).size(icon::XS))
                        .child("Compute CLIP"),
                ),
        );
    }

    // 6. Runtimes (CUDA Runtime, ffmpeg, llama.cpp, whisper.cpp)
    let installed_runtimes = [
        st.cuda_status.installed,
        st.ffmpeg_status.installed,
        st.llama_status.installed,
        st.whisper_status.installed,
    ]
    .into_iter()
    .filter(|&v| v)
    .count();

    let cuda_row: AnyElement = if st.cuda_installing {
        let (label, frac) = if let Some(ref prog) = st.cuda_progress {
            let phase = match prog.phase {
                CudaInstallPhase::Querying => "Resolving",
                CudaInstallPhase::Downloading => "Downloading",
                CudaInstallPhase::Extracting => "Extracting",
            };
            let bytes = format_bytes(i64::try_from(prog.bytes_received).unwrap_or(i64::MAX));
            let text = match prog.total_bytes {
                Some(t) if t > 0 => {
                    let pct = ((prog.bytes_received as f64 / t as f64) * 100.0).clamp(0.0, 100.0);
                    format!(
                        "{phase} {} ({}/{}) • {bytes} ({pct:.0}%)",
                        prog.package, prog.package_index, prog.package_total
                    )
                }
                _ => format!(
                    "{phase} {} ({}/{}) • {bytes}",
                    prog.package, prog.package_index, prog.package_total
                ),
            };
            let pkg_base = (prog.package_index.saturating_sub(1)) as f32;
            let pkg_inner = match prog.phase {
                CudaInstallPhase::Querying => 0.05,
                CudaInstallPhase::Downloading => {
                    prog.total_bytes.filter(|&t| t > 0).map_or(0.35, |t| {
                        (prog.bytes_received as f32 / t as f32).clamp(0.0, 1.0)
                    })
                }
                CudaInstallPhase::Extracting => 0.95,
            };
            let overall =
                ((pkg_base + pkg_inner) / (prog.package_total.max(1) as f32)).clamp(0.02, 1.0);
            (text, overall)
        } else {
            ("Preparing CUDA runtime install…".to_string(), 0.02)
        };
        render_runtime_card_progress(
            "st-cuda-cancel",
            "CUDA Runtime",
            label,
            frac,
            p,
            cx.listener(|this, _, _, cx| this.cancel_cuda_runtime_install(cx)),
        )
    } else {
        let size_txt = format_bytes(i64::try_from(st.cuda_status.total_bytes).unwrap_or(i64::MAX));
        render_runtime_card(
            RuntimeCardSpec {
                install_id: "st-cuda-install",
                remove_id: Some("st-cuda-remove"),
                title: "CUDA Runtime",
                description: "NVIDIA CUDA 13 & cuDNN 9 DLLs for fast ONNX GPU tagging",
                installed: st.cuda_status.installed,
                status_label: if st.cuda_status.installed {
                    format!("Installed • {size_txt}")
                } else {
                    "Not installed".to_string()
                },
                meta_detail: if st.cuda_status.installed {
                    format!("{} DLLs ready for ONNX CUDA EP", st.cuda_status.dll_count)
                } else {
                    String::new()
                },
                can_remove: !is_busy,
            },
            p,
            cx.listener(|this, _, _, cx| this.start_cuda_runtime_install(cx)),
            cx.listener(|this, _, _, cx| this.remove_cuda_runtime_files(cx)),
        )
    };

    let ffmpeg_row: AnyElement = if st.ffmpeg_installing {
        let (label, frac_dl) = if let Some(ref prog) = st.ffmpeg_progress {
            let phase = match prog.phase {
                FfmpegInstallPhase::Querying => "Resolving ffmpeg",
                FfmpegInstallPhase::Downloading => "Downloading ffmpeg",
                FfmpegInstallPhase::Extracting => "Extracting ffmpeg",
            };
            let bytes = format_bytes(i64::try_from(prog.bytes_received).unwrap_or(i64::MAX));
            let text = match prog.total_bytes {
                Some(t) if t > 0 => {
                    let pct = ((prog.bytes_received as f64 / t as f64) * 100.0).clamp(0.0, 100.0);
                    format!("{phase} • {bytes} ({pct:.0}%)")
                }
                _ => format!("{phase} • {bytes}"),
            };
            let dl_frac = match prog.phase {
                FfmpegInstallPhase::Querying => 0.05,
                FfmpegInstallPhase::Downloading => {
                    prog.total_bytes.filter(|&t| t > 0).map_or(0.35, |t| {
                        (prog.bytes_received as f32 / t as f32).clamp(0.05, 0.95)
                    })
                }
                FfmpegInstallPhase::Extracting => 0.96,
            };
            (text, dl_frac)
        } else {
            ("Preparing ffmpeg install…".to_string(), 0.04)
        };
        render_runtime_card_progress(
            "st-ffmpeg-cancel",
            "ffmpeg",
            label,
            frac_dl,
            p,
            cx.listener(|this, _, _, cx| this.cancel_ffmpeg_install(cx)),
        )
    } else {
        let badge_txt = if !st.ffmpeg_status.installed {
            "Not installed".to_string()
        } else if st.ffmpeg_status.on_system_path {
            "System PATH".to_string()
        } else {
            let size_txt =
                format_bytes(i64::try_from(st.ffmpeg_status.size_bytes).unwrap_or(i64::MAX));
            format!("Installed • {size_txt}")
        };
        render_runtime_card(
            RuntimeCardSpec {
                install_id: "st-ffmpeg-install",
                remove_id: (!st.ffmpeg_status.on_system_path).then_some("st-ffmpeg-remove"),
                title: "ffmpeg",
                description: "Universal video thumbnails, scene-change keyframes & audio extraction",
                installed: st.ffmpeg_status.installed,
                status_label: badge_txt,
                meta_detail: String::new(),
                can_remove: !is_busy,
            },
            p,
            cx.listener(|this, _, _, cx| this.start_ffmpeg_install(cx)),
            cx.listener(|this, _, _, cx| this.remove_ffmpeg_files(cx)),
        )
    };

    let llama_row: AnyElement = if st.llama_installing {
        let (label, frac_dl) = if let Some(ref prog) = st.llama_progress {
            let phase = match prog.phase {
                LlamaInstallPhase::Querying => "Resolving llama.cpp",
                LlamaInstallPhase::Downloading => "Downloading",
                LlamaInstallPhase::Extracting => "Extracting",
            };
            let bytes = format_bytes(i64::try_from(prog.bytes_received).unwrap_or(i64::MAX));
            let text = match prog.total_bytes {
                Some(t) if t > 0 => {
                    let pct = ((prog.bytes_received as f64 / t as f64) * 100.0).clamp(0.0, 100.0);
                    format!("{phase} {} • {bytes} ({pct:.0}%)", prog.artifact)
                }
                _ => format!("{phase} {} • {bytes}", prog.artifact),
            };
            let frac = match prog.phase {
                LlamaInstallPhase::Querying => 0.05,
                LlamaInstallPhase::Downloading => {
                    prog.total_bytes.filter(|&t| t > 0).map_or(0.4, |t| {
                        (prog.bytes_received as f32 / t as f32).clamp(0.05, 0.95)
                    })
                }
                LlamaInstallPhase::Extracting => 0.96,
            };
            (text, frac)
        } else {
            ("Preparing llama.cpp install…".to_string(), 0.04)
        };
        render_runtime_card_progress(
            "st-llama-cancel",
            "llama.cpp",
            label,
            frac_dl,
            p,
            cx.listener(|this, _, _, cx| this.cancel_llama_runtime_install(cx)),
        )
    } else {
        let size_txt = format_bytes(i64::try_from(st.llama_status.total_bytes).unwrap_or(i64::MAX));
        let backend = st.llama_status.backend.as_deref().unwrap_or("Ready");
        render_runtime_card(
            RuntimeCardSpec {
                install_id: "st-llama-install",
                remove_id: Some("st-llama-remove"),
                title: "llama.cpp",
                description: "Multimodal GGUF runtime (CUDA 12.4 / Vulkan) for VLM captioners",
                installed: st.llama_status.installed,
                status_label: if st.llama_status.installed {
                    format!("{backend} • {size_txt}")
                } else {
                    "Not installed".to_string()
                },
                meta_detail: if st.llama_status.installed {
                    format!("llama-mtmd-cli + {} DLLs", st.llama_status.dll_count)
                } else {
                    String::new()
                },
                can_remove: !is_busy,
            },
            p,
            cx.listener(|this, _, _, cx| this.start_llama_runtime_install(cx)),
            cx.listener(|this, _, _, cx| this.remove_llama_runtime_files(cx)),
        )
    };

    let whisper_row: AnyElement = if st.whisper_installing {
        let (label, frac_dl) = if let Some(ref prog) = st.whisper_progress {
            let phase = match prog.phase {
                WhisperInstallPhase::Querying => "Resolving whisper.cpp",
                WhisperInstallPhase::Downloading => "Downloading",
                WhisperInstallPhase::Extracting => "Extracting",
            };
            let bytes = format_bytes(i64::try_from(prog.bytes_received).unwrap_or(i64::MAX));
            let text = match prog.total_bytes {
                Some(t) if t > 0 => {
                    let pct = ((prog.bytes_received as f64 / t as f64) * 100.0).clamp(0.0, 100.0);
                    format!("{phase} {} • {bytes} ({pct:.0}%)", prog.artifact)
                }
                _ => format!("{phase} {} • {bytes}", prog.artifact),
            };
            let frac = match prog.phase {
                WhisperInstallPhase::Querying => 0.05,
                WhisperInstallPhase::Downloading => {
                    prog.total_bytes.filter(|&t| t > 0).map_or(0.4, |t| {
                        (prog.bytes_received as f32 / t as f32).clamp(0.05, 0.95)
                    })
                }
                WhisperInstallPhase::Extracting => 0.96,
            };
            (text, frac)
        } else {
            ("Preparing whisper.cpp install…".to_string(), 0.04)
        };
        render_runtime_card_progress(
            "st-whisper-cancel",
            "whisper.cpp",
            label,
            frac_dl,
            p,
            cx.listener(|this, _, _, cx| this.cancel_whisper_runtime_install(cx)),
        )
    } else {
        let size_txt =
            format_bytes(i64::try_from(st.whisper_status.total_bytes).unwrap_or(i64::MAX));
        let backend = st.whisper_status.backend.as_deref().unwrap_or("Ready");
        render_runtime_card(
            RuntimeCardSpec {
                install_id: "st-whisper-install",
                remove_id: Some("st-whisper-remove"),
                title: "whisper.cpp",
                description: "Audio speech-to-text runtime (CUDA 12.4 / CPU) for Whisper",
                installed: st.whisper_status.installed,
                status_label: if st.whisper_status.installed {
                    format!("{backend} • {size_txt}")
                } else {
                    "Not installed".to_string()
                },
                meta_detail: if st.whisper_status.installed {
                    format!("whisper-cli + {} DLLs", st.whisper_status.dll_count)
                } else {
                    String::new()
                },
                can_remove: !is_busy,
            },
            p,
            cx.listener(|this, _, _, cx| this.start_whisper_runtime_install(cx)),
            cx.listener(|this, _, _, cx| this.remove_whisper_runtime_files(cx)),
        )
    };

    let (rt_open, mut runtimes_card) = collapsible_tagger_card(
        CollapsibleHeader {
            key: "runtimes",
            title: "Runtimes",
            count_badge: format!("{installed_runtimes} / 4 installed"),
            subtitle: Some("Local GPU & media helpers".to_string()),
            notice_chip: None,
        },
        shell,
        p,
        cx,
    );
    if rt_open {
        runtimes_card = runtimes_card
            .child(cuda_row)
            .child(ffmpeg_row)
            .child(llama_row)
            .child(whisper_row);
    }

    // 7. Options & Advanced (collapsible)
    let providers = [
        (ExecutionProvider::Auto, "Auto"),
        (ExecutionProvider::Cuda, "CUDA"),
        (ExecutionProvider::DirectMl, "DirectML"),
        (ExecutionProvider::Cpu, "CPU"),
    ];
    let active_provider_badge = st
        .last_active_provider
        .clone()
        .map(|prov| format!("Active: {prov}"));
    let provider_hint = st.last_provider_note.clone().or_else(|| {
        if matches!(
            ts.execution_provider,
            ExecutionProvider::Auto | ExecutionProvider::Cuda
        ) && !st.cuda_status.installed
        {
            Some(
                "Auto tries CUDA → DirectML → CPU. Install CUDA Runtime above to enable ONNX CUDA."
                    .to_string(),
            )
        } else {
            None
        }
    });

    let (opts_open, mut options_card) = collapsible_tagger_card(
        CollapsibleHeader {
            key: "options",
            title: "Options & Advanced",
            count_badge: format!("{:.2} thresh", ts.general_threshold),
            subtitle: Some(if ts.write_sidecar {
                ".seiri.json sidecars on".to_string()
            } else {
                ".seiri.json sidecars off".to_string()
            }),
            notice_chip: None,
        },
        shell,
        p,
        cx,
    );

    if opts_open {
        let adv_open = shell.settings_tagger_advanced_open;
        let preprocess_bounds = st.preprocess_dropdown_bounds.clone();
        let preprocess_paint = preprocess_bounds.clone();
        let custom_pp = st.custom_preprocess;

        options_card = options_card
            .child(
                v_flex()
                    .gap(px(6.))
                    .py(px(2.))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(
                                h_flex()
                                    .gap(px(8.))
                                    .items_center()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.text)
                                            .child("Hardware Acceleration"),
                                    )
                                    .when_some(active_provider_badge, |d, badge| {
                                        d.child(small_badge(badge, true, p))
                                    }),
                            )
                            .child(h_flex().gap(px(6.)).children(providers.into_iter().map(
                                |(ep, label)| {
                                    choice_pill(
                                        ("st-ep", ep as u64),
                                        label,
                                        ts.execution_provider == ep,
                                        p,
                                        cx.listener(move |this, _, _, cx| {
                                            this.settings.tagger.execution_provider = ep;
                                            this.persist_settings();
                                            cx.notify();
                                        }),
                                    )
                                },
                            ))),
                    )
                    .when_some(provider_hint, |d, hint| {
                        d.child(div().text_xs().text_color(p.text_tertiary).child(hint))
                    }),
            )
            .child(div().h(px(1.)).my(px(2.)).bg(p.divider))
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap(px(12.))
                    .py(px(2.))
                    .child(
                        v_flex()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text)
                                    .child("Replace AI tags on retag"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.text_tertiary)
                                    .child("Keeps your manual tags"),
                            ),
                    )
                    .child(fluent_switch(
                        "st-overwrite-sw",
                        ts.overwrite_existing,
                        p,
                        cx.listener(|this, _, _, cx| {
                            this.settings.tagger.overwrite_existing =
                                !this.settings.tagger.overwrite_existing;
                            this.persist_settings();
                            cx.notify();
                        }),
                    )),
            )
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap(px(12.))
                    .py(px(2.))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text)
                            .child("Save .seiri.json metadata next to media"),
                    )
                    .child(fluent_switch(
                        "st-sidecar-sw",
                        ts.write_sidecar,
                        p,
                        cx.listener(|this, _, _, cx| {
                            this.settings.tagger.write_sidecar =
                                !this.settings.tagger.write_sidecar;
                            this.persist_settings();
                            cx.notify();
                        }),
                    )),
            )
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap(px(12.))
                    .py(px(2.))
                    .child(
                        v_flex()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text)
                                    .child("Save tag confidence scores"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.text_tertiary)
                                    .child("Stores per-tag scores in .seiri.json"),
                            ),
                    )
                    .child(fluent_switch(
                        "st-conf-sw",
                        ts.save_tag_confidences,
                        p,
                        cx.listener(|this, _, _, cx| {
                            this.settings.tagger.save_tag_confidences =
                                !this.settings.tagger.save_tag_confidences;
                            this.persist_settings();
                            cx.notify();
                        }),
                    )),
            )
            .child(div().h(px(1.)).my(px(2.)).bg(p.divider))
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("Confidence thresholds"),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .flex_wrap()
                            .items_center()
                            .child(threshold_preset_btn(
                                "st-preset-def",
                                ThresholdPreset::ModelDefault.label(),
                                ThresholdPreset::ModelDefault,
                                p,
                                cx,
                            ))
                            .child(threshold_preset_btn(
                                "st-preset-acc",
                                ThresholdPreset::MoreAccurate.label(),
                                ThresholdPreset::MoreAccurate,
                                p,
                                cx,
                            ))
                            .child(threshold_preset_btn(
                                "st-preset-tag",
                                ThresholdPreset::MoreTags.label(),
                                ThresholdPreset::MoreTags,
                                p,
                                cx,
                            ))
                            .children(ts.custom_presets.iter().enumerate().map(|(ix, preset)| {
                                let preset_apply = preset.clone();
                                h_flex()
                                    .id(("st-cpreset", ix as u64))
                                    .h(px(24.))
                                    .pl(px(8.))
                                    .pr(px(4.))
                                    .gap(px(4.))
                                    .items_center()
                                    .rounded(radius::SMALL)
                                    .bg(p.selection)
                                    .border(BORDER)
                                    .border_color(p.selection_border)
                                    .text_xs()
                                    .text_color(p.text)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(p.pressed))
                                    .child(preset.name.clone())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.tagger.general_threshold =
                                            preset_apply.general;
                                        this.settings.tagger.character_threshold =
                                            preset_apply.character;
                                        this.settings.tagger.franchise_threshold =
                                            preset_apply.franchise;
                                        this.settings.tagger.artist_threshold = preset_apply.artist;
                                        this.settings.tagger.meta_threshold = preset_apply.meta;
                                        this.persist_settings();
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .id(("st-cpreset-del", ix as u64))
                                            .role(Role::Button)
                                            .size(px(16.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(3.))
                                            .text_color(p.text_secondary)
                                            .hover(|s| s.bg(p.hover).text_color(p.text))
                                            .child(Icon::new(IconName::X).size(px(10.)))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                if ix < this.settings.tagger.custom_presets.len() {
                                                    this.settings.tagger.custom_presets.remove(ix);
                                                    this.persist_settings();
                                                    cx.notify();
                                                }
                                            })),
                                    )
                            })),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(4.))
                    .child(threshold_slider_row(
                        "General",
                        "st-th-gen",
                        ts.general_threshold,
                        p,
                        |s, v| s.settings.tagger.general_threshold = v,
                        cx,
                    ))
                    .child(threshold_slider_row(
                        "Character",
                        "st-th-chr",
                        ts.character_threshold,
                        p,
                        |s, v| s.settings.tagger.character_threshold = v,
                        cx,
                    ))
                    .child(threshold_slider_row(
                        "Franchise",
                        "st-th-fran",
                        ts.franchise_threshold,
                        p,
                        |s, v| s.settings.tagger.franchise_threshold = v,
                        cx,
                    ))
                    .child(threshold_slider_row(
                        "Artist",
                        "st-th-art",
                        ts.artist_threshold,
                        p,
                        |s, v| s.settings.tagger.artist_threshold = v,
                        cx,
                    ))
                    .child(threshold_slider_row(
                        "Meta",
                        "st-th-met",
                        ts.meta_threshold,
                        p,
                        |s, v| s.settings.tagger.meta_threshold = v,
                        cx,
                    )),
            )
            .child(div().h(px(1.)).my(px(2.)).bg(p.divider))
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.))
                    .py(px(2.))
                    .child(
                        v_flex()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text)
                                    .child("Max tags per item"),
                            )
                            .child(div().text_xs().text_color(p.text_tertiary).child(
                                if ts.max_tags == 0 {
                                    "Uncapped (keeps every tag above threshold)".to_string()
                                } else {
                                    format!("Capped at {} highest-confidence tags", ts.max_tags)
                                },
                            )),
                    )
                    .child(
                        h_flex().gap(px(6.)).flex_wrap().children(
                            [
                                (0u32, "Uncapped"),
                                (64, "64"),
                                (128, "128"),
                                (256, "256"),
                                (512, "512"),
                            ]
                            .into_iter()
                            .map(|(val, label)| {
                                choice_pill(
                                    ("st-max-tags", u64::from(val)),
                                    label,
                                    ts.max_tags == val,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        this.settings.tagger.max_tags = val;
                                        this.persist_settings();
                                        cx.notify();
                                    }),
                                )
                            }),
                        ),
                    ),
            )
            .child(div().h(px(1.)).my(px(2.)).bg(p.divider))
            .child(render_testing_lab(shell, &catalog, &models_dir, p, cx))
            .child(div().h(px(1.)).my(px(2.)).bg(p.divider))
            .child(
                h_flex()
                    .id("st-advanced-toggle")
                    .role(Role::Button)
                    .justify_between()
                    .items_center()
                    .cursor_pointer()
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .items_center()
                            .child(
                                Icon::new(if adv_open {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(icon::XS)
                                .text_color(p.text_tertiary),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_secondary)
                                    .child("Custom ONNX & Danbooru Graph"),
                            ),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings_tagger_advanced_open = !this.settings_tagger_advanced_open;
                        cx.notify();
                    })),
            )
            .when(adv_open, |d| {
                d.child(
                    v_flex()
                        .gap(px(8.))
                        .pt(px(4.))
                        .child(
                            h_flex()
                                .gap(px(6.))
                                .flex_wrap()
                                .items_center()
                                .child(
                                    div().w(px(260.)).child(Input::new(
                                        &st.custom_repo_input,
                                        accent_input_menu,
                                    )),
                                )
                                .child(
                                    h_flex()
                                        .id("st-cust-pp-select")
                                        .role(Role::Button)
                                        .relative()
                                        .h(px(30.))
                                        .px(px(10.))
                                        .gap(px(6.))
                                        .items_center()
                                        .rounded(radius::SMALL)
                                        .bg(p.tile_bg)
                                        .border(BORDER)
                                        .border_color(p.border)
                                        .text_xs()
                                        .text_color(p.text)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(p.hover))
                                        .child(format!("Preprocess: {}", custom_pp.as_str()))
                                        .child(
                                            Icon::new(IconName::ChevronDown)
                                                .size(icon::XS)
                                                .text_color(p.text_secondary),
                                        )
                                        .child(
                                            canvas(
                                                move |b, _, _| preprocess_paint.set(b),
                                                |_, _, _, _| {},
                                            )
                                            .absolute()
                                            .inset_0(),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let b = preprocess_bounds.get();
                                            let pos = gpui::point(b.left(), b.bottom() + px(4.));
                                            let entity = cx.entity().downgrade();
                                            let current = this.tagger_ui.custom_preprocess;
                                            let kinds = [
                                                PreprocessKind::WdV3,
                                                PreprocessKind::PixaiV09,
                                                PreprocessKind::PixaiV10,
                                                PreprocessKind::JoyTag448,
                                                PreprocessKind::NudeNet320,
                                                PreprocessKind::NudeNet640,
                                                PreprocessKind::Clip224,
                                            ];
                                            let items = kinds
                                                .into_iter()
                                                .map(|kind| {
                                                    let ent = entity.clone();
                                                    let mut item = MenuItem::action(
                                                        kind.as_str(),
                                                        None,
                                                        move |_, cx| {
                                                            let _ = ent.update(cx, |shell, cx| {
                                                                shell.tagger_ui.custom_preprocess =
                                                                    kind;
                                                                cx.notify();
                                                            });
                                                        },
                                                    );
                                                    if let MenuItem::Action { checked, .. } =
                                                        &mut item
                                                    {
                                                        *checked = kind == current;
                                                    }
                                                    item
                                                })
                                                .collect();
                                            this.open_popover = None;
                                            this.open_menu = Some(
                                                OpenMenu::new(pos, items).with_width(px(160.)),
                                            );
                                            cx.notify();
                                        })),
                                )
                                .child(action_chip(
                                    "st-cust-add-hf",
                                    "Add HF Repo",
                                    IconName::Plus,
                                    false,
                                    p,
                                    cx.listener(|this, _, window, cx| {
                                        this.register_custom_hf_model(window, cx);
                                    }),
                                ))
                                .child(action_chip(
                                    "st-cust-import-local",
                                    "Import .onnx…",
                                    IconName::FolderOpen,
                                    false,
                                    p,
                                    cx.listener(|this, _, _, cx| {
                                        this.import_local_custom_model(cx)
                                    }),
                                )),
                        )
                        .child(div().h(px(1.)).bg(p.divider))
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .flex_wrap()
                                .gap(px(10.))
                                .child(
                                    v_flex()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.text)
                                                .child("Danbooru Tag Graph Sync"),
                                        )
                                        .child(div().text_xs().text_color(p.text_secondary).child(
                                            format!(
                                                "{} aliases • {} implications",
                                                format_count(st.danbooru_counts.0),
                                                format_count(st.danbooru_counts.1)
                                            ),
                                        )),
                                )
                                .child(
                                    h_flex()
                                        .id("st-sync-danbooru")
                                        .role(Role::Button)
                                        .h(px(30.))
                                        .px(px(10.))
                                        .gap(px(6.))
                                        .items_center()
                                        .rounded(radius::SMALL)
                                        .bg(p.hover)
                                        .border(BORDER)
                                        .border_color(p.border)
                                        .text_xs()
                                        .text_color(if st.danbooru_syncing {
                                            p.text_tertiary
                                        } else {
                                            p.text
                                        })
                                        .when(!st.danbooru_syncing, |d| {
                                            d.cursor_pointer().hover(|s| s.bg(p.pressed)).on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.sync_danbooru_graph_now(cx)
                                                }),
                                            )
                                        })
                                        .child(Icon::new(IconName::RefreshCw).size(icon::XS))
                                        .child(if st.danbooru_syncing {
                                            "Syncing…"
                                        } else {
                                            "Sync Graph"
                                        }),
                                ),
                        ),
                )
            });
    }

    v_flex()
        .max_w(px(740.))
        .gap(px(14.))
        .child(image_card)
        .child(video_card)
        .child(caption_card)
        .child(transcribe_card)
        .child(similarity_card)
        .child(runtimes_card)
        .child(options_card)
        .into_any_element()
}

fn keyframes_slider_row(
    keyframes: u32,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> impl IntoElement {
    let clamped = keyframes.clamp(1, 16);
    let frac = ((clamped - 1) as f32 / 15.0).clamp(0.0, 1.0);
    let track_bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
    let track_paint = track_bounds.clone();

    v_flex().gap(px(4.)).py(px(2.)).child(
        h_flex()
            .justify_between()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(p.text)
                    .child("Video keyframes"),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .child(
                        div()
                            .id("st-kf-dec")
                            .px(px(7.))
                            .py(px(2.))
                            .rounded(radius::SMALL)
                            .bg(p.hover)
                            .text_xs()
                            .text_color(p.text)
                            .cursor_pointer()
                            .child("−")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.tagger.video_keyframes =
                                    clamped.saturating_sub(1).max(1);
                                this.persist_settings();
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("st-kf-track")
                            .relative()
                            .w(px(140.))
                            .h(px(16.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                    let b = track_bounds.get();
                                    if f32::from(b.size.width) > 1.0 {
                                        let t = ((f32::from(ev.position.x - b.left()))
                                            / f32::from(b.size.width))
                                        .clamp(0.0, 1.0);
                                        let next = (1.0 + t * 15.0).round() as u32;
                                        this.settings.tagger.video_keyframes = next.clamp(1, 16);
                                        this.persist_settings();
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(6.))
                                    .rounded_full()
                                    .bg(p.hover)
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui::relative(frac))
                                            .rounded_full()
                                            .bg(p.accent),
                                    ),
                            )
                            .child(
                                canvas(move |b, _, _| track_paint.set(b), |_, _, _, _| {})
                                    .absolute()
                                    .inset_0(),
                            ),
                    )
                    .child(
                        div()
                            .id("st-kf-inc")
                            .px(px(7.))
                            .py(px(2.))
                            .rounded(radius::SMALL)
                            .bg(p.hover)
                            .text_xs()
                            .text_color(p.text)
                            .cursor_pointer()
                            .child("+")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.tagger.video_keyframes = (clamped + 1).min(16);
                                this.persist_settings();
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .w(px(56.))
                            .text_xs()
                            .text_color(p.text_secondary)
                            .child(if clamped == 1 {
                                "1 frame".to_string()
                            } else {
                                format!("{clamped} frames")
                            }),
                    ),
            ),
    )
}

fn threshold_preset_btn(
    id: &'static str,
    label: &'static str,
    preset: ThresholdPreset,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .role(Role::Button)
        .h(px(24.))
        .px(px(9.))
        .items_center()
        .rounded(radius::SMALL)
        .bg(p.hover)
        .border(BORDER)
        .border_color(p.border)
        .text_xs()
        .text_color(p.text)
        .cursor_pointer()
        .hover(|s| s.bg(p.pressed))
        .on_click(cx.listener(move |this, _, _, cx| {
            let cat = merged_catalog(&this.settings.tagger.custom_models);
            let first = this
                .settings
                .tagger
                .enabled_model_ids
                .first()
                .and_then(|id| cat.iter().find(|m| m.id.eq_ignore_ascii_case(id)))
                .unwrap_or(&cat[1]);
            let (general_th, character_th) = first.thresholds_for_preset(preset);
            this.settings.tagger.general_threshold = general_th;
            this.settings.tagger.character_threshold = character_th;
            this.settings.tagger.franchise_threshold = general_th;
            this.settings.tagger.artist_threshold = general_th;
            this.settings.tagger.meta_threshold = general_th;
            this.persist_settings();
            cx.notify();
        }))
        .child(label)
}

fn render_testing_lab(
    shell: &SeiriShell,
    catalog: &[ModelCatalogEntry],
    models_dir: &std::path::Path,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let ts = &shell.settings.tagger;
    let st = &shell.tagger_ui;
    let lab_th = st.lab_thresholds;
    let installed_img_taggers: Vec<&ModelCatalogEntry> = catalog
        .iter()
        .filter(|m| m.is_tagger() && m.targets.image && is_model_installed(models_dir, m))
        .collect();
    let effective_model_ids: &[String] = if st.lab_selected_model_ids.is_empty() {
        &ts.enabled_model_ids
    } else {
        &st.lab_selected_model_ids
    };

    let target_name = st
        .lab_target_path
        .as_ref()
        .and_then(|path| path.file_name().map(|n| n.to_string_lossy().into_owned()));
    let has_target = st.lab_target_path.is_some();

    let mut panel = v_flex()
        .p(px(12.))
        .gap(px(10.))
        .rounded(radius::SMALL)
        .bg(p.tile_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .flex_wrap()
                .gap(px(8.))
                .child(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .child(
                            Icon::new(IconName::SlidersHorizontal)
                                .size(icon::XS)
                                .text_color(p.accent),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child("Testing Lab"),
                        ),
                )
                .child(small_badge("No files modified", false, p)),
        )
        // Target image row + Run button
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .flex_wrap()
                .gap(px(8.))
                .child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .min_w_0()
                        .child(
                            div()
                                .size(px(40.))
                                .flex_shrink_0()
                                .rounded(radius::SMALL)
                                .overflow_hidden()
                                .bg(p.hover)
                                .border(BORDER)
                                .border_color(p.border)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(if let Some(ref thumb) = st.lab_target_thumb {
                                    img(thumb.clone())
                                        .size_full()
                                        .object_fit(ObjectFit::Cover)
                                        .into_any_element()
                                } else {
                                    Icon::new(IconName::Image)
                                        .size(icon::SM)
                                        .text_color(p.text_tertiary)
                                        .into_any_element()
                                }),
                        )
                        .child(
                            v_flex()
                                .gap(px(3.))
                                .min_w_0()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if has_target {
                                            p.text
                                        } else {
                                            p.text_tertiary
                                        })
                                        .truncate()
                                        .max_w(px(220.))
                                        .child(
                                            target_name
                                                .unwrap_or_else(|| "No image selected".to_string()),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .gap(px(6.))
                                        .child(action_chip(
                                            "st-lab-use-sel",
                                            "Use selected",
                                            IconName::Image,
                                            false,
                                            p,
                                            cx.listener(|this, _, _, cx| {
                                                this.use_selected_gallery_image_for_lab(cx);
                                            }),
                                        ))
                                        .child(action_chip(
                                            "st-lab-pick",
                                            "Pick image…",
                                            IconName::FolderOpen,
                                            false,
                                            p,
                                            cx.listener(|this, _, _, cx| {
                                                this.pick_lab_image(cx);
                                            }),
                                        )),
                                ),
                        ),
                )
                .child(
                    h_flex()
                        .id("st-lab-run")
                        .role(Role::Button)
                        .h(px(28.))
                        .px(px(12.))
                        .gap(px(6.))
                        .items_center()
                        .rounded(radius::SMALL)
                        .bg(if st.lab_running || !has_target {
                            p.hover
                        } else {
                            p.accent
                        })
                        .border(BORDER)
                        .border_color(if st.lab_running || !has_target {
                            p.border
                        } else {
                            p.accent
                        })
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if st.lab_running || !has_target {
                            p.text_tertiary
                        } else {
                            p.accent_text
                        })
                        .when(!st.lab_running && has_target, |d| {
                            d.cursor_pointer().hover(|s| s.opacity(0.92)).on_click(
                                cx.listener(|this, _, _, cx| this.run_testing_lab_tag(cx)),
                            )
                        })
                        .child(Icon::new(IconName::Sparkles).size(icon::XS))
                        .child(if st.lab_running {
                            "Running…"
                        } else {
                            "Run test"
                        }),
                ),
        );

    // Installed model selector pills
    if !installed_img_taggers.is_empty() {
        panel = panel.child(
            h_flex()
                .gap(px(6.))
                .flex_wrap()
                .items_center()
                .child(div().text_xs().text_color(p.text_tertiary).child("Models:"))
                .children(installed_img_taggers.into_iter().map(|entry| {
                    let id_str = entry.id.clone();
                    let active = effective_model_ids
                        .iter()
                        .any(|m| m.eq_ignore_ascii_case(&id_str));
                    choice_pill(
                        ("st-lab-mdl", seahash_str(&id_str)),
                        entry.display_name.clone(),
                        active,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            if this.tagger_ui.lab_selected_model_ids.is_empty() {
                                this.tagger_ui.lab_selected_model_ids =
                                    this.settings.tagger.enabled_model_ids.clone();
                            }
                            if let Some(pos) = this
                                .tagger_ui
                                .lab_selected_model_ids
                                .iter()
                                .position(|x| x.eq_ignore_ascii_case(&id_str))
                            {
                                this.tagger_ui.lab_selected_model_ids.remove(pos);
                            } else {
                                this.tagger_ui.lab_selected_model_ids.push(id_str.clone());
                            }
                            cx.notify();
                        }),
                    )
                })),
        );
    }

    if let Some(ref err) = st.lab_error {
        panel = panel.child(
            div()
                .px(px(8.))
                .py(px(5.))
                .rounded(radius::SMALL)
                .bg(gpui::hsla(0.0, 0.72, 0.50, 0.14))
                .border(BORDER)
                .border_color(gpui::hsla(0.0, 0.72, 0.55, 0.45))
                .text_xs()
                .text_color(gpui::hsla(0.0, 0.80, 0.72, 1.0))
                .child(err.clone()),
        );
    }

    // Lab preset buttons + independent sliders
    let lab_preset_btn =
        |id: &'static str, preset: ThresholdPreset, cx: &mut Context<SeiriShell>| {
            h_flex()
                .id(id)
                .role(Role::Button)
                .h(px(22.))
                .px(px(8.))
                .items_center()
                .rounded(radius::SMALL)
                .bg(p.hover)
                .border(BORDER)
                .border_color(p.border)
                .text_xs()
                .text_color(p.text)
                .cursor_pointer()
                .hover(|s| s.bg(p.pressed))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let cat = merged_catalog(&this.settings.tagger.custom_models);
                    let first_id = this
                        .tagger_ui
                        .lab_selected_model_ids
                        .first()
                        .or_else(|| this.settings.tagger.enabled_model_ids.first());
                    let first = first_id
                        .and_then(|id| cat.iter().find(|m| m.id.eq_ignore_ascii_case(id)))
                        .unwrap_or(&cat[1]);
                    let (gen_th, chr_th) = first.thresholds_for_preset(preset);
                    this.tagger_ui.lab_thresholds = TagThresholdConfig {
                        general: gen_th,
                        character: chr_th,
                        franchise: gen_th,
                        artist: gen_th,
                        meta: gen_th,
                        max_tags: this.tagger_ui.lab_thresholds.max_tags,
                    };
                    cx.notify();
                }))
                .child(preset.label())
        };

    panel = panel
        .child(div().h(px(1.)).bg(p.divider))
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .flex_wrap()
                .gap(px(6.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child("Lab sliders (live filter)"),
                )
                .child(
                    h_flex()
                        .gap(px(5.))
                        .flex_wrap()
                        .child(lab_preset_btn(
                            "st-lab-pre-def",
                            ThresholdPreset::ModelDefault,
                            cx,
                        ))
                        .child(lab_preset_btn(
                            "st-lab-pre-acc",
                            ThresholdPreset::MoreAccurate,
                            cx,
                        ))
                        .child(lab_preset_btn(
                            "st-lab-pre-tag",
                            ThresholdPreset::MoreTags,
                            cx,
                        ))
                        .children(ts.custom_presets.iter().enumerate().map(|(ix, preset)| {
                            let pa = preset.clone();
                            h_flex()
                                .id(("st-lab-cpreset", ix as u64))
                                .role(Role::Button)
                                .h(px(22.))
                                .px(px(8.))
                                .items_center()
                                .rounded(radius::SMALL)
                                .bg(p.selection)
                                .border(BORDER)
                                .border_color(p.selection_border)
                                .text_xs()
                                .text_color(p.text)
                                .cursor_pointer()
                                .hover(|s| s.bg(p.pressed))
                                .child(preset.name.clone())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.tagger_ui.lab_thresholds = TagThresholdConfig {
                                        general: pa.general,
                                        character: pa.character,
                                        franchise: pa.franchise,
                                        artist: pa.artist,
                                        meta: pa.meta,
                                        max_tags: this.tagger_ui.lab_thresholds.max_tags,
                                    };
                                    cx.notify();
                                }))
                        })),
                ),
        )
        .child(
            v_flex()
                .gap(px(3.))
                .child(lab_threshold_slider(
                    "General",
                    "st-lth-gen",
                    lab_th.general,
                    p,
                    |s, v| s.tagger_ui.lab_thresholds.general = v,
                    cx,
                ))
                .child(lab_threshold_slider(
                    "Character",
                    "st-lth-chr",
                    lab_th.character,
                    p,
                    |s, v| s.tagger_ui.lab_thresholds.character = v,
                    cx,
                ))
                .child(lab_threshold_slider(
                    "Franchise",
                    "st-lth-fran",
                    lab_th.franchise,
                    p,
                    |s, v| s.tagger_ui.lab_thresholds.franchise = v,
                    cx,
                ))
                .child(lab_threshold_slider(
                    "Artist",
                    "st-lth-art",
                    lab_th.artist,
                    p,
                    |s, v| s.tagger_ui.lab_thresholds.artist = v,
                    cx,
                ))
                .child(lab_threshold_slider(
                    "Meta",
                    "st-lth-met",
                    lab_th.meta,
                    p,
                    |s, v| s.tagger_ui.lab_thresholds.meta = v,
                    cx,
                )),
        )
        // Apply to defaults + Save as preset
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .flex_wrap()
                .gap(px(8.))
                .child(action_chip(
                    "st-lab-apply",
                    "Apply to defaults",
                    IconName::Check,
                    false,
                    p,
                    cx.listener(|this, _, _, cx| {
                        let l = this.tagger_ui.lab_thresholds;
                        this.settings.tagger.general_threshold = l.general;
                        this.settings.tagger.character_threshold = l.character;
                        this.settings.tagger.franchise_threshold = l.franchise;
                        this.settings.tagger.artist_threshold = l.artist;
                        this.settings.tagger.meta_threshold = l.meta;
                        this.persist_settings();
                        this.status_notice =
                            Some("Applied Testing Lab thresholds to defaults.".to_string());
                        cx.notify();
                    }),
                ))
                .child(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .child(
                            div().w(px(150.)).child(
                                Input::new(&st.lab_preset_name_input, accent_input_menu)
                                    .filled(px(26.), p.hover),
                            ),
                        )
                        .child(action_chip(
                            "st-lab-save-preset",
                            "Save as preset",
                            IconName::Save,
                            false,
                            p,
                            cx.listener(|this, _, window, cx| {
                                let name = this
                                    .tagger_ui
                                    .lab_preset_name_input
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .to_string();
                                if name.is_empty() {
                                    this.tagger_ui.lab_error =
                                        Some("Enter a preset name before saving.".to_string());
                                    cx.notify();
                                    return;
                                }
                                let l = this.tagger_ui.lab_thresholds;
                                let preset = CustomThresholdPreset {
                                    name: name.clone(),
                                    general: l.general,
                                    character: l.character,
                                    franchise: l.franchise,
                                    artist: l.artist,
                                    meta: l.meta,
                                };
                                if let Some(existing) = this
                                    .settings
                                    .tagger
                                    .custom_presets
                                    .iter_mut()
                                    .find(|p| p.name.eq_ignore_ascii_case(&name))
                                {
                                    *existing = preset;
                                } else {
                                    this.settings.tagger.custom_presets.push(preset);
                                }
                                this.tagger_ui
                                    .lab_preset_name_input
                                    .update(cx, |input, cx| input.set_value("", window, cx));
                                this.tagger_ui.lab_error = None;
                                this.persist_settings();
                                cx.notify();
                            }),
                        )),
                ),
        );

    // Live grouped results
    if let Some(ref result) = st.lab_result {
        let included_count = result
            .tags
            .iter()
            .filter(|t| t.score >= lab_th.threshold_for(t.category))
            .count();
        let total_count = result.tags.len();
        let rating_txt = result
            .rating
            .as_ref()
            .map_or("Rating: none".to_string(), |r| {
                format!("Rating: {} ({:.2})", r.name, r.score)
            });
        let show_excluded = st.lab_show_excluded;

        let mut results_col = v_flex()
            .pt(px(6.))
            .gap(px(8.))
            .border_t(BORDER)
            .border_color(p.divider)
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .items_center()
                            .flex_wrap()
                            .text_xs()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child(format!("{included_count} / {total_count} tags")),
                            )
                            .child(div().text_color(p.text_secondary).child(rating_txt))
                            .child(div().text_color(p.text_tertiary).child(format!(
                                "{} • {} • {} ms",
                                result.model_ids.join(", "),
                                result.provider,
                                result.elapsed_ms
                            ))),
                    )
                    .child(choice_pill(
                        "st-lab-toggle-excl",
                        if show_excluded {
                            "Hide below threshold"
                        } else {
                            "Show below threshold"
                        },
                        show_excluded,
                        p,
                        cx.listener(|this, _, _, cx| {
                            this.tagger_ui.lab_show_excluded = !this.tagger_ui.lab_show_excluded;
                            cx.notify();
                        }),
                    )),
            );

        for cat in [
            TagCategory::Character,
            TagCategory::Franchise,
            TagCategory::Artist,
            TagCategory::General,
            TagCategory::Meta,
        ] {
            let th = lab_th.threshold_for(cat);
            let mut cat_tags: Vec<&seiri_tagger::labels::ModelScoredTag> = result
                .tags
                .iter()
                .filter(|t| t.category == cat && (show_excluded || t.score >= th))
                .collect();
            if cat_tags.is_empty() {
                continue;
            }
            cat_tags.sort_by(|a, b| b.score.total_cmp(&a.score));
            let cat_included = cat_tags.iter().filter(|t| t.score >= th).count();
            let (tint_bg, tint_border, tint_fg) = chip_tint(cat, &shell.settings.gallery, p);
            let chips = h_flex()
                .gap(px(4.))
                .flex_wrap()
                .children(cat_tags.into_iter().map(|t| {
                    let included = t.score >= th;
                    let text = format!("{} {:.2}", t.name, t.score);
                    if included {
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(radius::SMALL)
                            .bg(tint_bg)
                            .border(BORDER)
                            .border_color(tint_border)
                            .text_xs()
                            .text_color(tint_fg)
                            .child(text)
                    } else {
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(radius::SMALL)
                            .bg(gpui::transparent_black())
                            .border(BORDER)
                            .border_dashed()
                            .border_color(p.border)
                            .text_xs()
                            .text_color(p.text_tertiary)
                            .opacity(0.75)
                            .child(text)
                    }
                }));
            results_col = results_col.child(
                v_flex()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_secondary)
                            .child(format!("{} ({cat_included})", cat.label())),
                    )
                    .child(chips),
            );
        }

        panel = panel.child(results_col);
    }

    panel.into_any_element()
}

fn lab_threshold_slider(
    label: &'static str,
    id_prefix: &'static str,
    value: f32,
    p: &Palette,
    set_fn: fn(&mut SeiriShell, f32),
    cx: &mut Context<SeiriShell>,
) -> impl IntoElement {
    let clamped = value.clamp(0.05, 0.95);
    let frac = ((clamped - 0.05) / 0.90).clamp(0.0, 1.0);
    let track_bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
    let track_paint = track_bounds.clone();
    h_flex()
        .gap(px(8.))
        .items_center()
        .child(
            div()
                .w(px(76.))
                .text_xs()
                .text_color(p.text_secondary)
                .child(label),
        )
        .child(
            div()
                .id((id_prefix, 1u64))
                .px(px(6.))
                .py(px(1.))
                .rounded(radius::SMALL)
                .bg(p.hover)
                .text_xs()
                .text_color(p.text)
                .cursor_pointer()
                .child("−")
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next = ((clamped - 0.01) * 100.0).round() / 100.0;
                    set_fn(this, next.clamp(0.05, 0.95));
                    cx.notify();
                })),
        )
        .child(
            div()
                .id((id_prefix, 3u64))
                .relative()
                .w(px(220.))
                .h(px(14.))
                .flex()
                .items_center()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        let b = track_bounds.get();
                        if f32::from(b.size.width) > 1.0 {
                            let t = ((f32::from(ev.position.x - b.left()))
                                / f32::from(b.size.width))
                            .clamp(0.0, 1.0);
                            let raw = 0.05 + t * 0.90;
                            let next = ((raw * 100.0).round() / 100.0).clamp(0.05, 0.95);
                            set_fn(this, next);
                            cx.notify();
                        }
                    }),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(5.))
                        .rounded_full()
                        .bg(p.hover)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(frac))
                                .rounded_full()
                                .bg(p.accent),
                        ),
                )
                .child(
                    canvas(move |b, _, _| track_paint.set(b), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                ),
        )
        .child(
            div()
                .id((id_prefix, 2u64))
                .px(px(6.))
                .py(px(1.))
                .rounded(radius::SMALL)
                .bg(p.hover)
                .text_xs()
                .text_color(p.text)
                .cursor_pointer()
                .child("+")
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next = ((clamped + 0.01) * 100.0).round() / 100.0;
                    set_fn(this, next.clamp(0.05, 0.95));
                    cx.notify();
                })),
        )
        .child(
            div()
                .w(px(36.))
                .text_xs()
                .text_color(p.text)
                .child(format!("{clamped:.2}")),
        )
}

fn threshold_slider_row(
    label: &'static str,
    id_prefix: &'static str,
    value: f32,
    p: &Palette,
    set_fn: fn(&mut SeiriShell, f32),
    cx: &mut Context<SeiriShell>,
) -> impl IntoElement {
    let clamped = value.clamp(0.05, 0.95);
    let frac = ((clamped - 0.05) / 0.90).clamp(0.0, 1.0);
    let track_bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
    let track_paint = track_bounds.clone();
    h_flex()
        .gap(px(10.))
        .items_center()
        .child(
            div()
                .w(px(90.))
                .text_xs()
                .text_color(p.text_secondary)
                .child(label),
        )
        .child(
            div()
                .id((id_prefix, 1u64))
                .px(px(7.))
                .py(px(2.))
                .rounded(radius::SMALL)
                .bg(p.hover)
                .text_xs()
                .text_color(p.text)
                .cursor_pointer()
                .child("−")
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next = ((clamped - 0.05) * 100.0).round() / 100.0;
                    set_fn(this, next.clamp(0.05, 0.95));
                    this.persist_settings();
                    cx.notify();
                })),
        )
        .child(
            div()
                .id((id_prefix, 3u64))
                .relative()
                .w(px(220.))
                .h(px(16.))
                .flex()
                .items_center()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        let b = track_bounds.get();
                        if f32::from(b.size.width) > 1.0 {
                            let t = ((f32::from(ev.position.x - b.left()))
                                / f32::from(b.size.width))
                            .clamp(0.0, 1.0);
                            let raw = 0.05 + t * 0.90;
                            let next = ((raw * 20.0).round() / 20.0).clamp(0.05, 0.95);
                            set_fn(this, next);
                            this.persist_settings();
                            cx.notify();
                        }
                    }),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(6.))
                        .rounded_full()
                        .bg(p.hover)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(frac))
                                .rounded_full()
                                .bg(p.accent),
                        ),
                )
                .child(
                    canvas(move |b, _, _| track_paint.set(b), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                ),
        )
        .child(
            div()
                .id((id_prefix, 2u64))
                .px(px(7.))
                .py(px(2.))
                .rounded(radius::SMALL)
                .bg(p.hover)
                .text_xs()
                .text_color(p.text)
                .cursor_pointer()
                .child("+")
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next = ((clamped + 0.05) * 100.0).round() / 100.0;
                    set_fn(this, next.clamp(0.05, 0.95));
                    this.persist_settings();
                    cx.notify();
                })),
        )
        .child(
            div()
                .w(px(40.))
                .text_xs()
                .text_color(p.text)
                .child(format!("{clamped:.2}")),
        )
}

fn primary_btn_owned(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    icon_name: IconName,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .role(Role::Button)
        .h(px(28.))
        .px(px(10.))
        .gap(px(5.))
        .items_center()
        .rounded(radius::SMALL)
        .bg(p.accent)
        .text_color(p.accent_text)
        .text_xs()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .cursor_pointer()
        .child(Icon::new(icon_name).size(icon::XS))
        .child(label.into())
        .on_click(on_click)
}

fn render_bridge_section(
    shell: &mut SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    div()
        .max_w(px(740.))
        .child(crate::bridge_ui::render_bridge_settings_card(shell, p, cx))
        .into_any_element()
}

fn render_updates_section(
    shell: &SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let channel = shell.settings.updates.channel;
    let check_startup = shell.settings.updates.check_on_startup;
    let data_dir = seiri_app::data_directory();
    let active_accel = shell
        .tagger_ui
        .last_active_provider
        .clone()
        .unwrap_or_else(|| match shell.settings.tagger.execution_provider {
            ExecutionProvider::Auto => "Auto (CUDA → DirectML → CPU)".to_string(),
            ExecutionProvider::Cuda => "CUDA".to_string(),
            ExecutionProvider::DirectMl => "DirectML".to_string(),
            ExecutionProvider::Cpu => "CPU".to_string(),
        });
    let counts = shell.snapshot.counts;
    let tagged_count = counts.total.saturating_sub(counts.untagged);

    let about_info_row = |icon_name: IconName, label: &'static str, value: String| {
        h_flex()
            .p(px(10.))
            .gap(px(10.))
            .items_center()
            .rounded(radius::SMALL)
            .bg(p.tile_bg)
            .border(BORDER)
            .border_color(p.border)
            .child(
                div()
                    .size(px(28.))
                    .flex_shrink_0()
                    .rounded(radius::SMALL)
                    .bg(p.hover)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(icon_name).size(icon::XS).text_color(p.accent)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(div().text_xs().text_color(p.text_tertiary).child(label))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text)
                            .truncate()
                            .child(value),
                    ),
            )
    };

    v_flex()
        .max_w(px(740.))
        .gap(px(14.))
        .child(
            v_flex()
                .p(px(16.))
                .gap(px(12.))
                .rounded(radius::MEDIUM)
                .bg(p.card_bg)
                .border(BORDER)
                .border_color(p.border)
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .items_center()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child("Updates"),
                                )
                                .child(small_badge(format!("v{}", seiri_core::VERSION), true, p)),
                        )
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .items_center()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(p.text_secondary)
                                        .child("Auto-check on startup"),
                                )
                                .child(fluent_switch(
                                    "upd-startup",
                                    check_startup,
                                    p,
                                    cx.listener(|this, _, _, cx| {
                                        this.settings.updates.check_on_startup =
                                            !this.settings.updates.check_on_startup;
                                        this.persist_settings();
                                        cx.notify();
                                    }),
                                )),
                        ),
                )
                .child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .child("Release channel"),
                        )
                        .child(choice_pill(
                            "upd-prerelease",
                            "Pre-release",
                            channel == UpdateChannel::PreRelease,
                            p,
                            cx.listener(|this, _, _, cx| {
                                this.settings.updates.channel = UpdateChannel::PreRelease;
                                this.persist_settings();
                                cx.notify();
                            }),
                        ))
                        .child(choice_pill(
                            "upd-stable",
                            "Stable",
                            channel == UpdateChannel::Stable,
                            p,
                            cx.listener(|this, _, _, cx| {
                                this.settings.updates.channel = UpdateChannel::Stable;
                                this.persist_settings();
                                cx.notify();
                            }),
                        )),
                )
                .child(div().h(px(1.)).bg(p.divider))
                .child(crate::updater_ui::render_updates_controls(shell, p, cx)),
        )
        .child(
            v_flex()
                .p(px(16.))
                .gap(px(14.))
                .rounded(radius::MEDIUM)
                .bg(p.card_bg)
                .border(BORDER)
                .border_color(p.border)
                .child(
                    // Hero header inspired by Seiri Android
                    h_flex()
                        .gap(px(14.))
                        .items_center()
                        .child(
                            div()
                                .size(px(50.))
                                .flex_shrink_0()
                                .rounded(radius::MEDIUM)
                                .bg(p.selection)
                                .border(BORDER)
                                .border_color(p.selection_border)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::new(IconName::Sparkles)
                                        .size(px(24.))
                                        .text_color(p.accent),
                                ),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(3.))
                                .child(
                                    h_flex()
                                        .gap(px(8.))
                                        .items_center()
                                        .child(
                                            div()
                                                .text_lg()
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(p.text)
                                                .child("Seiri for Windows"),
                                        )
                                        .child(small_badge(
                                            format!("v{}", seiri_core::VERSION),
                                            true,
                                            p,
                                        )),
                                )
                                .child(div().text_xs().text_color(p.text_secondary).child(
                                    "Fast local AI-assisted media library & Danbooru tagger",
                                )),
                        ),
                )
                .child(
                    v_flex()
                        .gap(px(8.))
                        .child(about_info_row(
                            IconName::Package,
                            "Build & Architecture",
                            format!(
                                "Windows {} • {} • v{}",
                                std::env::consts::ARCH,
                                if cfg!(debug_assertions) {
                                    "Debug"
                                } else {
                                    "Release"
                                },
                                seiri_core::VERSION
                            ),
                        ))
                        .child(about_info_row(
                            IconName::Cpu,
                            "GPU & Acceleration",
                            format!("{} • Tagger: {active_accel}", shell.gpu_adapter),
                        ))
                        .child(about_info_row(
                            IconName::Images,
                            "Library Stats",
                            format!(
                                "{} items · {} tagged · {} tags · {} folders",
                                format_count(counts.total),
                                format_count(tagged_count),
                                format_count(counts.tag_count),
                                format_count(shell.snapshot.folders.len()),
                            ),
                        ))
                        .child(
                            h_flex()
                                .p(px(10.))
                                .gap(px(10.))
                                .items_center()
                                .rounded(radius::SMALL)
                                .bg(p.tile_bg)
                                .border(BORDER)
                                .border_color(p.border)
                                .child(
                                    div()
                                        .size(px(28.))
                                        .flex_shrink_0()
                                        .rounded(radius::SMALL)
                                        .bg(p.hover)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            Icon::new(IconName::HardDrive)
                                                .size(icon::XS)
                                                .text_color(p.accent),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(1.))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(p.text_tertiary)
                                                .child("Data Directory"),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(p.text)
                                                .truncate()
                                                .child(seiri_core::display_path(&data_dir)),
                                        ),
                                )
                                .child(icon_action_btn(
                                    "about-open-data-dir",
                                    IconName::FolderOpen,
                                    "Open data directory",
                                    false,
                                    false,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        this.open_or_reveal_dir(data_dir.clone(), cx);
                                    }),
                                )),
                        ),
                )
                .child(
                    h_flex()
                        .gap(px(8.))
                        .flex_wrap()
                        .child(action_chip(
                            "settings-shortcuts-btn",
                            "Keyboard Shortcuts (F1)",
                            IconName::Keyboard,
                            false,
                            p,
                            cx.listener(|this, _, _, cx| {
                                this.shortcuts_open = true;
                                cx.notify();
                            }),
                        ))
                        .child(action_chip(
                            "about-github-link",
                            "GitHub Repository",
                            IconName::ExternalLink,
                            false,
                            p,
                            cx.listener(|this, _, _, cx| {
                                if let Err(err) = seiri_app::open_external_url(
                                    "https://github.com/AkoShreyu/Seiri-Windows",
                                ) {
                                    this.status_notice = Some(err);
                                    cx.notify();
                                }
                            }),
                        )),
                ),
        )
        .into_any_element()
}

impl SeiriShell {
    fn open_or_reveal_dir(&mut self, dir: std::path::PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { seiri_app::library::open_media_file(&dir) })
                .await;
            if let Err(err) = res {
                let _ = this.update(cx, |shell, cx| {
                    shell.status_notice = Some(format!("Open folder failed: {err}"));
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

pub(crate) fn section_card(
    title: &'static str,
    subtitle: Option<String>,
    p: &Palette,
) -> gpui::Div {
    v_flex()
        .p(px(16.))
        .gap(px(10.))
        .rounded(radius::MEDIUM)
        .bg(p.card_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            v_flex()
                .gap(px(2.))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child(title),
                )
                .when_some(subtitle, |d, sub| {
                    d.child(div().text_xs().text_color(p.text_secondary).child(sub))
                }),
        )
}

pub(crate) fn action_chip(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    icon_name: IconName,
    danger: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let hover = p.pressed;
    h_flex()
        .id(id)
        .role(Role::Button)
        .h(px(30.))
        .px(px(10.))
        .gap(px(6.))
        .rounded(radius::SMALL)
        .bg(p.hover)
        .border(BORDER)
        .border_color(p.border)
        .text_xs()
        .text_color(if danger { p.danger } else { p.text })
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(Icon::new(icon_name).size(icon::XS))
        .child(label.into())
        .on_click(on_click)
}

pub(crate) fn choice_pill(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    selected: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let hover = p.hover;
    h_flex()
        .id(id)
        .role(Role::Button)
        .h(px(30.))
        .px(px(12.))
        .rounded(radius::SMALL)
        .border(BORDER)
        .border_color(if selected {
            p.selection_border
        } else {
            p.border
        })
        .bg(if selected { p.selection } else { p.tile_bg })
        .text_xs()
        .text_color(if selected { p.accent } else { p.text })
        .cursor_pointer()
        .hover(move |s| s.bg(if selected { p.selection } else { hover }))
        .child(label.into())
        .on_click(on_click)
}

pub(crate) fn icon_action_btn(
    id: impl Into<gpui::ElementId>,
    icon_name: IconName,
    tooltip: impl Into<gpui::SharedString>,
    accent: bool,
    danger: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let tip: gpui::SharedString = tooltip.into();
    let hover = p.pressed;
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(tip.clone())
        .size(px(28.))
        .flex_shrink_0()
        .justify_center()
        .items_center()
        .rounded(radius::SMALL)
        .border(BORDER)
        .border_color(if accent { p.selection_border } else { p.border })
        .bg(if accent { p.selection } else { p.hover })
        .cursor_pointer()
        .hover(move |s| s.bg(if accent { p.selection } else { hover }))
        .tooltip(move |_, cx| seiri_ui::tooltip::text(tip.clone(), cx))
        .child(Icon::new(icon_name).size(icon::XS).text_color(if danger {
            p.danger
        } else if accent {
            p.accent
        } else {
            p.text
        }))
        .on_click(on_click)
        .into_any_element()
}

pub(crate) fn dashed_border_overlay(color: gpui::Hsla) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x0 = f32::from(bounds.origin.x);
            let y0 = f32::from(bounds.origin.y);
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            if w < 12.0 || h < 12.0 {
                return;
            }
            let thickness = px(1.5);
            let dash = 6.0_f32;
            let gap = 5.0_f32;
            let step = dash + gap;
            let inset = 4.0_f32;
            let mut x = x0 + inset;
            while x < x0 + w - inset {
                let seg_w = (x0 + w - inset - x).min(dash);
                window.paint_quad(gpui::fill(
                    gpui::Bounds::new(gpui::point(px(x), px(y0)), gpui::size(px(seg_w), thickness)),
                    color,
                ));
                window.paint_quad(gpui::fill(
                    gpui::Bounds::new(
                        gpui::point(px(x), px(y0 + h - 1.5)),
                        gpui::size(px(seg_w), thickness),
                    ),
                    color,
                ));
                x += step;
            }
            let mut y = y0 + inset;
            while y < y0 + h - inset {
                let seg_h = (y0 + h - inset - y).min(dash);
                window.paint_quad(gpui::fill(
                    gpui::Bounds::new(gpui::point(px(x0), px(y)), gpui::size(thickness, px(seg_h))),
                    color,
                ));
                window.paint_quad(gpui::fill(
                    gpui::Bounds::new(
                        gpui::point(px(x0 + w - 1.5), px(y)),
                        gpui::size(thickness, px(seg_h)),
                    ),
                    color,
                ));
                y += step;
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

fn theme_subsection_label(label: &str, p: &Palette) -> impl IntoElement {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_secondary)
        .child(label.to_string())
}

fn theme_swatch_card(
    id: impl Into<gpui::ElementId>,
    name: impl Into<gpui::SharedString>,
    tp: &Palette,
    committed: bool,
    previewed: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let hover = p.tile_hover;
    let name: gpui::SharedString = name.into();
    let dots = [tp.window_bg, tp.card_bg, tp.accent];

    v_flex()
        .id(id)
        .role(Role::Button)
        .flex_1()
        .min_w_0()
        .h(px(74.))
        .px(px(10.))
        .py(px(10.))
        .gap(px(8.))
        .items_center()
        .justify_center()
        .rounded(radius::MEDIUM)
        .border(if previewed || committed {
            px(1.5)
        } else {
            BORDER
        })
        .border_color(if previewed {
            p.accent
        } else if committed {
            p.selection_border
        } else {
            p.border
        })
        .bg(if previewed { p.selection } else { p.tile_bg })
        .cursor_pointer()
        .hover(move |s| s.bg(if previewed { p.selection } else { hover }))
        .child(
            h_flex()
                .items_center()
                .justify_center()
                .children(dots.into_iter().enumerate().map(|(ix, c)| {
                    div()
                        .size(px(20.))
                        .when(ix > 0, |d| d.ml(px(-6.)))
                        .rounded_full()
                        .bg(c)
                        .border(px(1.5))
                        .border_color(p.card_bg)
                })),
        )
        .child(
            h_flex()
                .w_full()
                .gap(px(4.))
                .items_center()
                .justify_center()
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .font_weight(if previewed || committed {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if previewed { p.accent } else { p.text })
                        .child(name),
                )
                .when(committed, |d| {
                    d.child(
                        div().flex_shrink_0().child(
                            Icon::new(IconName::Check)
                                .size(px(11.))
                                .text_color(p.accent),
                        ),
                    )
                }),
        )
        .on_click(on_click)
        .into_any_element()
}

fn backdrop_swatch_card(
    id: impl Into<gpui::ElementId>,
    mode: BackdropMode,
    tp: &Palette,
    selected: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let hover = p.tile_hover;
    let dots = match mode {
        BackdropMode::MicaAlt => [
            wash(tp.window_bg, tp.accent, 0.20),
            tp.sidebar_bg,
            tp.accent.opacity(0.65),
        ],
        BackdropMode::Mica => [
            wash(tp.window_bg, tp.accent, 0.08),
            tp.content_bg.opacity(0.75),
            tp.accent.opacity(0.45),
        ],
        BackdropMode::Acrylic => [
            tp.card_bg.opacity(0.55),
            tp.content_bg.opacity(0.42),
            tp.accent.opacity(0.55),
        ],
        BackdropMode::Solid => [tp.window_bg, tp.card_bg, tp.text_secondary],
    };

    v_flex()
        .id(id)
        .role(Role::Button)
        .flex_1()
        .min_w_0()
        .h(px(74.))
        .px(px(10.))
        .py(px(10.))
        .gap(px(8.))
        .items_center()
        .justify_center()
        .rounded(radius::MEDIUM)
        .border(if selected { px(1.5) } else { BORDER })
        .border_color(if selected { p.accent } else { p.border })
        .bg(if selected { p.selection } else { p.tile_bg })
        .cursor_pointer()
        .hover(move |s| s.bg(if selected { p.selection } else { hover }))
        .child(
            h_flex()
                .items_center()
                .justify_center()
                .children(dots.into_iter().enumerate().map(|(ix, c)| {
                    div()
                        .size(px(20.))
                        .when(ix > 0, |d| d.ml(px(-6.)))
                        .rounded_full()
                        .bg(c)
                        .border(px(1.5))
                        .border_color(p.card_bg)
                })),
        )
        .child(
            h_flex()
                .w_full()
                .gap(px(4.))
                .items_center()
                .justify_center()
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if selected { p.accent } else { p.text })
                        .child(mode.display_name()),
                )
                .when(selected, |d| {
                    d.child(
                        div().flex_shrink_0().child(
                            Icon::new(IconName::Check)
                                .size(px(11.))
                                .text_color(p.accent),
                        ),
                    )
                }),
        )
        .on_click(on_click)
        .into_any_element()
}

fn render_unified_theme_preview(
    tp: &Palette,
    _backdrop: BackdropMode,
    gallery: &GallerySettings,
    _theme_label: &str,
    _ui_palette: &Palette,
) -> AnyElement {
    // Ported directly from Figma node 143:686 (537x291 proportions scaled to 470x255).
    let topbar_bg = if gallery.gallery_topbar_accent {
        wash(tp.content_bg, tp.accent, if tp.dark { 0.18 } else { 0.12 })
    } else {
        tp.content_bg
    };
    let topbar_border = if gallery.gallery_topbar_accent {
        tp.selection_border.opacity(0.55)
    } else {
        tp.divider
    };
    let tile_r = (gallery.tile_corner_radius_px() * 0.8).clamp(0.0, 14.0);
    let nav_tint = wash(tp.sidebar_bg, tp.accent, if tp.dark { 0.18 } else { 0.12 });
    let tile_colors = [0x7DBDBD_u32, 0xC0D091, 0x531516, 0x382650];

    v_flex()
        .w(px(470.))
        .h(px(255.))
        .rounded(px(8.))
        .border(BORDER)
        .border_color(tp.border)
        .bg(tp.sidebar_bg)
        .overflow_hidden()
        .child(
            // Top tab row (Figma nodes 141:272 active tab + 141:273 inactive tab)
            h_flex()
                .h(px(21.))
                .px(px(12.))
                .pt(px(4.))
                .gap(px(7.))
                .items_center()
                .child(
                    div()
                        .w(px(70.))
                        .h(px(12.))
                        .rounded(px(3.5))
                        .bg(tp.tab_active),
                )
                .child(div().w(px(70.)).h(px(12.)).rounded(px(3.5)).bg(tp.card_bg)),
        )
        .child(
            // Main split: left sidebar + inset rounded content pane
            h_flex()
                .flex_1()
                .min_h_0()
                .child(
                    v_flex()
                        .w(px(100.))
                        .h_full()
                        .px(px(12.))
                        .pt(px(9.))
                        .gap(px(7.))
                        // Active sidebar item (141:268)
                        .child(div().w_full().h(px(18.)).rounded(px(4.)).bg(nav_tint))
                        // Primary nav skeleton rows (141:269, 141:270)
                        .child(div().w(px(58.)).h(px(6.)).rounded(px(3.)).bg(nav_tint))
                        .child(div().w(px(58.)).h(px(6.)).rounded(px(3.)).bg(nav_tint))
                        // Divider (141:274)
                        .child(div().w_full().h(px(1.)).my(px(1.)).bg(tp.divider))
                        // Folder row with count pill (141:330 + 141:340)
                        .child(
                            h_flex()
                                .w_full()
                                .justify_between()
                                .items_center()
                                .child(div().w(px(52.)).h(px(6.)).rounded(px(3.)).bg(nav_tint))
                                .child(div().w(px(17.)).h(px(6.)).rounded(px(3.)).bg(nav_tint)),
                        )
                        .child(div().w(px(50.)).h(px(6.)).rounded(px(3.)).bg(nav_tint))
                        .child(div().w(px(68.)).h(px(6.)).rounded(px(3.)).bg(nav_tint))
                        .child(div().w(px(32.)).h(px(6.)).rounded(px(3.)).bg(nav_tint))
                        // Divider (141:337)
                        .child(div().w_full().h(px(1.)).my(px(1.)).bg(tp.divider))
                        // Bottom nav skeleton row (141:338)
                        .child(div().w(px(44.)).h(px(6.)).rounded(px(3.)).bg(nav_tint)),
                )
                .child(
                    // Inset gallery pane (141:271)
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .rounded_tl(px(8.))
                        .rounded_tr(px(8.))
                        .rounded_bl(px(8.))
                        .rounded_br(px(8.))
                        .border(BORDER)
                        .border_color(tp.border)
                        .bg(tp.content_bg)
                        .overflow_hidden()
                        .child(
                            // Command bar (141:275) + Search pill (141:339)
                            h_flex()
                                .h(px(18.))
                                .px(px(9.))
                                .items_center()
                                .bg(topbar_bg)
                                .border_b(BORDER)
                                .border_color(topbar_border)
                                .child(div().w(px(174.)).h(px(11.)).rounded(px(3.)).bg(tp.card_bg)),
                        )
                        .child(
                            // 4 colored media tiles (141:329, 334, 335, 336)
                            h_flex()
                                .flex_1()
                                .p(px(9.))
                                .gap(px(5.))
                                .items_start()
                                .children(tile_colors.into_iter().map(|hex| {
                                    div().flex_1().h(px(74.)).rounded(px(tile_r)).bg(rgb(hex))
                                })),
                        )
                        .child(
                            // Bottom status bar (141:341)
                            div()
                                .h(px(18.))
                                .w_full()
                                .bg(tp.bar_bg)
                                .border_t(BORDER)
                                .border_color(tp.divider),
                        ),
                ),
        )
        .into_any_element()
}

fn render_gallery_card_designer(
    gallery: &GallerySettings,
    shell: &SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let corner_px = gallery.tile_corner_radius_px();
    let show_outline = gallery.selection_style.shows_outline();
    let border_px = if show_outline { 2.0 } else { 1.0 };
    let inner_r = px((corner_px - border_px).max(0.0));
    let overlays = collect_corner_overlays(gallery, true, true, 69, Some("MP4"), Some("0:32"));

    let preview_art: AnyElement = match shell.preview_doodle.clone() {
        Some(im) => img(im)
            .size_full()
            .object_fit(ObjectFit::Cover)
            .rounded(inner_r)
            .into_any_element(),
        None => div()
            .size_full()
            .rounded(inner_r)
            .bg(rgb(0x7B8089))
            .into_any_element(),
    };

    let card_frame = div()
        .id("gallery-card-live-preview")
        .relative()
        .w(px(270.))
        .h(px(196.))
        .flex_shrink_0()
        .rounded(px(corner_px))
        .bg(if show_outline { p.selection } else { p.tile_bg })
        .border(if show_outline { px(2.) } else { BORDER })
        .border_color(if show_outline { p.accent } else { p.border })
        .overflow_hidden()
        .child(preview_art);

    let card_with_overlays =
        append_tile_corner_overlays(card_frame, &overlays, None, true, false, p, cx);

    let render_corner_box = |corner: BadgeCorner, title: &'static str| {
        let items: Vec<TileOverlayItem> = TileOverlayItem::ALL
            .iter()
            .copied()
            .filter(|ov| ov.is_visible(gallery) && ov.corner(gallery) == corner)
            .collect();
        let moves = adjacent_corner_moves(corner);

        let mut box_el = v_flex()
            .w_full()
            .p(px(8.))
            .gap(px(5.))
            .rounded(radius::SMALL)
            .bg(p.tile_bg)
            .border(BORDER)
            .border_color(p.border)
            .child(
                div()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_tertiary)
                    .child(title),
            );

        if items.is_empty() {
            box_el = box_el.child(div().text_xs().text_color(p.text_tertiary).child("None"));
        } else {
            for ov in items {
                let id_base = (corner as u64) * 32 + (ov as u64) * 4;
                let (icon_a, dest_a, tip_a) = moves[0];
                let (icon_b, dest_b, tip_b) = moves[1];
                box_el = box_el.child(
                    v_flex()
                        .gap(px(2.))
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text)
                                .child(ov.label()),
                        )
                        .child(
                            h_flex()
                                .gap(px(4.))
                                .items_center()
                                .child(small_icon_step_btn(
                                    ("gc-mv-a", id_base),
                                    icon_a,
                                    tip_a,
                                    false,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        ov.set_corner(&mut this.settings.gallery, dest_a);
                                        this.persist_settings();
                                        cx.notify();
                                    }),
                                ))
                                .child(small_icon_step_btn(
                                    ("gc-mv-b", id_base),
                                    icon_b,
                                    tip_b,
                                    false,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        ov.set_corner(&mut this.settings.gallery, dest_b);
                                        this.persist_settings();
                                        cx.notify();
                                    }),
                                ))
                                .child(small_icon_step_btn(
                                    ("gc-hide", id_base),
                                    IconName::EyeOff,
                                    "Hide overlay",
                                    true,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        ov.set_visible(&mut this.settings.gallery, false);
                                        this.persist_settings();
                                        cx.notify();
                                    }),
                                )),
                        ),
                );
            }
        }
        box_el
    };

    h_flex()
        .w_full()
        .py(px(8.))
        .gap(px(16.))
        .justify_center()
        .items_stretch()
        .child(
            v_flex()
                .w(px(160.))
                .gap(px(28.))
                .justify_between()
                .child(render_corner_box(BadgeCorner::TopLeft, "Top-Left"))
                .child(render_corner_box(BadgeCorner::BottomLeft, "Bottom-Left")),
        )
        .child(
            v_flex()
                .justify_center()
                .items_center()
                .child(card_with_overlays),
        )
        .child(
            v_flex()
                .w(px(160.))
                .gap(px(28.))
                .justify_between()
                .child(render_corner_box(BadgeCorner::TopRight, "Top-Right"))
                .child(render_corner_box(BadgeCorner::BottomRight, "Bottom-Right")),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn numeric_slider_control(
    id_prefix: &'static str,
    value: u32,
    min: u32,
    max: u32,
    _step: u32,
    disabled: bool,
    bounds_cell: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    p: &Palette,
    on_track_down: impl Fn(&gpui::MouseDownEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_dec: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_inc: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let clamped = value.clamp(min, max);
    let span = (max.saturating_sub(min)).max(1) as f32;
    let frac = ((clamped - min) as f32 / span).clamp(0.0, 1.0);
    let paint_cell = bounds_cell;

    h_flex()
        .gap(px(8.))
        .items_center()
        .child(
            div()
                .id((id_prefix, 1u64))
                .role(Role::Button)
                .px(px(7.))
                .py(px(2.))
                .rounded(radius::SMALL)
                .bg(p.hover)
                .text_xs()
                .text_color(p.text)
                .when(!disabled, |d| d.cursor_pointer().on_click(on_dec))
                .child("−"),
        )
        .child(
            div()
                .id((id_prefix, 2u64))
                .relative()
                .w(px(200.))
                .h(px(20.))
                .flex()
                .items_center()
                .when(!disabled, |d| {
                    d.cursor_pointer()
                        .on_mouse_down(MouseButton::Left, on_track_down)
                })
                .child(
                    div()
                        .w_full()
                        .h(px(5.))
                        .rounded_full()
                        .bg(p.hover)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(frac))
                                .rounded_full()
                                .bg(p.accent),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .right(px(14.))
                        .top(px(3.))
                        .h(px(14.))
                        .child(
                            div()
                                .absolute()
                                .left(gpui::relative(frac))
                                .size(px(14.))
                                .rounded_full()
                                .bg(p.card_bg)
                                .border(BORDER)
                                .border_color(p.accent),
                        ),
                )
                .child(
                    canvas(move |b, _, _| paint_cell.set(b), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                ),
        )
        .child(
            div()
                .id((id_prefix, 3u64))
                .role(Role::Button)
                .px(px(7.))
                .py(px(2.))
                .rounded(radius::SMALL)
                .bg(p.hover)
                .text_xs()
                .text_color(p.text)
                .when(!disabled, |d| d.cursor_pointer().on_click(on_inc))
                .child("+"),
        )
        .into_any_element()
}

pub(crate) fn seahash_str(s: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in s.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_quick_action_drag_reorders_moves_zones_and_hides_without_dups() {
        let mut g = GallerySettings {
            inspector_action_rows: vec![
                vec![
                    QuickAction::Lightbox,
                    QuickAction::Open,
                    QuickAction::Favorite,
                ],
                vec![QuickAction::Copy],
            ],
            inspector_overflow_actions: vec![QuickAction::Reveal],
            ..Default::default()
        };

        // Forward reorder inside Row 0: move Lightbox to index 3 (end)
        move_sidebar_action(
            &mut g,
            QuickAction::Lightbox,
            SidebarQaZone::Row(0),
            SidebarQaZone::Row(0),
            Some(3),
        );
        assert_eq!(
            g.inspector_action_rows[0],
            vec![
                QuickAction::Open,
                QuickAction::Favorite,
                QuickAction::Lightbox
            ]
        );

        // Cross-row move: Copy -> Row 0 at index 1
        move_sidebar_action(
            &mut g,
            QuickAction::Copy,
            SidebarQaZone::Row(1),
            SidebarQaZone::Row(0),
            Some(1),
        );
        assert_eq!(
            g.inspector_action_rows[0],
            vec![
                QuickAction::Open,
                QuickAction::Copy,
                QuickAction::Favorite,
                QuickAction::Lightbox
            ]
        );
        assert!(g.inspector_action_rows[1].is_empty());

        // Move to Hidden
        move_sidebar_action(
            &mut g,
            QuickAction::Open,
            SidebarQaZone::Row(0),
            SidebarQaZone::Hidden,
            None,
        );
        assert!(!g.inspector_actions.contains(&QuickAction::Open));
        assert!(!g.inspector_overflow_actions.contains(&QuickAction::Open));

        // Move from Hidden back to Overflow
        move_sidebar_action(
            &mut g,
            QuickAction::Open,
            SidebarQaZone::Hidden,
            SidebarQaZone::Overflow,
            Some(0),
        );
        assert_eq!(
            g.inspector_overflow_actions,
            vec![QuickAction::Open, QuickAction::Reveal]
        );
    }

    #[test]
    fn floating_bar_drag_and_category_reorder_work_cleanly() {
        let mut g = GallerySettings {
            selection_bar_actions: vec![
                QuickAction::Favorite,
                QuickAction::Copy,
                QuickAction::Reveal,
            ],
            selection_bar_overflow_actions: vec![QuickAction::Open],
            ..Default::default()
        };

        move_floating_action(
            &mut g,
            QuickAction::Reveal,
            FloatingBarQaZone::Main,
            FloatingBarQaZone::Main,
            Some(0),
        );
        assert_eq!(
            g.selection_bar_actions,
            vec![
                QuickAction::Reveal,
                QuickAction::Favorite,
                QuickAction::Copy
            ]
        );

        move_floating_action(
            &mut g,
            QuickAction::Copy,
            FloatingBarQaZone::Main,
            FloatingBarQaZone::Hidden,
            None,
        );
        assert!(!g.selection_bar_actions.contains(&QuickAction::Copy));
        assert!(
            !g.selection_bar_overflow_actions
                .contains(&QuickAction::Copy)
        );

        let mut order = vec![
            TagCategory::Franchise,
            TagCategory::Character,
            TagCategory::Artist,
        ];
        reorder_tag_category(&mut order, 2, 0);
        assert_eq!(
            order,
            vec![
                TagCategory::Artist,
                TagCategory::Franchise,
                TagCategory::Character,
            ]
        );
    }
}
