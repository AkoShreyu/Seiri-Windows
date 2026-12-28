//! Sectioned Settings view (`M3-T05`, polished for Feedback #9).

use std::sync::atomic::Ordering;

use gpui::{
    AnyElement, AppContext, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Role, StatefulInteractiveElement, Styled, canvas, div, px, rgb,
};
use seiri_core::{
    BadgeCorner, ExecutionProvider, GallerySettings, InspectorActionBarMode, QuickAction,
    SelectionIndicatorStyle, TileCornerRadius, UpdateChannel,
};
use seiri_tagger::catalog::{
    ModelCatalogEntry, ModelRole, PreprocessKind, ThresholdPreset, is_model_installed,
    merged_catalog,
};
use seiri_tagger::cuda_runtime::CudaInstallPhase;
use seiri_tagger::ffmpeg_runtime::FfmpegInstallPhase;
use seiri_tagger::llama_runtime::LlamaInstallPhase;
use seiri_tagger::models_directory;
use seiri_tagger::whisper_runtime::WhisperInstallPhase;
use seiri_ui::input::Input;
use seiri_ui::palette::wash;
use seiri_ui::scrollbar::{Scrollbar, ScrollbarMode};
use seiri_ui::tokens::{BORDER, icon, radius, typography};
use seiri_ui::{BackdropMode, FluentBuilder as _, Icon, IconName, Palette, h_flex, themes, v_flex};

use crate::menu::{MenuItem, OpenMenu};
use crate::shell::{SeiriShell, append_tile_corner_overlays};
use seiri_app::gallery_layout::collect_corner_overlays;
use seiri_app::state::{format_bytes, format_count};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SettingsSection {
    #[default]
    Appearance,
    Library,
    QuickActions,
    Tagging,
    Bridge,
    Updates,
}

impl SettingsSection {
    const ALL: &[(Self, IconName, &'static str)] = &[
        (Self::Appearance, IconName::Palette, "Appearance"),
        (Self::Library, IconName::Folder, "Library & Cache"),
        (
            Self::QuickActions,
            IconName::SlidersHorizontal,
            "Quick Actions",
        ),
        (Self::Tagging, IconName::Sparkles, "Tagging & Models"),
        (Self::Bridge, IconName::Wifi, "Companion Bridge"),
        (Self::Updates, IconName::Download, "Updates & About"),
    ];

    const fn title(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Library => "Library & Cache",
            Self::QuickActions => "Quick Actions",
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
        SettingsSection::Library => render_library_section(shell, p, cx),
        SettingsSection::QuickActions => render_quick_actions_section(shell, p, cx),
        SettingsSection::Tagging => render_tagging_section(shell, p, cx),
        SettingsSection::Bridge => render_bridge_section(shell, p, cx),
        SettingsSection::Updates => render_updates_section(shell, p, cx),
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
                .max_w(px(740.))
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

    let system_selected = active_theme.eq_ignore_ascii_case("system");
    let system_previewed = preview_theme.eq_ignore_ascii_case("system");
    let (system_palette, _) =
        themes::resolve_palette("system", BackdropMode::Solid, custom_dir.as_deref());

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

    let themes_top_row = h_flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .flex_wrap()
        .child(theme_swatch_card(
            "theme-system",
            "Follow System",
            &system_palette,
            system_selected,
            system_previewed,
            p,
            cx.listener(|this, _, _, cx| {
                this.settings_pending_theme = Some("system".to_string());
                cx.notify();
            }),
        ))
        .when_some(custom_dir, |d, dir| {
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
        });

    let backdrop_row = h_flex()
        .gap(px(8.))
        .flex_wrap()
        .items_center()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_secondary)
                .w(px(110.))
                .child("Window Backdrop"),
        )
        .children(BackdropMode::ALL.iter().map(|&mode| {
            let selected = mode == active_backdrop;
            choice_pill(
                ("backdrop", mode as u64),
                mode.display_name(),
                selected,
                p,
                cx.listener(move |this, _, window, cx| this.switch_backdrop(mode, window, cx)),
            )
        }));

