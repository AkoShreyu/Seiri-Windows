//! Keyboard shortcut cheat sheet modal (`M8-T04`, opened via `F1`, `?`, or Settings).

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement as _, MouseButton, ParentElement, Role,
    StatefulInteractiveElement, Styled, div, hsla, px,
};
use seiri_ui::tokens::{BORDER, icon, radius, space};
use seiri_ui::{Icon, IconName, Palette, h_flex, v_flex};

use crate::shell::SeiriShell;

pub(crate) struct ShortcutEntry {
    pub keys: &'static str,
    pub description: &'static str,
}

pub(crate) struct ShortcutGroup {
    pub title: &'static str,
    pub entries: &'static [ShortcutEntry],
}

static SHORTCUT_GROUPS: &[ShortcutGroup] = &[
    ShortcutGroup {
        title: "Navigation & Window",
        entries: &[
            ShortcutEntry {
                keys: "Ctrl+T",
                description: "Open a new tab",
            },
            ShortcutEntry {
                keys: "Ctrl+W",
                description: "Close current tab",
            },
            ShortcutEntry {
                keys: "Ctrl+Tab / Ctrl+Shift+Tab",
                description: "Switch to next / previous tab",
            },
            ShortcutEntry {
                keys: "Ctrl+B",
                description: "Toggle left sidebar",
            },
            ShortcutEntry {
                keys: "Ctrl+P",
                description: "Toggle Inspector preview pane",
            },
            ShortcutEntry {
                keys: "Ctrl+F",
                description: "Focus tag search box",
            },
            ShortcutEntry {
                keys: "Ctrl+,",
                description: "Open Settings",
            },
            ShortcutEntry {
                keys: "F5",
                description: "Rescan library folders",
            },
            ShortcutEntry {
                keys: "F1 / ? / Ctrl+/",
                description: "Open or close this keyboard shortcuts sheet",
            },
            ShortcutEntry {
                keys: "Escape",
                description: "Close active dialog, menu, search popup, or clear selection",
            },
        ],
    },
    ShortcutGroup {
        title: "Gallery & Selection",
        entries: &[
            ShortcutEntry {
                keys: "Arrow Keys",
                description: "Move selection spatially across tiles",
            },
            ShortcutEntry {
                keys: "Shift + Arrow Keys",
                description: "Extend range selection spatially",
            },
            ShortcutEntry {
                keys: "Ctrl + Click",
                description: "Toggle item in selection",
            },
            ShortcutEntry {
                keys: "Shift + Click",
                description: "Select range from anchor item",
            },
            ShortcutEntry {
                keys: "Drag",
                description: "Marquee box selection (hold Ctrl/Shift to add)",
            },
            ShortcutEntry {
                keys: "Ctrl+A",
                description: "Select all visible items",
            },
            ShortcutEntry {
                keys: "Space / Enter / Double-Click",
                description: "Open Lightbox for selected item",
            },
            ShortcutEntry {
                keys: "Delete",
                description: "Move selected item(s) to Recycle Bin",
            },
            ShortcutEntry {
                keys: "Shift+Delete",
                description: "Delete selected item(s) permanently (with confirmation)",
            },
        ],
    },
    ShortcutGroup {
        title: "Lightbox",
        entries: &[
            ShortcutEntry {
                keys: "Left / PageUp",
                description: "Previous item",
            },
            ShortcutEntry {
                keys: "Right / PageDown",
                description: "Next item",
            },
            ShortcutEntry {
                keys: "0 / F / Double-Click",
                description: "Fit image to window (or toggle Fit ↔ 1:1)",
            },
            ShortcutEntry {
                keys: "1",
                description: "Zoom to actual pixel size (1:1)",
            },
            ShortcutEntry {
                keys: "+ / = / - / Mouse Wheel",
                description: "Zoom in or out",
            },
            ShortcutEntry {
                keys: "Drag",
                description: "Pan zoomed image",
            },
            ShortcutEntry {
                keys: "I",
                description: "Toggle info & Danbooru tags drawer",
            },
            ShortcutEntry {
                keys: "Escape",
                description: "Close Lightbox",
            },
        ],
    },
    ShortcutGroup {
        title: "Search & Manual Tagging",
        entries: &[
            ShortcutEntry {
                keys: "Enter (in Search)",
                description: "Record query in recent searches & close popup",
            },
            ShortcutEntry {
                keys: "Enter (in + Add tag)",
                description: "Attach manual tag (source = manual) to selection",
            },
            ShortcutEntry {
                keys: "Click tag pill",
                description: "Filter gallery by that tag",
            },
        ],
    },
];

#[must_use]
pub(crate) fn shortcut_groups() -> &'static [ShortcutGroup] {
    SHORTCUT_GROUPS
}

pub(crate) fn render_shortcuts_modal(
    _shell: &SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let mut sections = v_flex()
        .id("shortcuts-scroll")
        .flex_1()
        .min_h_0()
        .gap(space::MD)
        .overflow_y_scroll();

    for group in shortcut_groups() {
        let mut rows = v_flex().gap(px(4.));
        for entry in group.entries {
            rows = rows.child(
                h_flex()
                    .px(px(10.))
                    .py(px(6.))
                    .gap(space::MD)
                    .items_center()
                    .justify_between()
                    .rounded(radius::SMALL)
                    .bg(p.tile_bg)
                    .border(BORDER)
                    .border_color(p.border)
                    .child(div().text_xs().text_color(p.text).child(entry.description))
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(8.))
                            .py(px(2.))
                            .rounded(radius::SMALL)
                            .bg(p.hover)
                            .border(BORDER)
                            .border_color(p.border)
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(p.accent)
                            .child(entry.keys),
                    ),
            );
        }
        sections = sections.child(
            v_flex()
                .gap(px(6.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child(group.title),
                )
                .child(rows),
        );
    }

    div()
        .id("shortcuts-modal-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .bg(hsla(0., 0., 0., 0.56))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.shortcuts_open = false;
                cx.notify();
            }),
        )
        .child(
            v_flex()
                .id("shortcuts-dialog")
                .role(Role::Dialog)
                .aria_label("Keyboard Shortcuts")
                .w(px(640.))
                .max_w(px(680.))
                .max_h(px(560.))
                .p(px(20.))
                .gap(space::MD)
                .rounded(radius::LARGE)
                .bg(p.card_bg)
                .border(BORDER)
                .border_color(p.border)
                .shadow_lg()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .items_center()
                                .child(
                                    Icon::new(IconName::Keyboard)
                                        .size(icon::MD)
                                        .text_color(p.accent),
                                )
                                .child(
                                    div()
                                        .text_base()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child("Keyboard Shortcuts"),
                                ),
                        )
                        .child(
                            h_flex()
                                .id("shortcuts-close-btn")
                                .role(Role::Button)
                                .aria_label("Close keyboard shortcuts")
                                .size(px(28.))
                                .justify_center()
                                .rounded(radius::SMALL)
                                .cursor_pointer()
                                .hover(|s| s.bg(p.hover))
                                .tooltip(|_, cx| seiri_ui::tooltip::label("Close (Escape)", cx))
                                .child(
                                    Icon::new(IconName::X)
                                        .size(icon::SM)
                                        .text_color(p.text_secondary),
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.shortcuts_open = false;
                                    cx.notify();
                                })),
                        ),
                )
                .child(sections),
        )
        .into_any_element()
}
