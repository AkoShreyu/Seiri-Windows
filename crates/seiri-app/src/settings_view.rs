//! Sectioned Settings view (`M3-T05`, polished for Feedback #9).

use gpui::{
    AnyElement, AppContext, Context, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, div, px, rgb,
};
use seiri_core::{ExecutionProvider, QuickAction, UpdateChannel};
use seiri_ui::input::Input;
use seiri_ui::scrollbar::{Scrollbar, ScrollbarMode};
use seiri_ui::tokens::{BORDER, icon, radius, space, typography};
use seiri_ui::{BackdropMode, FluentBuilder as _, Icon, IconName, Palette, h_flex, themes, v_flex};

use crate::quick_actions;
use crate::shell::SeiriShell;
use seiri_app::state::format_count;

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
    let mut theme_grid = h_flex().flex_wrap().gap(px(8.)).child(theme_chip(
        "theme-system",
        "Follow System",
        [0x101418, 0xF3F3F3, 0x60CDFF],
        system_selected,
        p,
        cx.listener(|this, _, window, cx| this.switch_theme("system".to_string(), window, cx)),
    ));
    for summary in &all_themes {
        let tid = summary.id.clone();
        let selected = active_theme.eq_ignore_ascii_case(&tid);
        theme_grid = theme_grid.child(theme_chip(
            ("theme-chip", seahash_str(&tid)),
            summary.name.clone(),
            summary.preview,
            selected,
            p,
            cx.listener(move |this, _, window, cx| this.switch_theme(tid.clone(), window, cx)),
        ));
    }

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

    v_flex()
        .max_w(px(740.))
        .gap(px(14.))
        .child(section_card("Theme", None, p).child(theme_grid))
        .child(section_card("Window Material", None, p).child(backdrop_row))
        .child(
            section_card("Accent Color", None, p).child(
                h_flex()
                    .gap(px(8.))
                    .flex_wrap()
                    .child(
                        div()
                            .w(px(260.))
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
                    }),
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
    if shell.snapshot.folders.is_empty() && shell.settings.library.roots.is_empty() {
        folders_card = folders_card.child(
            div()
                .text_xs()
                .text_color(p.text_tertiary)
                .child("No library folders added yet."),
        );
    } else {
        for root in &shell.settings.library.roots {
            let root_rescan = root.clone();
            let root_remove = root.clone();
            let count = shell
                .snapshot
                .folders
                .iter()
                .find(|f| f.root_path.eq_ignore_ascii_case(root))
                .map(|f| f.item_count)
                .unwrap_or(0);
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
                                    .child(seiri_core::strip_verbatim_str(root)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.text_tertiary)
                                    .child(format!("{} items", format_count(count))),
                            ),
                    )
                    .child(action_chip(
                        ("rescan-root", seahash_str(root)),
                        "Rescan",
                        IconName::RefreshCw,
                        false,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            this.trigger_rescan(Some(root_rescan.clone()), cx);
                        }),
                    ))
                    .child(action_chip(
                        ("remove-root", seahash_str(root)),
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
    let cache_desc = shell.thumb_cache.as_ref().map(|cache| {
        let stats = cache.read(cx).stats();
        format!(
            "GPU memory in use: {} / {} ({} cached)",
            seiri_app::state::format_bytes(stats.used_bytes as i64),
            seiri_app::state::format_bytes(stats.budget_bytes as i64),
            format_count(stats.ready_count),
        )
    });

    let cache_card = section_card("Thumbnail Cache", cache_desc, p)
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
                })),
        )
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

fn render_tagging_section(
    shell: &SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let ts = &shell.settings.tagger;
    let providers = [
        (ExecutionProvider::Auto, "Auto (GPU → CPU)"),
        (ExecutionProvider::DirectMl, "DirectML"),
        (ExecutionProvider::Cpu, "CPU"),
    ];

    type SwitchHandler = Box<dyn Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App)>;
    let switch_row = |id: &'static str, label: &'static str, on: bool, on_click: SwitchHandler| {
        h_flex()
            .justify_between()
            .items_center()
            .py(px(2.))
            .child(div().text_xs().text_color(p.text).child(label))
            .child(fluent_switch(id, on, p, on_click))
    };

    v_flex()
        .max_w(px(740.))
        .gap(px(14.))
        .child(
            section_card("Inference", None, p)
                .child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .flex_wrap()
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .w(px(130.))
                                .child("Device"),
                        )
                        .children(providers.into_iter().map(|(ep, label)| {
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
                        })),
                )
                .child(switch_row(
                    "st-overwrite-sw",
                    "Overwrite existing AI tags on retag (manual tags preserved)",
                    ts.overwrite_existing,
                    Box::new(cx.listener(|this, _, _, cx| {
                        this.settings.tagger.overwrite_existing =
                            !this.settings.tagger.overwrite_existing;
                        this.persist_settings();
                        cx.notify();
                    })),
                ))
                .child(switch_row(
                    "st-sidecar-sw",
                    "Write .txt sidecars after tagging",
                    ts.write_sidecar,
                    Box::new(cx.listener(|this, _, _, cx| {
                        this.settings.tagger.write_sidecar = !this.settings.tagger.write_sidecar;
                        this.persist_settings();
                        cx.notify();
                    })),
                )),
        )
        .child(
            section_card("Models & Thresholds", None, p).child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .flex_wrap()
                    .gap(px(10.))
                    .child(div().text_xs().text_color(p.text_secondary).child(format!(
                        "{} enabled model(s) · thresholds {:.2} / {:.2}",
                        ts.enabled_model_ids.len(),
                        ts.general_threshold,
                        ts.character_threshold
                    )))
                    .child(primary_btn(
                        "st-open-tagger",
                        "Manage Models & Queue",
                        IconName::Sparkles,
                        p,
                        cx.listener(|this, _, window, cx| {
                            this.navigate_section(
                                seiri_app::state::NavSection::TaggingQueue,
                                window,
                                cx,
                            );
                        }),
                    )),
            ),
        )
        .into_any_element()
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

fn section_card(title: &'static str, subtitle: Option<String>, p: &Palette) -> gpui::Div {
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

fn action_chip(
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

fn choice_pill(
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

fn theme_chip(
    id: impl Into<gpui::ElementId>,
    name: impl Into<gpui::SharedString>,
    preview: [u32; 3],
    selected: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let hover = p.tile_hover;
    h_flex()
        .id(id)
        .role(Role::Button)
        .h(px(34.))
        .px(px(10.))
        .gap(px(8.))
        .rounded(radius::SMALL)
        .border(BORDER)
        .border_color(if selected { p.accent } else { p.border })
        .bg(if selected { p.selection } else { p.tile_bg })
        .text_xs()
        .text_color(p.text)
        .cursor_pointer()
        .hover(move |s| s.bg(if selected { p.selection } else { hover }))
        .child(h_flex().gap(px(3.)).children(preview.into_iter().map(|c| {
            div()
                .size(px(10.))
                .rounded_full()
                .bg(rgb(c))
                .border(BORDER)
                .border_color(p.border)
        })))
        .child(name.into())
        .on_click(on_click)
}

fn seahash_str(s: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in s.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}