    let accent_row = h_flex()
        .gap(px(8.))
        .flex_wrap()
        .items_center()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_secondary)
                .w(px(110.))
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
        ))
        .child(action_chip(
            "reset-accent",
            "System Accent",
            IconName::RotateCcw,
            false,
            p,
            cx.listener(|this, _, window, cx| {
                this.accent_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                this.apply_accent_hex("", window, cx);
            }),
        ));

    let gallery = shell.settings.gallery.clone();
    let unified_preview = render_unified_theme_preview(
        &preview_palette,
        active_backdrop,
        &gallery,
        &preview_theme_name,
        p,
    );

    let theme_workspace = section_card(
        "Theme Workspace",
        Some(
            "Preview themes, window backdrop, and accent color together before applying"
                .to_string(),
        ),
        p,
    )
    .child(unified_preview)
    .when(has_pending_theme, |d| {
        let pending_apply = preview_theme.clone();
        let label = format!("Previewing \"{preview_theme_name}\"");
        d.child(
            h_flex()
                .p(px(10.))
                .gap(px(10.))
                .justify_between()
                .items_center()
                .rounded(radius::SMALL)
                .bg(p.selection)
                .border(BORDER)
                .border_color(p.selection_border)
                .child(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .child(Icon::new(IconName::Eye).size(icon::XS).text_color(p.accent))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text)
                                .child(label),
                        ),
                )
                .child(
                    h_flex()
                        .gap(px(6.))
                        .child(action_chip(
                            "theme-discard-preview",
                            "Cancel",
                            IconName::X,
                            false,
                            p,
                            cx.listener(|this, _, _, cx| {
                                this.settings_pending_theme = None;
                                cx.notify();
                            }),
                        ))
                        .child(primary_btn_owned(
                            "theme-apply-preview",
                            "Apply Theme",
                            IconName::Check,
                            p,
                            cx.listener(move |this, _, window, cx| {
                                this.settings_pending_theme = None;
                                this.switch_theme(pending_apply.clone(), window, cx);
                            }),
                        )),
                ),
        )
    })
    .child(themes_top_row)
    .child(theme_subsection_label("Dark", p))
    .child(h_flex().flex_wrap().gap(px(8.)).children(dark_cards))
    .child(theme_subsection_label("Light", p))
    .child(h_flex().flex_wrap().gap(px(8.)).children(light_cards))
    .child(div().w_full().h(px(1.)).bg(p.divider))
    .child(backdrop_row)
    .child(accent_row);

    let live_preview = render_gallery_live_preview(&gallery, p, cx);
    let sel_enabled = gallery.selection_style.is_enabled();

    let corners_row = setting_control_row(
        "Rounded corners",
        h_flex()
            .gap(px(6.))
            .flex_wrap()
            .children(TileCornerRadius::ALL.iter().map(|&r| {
                choice_pill(
                    ("tile-radius", r as u64),
                    r.label(),
                    gallery.tile_corner_radius == r,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        this.settings.gallery.tile_corner_radius = r;
                        this.persist_settings();
                        cx.notify();
                    }),
                )
            })),
        p,
    );

    let selection_block =
        v_flex()
            .gap(px(6.))
            .child(setting_control_row(
                "Selection indicator",
                on_off_pill(
                    "sel-enabled-toggle",
                    sel_enabled,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        this.settings.gallery.selection_style = if sel_enabled {
                            SelectionIndicatorStyle::Off
                        } else {
                            SelectionIndicatorStyle::Both
                        };
                        this.persist_settings();
                        cx.notify();
                    }),
                ),
                p,
            ))
            .when(sel_enabled, |d| {
                d.child(
                    h_flex()
                        .pl(px(12.))
                        .gap(px(12.))
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .child(h_flex().gap(px(6.)).children(
                            SelectionIndicatorStyle::ALL.iter().map(|&style| {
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
                            }),
                        ))
                        .when(gallery.selection_style.shows_tick(), |row| {
                            row.child(visual_corner_picker(
                                "sel-corner",
                                gallery.selection_corner,
                                p,
                                cx,
                                |this, corner| this.settings.gallery.selection_corner = corner,
                            ))
                        }),
                )
            });

    let favorite_block = v_flex()
        .gap(px(6.))
        .child(setting_control_row(
            "Favorite red heart",
            on_off_pill(
                "fav-heart-toggle",
                gallery.show_favorite_heart,
                p,
                cx.listener(|this, _, _, cx| {
                    this.settings.gallery.show_favorite_heart =
                        !this.settings.gallery.show_favorite_heart;
                    this.persist_settings();
                    cx.notify();
                }),
            ),
            p,
        ))
        .when(gallery.show_favorite_heart, |d| {
            d.child(
                h_flex()
                    .pl(px(12.))
                    .justify_end()
                    .child(visual_corner_picker(
                        "fav-corner",
                        gallery.favorite_corner,
                        p,
                        cx,
                        |this, corner| this.settings.gallery.favorite_corner = corner,
                    )),
            )
        });

    let tag_count_block = v_flex()
        .gap(px(6.))
        .child(setting_control_row(
            "Tag count badge",
            on_off_pill(
                "tag-count-toggle",
                gallery.show_tag_count,
                p,
                cx.listener(|this, _, _, cx| {
                    this.settings.gallery.show_tag_count = !this.settings.gallery.show_tag_count;
                    this.persist_settings();
                    cx.notify();
                }),
            ),
            p,
        ))
        .when(gallery.show_tag_count, |d| {
            d.child(
                h_flex()
                    .pl(px(12.))
                    .justify_end()
                    .child(visual_corner_picker(
                        "tag-corner",
                        gallery.tag_count_corner,
                        p,
                        cx,
                        |this, corner| this.settings.gallery.tag_count_corner = corner,
                    )),
            )
        });

    let topbar_tint_row = setting_control_row(
        "Accent-tinted gallery top bar",
        on_off_pill(
            "topbar-accent-toggle",
            gallery.gallery_topbar_accent,
            p,
            cx.listener(|this, _, _, cx| {
                this.settings.gallery.gallery_topbar_accent =
                    !this.settings.gallery.gallery_topbar_accent;
                this.persist_settings();
                cx.notify();
            }),
        ),
        p,
    );

    v_flex()
        .max_w(px(740.))
        .gap(px(14.))
        .child(theme_workspace)
        .child(
            section_card(
                "Gallery Appearance",
                Some("Live preview updates immediately as you customize tile corners, badges, and top bar tint".to_string()),
                p,
            )
            .child(
                v_flex()
                    .gap(px(12.))
                    .child(live_preview)
                    .child(div().w_full().h(px(1.)).bg(p.divider))
                    .child(
                        v_flex()
                            .gap(px(10.))
                            .child(corners_row)
                            .child(selection_block)
                            .child(favorite_block)
                            .child(tag_count_block)
                            .child(topbar_tint_row),
                    ),
            ),
        )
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

