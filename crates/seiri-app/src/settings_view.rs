//! Sectioned Settings view (`M3-T05`, polished for Feedback #9).

use std::sync::atomic::Ordering;

use gpui::{
    AnyElement, AppContext, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Role, StatefulInteractiveElement, Styled, canvas, div, px, rgb,
};
use seiri_core::{
    BadgeCorner, ExecutionProvider, GallerySettings, QuickAction, SelectionIndicatorStyle,
    TileCornerRadius, UpdateChannel,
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
use seiri_ui::tokens::{BORDER, icon, radius, space, typography};
use seiri_ui::{BackdropMode, FluentBuilder as _, Icon, IconName, Palette, h_flex, themes, v_flex};

use crate::menu::{MenuItem, OpenMenu};
use crate::quick_actions;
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
    let active_backdrop = BackdropMode::parse(&shell.settings.appearance.backdrop);

    let system_selected = active_theme.eq_ignore_ascii_case("system");
    let (system_palette, _) =
        themes::resolve_palette("system", BackdropMode::Solid, custom_dir.as_deref());

    let mut dark_cards = Vec::new();
    let mut light_cards = Vec::new();
    for summary in &all_themes {
        let tid = summary.id.clone();
        let selected = active_theme.eq_ignore_ascii_case(&tid);
        let (preview_palette, _) =
            themes::resolve_palette(&tid, BackdropMode::Solid, custom_dir.as_deref());
        let card = theme_preview_card(
            ("theme-card", seahash_str(&tid)),
            summary.name.clone(),
            &preview_palette,
            selected,
            p,
            cx.listener(move |this, _, window, cx| this.switch_theme(tid.clone(), window, cx)),
        );
        if summary.dark {
            dark_cards.push(card);
        } else {
            light_cards.push(card);
        }
    }

    let themes_header_row = h_flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .flex_wrap()
        .child(theme_preview_card(
            "theme-system",
            "Follow System",
            &system_palette,
            system_selected,
            p,
            cx.listener(|this, _, window, cx| this.switch_theme("system".to_string(), window, cx)),
        ))
        .when_some(custom_dir, |d, dir| {
            d.child(action_chip(
                "open-themes-dir",
                "Themes Folder",
                IconName::FolderOpen,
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
                .text_color(p.text_secondary)
                .w(px(88.))
                .child("Accent Color"),
        )
        .child(
            div()
                .w(px(220.))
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
    let live_preview = render_gallery_live_preview(&gallery, p, cx);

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

    let selection_row = setting_control_row(
        "Selection indicator",
        h_flex()
            .gap(px(10.))
            .flex_wrap()
            .items_center()
            .child(
                h_flex()
                    .gap(px(6.))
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
                    })),
            )
            .when(gallery.selection_style.shows_tick(), |d| {
                d.child(corner_selector_pills(
                    "sel-corner",
                    gallery.selection_corner,
                    p,
                    cx,
                    |this, corner| this.settings.gallery.selection_corner = corner,
                ))
            }),
        p,
    );

    let favorite_row = setting_control_row(
        "Favorite red heart",
        h_flex()
            .gap(px(10.))
            .flex_wrap()
            .items_center()
            .child(on_off_pill(
                "fav-heart-toggle",
                gallery.show_favorite_heart,
                p,
                cx.listener(|this, _, _, cx| {
                    this.settings.gallery.show_favorite_heart =
                        !this.settings.gallery.show_favorite_heart;
                    this.persist_settings();
                    cx.notify();
                }),
            ))
            .when(gallery.show_favorite_heart, |d| {
                d.child(corner_selector_pills(
                    "fav-corner",
                    gallery.favorite_corner,
                    p,
                    cx,
                    |this, corner| this.settings.gallery.favorite_corner = corner,
                ))
            }),
        p,
    );

    let tag_count_row = setting_control_row(
        "Tag count badge",
        h_flex()
            .gap(px(10.))
            .flex_wrap()
            .items_center()
            .child(on_off_pill(
                "tag-count-toggle",
                gallery.show_tag_count,
                p,
                cx.listener(|this, _, _, cx| {
                    this.settings.gallery.show_tag_count = !this.settings.gallery.show_tag_count;
                    this.persist_settings();
                    cx.notify();
                }),
            ))
            .when(gallery.show_tag_count, |d| {
                d.child(corner_selector_pills(
                    "tag-corner",
                    gallery.tag_count_corner,
                    p,
                    cx,
                    |this, corner| this.settings.gallery.tag_count_corner = corner,
                ))
            }),
        p,
    );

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
        .child(
            section_card(
                "Themes",
                Some("Simplified preview of each theme's sidebar, top bar, content surface, tiles, and accent".to_string()),
                p,
            )
            .child(
                v_flex()
                    .gap(px(12.))
                    .child(themes_header_row)
                    .child(theme_subsection_label("Dark", p))
                    .child(h_flex().flex_wrap().gap(px(10.)).children(dark_cards))
                    .child(theme_subsection_label("Light", p))
                    .child(h_flex().flex_wrap().gap(px(10.)).children(light_cards)),
            ),
        )
        .child(
            section_card("Window Material", None, p).child(
                v_flex()
                    .gap(px(10.))
                    .child(backdrop_row)
                    .child(div().w_full().h(px(1.)).bg(p.divider))
                    .child(accent_row),
            ),
        )
        .child(
            section_card(
                "Gallery Appearance",
                Some("Live preview updates as you customize tile corners, badges, and top bar tint".to_string()),
                p,
            )
            .child(
                v_flex()
                    .gap(px(12.))
                    .child(live_preview)
                    .child(div().w_full().h(px(1.)).bg(p.divider))
                    .child(
                        v_flex()
                            .gap(px(8.))
                            .child(corners_row)
                            .child(selection_row)
                            .child(favorite_row)
                            .child(tag_count_row)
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
    let mut folders_card = section_card("Folders", None, p);
    let mut merged_roots: Vec<(String, String, usize)> = Vec::new();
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
        let count = matching_folder.map(|f| f.item_count).unwrap_or(0);
        let display = seiri_core::strip_verbatim_str(root);
        merged_roots.push((root.clone(), display, count));
    }
    for folder in &shell.snapshot.folders {
        let key = seiri_app::library::normalize_root_key(&folder.root_path);
        if seen_keys.insert(key) {
            let clean = seiri_core::strip_verbatim_str(&folder.root_path);
            merged_roots.push((folder.root_path.clone(), clean, folder.item_count));
        }
    }

    if merged_roots.is_empty() {
        folders_card = folders_card.child(
            div()
                .text_xs()
                .text_color(p.text_tertiary)
                .child("No library folders added yet."),
        );
    } else {
        for (root, clean_display, count) in merged_roots {
            let root_rescan = root.clone();
            let root_remove = root.clone();
            folders_card = folders_card.child(
                h_flex()
                    .p(px(10.))
                    .gap(px(10.))
                    .rounded(radius::SMALL)
                    .bg(p.tile_bg)
                    .border(BORDER)
                    .border_color(p.border)
                    .child(
                        Icon::new(IconName::Folder)
                            .size(icon::MD)
                            .text_color(p.accent),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(p.text)
                                    .truncate()
                                    .child(clean_display),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.text_tertiary)
                                    .child(format!("{} items", format_count(count))),
                            ),
                    )
                    .child(action_chip(
                        ("rescan-root", seahash_str(&root)),
                        "Rescan",
                        IconName::RefreshCw,
                        false,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            this.trigger_rescan(Some(root_rescan.clone()), cx);
                        }),
                    ))
                    .child(action_chip(
                        ("remove-root", seahash_str(&root)),
                        "Remove",
                        IconName::Trash,
                        true,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            this.remove_library_folder(&root_remove, cx);
                        }),
                    )),
            );
        }
    }
    folders_card = folders_card.child(
        h_flex()
            .gap(space::SM)
            .pt(px(2.))
            .child(primary_btn(
                "settings-add-folder",
                "Add Folder…",
                IconName::FolderPlus,
                p,
                cx.listener(|this, _, _, cx| this.add_folder_via_picker(cx)),
            ))
            .child(
                h_flex()
                    .id("settings-rescan-all")
                    .role(Role::Button)
                    .h(px(32.))
                    .px(px(12.))
                    .gap(px(6.))
                    .rounded(radius::SMALL)
                    .bg(p.hover)
                    .border(BORDER)
                    .border_color(p.border)
                    .text_xs()
                    .text_color(p.text)
                    .when(
                        shell.scanning || shell.settings.library.roots.is_empty(),
                        |d| d.opacity(0.45),
                    )
                    .when(
                        !shell.scanning && !shell.settings.library.roots.is_empty(),
                        |d| {
                            d.cursor_pointer().hover(|s| s.bg(p.pressed)).on_click(
                                cx.listener(|this, _, _, cx| this.trigger_rescan(None, cx)),
                            )
                        },
                    )
                    .child(Icon::new(IconName::RefreshCw).size(icon::XS))
                    .child(if shell.scanning {
                        "Scanning…"
                    } else {
                        "Rescan All"
                    }),
            ),
    );

    let disk_cap = shell.settings.cache.disk_limit_mb;
    let mem_cap = shell.settings.cache.memory_limit_mb;
    let cache_desc = match shell.thumb_cache.as_ref() {
        Some(cache) => {
            let stats = cache.read(cx).stats();
            format!(
                "Disk limit: {} MB • GPU memory: {} / {} ({} cached)",
                format_count(disk_cap as usize),
                format_bytes(stats.used_bytes as i64),
                format_bytes(stats.budget_bytes as i64),
                format_count(stats.ready_count),
            )
        }
        None => format!(
            "Disk limit: {} MB • GPU budget: {} MB",
            format_count(disk_cap as usize),
            format_count(mem_cap as usize),
        ),
    };
    let adv_open = shell.settings_cache_advanced_open;

    let mut cache_card = section_card("Thumbnail Cache", Some(cache_desc), p)
        .child(
            h_flex()
                .gap(px(10.))
                .flex_wrap()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_secondary)
                        .w(px(140.))
                        .child("Disk cache"),
                )
                .children([256u64, 512, 1024, 2048].into_iter().map(|mb| {
                    choice_pill(
                        ("disk-cap", mb),
                        format!("{mb} MB"),
                        disk_cap == mb,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            this.settings.cache.disk_limit_mb = mb;
                            this.persist_settings();
                            cx.notify();
                        }),
                    )
                }))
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
        )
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
                                .font_weight(gpui::FontWeight::SEMIBOLD)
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
    #[derive(Clone, Copy)]
    enum TargetBar {
        Inspector,
        SelectionBar,
    }

    let render_bar_editor = |target: TargetBar,
                             heading: &'static str,
                             current: Vec<QuickAction>| {
        let mut ordered = current.clone();
        for &act in QuickAction::ALL {
            if !ordered.contains(&act) {
                ordered.push(act);
            }
        }
        let id_prefix = match target {
            TargetBar::Inspector => "qa-insp",
            TargetBar::SelectionBar => "qa-sel",
        };
        let mut card =
            section_card(heading, None, p).child(h_flex().justify_end().child(action_chip(
                (id_prefix, 9999u64),
                "Reset to defaults",
                IconName::RotateCcw,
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
            )));

        let visible_len = current.len();
        for (row_ix, &action) in ordered.iter().enumerate() {
            let pos = current.iter().position(|&a| a == action);
            let enabled = pos.is_some();
            let can_up = pos.is_some_and(|i| i > 0);
            let can_down = pos.is_some_and(|i| i + 1 < visible_len);
            let icon_name = quick_actions::action_icon(action);

            card = card.child(
                h_flex()
                    .h(px(30.))
                    .px(px(8.))
                    .gap(px(8.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .bg(if enabled {
                        p.selection.opacity(0.42)
                    } else {
                        gpui::transparent_black()
                    })
                    .border(BORDER)
                    .border_color(if enabled {
                        p.border
                    } else {
                        gpui::transparent_black()
                    })
                    .child(
                        h_flex()
                            .id((id_prefix, row_ix as u64))
                            .flex_1()
                            .gap(px(8.))
                            .items_center()
                            .cursor_pointer()
                            .child(
                                div()
                                    .size(px(16.))
                                    .rounded(px(4.))
                                    .border(BORDER)
                                    .border_color(if enabled { p.accent } else { p.border })
                                    .bg(if enabled { p.accent } else { p.tile_bg })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(enabled, |d| {
                                        d.child(
                                            Icon::new(IconName::Check)
                                                .size(px(10.))
                                                .text_color(p.accent_text),
                                        )
                                    }),
                            )
                            .child(Icon::new(icon_name).size(icon::XS).text_color(if enabled {
                                p.text
                            } else {
                                p.text_tertiary
                            }))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(if enabled { p.text } else { p.text_secondary })
                                    .child(action.label()),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let list = match target {
                                    TargetBar::Inspector => {
                                        &mut this.settings.gallery.inspector_actions
                                    }
                                    TargetBar::SelectionBar => {
                                        &mut this.settings.gallery.selection_bar_actions
                                    }
                                };
                                if let Some(ix) = list.iter().position(|&a| a == action) {
                                    list.remove(ix);
                                } else {
                                    list.push(action);
                                }
                                this.persist_settings();
                                cx.notify();
                            })),
                    )
                    .when(enabled, |d| {
                        let up_ix = pos.unwrap_or(0);
                        d.child(
                            div()
                                .id((id_prefix, 1000u64 + row_ix as u64))
                                .size(px(24.))
                                .rounded(radius::SMALL)
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(!can_up, |b| b.opacity(0.3))
                                .when(can_up, |b| {
                                    b.cursor_pointer().hover(|s| s.bg(p.hover)).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            let list = match target {
                                                TargetBar::Inspector => {
                                                    &mut this.settings.gallery.inspector_actions
                                                }
                                                TargetBar::SelectionBar => {
                                                    &mut this.settings.gallery.selection_bar_actions
                                                }
                                            };
                                            if up_ix > 0 && up_ix < list.len() {
                                                list.swap(up_ix, up_ix - 1);
                                                this.persist_settings();
                                                cx.notify();
                                            }
                                        }),
                                    )
                                })
                                .child(
                                    Icon::new(IconName::ArrowUp)
                                        .size(icon::XS)
                                        .text_color(p.text_secondary),
                                ),
                        )
                        .child(
                            div()
                                .id((id_prefix, 2000u64 + row_ix as u64))
                                .size(px(24.))
                                .rounded(radius::SMALL)
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(!can_down, |b| b.opacity(0.3))
                                .when(can_down, |b| {
                                    b.cursor_pointer().hover(|s| s.bg(p.hover)).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            let list = match target {
                                                TargetBar::Inspector => {
                                                    &mut this.settings.gallery.inspector_actions
                                                }
                                                TargetBar::SelectionBar => {
                                                    &mut this.settings.gallery.selection_bar_actions
                                                }
                                            };
                                            if up_ix + 1 < list.len() {
                                                list.swap(up_ix, up_ix + 1);
                                                this.persist_settings();
                                                cx.notify();
                                            }
                                        }),
                                    )
                                })
                                .child(
                                    Icon::new(IconName::ArrowDown)
                                        .size(icon::XS)
                                        .text_color(p.text_secondary),
                                ),
                        )
                    }),
            );
        }
        card
    };

    v_flex()
        .max_w(px(740.))
        .gap(px(14.))
        .child(
            div()
                .text_xs()
                .text_color(p.text_secondary)
                .child("Hidden actions stay accessible under the ⋯ overflow menu."),
        )
        .child(render_bar_editor(
            TargetBar::Inspector,
            "Inspector Quick Actions",
            shell.settings.gallery.inspector_actions.clone(),
        ))
        .child(render_bar_editor(
            TargetBar::SelectionBar,
            "Floating Selection Bar Quick Actions",
            shell.settings.gallery.selection_bar_actions.clone(),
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
    let meta_line = if let Some(dl) = dl_state {
        let bytes = format_bytes(i64::try_from(dl.received).unwrap_or(i64::MAX));
        match dl.total {
            Some(t) if t > 0 => {
                let pct = ((dl.received as f64 / t as f64) * 100.0).clamp(0.0, 100.0);
                format!("Downloading {}: {bytes} ({pct:.0}%)", dl.file_name)
            }
            _ => format!("Downloading {}: {bytes}", dl.file_name),
        }
    } else if installed {
        format!(
            "Installed • {size_txt} • {} • {}",
            entry.license, entry.approx_vram
        )
    } else {
        format!(
            "Not downloaded • {size_txt} • {} • {}",
            entry.license, entry.approx_vram
        )
    };

    let dl_frac = dl_state.and_then(|dl| {
        dl.total
            .filter(|&t| t > 0)
            .map(|t| (dl.received as f32 / t as f32).clamp(0.0, 1.0))
    });

    let entry_dl = entry.clone();
    let entry_del = entry.clone();
    let id_enable = entry.id.clone();

    let mut badges: Vec<AnyElement> = Vec::new();
    if entry.role == ModelRole::Transcriber {
        badges.push(small_badge("Video Audio", true, p));
    } else if entry.role == ModelRole::Captioner {
        if entry.targets.image {
            badges.push(small_badge("Image", true, p));
        }
        if entry.targets.video {
            badges.push(small_badge("Video", true, p));
        }
    }
    if entry.is_custom() {
        badges.push(small_badge(entry.preprocess.as_str(), false, p));
    }

    let mut title_row = h_flex().gap(px(6.)).items_center().min_w_0().child(
        div()
            .text_sm()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(p.text)
            .truncate()
            .child(entry.display_name.clone()),
    );
    for b in badges {
        title_row = title_row.child(b);
    }

    let mut row = v_flex()
        .p(px(10.))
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
                .gap(px(8.))
                .child(title_row)
                .child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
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
                            d.child(action_chip(
                                ("st-mdl-cancel", key_hash),
                                "Cancel",
                                IconName::X,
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
                                d.child(primary_btn_owned(
                                    ("st-mdl-dl", key_hash),
                                    "Download",
                                    IconName::Download,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        this.start_model_download(entry_dl.clone(), cx);
                                    }),
                                ))
                            },
                        )
                        .when(installed, |d| {
                            d.child(
                                h_flex()
                                    .id(("st-mdl-del", key_hash))
                                    .role(Role::Button)
                                    .h(px(28.))
                                    .px(px(8.))
                                    .gap(px(4.))
                                    .items_center()
                                    .rounded(radius::SMALL)
                                    .bg(p.hover)
                                    .border(BORDER)
                                    .border_color(p.border)
                                    .text_xs()
                                    .text_color(if is_busy { p.text_tertiary } else { p.danger })
                                    .when(!is_busy, |b| {
                                        b.cursor_pointer().hover(|s| s.bg(p.pressed)).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.delete_installed_model(&entry_del, cx);
                                            }),
                                        )
                                    })
                                    .child(Icon::new(IconName::Trash).size(icon::XS))
                                    .child("Delete"),
                            )
                        }),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(p.text_secondary)
                .child(entry.description.clone()),
        )
        .child(div().text_xs().text_color(p.text_tertiary).child(meta_line));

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

fn render_runtime_progress_row(
    cancel_id: &'static str,
    label: String,
    frac: f32,
    p: &Palette,
    on_cancel: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    v_flex()
        .p(px(10.))
        .gap(px(6.))
        .rounded(radius::SMALL)
        .bg(p.tile_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(p.text)
                        .truncate()
                        .child(label),
                )
                .child(action_chip(
                    cancel_id,
                    "Cancel",
                    IconName::X,
                    false,
                    p,
                    on_cancel,
                )),
        )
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

fn render_runtime_ready_row(
    remove_id: Option<&'static str>,
    badge_text: String,
    detail: String,
    can_remove: bool,
    p: &Palette,
    on_remove: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    h_flex()
        .justify_between()
        .items_center()
        .flex_wrap()
        .gap(px(8.))
        .py(px(2.))
        .child(
            h_flex()
                .gap(px(8.))
                .items_center()
                .flex_wrap()
                .child(
                    div()
                        .px(px(8.))
                        .py(px(2.))
                        .rounded(px(8.))
                        .bg(gpui::hsla(0.36, 0.55, 0.45, 0.18))
                        .border(BORDER)
                        .border_color(gpui::hsla(0.36, 0.55, 0.55, 0.45))
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(gpui::hsla(0.36, 0.65, 0.68, 1.0))
                        .child(badge_text),
                )
                .child(div().text_xs().text_color(p.text_tertiary).child(detail)),
        )
        .when_some(remove_id, |d, id| {
            d.child(
                div()
                    .id(id)
                    .role(Role::Button)
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(radius::SMALL)
                    .text_xs()
                    .text_color(if can_remove {
                        p.text_secondary
                    } else {
                        p.text_tertiary
                    })
                    .when(can_remove, |b| {
                        b.cursor_pointer()
                            .hover(|s| s.bg(p.hover).text_color(p.danger))
                            .on_click(on_remove)
                    })
                    .child("Remove"),
            )
        })
        .into_any_element()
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
    let active_img_count = image_taggers
        .iter()
        .filter(|m| {
            is_model_installed(&models_dir, m)
                && is_enabled_in_target(ts, ToggleTarget::Image, &m.id)
        })
        .count();
    let mut image_card = section_card(
        "Image Taggers",
        Some(format!("{active_img_count} active (images & GIFs only)")),
        p,
    );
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

    // 2. Video Taggers
    let video_taggers: Vec<&ModelCatalogEntry> = catalog
        .iter()
        .filter(|m| m.is_tagger() && m.targets.video)
        .collect();
    let active_vid_count = video_taggers
        .iter()
        .filter(|m| {
            is_model_installed(&models_dir, m)
                && is_enabled_in_target(ts, ToggleTarget::Video, &m.id)
        })
        .count();
    let mut video_card = section_card(
        "Video Taggers",
        Some(format!(
            "{active_vid_count} active (multi-frame videos only)"
        )),
        p,
    );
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

    // 3. Captioning (Experimental)
    let captioners: Vec<&ModelCatalogEntry> = catalog.iter().filter(|m| m.is_captioner()).collect();
    let mut caption_card = section_card(
        "Captioning (Experimental)",
        Some(if st.llama_status.installed {
            "Writes to <stem>.seiri.json • requires llama.cpp".to_string()
        } else {
            "Install llama.cpp under Runtimes to run local VLM captioners".to_string()
        }),
        p,
    );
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

    // 4. Audio Transcription
    let transcribers: Vec<&ModelCatalogEntry> =
        catalog.iter().filter(|m| m.is_transcriber()).collect();
    let mut transcribe_card = section_card(
        "Audio Transcription",
        Some(
            if st.whisper_status.installed && st.ffmpeg_status.installed {
                "Writes to <stem>.seiri.json • skips silent videos cleanly".to_string()
            } else {
                "Requires ffmpeg + whisper.cpp under Runtimes".to_string()
            },
        ),
        p,
    );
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

    // 5. Similarity
    let mut similarity_card = section_card(
        "Similarity",
        Some("Powers Organize → Similar and Find Similar".to_string()),
        p,
    );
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
                        d.cursor_pointer()
                            .hover(|s| s.bg(p.pressed))
                            .on_click(cx.listener(|this, _, _, cx| this.start_clip_embeddings(cx)))
                    })
                    .child(Icon::new(IconName::Images).size(icon::XS))
                    .child("Compute CLIP"),
            ),
    );

    // 6. Runtimes (CUDA Runtime, ffmpeg, llama.cpp, whisper.cpp)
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
        render_runtime_progress_row(
            "st-cuda-cancel",
            label,
            frac,
            p,
            cx.listener(|this, _, _, cx| this.cancel_cuda_runtime_install(cx)),
        )
    } else if st.cuda_status.installed {
        let size_txt = format_bytes(i64::try_from(st.cuda_status.total_bytes).unwrap_or(i64::MAX));
        render_runtime_ready_row(
            Some("st-cuda-remove"),
            format!("CUDA Runtime • {size_txt}"),
            format!("{} DLLs for ONNX CUDA EP", st.cuda_status.dll_count),
            !is_busy,
            p,
            cx.listener(|this, _, _, cx| this.remove_cuda_runtime_files(cx)),
        )
    } else {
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
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(p.text)
                            .child("CUDA Runtime"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.text_tertiary)
                            .child("NVIDIA CUDA 13 & cuDNN 9 DLLs for fast ONNX GPU tagging"),
                    ),
            )
            .child(action_chip(
                "st-cuda-install",
                "Install CUDA Runtime",
                IconName::Download,
                false,
                p,
                cx.listener(|this, _, _, cx| this.start_cuda_runtime_install(cx)),
            ))
            .into_any_element()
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
        render_runtime_progress_row(
            "st-ffmpeg-cancel",
            label,
            frac_dl,
            p,
            cx.listener(|this, _, _, cx| this.cancel_ffmpeg_install(cx)),
        )
    } else if st.ffmpeg_status.installed {
        let badge_txt = if st.ffmpeg_status.on_system_path {
            "ffmpeg (system PATH)".to_string()
        } else {
            let size_txt =
                format_bytes(i64::try_from(st.ffmpeg_status.size_bytes).unwrap_or(i64::MAX));
            format!("ffmpeg • {size_txt}")
        };
        render_runtime_ready_row(
            (!st.ffmpeg_status.on_system_path).then_some("st-ffmpeg-remove"),
            badge_txt,
            "Scene-change sampling, AV1 thumbnails & Whisper audio".to_string(),
            !is_busy,
            p,
            cx.listener(|this, _, _, cx| this.remove_ffmpeg_files(cx)),
        )
    } else {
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
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(p.text)
                            .child("ffmpeg"),
                    )
                    .child(
                        div().text_xs().text_color(p.text_tertiary).child(
                            "Universal video thumbnails, scene keyframes & audio extraction",
                        ),
                    ),
            )
            .child(action_chip(
                "st-ffmpeg-install",
                "Install ffmpeg",
                IconName::Download,
                false,
                p,
                cx.listener(|this, _, _, cx| this.start_ffmpeg_install(cx)),
            ))
            .into_any_element()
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
        render_runtime_progress_row(
            "st-llama-cancel",
            label,
            frac_dl,
            p,
            cx.listener(|this, _, _, cx| this.cancel_llama_runtime_install(cx)),
        )
    } else if st.llama_status.installed {
        let size_txt = format_bytes(i64::try_from(st.llama_status.total_bytes).unwrap_or(i64::MAX));
        let backend = st.llama_status.backend.as_deref().unwrap_or("Ready");
        render_runtime_ready_row(
            Some("st-llama-remove"),
            format!("llama.cpp ({backend}) • {size_txt}"),
            format!(
                "llama-mtmd-cli + {} DLLs for GGUF VLM captioners",
                st.llama_status.dll_count
            ),
            !is_busy,
            p,
            cx.listener(|this, _, _, cx| this.remove_llama_runtime_files(cx)),
        )
    } else {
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
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(p.text)
                            .child("llama.cpp"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.text_tertiary)
                            .child("llama-mtmd-cli + CUDA 12.4 (or Vulkan) for VLM captioners"),
                    ),
            )
            .child(action_chip(
                "st-llama-install",
                "Install llama.cpp",
                IconName::Download,
                false,
                p,
                cx.listener(|this, _, _, cx| this.start_llama_runtime_install(cx)),
            ))
            .into_any_element()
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
        render_runtime_progress_row(
            "st-whisper-cancel",
            label,
            frac_dl,
            p,
            cx.listener(|this, _, _, cx| this.cancel_whisper_runtime_install(cx)),
        )
    } else if st.whisper_status.installed {
        let size_txt =
            format_bytes(i64::try_from(st.whisper_status.total_bytes).unwrap_or(i64::MAX));
        let backend = st.whisper_status.backend.as_deref().unwrap_or("Ready");
        render_runtime_ready_row(
            Some("st-whisper-remove"),
            format!("whisper.cpp ({backend}) • {size_txt}"),
            format!(
                "whisper-cli + {} DLLs for audio transcription",
                st.whisper_status.dll_count
            ),
            !is_busy,
            p,
            cx.listener(|this, _, _, cx| this.remove_whisper_runtime_files(cx)),
        )
    } else {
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
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(p.text)
                            .child("whisper.cpp"),
                    )
                    .child(
                        div().text_xs().text_color(p.text_tertiary).child(
                            "whisper-cli + CUDA 12.4 (or CPU) for video speech transcription",
                        ),
                    ),
            )
            .child(action_chip(
                "st-whisper-install",
                "Install whisper.cpp",
                IconName::Download,
                false,
                p,
                cx.listener(|this, _, _, cx| this.start_whisper_runtime_install(cx)),
            ))
            .into_any_element()
    };

    let runtimes_card = section_card("Runtimes", None, p)
        .child(cuda_row)
        .child(div().h(px(1.)).my(px(2.)).bg(p.divider))
        .child(ffmpeg_row)
        .child(div().h(px(1.)).my(px(2.)).bg(p.divider))
        .child(llama_row)
        .child(div().h(px(1.)).my(px(2.)).bg(p.divider))
        .child(whisper_row);

    // 7. Options Card (Hardware Acceleration, sidecars, thresholds)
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

    let options_card = section_card("Options", None, p)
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
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(p.text)
                                        .child("Hardware Acceleration"),
                                )
                                .when_some(active_provider_badge, |d, badge| {
                                    d.child(
                                        div()
                                            .px(px(7.))
                                            .py(px(1.))
                                            .rounded(px(8.))
                                            .bg(p.selection)
                                            .border(BORDER)
                                            .border_color(p.selection_border)
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(p.accent)
                                            .child(badge),
                                    )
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
                                .font_weight(gpui::FontWeight::MEDIUM)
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
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(p.text)
                        .child("Save .txt tag files next to images"),
                )
                .child(fluent_switch(
                    "st-sidecar-sw",
                    ts.write_sidecar,
                    p,
                    cx.listener(|this, _, _, cx| {
                        this.settings.tagger.write_sidecar = !this.settings.tagger.write_sidecar;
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
                        .font_weight(gpui::FontWeight::SEMIBOLD)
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
        );

    // 8. Collapsible Advanced Section
    let adv_open = shell.settings_tagger_advanced_open;
    let preprocess_bounds = st.preprocess_dropdown_bounds.clone();
    let preprocess_paint = preprocess_bounds.clone();
    let custom_pp = st.custom_preprocess;

    let mut adv_card = v_flex()
        .p(px(16.))
        .gap(px(12.))
        .rounded(radius::MEDIUM)
        .bg(p.card_bg)
        .border(BORDER)
        .border_color(p.border)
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
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child("Advanced"),
                        ),
                )
                .when(!adv_open, |d| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(p.text_tertiary)
                            .child("Custom ONNX models & Danbooru tag graph sync"),
                    )
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.settings_tagger_advanced_open = !this.settings_tagger_advanced_open;
                    cx.notify();
                })),
        );

    if adv_open {
        adv_card = adv_card
            .child(div().h(px(1.)).bg(p.divider))
            .child(
                v_flex()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("Register Custom ONNX Model"),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .flex_wrap()
                            .items_center()
                            .child(
                                div()
                                    .w(px(260.))
                                    .child(Input::new(&st.custom_repo_input, accent_input_menu)),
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
                                                if let MenuItem::Action { checked, .. } = &mut item
                                                {
                                                    *checked = kind == current;
                                                }
                                                item
                                            })
                                            .collect();
                                        this.open_popover = None;
                                        this.open_menu =
                                            Some(OpenMenu::new(pos, items).with_width(px(160.)));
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
                                cx.listener(|this, _, _, cx| this.import_local_custom_model(cx)),
                            )),
                    ),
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
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child("Danbooru Tag Graph Sync"),
                            )
                            .child(div().text_xs().text_color(p.text_secondary).child(format!(
                                "{} aliases • {} implications",
                                format_count(st.danbooru_counts.0),
                                format_count(st.danbooru_counts.1)
                            ))),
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
                                    cx.listener(|this, _, _, cx| this.sync_danbooru_graph_now(cx)),
                                )
                            })
                            .child(Icon::new(IconName::RefreshCw).size(icon::XS))
                            .child(if st.danbooru_syncing {
                                "Syncing…"
                            } else {
                                "Sync Graph"
                            }),
                    ),
            );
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
        .child(adv_card)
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

    v_flex()
        .max_w(px(740.))
        .gap(px(14.))
        .child(
            section_card("Updates", None, p)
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
                                        .text_xs()
                                        .text_color(p.text_secondary)
                                        .child("Channel"),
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
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .items_center()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(p.text_secondary)
                                        .child("Check on startup"),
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
                .child(crate::updater_ui::render_updates_controls(shell, p, cx)),
        )
        .child(
            section_card("About Seiri", None, p)
                .child(
                    h_flex()
                        .gap(px(12.))
                        .flex_wrap()
                        .items_center()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(format!("Seiri v{}", seiri_core::VERSION)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .child(shell.gpu_adapter.clone()),
                        )
                        .child(div().flex_1())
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
                        )),
                )
                .child(div().text_xs().text_color(p.text_tertiary).child(format!(
                    "Data folder: {}",
                    seiri_core::display_path(&seiri_app::data_directory())
                ))),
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