fn render_quick_actions_section(
    shell: &SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum TargetBar {
        Inspector,
        SelectionBar,
    }

    let mode = shell.settings.gallery.when_inspector_open;
    let inspector_actions = shell.settings.gallery.inspector_actions.clone();
    let floating_actions = shell.settings.gallery.selection_bar_actions.clone();

    let policy_card = section_card(
        "When Inspector sidebar is open",
        Some("Avoid duplicate action rows while both an item is selected and the Inspector is visible".to_string()),
        p,
    )
    .child(h_flex().gap(px(8.)).flex_wrap().children(
        InspectorActionBarMode::ALL.iter().map(|&opt| {
            choice_pill(
                ("qa-when-insp", opt as u64),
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

    let render_overflow_menu_preview =
        |pinned: &[QuickAction], id_ns: &'static str| -> AnyElement {
            let mut overflow: Vec<QuickAction> = QuickAction::ALL
                .iter()
                .copied()
                .filter(|a| !pinned.contains(a))
                .collect();
            if overflow.is_empty() {
                return div()
                    .w(px(196.))
                    .p(px(8.))
                    .rounded(radius::MEDIUM)
                    .bg(p.card_bg)
                    .border(BORDER)
                    .border_color(p.border)
                    .shadow_md()
                    .text_xs()
                    .text_color(p.text_tertiary)
                    .child("All actions are pinned")
                    .into_any_element();
            }
            overflow.sort_by_key(|a| {
                usize::from(matches!(
                    a,
                    QuickAction::MoveToTrash | QuickAction::DeletePermanently
                ))
            });
            let mut menu = v_flex()
                .w(px(196.))
                .p(px(4.))
                .gap(px(1.))
                .rounded(radius::MEDIUM)
                .bg(p.card_bg)
                .border(BORDER)
                .border_color(p.border)
                .shadow_md();
            let mut added_sep = false;
            for (ix, action) in overflow.into_iter().enumerate() {
                let destructive = matches!(
                    action,
                    QuickAction::MoveToTrash | QuickAction::DeletePermanently
                );
                if destructive && !added_sep && ix > 0 {
                    added_sep = true;
                    menu = menu.child(div().h(px(1.)).my(px(2.)).bg(p.divider));
                }
                let danger = action == QuickAction::DeletePermanently;
                menu = menu.child(
                    h_flex()
                        .id((id_ns, ix))
                        .h(px(24.))
                        .px(px(8.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(radius::SMALL)
                        .text_xs()
                        .text_color(if danger { p.danger } else { p.text_secondary })
                        .child(
                            Icon::new(crate::quick_actions::action_icon(action))
                                .size(px(12.))
                                .text_color(if danger { p.danger } else { p.text_tertiary }),
                        )
                        .child(action.label()),
                );
            }
            menu.into_any_element()
        };

    let render_bar_preview_panel = |target: TargetBar,
                                    title: &'static str,
                                    subtitle: &'static str,
                                    pinned: Vec<QuickAction>| {
        let id_prefix = match target {
            TargetBar::Inspector => "qa-prev-insp",
            TargetBar::SelectionBar => "qa-prev-sel",
        };
        let hidden_by_policy = match target {
            TargetBar::Inspector => mode == InspectorActionBarMode::HideInspectorBar,
            TargetBar::SelectionBar => mode == InspectorActionBarMode::HideFloatingBar,
        };
        let len = pinned.len();

        let mut bar_row = h_flex()
            .p(px(6.))
            .gap(px(4.))
            .items_center()
            .rounded(radius::MEDIUM)
            .bg(p.card_bg)
            .border(BORDER)
            .border_color(p.border)
            .when(target == TargetBar::SelectionBar, |d| {
                d.child(
                    div()
                        .px(px(6.))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.accent)
                        .child("1 selected"),
                )
                .child(div().w(px(1.)).h(px(16.)).mx(px(2.)).bg(p.divider))
            });

        for (ix, &action) in pinned.iter().enumerate() {
            let danger = matches!(
                action,
                QuickAction::MoveToTrash | QuickAction::DeletePermanently
            );
            bar_row = bar_row.child(
                h_flex()
                    .id((id_prefix, ix as u64))
                    .h(px(28.))
                    .px(px(6.))
                    .gap(px(4.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .bg(p.tile_bg)
                    .border(BORDER)
                    .border_color(p.border)
                    .tooltip(move |_, cx| seiri_ui::tooltip::label(action.label(), cx))
                    .child(
                        Icon::new(crate::quick_actions::action_icon(action))
                            .size(icon::XS)
                            .text_color(if danger { p.danger } else { p.text }),
                    ),
            );
        }
        bar_row = bar_row.child(
            div()
                .size(px(28.))
                .rounded(radius::SMALL)
                .bg(p.selection)
                .border(BORDER)
                .border_color(p.selection_border)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(IconName::Ellipsis)
                        .size(icon::XS)
                        .text_color(p.accent),
                ),
        );

        let overflow_menu = render_overflow_menu_preview(&pinned, id_prefix);

        // Pinned reorderable chips strip
        let mut pinned_chips = h_flex().flex_wrap().gap(px(6.));
        for (ix, &action) in pinned.iter().enumerate() {
            let can_left = ix > 0;
            let can_right = ix + 1 < len;
            pinned_chips = pinned_chips.child(
                h_flex()
                    .h(px(26.))
                    .px(px(6.))
                    .gap(px(4.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .bg(p.selection)
                    .border(BORDER)
                    .border_color(p.selection_border)
                    .text_xs()
                    .text_color(p.text)
                    .child(
                        Icon::new(crate::quick_actions::action_icon(action))
                            .size(px(11.))
                            .text_color(p.accent),
                    )
                    .child(action.label())
                    .when(can_left, |d| {
                        d.child(
                            div()
                                .id((id_prefix, 1000u64 + ix as u64))
                                .px(px(2.))
                                .cursor_pointer()
                                .hover(|s| s.text_color(p.accent))
                                .child(Icon::new(IconName::ChevronLeft).size(px(11.)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let list = match target {
                                        TargetBar::Inspector => {
                                            &mut this.settings.gallery.inspector_actions
                                        }
                                        TargetBar::SelectionBar => {
                                            &mut this.settings.gallery.selection_bar_actions
                                        }
                                    };
                                    if ix > 0 && ix < list.len() {
                                        list.swap(ix, ix - 1);
                                        this.persist_settings();
                                        cx.notify();
                                    }
                                })),
                        )
                    })
                    .when(can_right, |d| {
                        d.child(
                            div()
                                .id((id_prefix, 2000u64 + ix as u64))
                                .px(px(2.))
                                .cursor_pointer()
                                .hover(|s| s.text_color(p.accent))
                                .child(Icon::new(IconName::ChevronRight).size(px(11.)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let list = match target {
                                        TargetBar::Inspector => {
                                            &mut this.settings.gallery.inspector_actions
                                        }
                                        TargetBar::SelectionBar => {
                                            &mut this.settings.gallery.selection_bar_actions
                                        }
                                    };
                                    if ix + 1 < list.len() {
                                        list.swap(ix, ix + 1);
                                        this.persist_settings();
                                        cx.notify();
                                    }
                                })),
                        )
                    })
                    .child(
                        div()
                            .id((id_prefix, 3000u64 + ix as u64))
                            .px(px(2.))
                            .cursor_pointer()
                            .hover(|s| s.text_color(p.danger))
                            .child(Icon::new(IconName::X).size(px(11.)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let list = match target {
                                    TargetBar::Inspector => {
                                        &mut this.settings.gallery.inspector_actions
                                    }
                                    TargetBar::SelectionBar => {
                                        &mut this.settings.gallery.selection_bar_actions
                                    }
                                };
                                if ix < list.len() {
                                    list.remove(ix);
                                    this.persist_settings();
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }

        // Unpinned available actions as compact clickable cards
        let unpinned: Vec<QuickAction> = QuickAction::ALL
            .iter()
            .copied()
            .filter(|a| !pinned.contains(a))
            .collect();
        let mut add_cards = h_flex().flex_wrap().gap(px(6.));
        for (ix, action) in unpinned.iter().copied().enumerate() {
            add_cards = add_cards.child(
                h_flex()
                    .id((id_prefix, 4000u64 + ix as u64))
                    .role(Role::Button)
                    .h(px(28.))
                    .px(px(9.))
                    .gap(px(5.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .bg(p.tile_bg)
                    .border(BORDER)
                    .border_color(p.border)
                    .text_xs()
                    .text_color(p.text_secondary)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover).text_color(p.text))
                    .child(Icon::new(IconName::Plus).size(px(11.)).text_color(p.accent))
                    .child(
                        Icon::new(crate::quick_actions::action_icon(action))
                            .size(icon::XS)
                            .text_color(p.text_secondary),
                    )
                    .child(action.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let list = match target {
                            TargetBar::Inspector => &mut this.settings.gallery.inspector_actions,
                            TargetBar::SelectionBar => {
                                &mut this.settings.gallery.selection_bar_actions
                            }
                        };
                        if !list.contains(&action) {
                            list.push(action);
                            this.persist_settings();
                            cx.notify();
                        }
                    })),
            );
        }

        v_flex()
            .p(px(14.))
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
                            .gap(px(1.))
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
                                    .when(hidden_by_policy, |d| {
                                        d.child(small_badge("Hidden when Inspector open", false, p))
                                    }),
                            )
                            .child(div().text_xs().text_color(p.text_secondary).child(subtitle)),
                    )
                    .child(icon_action_btn(
                        (id_prefix, 9999u64),
                        IconName::RotateCcw,
                        "Reset to defaults",
                        false,
                        false,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            match target {
                                TargetBar::Inspector => {
                                    this.settings.gallery.inspector_actions =
                                        QuickAction::default_inspector();
                                }
                                TargetBar::SelectionBar => {
                                    this.settings.gallery.selection_bar_actions =
                                        QuickAction::default_selection_bar();
                                }
                            }
                            this.persist_settings();
                            cx.notify();
                        }),
                    )),
            )
            .child({
                // Live preview box showing bar + open overflow menu cleanly
                let box_el = v_flex()
                    .p(px(12.))
                    .gap(px(8.))
                    .rounded(radius::SMALL)
                    .bg(p.content_bg)
                    .border(BORDER)
                    .border_color(p.divider)
                    .items_end();
                if target == TargetBar::SelectionBar {
                    box_el.child(overflow_menu).child(bar_row)
                } else {
                    box_el.child(bar_row).child(overflow_menu)
                }
            })
            .child(
                v_flex()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_secondary)
                            .child("Pinned actions (reorder or unpin)"),
                    )
                    .child(if pinned.is_empty() {
                        div()
                            .text_xs()
                            .text_color(p.text_tertiary)
                            .child("No actions pinned — all actions appear in ⋯")
                            .into_any_element()
                    } else {
                        pinned_chips.into_any_element()
                    }),
            )
            .when(!unpinned.is_empty(), |d| {
                d.child(
                    v_flex()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_secondary)
                                .child("Available actions (click to pin)"),
                        )
                        .child(add_cards),
                )
            })
    };

    v_flex()
        .max_w(px(740.))
        .gap(px(14.))
        .child(policy_card)
        .child(render_bar_preview_panel(
            TargetBar::Inspector,
            "Inspector Quick Actions",
            "Shown inside the right Inspector sidebar",
            inspector_actions,
        ))
        .child(render_bar_preview_panel(
            TargetBar::SelectionBar,
            "Floating Selection Bar",
            "Shown over the gallery bottom center when items are selected",
            floating_actions,
        ))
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

    let mut title_row = h_flex()
        .gap(px(6.))
        .items_center()
        .flex_wrap()
        .min_w_0()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text)
                .truncate()
                .child(entry.display_name.clone()),
        )
        .child(status_badge);
    for b in target_badges {
        title_row = title_row.child(b);
    }

    let mut row = v_flex()
        .p(px(12.))
        .gap(px(6.))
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
                .gap(px(8.))
                .child(title_row)
                .child(
                    h_flex()
                        .gap(px(6.))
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
                .child(clean_model_description(&entry.description)),
        )
        .child(
            h_flex()
                .gap(px(12.))
                .items_center()
                .flex_wrap()
                .text_xs()
                .text_color(p.text_tertiary)
                .child(format!("Size: {size_txt}"))
                .child(format!("VRAM: {vram_txt}"))
                .child(format!("Recommended: {mode_txt}")),
        );

    if let Some(dl) = dl_state {
        let bytes = format_bytes(i64::try_from(dl.received).unwrap_or(i64::MAX));
        row = row.child(
            div()
                .text_xs()
                .text_color(p.accent)
                .child(format!("{}: {bytes}", dl.file_name)),
        );
    }

    if let Some(frac) = dl_frac {
        row = row.child(
            div()
                .w_full()
                .h(px(4.))
                .mt(px(2.))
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
        for entry in image_taggers {
            image_card = image_card.child(render_model_row(
                entry,
                "img",
                ToggleTarget::Image,
                shell,
                &models_dir,
                p,
                cx,
            ));
        }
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
        for entry in video_taggers {
            video_card = video_card.child(render_model_row(
                entry,
                "vid",
                ToggleTarget::Video,
                shell,
                &models_dir,
                p,
                cx,
            ));
        }
        video_card = video_card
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
        for entry in captioners {
            caption_card = caption_card.child(render_model_row(
                entry,
                "cap",
                ToggleTarget::Captioner,
                shell,
                &models_dir,
                p,
                cx,
            ));
        }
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
        for entry in transcribers {
            transcribe_card = transcribe_card.child(render_model_row(
                entry,
                "asr",
                ToggleTarget::Transcriber,
                shell,
                &models_dir,
                p,
                cx,
            ));
        }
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
                ".txt sidecars on".to_string()
            } else {
                ".txt sidecars off".to_string()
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
                            .child("Save .txt tag files next to images"),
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
                            .child(threshold_preset_btn(
                                "st-preset-bal",
                                "Balanced",
                                ThresholdPreset::Balanced,
                                p,
                                cx,
                            ))
                            .child(threshold_preset_btn(
                                "st-preset-pre",
                                "Precise",
                                ThresholdPreset::Precise,
                                p,
                                cx,
                            ))
                            .child(threshold_preset_btn(
                                "st-preset-rec",
                                "Recall",
                                ThresholdPreset::Recall,
                                p,
                                cx,
                            )),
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
                        "Copyright",
                        "st-th-cop",
                        ts.copyright_threshold,
                        p,
                        |s, v| s.settings.tagger.copyright_threshold = v,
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
            this.settings.tagger.copyright_threshold = general_th;
            this.settings.tagger.artist_threshold = general_th;
            this.settings.tagger.meta_threshold = general_th;
            this.persist_settings();
            cx.notify();
        }))
        .child(label)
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
    let dots = [tp.window_bg, tp.sidebar_bg, tp.content_bg, tp.accent];

    h_flex()
        .id(id)
        .role(Role::Button)
        .h(px(34.))
        .px(px(10.))
        .gap(px(8.))
        .items_center()
        .rounded(radius::SMALL)
        .border(if previewed { px(1.5) } else { BORDER })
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
                .gap(px(3.))
                .items_center()
                .children(dots.into_iter().map(|c| {
                    div()
                        .size(px(10.))
                        .rounded_full()
                        .bg(c)
                        .border(BORDER)
                        .border_color(p.border)
                })),
        )
        .child(
            div()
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
                Icon::new(IconName::Check)
                    .size(px(11.))
                    .text_color(p.accent),
            )
        })
        .on_click(on_click)
        .into_any_element()
}