fn primary_btn(
    id: &'static str,
    label: &'static str,
    icon_name: IconName,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .role(Role::Button)
        .h(px(32.))
        .px(px(12.))
        .gap(px(6.))
        .rounded(radius::SMALL)
        .bg(p.accent)
        .text_color(p.accent_text)
        .text_xs()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .cursor_pointer()
        .child(Icon::new(icon_name).size(icon::SM))
        .child(label)
        .on_click(on_click)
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

fn theme_subsection_label(label: &str, p: &Palette) -> impl IntoElement {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_secondary)
        .child(label.to_string())
}

fn theme_preview_card(
    id: impl Into<gpui::ElementId>,
    name: impl Into<gpui::SharedString>,
    tp: &Palette,
    selected: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let hover = p.tile_hover;
    let name: gpui::SharedString = name.into();
    let active_accent = tp.accent;

    v_flex()
        .id(id)
        .role(Role::Button)
        .w(px(148.))
        .p(px(6.))
        .gap(px(6.))
        .rounded(radius::MEDIUM)
        .border(if selected { px(2.) } else { BORDER })
        .border_color(if selected { p.accent } else { p.border })
        .bg(if selected { p.selection } else { p.tile_bg })
        .cursor_pointer()
        .hover(move |s| s.bg(if selected { p.selection } else { hover }))
        .child(
            // Simplified Seiri UI mini-mockup using the target theme's real Palette.
            v_flex()
                .w_full()
                .h(px(74.))
                .rounded(radius::SMALL)
                .border(BORDER)
                .border_color(tp.border)
                .bg(tp.window_bg)
                .overflow_hidden()
                .child(
                    // Mini titlebar with active tab pill + accent dot.
                    h_flex()
                        .h(px(14.))
                        .px(px(5.))
                        .gap(px(4.))
                        .items_center()
                        .bg(tp.titlebar_bg)
                        .border_b(BORDER)
                        .border_color(tp.divider)
                        .child(
                            h_flex()
                                .px(px(5.))
                                .h(px(9.))
                                .gap(px(3.))
                                .items_center()
                                .rounded(px(3.))
                                .bg(tp.tab_active)
                                .border(BORDER)
                                .border_color(tp.border)
                                .child(div().size(px(4.)).rounded_full().bg(active_accent))
                                .child(div().w(px(20.)).h(px(2.5)).rounded_full().bg(tp.text)),
                        )
                        .child(
                            div()
                                .w(px(16.))
                                .h(px(3.))
                                .rounded_full()
                                .bg(tp.text_tertiary),
                        ),
                )
                .child(
                    // Sidebar strip + main content pane.
                    h_flex()
                        .flex_1()
                        .min_h_0()
                        .p(px(4.))
                        .gap(px(4.))
                        .child(
                            v_flex()
                                .w(px(26.))
                                .h_full()
                                .p(px(3.))
                                .gap(px(3.))
                                .rounded(px(3.))
                                .bg(tp.sidebar_bg)
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(5.))
                                        .rounded(px(2.))
                                        .bg(tp.selection)
                                        .border(BORDER)
                                        .border_color(active_accent),
                                )
                                .child(
                                    div()
                                        .w(px(16.))
                                        .h(px(3.))
                                        .rounded_full()
                                        .bg(tp.text_tertiary),
                                )
                                .child(
                                    div()
                                        .w(px(14.))
                                        .h(px(3.))
                                        .rounded_full()
                                        .bg(tp.text_tertiary),
                                ),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .h_full()
                                .rounded(px(4.))
                                .border(BORDER)
                                .border_color(tp.border)
                                .bg(tp.content_bg)
                                .overflow_hidden()
                                .child(
                                    h_flex()
                                        .h(px(11.))
                                        .px(px(4.))
                                        .gap(px(3.))
                                        .items_center()
                                        .bg(tp.commandbar_bg)
                                        .border_b(BORDER)
                                        .border_color(tp.divider)
                                        .child(
                                            div().flex_1().h(px(5.)).rounded(px(2.)).bg(tp.tile_bg),
                                        )
                                        .child(
                                            div()
                                                .w(px(10.))
                                                .h(px(5.))
                                                .rounded(px(2.))
                                                .bg(active_accent),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .flex_1()
                                        .p(px(4.))
                                        .gap(px(4.))
                                        .child(
                                            div()
                                                .flex_1()
                                                .h_full()
                                                .rounded(px(3.))
                                                .bg(tp.tile_bg)
                                                .border(BORDER)
                                                .border_color(active_accent),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .h_full()
                                                .rounded(px(3.))
                                                .bg(tp.card_bg)
                                                .border(BORDER)
                                                .border_color(tp.border),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .h_full()
                                                .rounded(px(3.))
                                                .bg(tp.tile_hover)
                                                .border(BORDER)
                                                .border_color(tp.border),
                                        ),
                                ),
                        ),
                ),
        )
        .child(
            h_flex()
                .px(px(2.))
                .items_center()
                .justify_between()
                .gap(px(4.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if selected { p.accent } else { p.text })
                        .child(name),
                )
                .when(selected, |d| {
                    d.child(
                        div()
                            .size(px(15.))
                            .rounded_full()
                            .bg(p.accent)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(IconName::Check)
                                    .size(px(9.5))
                                    .text_color(rgb(0xFFFFFF)),
                            ),
                    )
                }),
        )
        .on_click(on_click)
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

fn corner_selector_pills(
    prefix: &'static str,
    active: BadgeCorner,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
    setter: fn(&mut SeiriShell, BadgeCorner),
) -> AnyElement {
    h_flex()
        .gap(px(4.))
        .items_center()
        .child(div().text_xs().text_color(p.text_tertiary).child("Corner:"))
        .children(BadgeCorner::ALL.iter().map(|&corner| {
            let selected = corner == active;
            choice_pill(
                (prefix, corner as u64),
                corner.short_label(),
                selected,
                p,
                cx.listener(move |this, _, _, cx| {
                    setter(this, corner);
                    this.persist_settings();
                    cx.notify();
                }),
            )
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