fn render_unified_theme_preview(
    tp: &Palette,
    backdrop: BackdropMode,
    gallery: &GallerySettings,
    theme_label: &str,
    _ui_palette: &Palette,
) -> AnyElement {
    let topbar_bg = if gallery.gallery_topbar_accent {
        wash(tp.content_bg, tp.accent, if tp.dark { 0.18 } else { 0.12 })
    } else {
        tp.commandbar_bg
    };
    let topbar_border = if gallery.gallery_topbar_accent {
        tp.selection_border
    } else {
        tp.divider
    };
    let tile_r = (gallery.tile_corner_radius.px_value() * 0.65).max(0.0);

    v_flex()
        .w_full()
        .h(px(214.))
        .rounded(radius::MEDIUM)
        .border(BORDER)
        .border_color(tp.border)
        .bg(tp.window_bg)
        .overflow_hidden()
        .child(
            // Title bar with rounded active tab + theme/backdrop pill + window buttons
            h_flex()
                .h(px(28.))
                .px(px(10.))
                .gap(px(8.))
                .items_center()
                .bg(tp.titlebar_bg)
                .border_b(BORDER)
                .border_color(tp.divider)
                .child(
                    h_flex()
                        .h(px(20.))
                        .px(px(8.))
                        .gap(px(5.))
                        .items_center()
                        .rounded(radius::SMALL)
                        .bg(tp.tab_active)
                        .border(BORDER)
                        .border_color(tp.border)
                        .child(div().size(px(7.)).rounded_full().bg(tp.accent))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tp.text)
                                .child("All Media"),
                        ),
                )
                .child(
                    div()
                        .px(px(7.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(tp.tile_bg)
                        .text_size(px(10.))
                        .text_color(tp.text_secondary)
                        .child(format!("{theme_label} · {}", backdrop.display_name())),
                )
                .child(div().flex_1())
                .child(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .child(div().w(px(8.)).h(px(1.5)).bg(tp.text_tertiary))
                        .child(
                            div()
                                .size(px(7.))
                                .border(BORDER)
                                .border_color(tp.text_tertiary),
                        )
                        .child(div().size(px(7.)).rounded_full().bg(tp.text_tertiary)),
                ),
        )
        .child(
            // Main split: sidebar + inset rounded content pane + bottom activity bar
            h_flex()
                .flex_1()
                .min_h_0()
                .p(px(6.))
                .gap(px(6.))
                .child(
                    // Left sidebar
                    v_flex()
                        .w(px(120.))
                        .h_full()
                        .p(px(6.))
                        .gap(px(4.))
                        .rounded(radius::SMALL)
                        .bg(tp.sidebar_bg)
                        .child(
                            h_flex()
                                .h(px(20.))
                                .px(px(6.))
                                .gap(px(5.))
                                .items_center()
                                .rounded(px(4.))
                                .bg(tp.selection)
                                .border(BORDER)
                                .border_color(tp.selection_border)
                                .child(div().size(px(6.)).rounded_full().bg(tp.accent))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tp.text)
                                        .child("All Media"),
                                ),
                        )
                        .child(
                            h_flex()
                                .h(px(18.))
                                .px(px(6.))
                                .gap(px(5.))
                                .items_center()
                                .child(div().size(px(5.)).rounded_full().bg(tp.text_tertiary))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(tp.text_secondary)
                                        .child("Favorites"),
                                ),
                        )
                        .child(
                            h_flex()
                                .h(px(18.))
                                .px(px(6.))
                                .gap(px(5.))
                                .items_center()
                                .child(div().size(px(5.)).rounded_full().bg(tp.text_tertiary))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(tp.text_secondary)
                                        .child("Tagging"),
                                ),
                        )
                        .child(div().h(px(1.)).my(px(2.)).bg(tp.divider))
                        .child(
                            div()
                                .px(px(4.))
                                .text_size(px(9.))
                                .text_color(tp.text_tertiary)
                                .child("FOLDERS"),
                        )
                        .child(
                            h_flex()
                                .px(px(6.))
                                .gap(px(4.))
                                .items_center()
                                .child(div().size(px(5.)).rounded(px(1.)).bg(tp.accent))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(tp.text_secondary)
                                        .child("Art Dump"),
                                ),
                        ),
                )
                .child(
                    // Inset rounded main content pane
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .rounded(radius::MEDIUM)
                        .border(BORDER)
                        .border_color(tp.border)
                        .bg(tp.content_bg)
                        .overflow_hidden()
                        .child(
                            // Command bar
                            h_flex()
                                .h(px(28.))
                                .px(px(8.))
                                .gap(px(6.))
                                .items_center()
                                .bg(topbar_bg)
                                .border_b(BORDER)
                                .border_color(topbar_border)
                                .child(
                                    h_flex()
                                        .flex_1()
                                        .h(px(18.))
                                        .px(px(6.))
                                        .items_center()
                                        .rounded(px(4.))
                                        .bg(tp.card_bg)
                                        .border(BORDER)
                                        .border_color(tp.border)
                                        .text_size(px(9.5))
                                        .text_color(tp.text_tertiary)
                                        .child("Search tags..."),
                                )
                                .child(
                                    div()
                                        .h(px(18.))
                                        .px(px(6.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(4.))
                                        .bg(tp.tile_bg)
                                        .border(BORDER)
                                        .border_color(tp.border)
                                        .text_size(px(9.5))
                                        .text_color(tp.text_secondary)
                                        .child("Grid"),
                                ),
                        )
                        .child(
                            // Gallery tiles grid
                            h_flex()
                                .flex_1()
                                .p(px(8.))
                                .gap(px(6.))
                                .items_stretch()
                                .child(
                                    div()
                                        .flex_1()
                                        .rounded(px(tile_r))
                                        .bg(tp.selection)
                                        .border(px(1.5))
                                        .border_color(tp.accent)
                                        .p(px(4.))
                                        .child(div().size(px(10.)).rounded_full().bg(tp.accent)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .rounded(px(tile_r))
                                        .bg(tp.card_bg)
                                        .border(BORDER)
                                        .border_color(tp.border),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .rounded(px(tile_r))
                                        .bg(tp.tile_bg)
                                        .border(BORDER)
                                        .border_color(tp.border),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .rounded(px(tile_r))
                                        .bg(tp.tile_hover)
                                        .border(BORDER)
                                        .border_color(tp.border),
                                ),
                        )
                        .child(
                            // Bottom activity bar
                            h_flex()
                                .h(px(20.))
                                .px(px(8.))
                                .justify_between()
                                .items_center()
                                .bg(tp.bar_bg)
                                .border_t(BORDER)
                                .border_color(tp.divider)
                                .child(
                                    div()
                                        .text_size(px(9.))
                                        .text_color(tp.text_secondary)
                                        .child("14,768 items"),
                                )
                                .child(
                                    h_flex()
                                        .gap(px(5.))
                                        .items_center()
                                        .child(
                                            div()
                                                .w(px(42.))
                                                .h(px(3.))
                                                .rounded_full()
                                                .bg(tp.hover)
                                                .overflow_hidden()
                                                .child(
                                                    div()
                                                        .w(gpui::relative(0.62))
                                                        .h_full()
                                                        .rounded_full()
                                                        .bg(tp.accent),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(9.))
                                                .text_color(tp.accent)
                                                .child("CUDA"),
                                        ),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

fn render_gallery_live_preview(
    gallery: &GallerySettings,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let topbar_bg = if gallery.gallery_topbar_accent {
        wash(p.content_bg, p.accent, 0.14)
    } else {
        p.commandbar_bg
    };
    let topbar_border = if gallery.gallery_topbar_accent {
        p.selection_border
    } else {
        p.divider
    };
    let corner_px = gallery.tile_corner_radius.px_value();

    struct PreviewSample<'a> {
        selected: bool,
        favorite: bool,
        tag_count: i64,
        duration: Option<&'a str>,
        top_hex: u32,
        bot_hex: u32,
    }

    let samples = [
        PreviewSample {
            selected: true,
            favorite: true,
            tag_count: 14,
            duration: None,
            top_hex: 0x334168,
            bot_hex: 0x5C4878,
        },
        PreviewSample {
            selected: false,
            favorite: true,
            tag_count: 8,
            duration: None,
            top_hex: 0x6B433B,
            bot_hex: 0x8F6547,
        },
        PreviewSample {
            selected: false,
            favorite: false,
            tag_count: 5,
            duration: Some("0:32"),
            top_hex: 0x264D59,
            bot_hex: 0x3C6B6E,
        },
        PreviewSample {
            selected: false,
            favorite: false,
            tag_count: 0,
            duration: None,
            top_hex: 0x4A3A59,
            bot_hex: 0x634B69,
        },
    ];

    let mut tiles_row = h_flex().gap(px(10.)).p(px(12.)).items_center();
    for (idx, sample) in samples.iter().enumerate() {
        let overlays = collect_corner_overlays(
            gallery,
            sample.selected,
            sample.favorite,
            sample.tag_count,
            sample.duration,
        );
        let tile_bg = if sample.selected && gallery.selection_style.shows_outline() {
            p.selection
        } else {
            p.tile_bg
        };
        let border_color = if sample.selected && gallery.selection_style.shows_outline() {
            p.accent
        } else {
            p.border
        };

        let tile_inner = v_flex()
            .size_full()
            .rounded(px(corner_px))
            .overflow_hidden()
            .bg(rgb(sample.top_hex))
            .child(div().flex_1().w_full().bg(rgb(sample.top_hex)))
            .child(div().h(px(46.)).w_full().bg(rgb(sample.bot_hex)));

        let tile_with_art = div()
            .id(("gallery-preview-tile", idx))
            .relative()
            .flex_1()
            .h(px(116.))
            .rounded(px(corner_px))
            .bg(tile_bg)
            .border(
                if sample.selected && gallery.selection_style.shows_outline() {
                    px(2.)
                } else {
                    BORDER
                },
            )
            .border_color(border_color)
            .overflow_hidden()
            .child(tile_inner);

        tiles_row = tiles_row.child(append_tile_corner_overlays(
            tile_with_art,
            &overlays,
            None,
            true,
            true,
            p,
            cx,
        ));
    }

    v_flex()
        .w_full()
        .rounded(radius::MEDIUM)
        .border(BORDER)
        .border_color(p.border)
        .bg(p.content_bg)
        .overflow_hidden()
        .child(
            // Mini gallery top bar matching the real gallery top bar styling.
            h_flex()
                .h(px(36.))
                .px(px(10.))
                .gap(px(8.))
                .items_center()
                .bg(topbar_bg)
                .border_b(BORDER)
                .border_color(topbar_border)
                .child(
                    div()
                        .size(px(22.))
                        .rounded(radius::SMALL)
                        .bg(p.tile_bg)
                        .border(BORDER)
                        .border_color(p.border)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(IconName::PanelLeft)
                                .size(icon::XS)
                                .text_color(p.text_secondary),
                        ),
                )
                .child(
                    h_flex()
                        .flex_1()
                        .h(px(24.))
                        .px(px(8.))
                        .gap(px(6.))
                        .items_center()
                        .rounded(radius::SMALL)
                        .bg(p.card_bg)
                        .border(BORDER)
                        .border_color(p.border)
                        .child(
                            Icon::new(IconName::Search)
                                .size(icon::XS)
                                .text_color(p.text_tertiary),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_tertiary)
                                .child("Search tags..."),
                        ),
                )
                .child(
                    h_flex()
                        .h(px(22.))
                        .px(px(7.))
                        .gap(px(4.))
                        .items_center()
                        .rounded(radius::SMALL)
                        .bg(p.tile_bg)
                        .border(BORDER)
                        .border_color(p.border)
                        .text_xs()
                        .text_color(p.text_secondary)
                        .child("Date")
                        .child(Icon::new(IconName::ArrowDown).size(px(10.))),
                )
                .child(
                    div()
                        .size(px(22.))
                        .rounded(radius::SMALL)
                        .bg(p.tile_bg)
                        .border(BORDER)
                        .border_color(p.border)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(IconName::SlidersHorizontal)
                                .size(icon::XS)
                                .text_color(p.text_secondary),
                        ),
                ),
        )
        .child(tiles_row)
        .into_any_element()
}

fn setting_control_row(label: &str, control: impl IntoElement, p: &Palette) -> AnyElement {
    h_flex()
        .w_full()
        .gap(px(12.))
        .items_center()
        .justify_between()
        .flex_wrap()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text)
                .child(label.to_string()),
        )
        .child(control)
        .into_any_element()
}

fn on_off_pill(
    id: impl Into<gpui::ElementId>,
    enabled: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    choice_pill(id, if enabled { "On" } else { "Off" }, enabled, p, on_click).into_any_element()
}

fn visual_corner_picker(
    prefix: &'static str,
    active: BadgeCorner,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
    setter: fn(&mut SeiriShell, BadgeCorner),
) -> AnyElement {
    h_flex()
        .gap(px(6.))
        .items_center()
        .child(div().text_xs().text_color(p.text_tertiary).child("Corner"))
        .children(BadgeCorner::ALL.iter().map(|&corner| {
            let selected = corner == active;
            let hover = p.hover;
            let tip = match corner {
                BadgeCorner::TopLeft => "Top left",
                BadgeCorner::TopRight => "Top right",
                BadgeCorner::BottomLeft => "Bottom left",
                BadgeCorner::BottomRight => "Bottom right",
            };
            let dot = div().size(px(6.)).rounded_full().bg(if selected {
                p.accent
            } else {
                p.text_secondary
            });
            let positioned_dot = match corner {
                BadgeCorner::TopLeft => dot.absolute().top(px(3.)).left(px(3.)),
                BadgeCorner::TopRight => dot.absolute().top(px(3.)).right(px(3.)),
                BadgeCorner::BottomLeft => dot.absolute().bottom(px(3.)).left(px(3.)),
                BadgeCorner::BottomRight => dot.absolute().bottom(px(3.)).right(px(3.)),
            };
            div()
                .id((prefix, corner as u64))
                .role(Role::Button)
                .aria_label(tip)
                .relative()
                .w(px(32.))
                .h(px(22.))
                .rounded(px(5.))
                .border(if selected { px(1.5) } else { BORDER })
                .border_color(if selected { p.accent } else { p.border })
                .bg(if selected { p.selection } else { p.tile_bg })
                .cursor_pointer()
                .hover(move |s| s.bg(if selected { p.selection } else { hover }))
                .tooltip(move |_, cx| seiri_ui::tooltip::label(tip, cx))
                .child(positioned_dot)
                .on_click(cx.listener(move |this, _, _, cx| {
                    setter(this, corner);
                    this.persist_settings();
                    cx.notify();
                }))
        }))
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
