//! Dockable, resizable right Preview Pane / Inspector (`M5-T01`),
//! Gallery/Folder overview card, single-item & multi-select collage preview,
//! customizable icon-only quick action bar, clean category-tinted tag chips,
//! and overlay-HWND video transport bar (`M5-T03`).

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ObjectFit, ParentElement,
    Role, StatefulInteractiveElement, Styled, StyledImage as _, Window, canvas, div, hsla, img, px,
};
use seiri_core::{
    GallerySettings, InspectorActionBarMode, InspectorDetailField, InspectorPreviewScaleMode,
    InspectorSummaryField, MediaItem, MediaKind, QuickAction, Rating, TagCategory,
    TagConfidenceBarStyle, TagSortOrder, TagSource,
};
use seiri_db::{CaptionKind, MediaCaptionRecord, TagLink};
use seiri_tagger::catalog::{TagMediaKind, is_model_installed, merged_catalog};
use seiri_tagger::models_directory;
use seiri_ui::input::{Input, Textarea};
use seiri_ui::scrollbar::{Scrollbar, ScrollbarMode};
use seiri_ui::tokens::{BORDER, icon, radius};
use seiri_ui::{FluentBuilder as _, Icon, IconName, Palette, h_flex, v_flex};

use crate::menu::{MenuItem, OpenMenu};
use crate::quick_actions;
use crate::settings_view::SettingsSection;
use crate::shell::{SeiriShell, configured_category_color};
use crate::video_host;
use seiri_app::gallery_layout::format_duration;
use seiri_app::library::abs_path_for;
use seiri_app::query_ux::{SearchChipPolarity, SearchTagChip};
use seiri_app::state::{NavSection, format_bytes, format_count};

fn noop_ctx_menu(
    _: &gpui::Entity<seiri_ui::input::InputState>,
    _: gpui::Point<gpui::Pixels>,
    _: &mut Window,
    _: &mut gpui::App,
) {
}

pub(crate) fn chip_tint(
    category: TagCategory,
    gallery: &GallerySettings,
    p: &Palette,
) -> (gpui::Hsla, gpui::Hsla, gpui::Hsla) {
    let base = configured_category_color(category, gallery, p);
    if p.dark {
        (base.opacity(0.16), base.opacity(0.36), p.text)
    } else {
        (base.opacity(0.14), base.opacity(0.38), p.text)
    }
}

pub(crate) fn render_preview_pane(
    shell: &mut SeiriShell,
    p: &Palette,
    window: &Window,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let selected_count = shell.current_tab().selected_ids.len();
    let width = shell.settings.gallery.preview_width_px.clamp(240, 560) as f32;

    let body: AnyElement = if selected_count > 1 {
        render_multi_inspector(shell, selected_count, p, cx)
    } else if let Some(item) = shell.primary_selected_item().cloned() {
        render_single_inspector(shell, &item, p, window, cx)
    } else {
        render_overview_inspector(shell, p)
    };

    h_flex()
        .w(px(width))
        .flex_shrink_0()
        .h_full()
        .child(
            // Drag handle for live resizing (`M5-T01`: smoothly reflows River/Masonry).
            div()
                .id("preview-splitter")
                .w(px(5.))
                .h_full()
                .cursor_col_resize()
                .bg(if shell.preview_resizing {
                    p.accent.opacity(0.6)
                } else {
                    p.divider
                })
                .hover(|s| s.bg(p.accent.opacity(0.5)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.preview_resizing = true;
                        cx.notify();
                    }),
                ),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(
                    h_flex()
                        .h(px(36.))
                        .px(px(12.))
                        .items_center()
                        .justify_between()
                        .border_b(BORDER)
                        .border_color(p.divider)
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text_secondary)
                                .child("INSPECTOR"),
                        )
                        .child(
                            div()
                                .id("close-preview-pane")
                                .role(Role::Button)
                                .aria_label("Close Preview Pane")
                                .size(px(24.))
                                .rounded(radius::SMALL)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.bg(p.hover))
                                .tooltip(|_, cx| {
                                    seiri_ui::tooltip::label("Close Preview Pane (Ctrl+P)", cx)
                                })
                                .child(
                                    Icon::new(IconName::X)
                                        .size(icon::XS)
                                        .text_color(p.text_secondary),
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.preview_open = false;
                                    video_host::hide_immediate();
                                    video_host::cancel_fallback();
                                    cx.notify();
                                })),
                        ),
                )
                .child(body),
        )
        .into_any_element()
}

fn render_overview_inspector(shell: &SeiriShell, p: &Palette) -> AnyElement {
    let tab = shell.current_tab();
    let title = tab.section.title();
    let subtitle = match &tab.section {
        NavSection::Folder(root) => Some(seiri_core::strip_verbatim_str(root)),
        NavSection::Subfolder { root, rel_dir } => Some(format!(
            "{}/{rel_dir}",
            seiri_core::strip_verbatim_str(root)
        )),
        NavSection::AllMedia => Some("Entire indexed library".to_string()),
        NavSection::Favorites => Some("Starred media items".to_string()),
        _ => None,
    };

    let total = shell.visible_items.len();
    let tagged = shell
        .visible_items
        .iter()
        .filter(|it| it.tag_count > 0)
        .count();
    let untagged = total.saturating_sub(tagged);
    let favorites = shell
        .visible_items
        .iter()
        .filter(|it| it.is_favorite)
        .count();
    let total_bytes: i64 = shell
        .visible_items
        .iter()
        .map(|it| it.byte_size.max(0))
        .sum();

    let stat_row = |label: &'static str, value: String| {
        h_flex()
            .justify_between()
            .items_center()
            .py(px(5.))
            .border_b(BORDER)
            .border_color(p.divider)
            .child(div().text_xs().text_color(p.text_secondary).child(label))
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(p.text)
                    .child(value),
            )
    };

    v_flex()
        .flex_1()
        .min_h_0()
        .p(px(14.))
        .gap(px(12.))
        .child(
            v_flex()
                .p(px(14.))
                .gap(px(10.))
                .rounded(radius::MEDIUM)
                .bg(p.tile_bg)
                .border(BORDER)
                .border_color(p.border)
                .child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .child(
                            div()
                                .size(px(30.))
                                .rounded(radius::SMALL)
                                .bg(p.selection)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::new(match &tab.section {
                                        NavSection::Favorites => IconName::Heart,
                                        NavSection::Folder(_) | NavSection::Subfolder { .. } => {
                                            IconName::Folder
                                        }
                                        _ => IconName::Images,
                                    })
                                    .size(icon::SM)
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
                                        .text_sm()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .truncate()
                                        .child(title),
                                )
                                .when_some(subtitle, |d, sub| {
                                    d.child(
                                        div()
                                            .text_xs()
                                            .text_color(p.text_tertiary)
                                            .truncate()
                                            .child(sub),
                                    )
                                }),
                        ),
                )
                .child(if shell.gallery_loading && tab.section.is_gallery() {
                    div()
                        .pt(px(2.))
                        .text_xs()
                        .text_color(p.text_secondary)
                        .child("Loading library…")
                        .into_any_element()
                } else {
                    v_flex()
                        .pt(px(2.))
                        .child(stat_row("Total items", format_count(total)))
                        .child(stat_row("Tagged", format_count(tagged)))
                        .child(stat_row("Untagged", format_count(untagged)))
                        .child(stat_row("Favorites", format_count(favorites)))
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .pt(px(5.))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(p.text_secondary)
                                        .child("Size on disk"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(format_bytes(total_bytes)),
                                ),
                        )
                        .into_any_element()
                }),
        )
        .child(
            div()
                .px(px(2.))
                .text_xs()
                .text_color(p.text_tertiary)
                .child("Select an item to preview, tag, or copy it."),
        )
        .into_any_element()
}

fn render_quick_action_row(
    shell: &SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> Option<AnyElement> {
    let selection_count = shell.current_tab().selected_ids.len();
    let pairs = shell.selected_items_with_paths();
    let has_paths = !pairs.is_empty();
    let any_unfavorited = quick_actions::selection_any_unfavorited(shell);
    let is_single_image = shell
        .primary_selected_item()
        .is_some_and(|i| i.kind == MediaKind::Image);
    let rows: Vec<Vec<QuickAction>> = shell
        .settings
        .gallery
        .inspector_action_rows
        .iter()
        .filter(|r| !r.is_empty())
        .cloned()
        .collect();
    let overflow_actions = shell.settings.gallery.inspector_overflow_actions.clone();
    let show_more = !overflow_actions.is_empty();
    if rows.is_empty() && !show_more {
        return None;
    }

    let more_btn = |more_bounds_cell: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
                    overflow: Vec<QuickAction>| {
        h_flex()
            .id("pv-qa-more")
            .relative()
            .role(Role::Button)
            .aria_label("More actions")
            .w(px(32.))
            .h(px(30.))
            .flex_shrink_0()
            .justify_center()
            .items_center()
            .rounded(radius::SMALL)
            .border(BORDER)
            .border_color(p.border)
            .bg(p.tile_bg)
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
                    move |bounds, _, _| more_bounds_cell.set(bounds),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                quick_actions::open_overflow_menu(
                    this,
                    &overflow,
                    quick_actions::OverflowPlacement::BelowButton {
                        bounds: this.inspector_more_bounds.get(),
                        fallback: ev.position(),
                    },
                    cx,
                );
            }))
    };

    let mut stack = v_flex().flex_shrink_0().gap(px(4.));
    if rows.is_empty() {
        stack = stack.child(h_flex().w_full().justify_end().child(more_btn(
            shell.inspector_more_bounds.clone(),
            overflow_actions,
        )));
        return Some(stack.into_any_element());
    }

    for (row_ix, actions) in rows.iter().enumerate() {
        let mut row = h_flex().w_full().gap(px(4.)).items_center();
        for (col_ix, &action) in actions.iter().enumerate() {
            let available = quick_actions::is_action_available(action, selection_count, has_paths);
            let label = quick_actions::action_label(
                action,
                selection_count,
                any_unfavorited,
                is_single_image,
            );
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

            row = row.child(
                h_flex()
                    .id(("pv-qa", row_ix * 100 + col_ix))
                    .role(Role::Button)
                    .aria_label(label)
                    .flex_1()
                    .min_w(px(28.))
                    .h(px(30.))
                    .justify_center()
                    .items_center()
                    .rounded(radius::SMALL)
                    .border(BORDER)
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
        if row_ix == 0 && show_more {
            row = row.child(more_btn(
                shell.inspector_more_bounds.clone(),
                overflow_actions.clone(),
            ));
        }
        stack = stack.child(row);
    }

    Some(stack.into_any_element())
}

fn friendly_model_label(
    model_id: &str,
    catalog: &[seiri_tagger::catalog::ModelCatalogEntry],
) -> String {
    if model_id.eq_ignore_ascii_case("manual") {
        return "Manual note".to_string();
    }
    if let Some(entry) = catalog.iter().find(|m| m.id.eq_ignore_ascii_case(model_id)) {
        return entry.display_name.clone();
    }
    model_id.to_string()
}

fn render_caption_editor_box(
    shell: &SeiriShell,
    kind: CaptionKind,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let ns = match kind {
        CaptionKind::Caption => "cap",
        CaptionKind::Transcript => "tr",
    };
    v_flex()
        .gap(px(6.))
        .p(px(8.))
        .rounded(radius::SMALL)
        .bg(p.card_bg.opacity(0.75))
        .border(BORDER)
        .border_color(p.accent.opacity(0.65))
        .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
            if ev.keystroke.key == "escape" {
                this.cancel_preview_caption_edit(cx);
            }
        }))
        .child(Textarea::dialog(
            &shell.preview_caption_input,
            noop_ctx_menu,
            p.hover,
            None,
        ))
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_tertiary)
                        .child("Ctrl+Enter to save"),
                )
                .child(
                    h_flex()
                        .gap(px(6.))
                        .child(
                            div()
                                .id(("pv-cap-cancel", if ns == "cap" { 1u64 } else { 2u64 }))
                                .role(Role::Button)
                                .h(px(24.))
                                .px(px(8.))
                                .rounded(radius::SMALL)
                                .border(BORDER)
                                .border_color(p.border)
                                .bg(p.hover)
                                .text_xs()
                                .text_color(p.text_secondary)
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .hover(|s| s.bg(p.pressed))
                                .child("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_preview_caption_edit(cx);
                                })),
                        )
                        .child(
                            div()
                                .id(("pv-cap-save", if ns == "cap" { 1u64 } else { 2u64 }))
                                .role(Role::Button)
                                .h(px(24.))
                                .px(px(10.))
                                .rounded(radius::SMALL)
                                .bg(p.accent)
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(p.accent_text)
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .child("Save")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.commit_preview_caption_edit(window, cx);
                                })),
                        ),
                ),
        )
        .into_any_element()
}

fn render_captions_card(
    shell: &SeiriShell,
    item: &MediaItem,
    abs_path: Option<&std::path::Path>,
    all_entries: &[MediaCaptionRecord],
    card_kind: CaptionKind,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let entries: Vec<&MediaCaptionRecord> =
        all_entries.iter().filter(|e| e.kind == card_kind).collect();
    let item_id = item.id;
    let media_kind = TagMediaKind::from_ext_and_kind(&item.ext, item.kind);
    let data_dir = seiri_app::data_directory();
    let models_dir = models_directory(&data_dir);
    let catalog = merged_catalog(&shell.settings.tagger.custom_models);

    let compatible_installed: Vec<seiri_tagger::catalog::ModelCatalogEntry> = catalog
        .iter()
        .filter(|m| {
            let role_ok = match card_kind {
                CaptionKind::Caption => m.is_captioner(),
                CaptionKind::Transcript => m.is_transcriber(),
            };
            role_ok && m.supports_media(media_kind) && is_model_installed(&models_dir, m)
        })
        .cloned()
        .collect();

    let card_title = match card_kind {
        CaptionKind::Caption => {
            if entries.is_empty() {
                "Captions".to_string()
            } else {
                format!("Captions ({})", entries.len())
            }
        }
        CaptionKind::Transcript => {
            if entries.is_empty() {
                "Transcript".to_string()
            } else {
                format!("Transcript ({})", entries.len())
            }
        }
    };
    let run_label = match card_kind {
        CaptionKind::Caption => "Run Captioner",
        CaptionKind::Transcript => "Transcribe",
    };
    let id_base: u64 = match card_kind {
        CaptionKind::Caption => 101,
        CaptionKind::Transcript => 202,
    };

    let existing_manual_text = entries
        .iter()
        .find(|e| e.model_id.eq_ignore_ascii_case("manual"))
        .map(|e| e.text.clone())
        .unwrap_or_default();

    let is_busy = shell.tagger_ui.active_vlm_whisper_label.is_some();
    let picker_bounds = shell.preview_caption_picker_bounds.clone();
    let picker_paint = picker_bounds.clone();
    let abs_owned = abs_path.map(std::path::Path::to_path_buf);

    let mut card = v_flex()
        .flex_shrink_0()
        .gap(px(8.))
        .p(px(10.))
        .rounded(radius::MEDIUM)
        .bg(p.tile_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child(card_title),
                )
                .child(
                    h_flex()
                        .gap(px(5.))
                        .items_center()
                        .child(
                            h_flex()
                                .id(("pv-cap-add", id_base))
                                .role(Role::Button)
                                .h(px(22.))
                                .px(px(7.))
                                .gap(px(3.))
                                .items_center()
                                .rounded(radius::SMALL)
                                .border(BORDER)
                                .border_color(p.border)
                                .bg(p.hover.opacity(0.65))
                                .text_xs()
                                .text_color(p.text)
                                .cursor_pointer()
                                .hover(|s| s.bg(p.hover))
                                .child(
                                    Icon::new(IconName::Plus)
                                        .size(icon::XS)
                                        .text_color(p.accent),
                                )
                                .child("Add")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.begin_preview_caption_edit(
                                        MediaCaptionRecord {
                                            media_id: item_id,
                                            model_id: "manual".to_string(),
                                            kind: card_kind,
                                            text: existing_manual_text.clone(),
                                            lang: None,
                                            updated_at: String::new(),
                                        },
                                        window,
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            h_flex()
                                .id(("pv-cap-run", id_base))
                                .role(Role::Button)
                                .relative()
                                .h(px(22.))
                                .px(px(7.))
                                .gap(px(4.))
                                .items_center()
                                .rounded(radius::SMALL)
                                .border(BORDER)
                                .border_color(if compatible_installed.is_empty() {
                                    p.border
                                } else {
                                    p.selection_border
                                })
                                .bg(if compatible_installed.is_empty() {
                                    p.hover.opacity(0.55)
                                } else {
                                    p.selection
                                })
                                .text_xs()
                                .text_color(if is_busy {
                                    p.text_tertiary
                                } else if compatible_installed.is_empty() {
                                    p.text_secondary
                                } else {
                                    p.accent
                                })
                                .when(!is_busy && abs_owned.is_some(), |d| {
                                    let models = compatible_installed.clone();
                                    let media_p = abs_owned.clone();
                                    d.cursor_pointer().hover(|s| s.bg(p.hover)).on_click(
                                        cx.listener(move |this, _, window, cx| {
                                            let Some(path) = media_p.clone() else {
                                                return;
                                            };
                                            if models.is_empty() {
                                                this.status_notice = Some(match card_kind {
                                                    CaptionKind::Caption => {
                                                        "Download a captioner model under Settings → Tagging & Models".to_string()
                                                    }
                                                    CaptionKind::Transcript => {
                                                        "Download Whisper under Settings → Tagging & Models".to_string()
                                                    }
                                                });
                                                this.open_settings_section(
                                                    SettingsSection::Tagging,
                                                    window,
                                                    cx,
                                                );
                                                return;
                                            }
                                            if models.len() == 1 {
                                                let m = models[0].clone();
                                                match card_kind {
                                                    CaptionKind::Caption => {
                                                        this.run_captioner_on_item(
                                                            item_id,
                                                            path,
                                                            media_kind,
                                                            m,
                                                            cx,
                                                        );
                                                    }
                                                    CaptionKind::Transcript => {
                                                        this.run_transcriber_on_item(
                                                            item_id, path, m, cx,
                                                        );
                                                    }
                                                }
                                            } else {
                                                let b = picker_bounds.get();
                                                let pos = gpui::point(b.left(), b.bottom() + px(4.));
                                                let entity = cx.entity().downgrade();
                                                let items = models
                                                    .iter()
                                                    .map(|m| {
                                                        let ent = entity.clone();
                                                        let mdl = m.clone();
                                                        let p_clone = path.clone();
                                                        MenuItem::action(
                                                            m.display_name.clone(),
                                                            None,
                                                            move |_, cx| {
                                                                let _ = ent.update(cx, |shell, cx| {
                                                                    match card_kind {
                                                                        CaptionKind::Caption => {
                                                                            shell.run_captioner_on_item(
                                                                                item_id,
                                                                                p_clone.clone(),
                                                                                media_kind,
                                                                                mdl.clone(),
                                                                                cx,
                                                                            );
                                                                        }
                                                                        CaptionKind::Transcript => {
                                                                            shell.run_transcriber_on_item(
                                                                                item_id,
                                                                                p_clone.clone(),
                                                                                mdl.clone(),
                                                                                cx,
                                                                            );
                                                                        }
                                                                    }
                                                                });
                                                            },
                                                        )
                                                    })
                                                    .collect();
                                                this.open_popover = None;
                                                this.open_menu = Some(
                                                    OpenMenu::new(pos, items).with_width(px(210.)),
                                                );
                                                cx.notify();
                                            }
                                        }),
                                    )
                                })
                                .child(
                                    canvas(move |b, _, _| picker_paint.set(b), |_, _, _, _| {})
                                        .absolute()
                                        .inset_0(),
                                )
                                .child(Icon::new(match card_kind {
                                    CaptionKind::Caption => IconName::Sparkles,
                                    CaptionKind::Transcript => IconName::Mic,
                                })
                                .size(icon::XS))
                                .child(run_label),
                        ),
                ),
        );

    let active_edit = shell
        .preview_caption_editing
        .as_ref()
        .filter(|(id, _, k)| *id == item_id && *k == card_kind)
        .map(|(_, mid, _)| mid.clone());

    let editing_existing = active_edit
        .as_ref()
        .is_some_and(|mid| entries.iter().any(|e| e.model_id == *mid));

    if let Some(ref _new_mid) = active_edit
        && !editing_existing
    {
        card = card.child(render_caption_editor_box(shell, card_kind, p, cx));
    }

    if entries.is_empty() && active_edit.is_none() {
        card = card.child(
            div()
                .text_xs()
                .text_color(p.text_tertiary)
                .child(match card_kind {
                    CaptionKind::Caption => "No captions yet. Run a captioner or click + Add.",
                    CaptionKind::Transcript => "No transcript yet. Click Transcribe or + Add.",
                }),
        );
        return card.into_any_element();
    }

    for entry in entries {
        let is_editing_this = active_edit
            .as_deref()
            .is_some_and(|mid| mid == entry.model_id);
        let badge_name = friendly_model_label(&entry.model_id, &catalog);
        let date_short = if entry.updated_at.len() >= 10 {
            entry.updated_at[..10].to_string()
        } else {
            entry.updated_at.clone()
        };
        let entry_key = gpui::SharedString::from(format!(
            "{}:{}:{}",
            item_id,
            card_kind.as_str(),
            entry.model_id
        ));
        let text_copy = entry.text.clone();
        let text_edit = entry.text.clone();
        let model_edit = entry.model_id.clone();
        let lang_edit = entry.lang.clone();
        let model_del = entry.model_id.clone();

        let mut box_entry = v_flex()
            .gap(px(5.))
            .p(px(8.))
            .rounded(radius::SMALL)
            .bg(p.card_bg.opacity(0.65))
            .border(BORDER)
            .border_color(p.divider)
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        h_flex()
                            .gap(px(5.))
                            .items_center()
                            .min_w_0()
                            .child(
                                div()
                                    .px(px(6.))
                                    .py(px(1.))
                                    .rounded(radius::SMALL)
                                    .bg(p.selection)
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(p.accent)
                                    .truncate()
                                    .child(badge_name),
                            )
                            .when_some(entry.lang.as_ref(), |d, lang| {
                                d.child(
                                    div()
                                        .px(px(5.))
                                        .py(px(1.))
                                        .rounded(radius::SMALL)
                                        .bg(p.hover)
                                        .text_xs()
                                        .text_color(p.text_secondary)
                                        .child(lang.to_ascii_uppercase()),
                                )
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.text_tertiary)
                                    .child(date_short),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(px(2.))
                            .flex_shrink_0()
                            .child(
                                div()
                                    .id((entry_key.clone(), 1))
                                    .role(Role::Button)
                                    .aria_label("Copy text")
                                    .size(px(22.))
                                    .rounded(radius::SMALL)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(p.hover))
                                    .tooltip(|_, cx| seiri_ui::tooltip::label("Copy", cx))
                                    .child(
                                        Icon::new(IconName::Copy)
                                            .size(icon::XS)
                                            .text_color(p.text_secondary),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                            text_copy.clone(),
                                        ));
                                        this.status_notice =
                                            Some("Copied to clipboard".to_string());
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id((entry_key.clone(), 2))
                                    .role(Role::Button)
                                    .aria_label("Edit text")
                                    .size(px(22.))
                                    .rounded(radius::SMALL)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(p.hover))
                                    .tooltip(|_, cx| seiri_ui::tooltip::label("Edit", cx))
                                    .child(
                                        Icon::new(IconName::Pencil)
                                            .size(icon::XS)
                                            .text_color(p.text_secondary),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.begin_preview_caption_edit(
                                            MediaCaptionRecord {
                                                media_id: item_id,
                                                model_id: model_edit.clone(),
                                                kind: card_kind,
                                                text: text_edit.clone(),
                                                lang: lang_edit.clone(),
                                                updated_at: String::new(),
                                            },
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                div()
                                    .id((entry_key, 3))
                                    .role(Role::Button)
                                    .aria_label("Delete entry")
                                    .size(px(22.))
                                    .rounded(radius::SMALL)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(p.hover))
                                    .tooltip(|_, cx| seiri_ui::tooltip::label("Delete", cx))
                                    .child(
                                        Icon::new(IconName::Trash)
                                            .size(icon::XS)
                                            .text_color(p.text_tertiary),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.delete_preview_caption_entry(
                                            item_id,
                                            model_del.clone(),
                                            card_kind,
                                            cx,
                                        );
                                    })),
                            ),
                    ),
            );

        if is_editing_this {
            box_entry = box_entry.child(render_caption_editor_box(shell, card_kind, p, cx));
        } else {
            box_entry =
                box_entry.child(div().text_xs().text_color(p.text).child(entry.text.clone()));
        }
        card = card.child(box_entry);
    }

    card.into_any_element()
}

fn render_single_inspector(
    shell: &mut SeiriShell,
    item: &MediaItem,
    p: &Palette,
    window: &Window,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let abs = abs_path_for(item, &shell.snapshot.folder_roots);
    let item_id = item.id;
    let is_fill = shell.settings.gallery.inspector_preview_scale == InspectorPreviewScaleMode::Fill;
    let max_h = shell.settings.gallery.inspector_preview_max_height_px();
    let corner_px = shell.settings.gallery.inspector_preview_corner_radius_px();
    let corner_r = px(corner_px);
    let inner_corner_r = px((corner_px - 1.0).max(0.0));
    let inner_w =
        (shell.settings.gallery.preview_width_px.clamp(240, 560) as f32 - 28.0).max(160.0);
    let slot_height = if is_fill {
        230.0
    } else {
        match (item.width, item.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => {
                (inner_w * (h as f32 / w as f32)).clamp(110.0, max_h)
            }
            _ => max_h.min(260.0),
        }
    };

    let preview_visual: AnyElement = if item.kind == MediaKind::Video {
        let video_cell = shell.preview_video_bounds.clone();
        let scroll_bounds_cell = shell.preview_scroll_bounds.clone();
        let video_scroll_y_cell = shell.preview_video_scroll_y.clone();
        let preview_scroll_for_paint = shell.preview_scroll.clone();
        let owner = video_host::owner_hwnd(window).unwrap_or(0);
        let path_opt = abs.clone();
        let snap = video_host::snapshot();
        let snap_path = snap.active_path.clone();
        let lightbox_open = shell.lightbox.is_some();
        let occluded = shell.is_ui_occluded();
        v_flex()
            .flex_shrink_0()
            .gap(px(6.))
            .child(
                div()
                    .id("preview-video-slot")
                    .relative()
                    .w_full()
                    .h(px(slot_height))
                    .flex_shrink_0()
                    .rounded(corner_r)
                    .overflow_hidden()
                    .bg(hsla(0., 0., 0., 0.85))
                    .border(BORDER)
                    .border_color(p.border)
                    .on_click({
                        let slot_path = abs.clone();
                        let slot_owner = owner;
                        cx.listener(move |this, _, window, cx| {
                            let snap = video_host::snapshot();
                            let matches = slot_path
                                .as_ref()
                                .is_some_and(|path| snap.active_path.as_ref() == Some(path));
                            if matches && snap.converting {
                                this.ensure_video_poll(cx);
                                return;
                            }
                            if matches && snap.error.is_none() {
                                video_host::toggle();
                            } else if let Some(path) = slot_path.as_ref()
                                && slot_owner != 0
                                && let Some((rect, clip)) = video_host::clipped_screen_rects(
                                    this.preview_video_bounds.get(),
                                    window,
                                )
                            {
                                video_host::play_or_attach(slot_owner, path, rect, clip);
                            } else {
                                video_host::toggle();
                            }
                            this.ensure_video_poll(cx);
                        })
                    })
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                let mut mask = window.content_mask().bounds;
                                let sb = scroll_bounds_cell.get();
                                if f32::from(sb.size.width) > 0.0 && f32::from(sb.size.height) > 0.0
                                {
                                    mask = mask.intersect(&sb);
                                }
                                let geom = video_host::VideoSlotBounds { slot: bounds, mask };
                                video_cell.set(geom);
                                video_scroll_y_cell
                                    .set(f32::from(preview_scroll_for_paint.offset().y));
                                if lightbox_open || occluded || owner == 0 {
                                    return;
                                }
                                let matches = path_opt
                                    .as_ref()
                                    .is_some_and(|p| snap_path.as_ref() == Some(p));
                                if !matches {
                                    return;
                                }
                                if let Some((rect, clip)) =
                                    video_host::clipped_screen_rects(geom, window)
                                {
                                    video_host::reposition(owner, rect, clip);
                                } else {
                                    video_host::hide_immediate();
                                }
                            },
                        )
                        .absolute()
                        .inset_0(),
                    ),
            )
            .child(render_video_controls(
                &snap,
                abs.as_deref(),
                owner,
                shell.preview_video_bounds.get(),
                window,
                p,
                cx,
            ))
            .into_any_element()
    } else {
        let hi_res = shell
            .preview_image
            .as_ref()
            .filter(|(id, _)| *id == item_id)
            .map(|(_, im)| im.clone())
            .or_else(|| {
                shell.thumb_cache.as_ref().and_then(|cache| {
                    cache.update(cx, |c, cx| c.get_or_request(item, abs.as_deref(), 512, cx))
                })
            });
        div()
            .id("preview-image-box")
            .w_full()
            .h(px(slot_height))
            .flex_shrink_0()
            .rounded(corner_r)
            .overflow_hidden()
            .bg(p.tile_bg)
            .border(BORDER)
            .border_color(p.border)
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_lightbox_for(item_id, window, cx);
            }))
            .child(match hi_res {
                Some(im) => img(im)
                    .id(("preview-anim", item_id as u64))
                    .size_full()
                    .rounded(inner_corner_r)
                    .object_fit(if is_fill {
                        ObjectFit::Cover
                    } else {
                        ObjectFit::Contain
                    })
                    .into_any_element(),
                None => Icon::new(IconName::FileImage)
                    .size(px(36.))
                    .text_color(p.text_tertiary)
                    .into_any_element(),
            })
            .into_any_element()
    };

    let inspector = shell
        .preview_inspector
        .as_ref()
        .filter(|(id, _)| *id == item_id)
        .map(|(_, d)| d.clone())
        .unwrap_or_default();

    let mut summary_parts = Vec::new();
    for &field in &shell.settings.gallery.inspector_summary_fields {
        match field {
            InspectorSummaryField::Format => {
                let fmt = item.ext.trim_start_matches('.').to_ascii_uppercase();
                if !fmt.is_empty() {
                    summary_parts.push(fmt);
                }
            }
            InspectorSummaryField::Resolution => {
                if let (Some(w), Some(h)) = (item.width, item.height) {
                    summary_parts.push(format!("{w}×{h}"));
                } else {
                    summary_parts.push("—".to_string());
                }
            }
            InspectorSummaryField::Size => {
                summary_parts.push(format_bytes(item.byte_size));
            }
            InspectorSummaryField::Duration => {
                if let Some(ms) = item.duration_ms {
                    summary_parts.push(format_duration(ms));
                }
            }
            InspectorSummaryField::Date => {
                let ts = item.taken_at.as_deref().unwrap_or(&item.mtime_utc);
                if !ts.is_empty() {
                    summary_parts.push(seiri_app::format_utc_as_local(ts));
                }
            }
        }
    }
    let summary_line = (!summary_parts.is_empty()).then(|| summary_parts.join(" • "));

    let details_open = shell.preview_details_open;
    let mut details_box = v_flex()
        .flex_shrink_0()
        .p(px(10.))
        .gap(px(5.))
        .rounded(radius::MEDIUM)
        .bg(p.tile_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            h_flex()
                .id("pv-details-toggle")
                .justify_between()
                .items_center()
                .cursor_pointer()
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child("Details"),
                )
                .child(
                    Icon::new(if details_open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size(icon::XS)
                    .text_color(p.text_tertiary),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.preview_details_open = !this.preview_details_open;
                    cx.notify();
                })),
        );

    if details_open {
        let tag_source_summary = || -> String {
            let has = |src: TagSource| {
                if !inspector.tag_sources.is_empty() {
                    inspector.tag_sources.contains(&src)
                } else {
                    inspector.tags.iter().any(|t| t.source == src)
                }
            };
            let mut parts = Vec::new();
            if has(TagSource::Manual) {
                parts.push("Manual");
            }
            if has(TagSource::Sidecar) {
                parts.push("Sidecar");
            }
            if has(TagSource::Model) {
                parts.push("Model");
            }
            if parts.is_empty() {
                "None".to_string()
            } else {
                parts.join(", ")
            }
        };

        let mut detail_rows: Vec<(&'static str, String)> = Vec::new();
        for &field in &shell.settings.gallery.inspector_detail_fields {
            match field {
                InspectorDetailField::Filename => {
                    detail_rows.push(("Filename", item.file_name.clone()));
                }
                InspectorDetailField::Path => {
                    if let Some(path) = abs.as_ref() {
                        detail_rows.push(("Folder / Path", seiri_core::display_path(path)));
                    }
                }
                InspectorDetailField::Dimensions => {
                    if let (Some(w), Some(h)) = (item.width, item.height) {
                        detail_rows.push(("Dimensions", format!("{w} × {h}")));
                    }
                }
                InspectorDetailField::FileSize => {
                    detail_rows.push(("File Size", format_bytes(item.byte_size)));
                }
                InspectorDetailField::Format => {
                    let fmt = item.ext.trim_start_matches('.').to_ascii_uppercase();
                    if !fmt.is_empty() {
                        detail_rows.push(("Format", fmt));
                    }
                }
                InspectorDetailField::Duration => {
                    if let Some(ms) = item.duration_ms {
                        detail_rows.push(("Duration", format_duration(ms)));
                    }
                }
                InspectorDetailField::DateModified => {
                    if !item.mtime_utc.is_empty() {
                        detail_rows.push((
                            "Date Modified",
                            seiri_app::format_utc_as_local(&item.mtime_utc),
                        ));
                    }
                }
                InspectorDetailField::DateTaken => {
                    if let Some(ts) = item.taken_at.as_deref() {
                        detail_rows.push(("Date Taken", seiri_app::format_utc_as_local(ts)));
                    }
                }
                InspectorDetailField::TagSource => {
                    detail_rows.push(("Tag Source", tag_source_summary()));
                }
                InspectorDetailField::ModelUsed => {
                    if !inspector.models_used.is_empty() {
                        let cat = merged_catalog(&shell.settings.tagger.custom_models);
                        let names: Vec<String> = inspector
                            .models_used
                            .iter()
                            .map(|id| {
                                cat.iter()
                                    .find(|m| m.id.eq_ignore_ascii_case(id))
                                    .map_or_else(|| id.clone(), |m| m.display_name.clone())
                            })
                            .collect();
                        detail_rows.push(("Model Used", names.join(", ")));
                    }
                }
                InspectorDetailField::LastTagged => {
                    if let Some(ts) = inspector.last_tagged_at.as_deref() {
                        detail_rows.push(("Last Tagged", seiri_app::format_utc_as_local(ts)));
                    }
                }
            }
        }

        for (label, value) in detail_rows {
            details_box = details_box.child(
                h_flex()
                    .gap(px(8.))
                    .text_xs()
                    .items_start()
                    .child(
                        div()
                            .w(px(86.))
                            .flex_shrink_0()
                            .text_color(p.text_tertiary)
                            .child(label),
                    )
                    .child(div().flex_1().min_w_0().text_color(p.text).child(value)),
            );
        }

        if !inspector.exif.is_empty() {
            let exif_open = shell.preview_exif_open;
            let mut exif_section = v_flex().pt(px(4.)).gap(px(4.)).child(
                h_flex()
                    .id("pv-exif-toggle")
                    .justify_between()
                    .cursor_pointer()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(p.text_secondary)
                            .child(format!("EXIF ({})", inspector.exif.len())),
                    )
                    .child(
                        Icon::new(if exif_open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .size(icon::XS)
                        .text_color(p.text_tertiary),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.preview_exif_open = !this.preview_exif_open;
                        cx.notify();
                    })),
            );
            if exif_open {
                for (k, v) in &inspector.exif {
                    exif_section = exif_section.child(
                        h_flex()
                            .gap(px(8.))
                            .text_xs()
                            .child(
                                div()
                                    .w(px(72.))
                                    .flex_shrink_0()
                                    .text_color(p.text_tertiary)
                                    .child(k.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(p.text)
                                    .child(v.clone()),
                            ),
                    );
                }
            }
            details_box = details_box.child(exif_section);
        }
    }

    let stack = v_flex()
        .id("preview-scroll")
        .flex_1()
        .min_h_0()
        .p(px(12.))
        .gap(px(10.))
        .overflow_y_scroll()
        .track_scroll(&shell.preview_scroll)
        .child(preview_visual)
        .when_some(summary_line, |d, line| {
            d.child(
                div()
                    .px(px(2.))
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(p.text_secondary)
                    .child(line),
            )
        })
        .when(
            shell.settings.gallery.when_inspector_open != InspectorActionBarMode::HideInspectorBar,
            |d| d.when_some(render_quick_action_row(shell, p, cx), |d, qa| d.child(qa)),
        )
        .child(render_tags_section(
            shell,
            vec![item_id],
            Some(item.rating.as_deref()),
            &inspector.tags,
            p,
            cx,
        ))
        .child(render_captions_card(
            shell,
            item,
            abs.as_deref(),
            &inspector.captions,
            CaptionKind::Caption,
            p,
            cx,
        ))
        .when(item.kind == MediaKind::Video, |d| {
            d.child(render_captions_card(
                shell,
                item,
                abs.as_deref(),
                &inspector.captions,
                CaptionKind::Transcript,
                p,
                cx,
            ))
        })
        .child(details_box);

    let scroll_bounds_cell = shell.preview_scroll_bounds.clone();
    let video_cell_for_scroll = shell.preview_video_bounds.clone();
    let video_scroll_y_for_scroll = shell.preview_video_scroll_y.clone();
    let scroll_handle_for_paint = shell.preview_scroll.clone();
    let is_video_item = item.kind == MediaKind::Video;
    let video_path_for_scroll = is_video_item.then(|| abs.clone()).flatten();
    let lightbox_open_for_scroll = shell.lightbox.is_some();

    div()
        .relative()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(stack)
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    scroll_bounds_cell.set(bounds);
                    if !is_video_item || lightbox_open_for_scroll {
                        return;
                    }
                    let Some(ref vpath) = video_path_for_scroll else {
                        return;
                    };
                    if video_host::snapshot().active_path.as_ref() != Some(vpath) {
                        return;
                    }
                    let mut geom = video_cell_for_scroll.get();
                    if f32::from(geom.slot.size.width) < 8.0 {
                        return;
                    }
                    let cur_y = f32::from(scroll_handle_for_paint.offset().y);
                    let delta_y = cur_y - video_scroll_y_for_scroll.get();
                    geom.slot.origin.y += px(delta_y);
                    geom.mask = bounds;
                    if video_host::clipped_screen_rects(geom, window).is_none() {
                        video_host::hide_immediate();
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
        .child(Scrollbar::vertical(
            "preview-bar",
            &shell.preview_scroll,
            ScrollbarMode::Hover,
        ))
        .into_any_element()
}

fn render_multi_collage(
    shell: &mut SeiriShell,
    items: &[MediaItem],
    total_count: usize,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let shown: Vec<&MediaItem> = items.iter().take(4).collect();
    let extra = total_count.saturating_sub(4);

    let mut tiles = Vec::with_capacity(shown.len());
    for (ix, item) in shown.iter().enumerate() {
        let abs = abs_path_for(item, &shell.snapshot.folder_roots);
        let thumb = shell.thumb_cache.as_ref().and_then(|cache| {
            cache.update(cx, |c, cx| c.get_or_request(item, abs.as_deref(), 256, cx))
        });
        let tile_el = div()
            .id(("pv-collage", ix))
            .flex_1()
            .h(px(88.))
            .rounded(radius::SMALL)
            .overflow_hidden()
            .bg(p.hover)
            .border(BORDER)
            .border_color(p.border)
            .flex()
            .items_center()
            .justify_center()
            .child(match thumb {
                Some(im) => img(im)
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .into_any_element(),
                None => Icon::new(if item.kind == MediaKind::Video {
                    IconName::FileVideoCamera
                } else {
                    IconName::FileImage
                })
                .size(px(22.))
                .text_color(p.text_tertiary)
                .into_any_element(),
            });
        tiles.push(tile_el);
    }

    let mut grid = v_flex().gap(px(4.));
    if tiles.len() <= 2 {
        let mut row = h_flex().gap(px(4.));
        for tile in tiles {
            row = row.child(tile);
        }
        grid = grid.child(row);
    } else {
        let mut iter = tiles.into_iter();
        let top = h_flex()
            .gap(px(4.))
            .when_some(iter.next(), |d, t| d.child(t))
            .when_some(iter.next(), |d, t| d.child(t));
        let bottom = h_flex()
            .gap(px(4.))
            .when_some(iter.next(), |d, t| d.child(t))
            .when_some(iter.next(), |d, t| d.child(t));
        grid = grid.child(top).child(bottom);
    }

    div()
        .relative()
        .flex_shrink_0()
        .w_full()
        .p(px(4.))
        .rounded(radius::MEDIUM)
        .bg(p.tile_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(grid)
        .when(extra > 0, |d| {
            d.child(
                div()
                    .absolute()
                    .bottom(px(10.))
                    .right(px(10.))
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(10.))
                    .bg(hsla(0., 0., 0., 0.72))
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(hsla(0., 0., 1., 0.96))
                    .child(format!("+{}", format_count(extra))),
            )
        })
        .into_any_element()
}

fn render_multi_inspector(
    shell: &mut SeiriShell,
    count: usize,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let pairs = shell.selected_items_with_paths();
    let mut ids: Vec<i64> = pairs.iter().map(|(id, _)| *id).collect();
    ids.sort_unstable();
    let selected_set = &shell.current_tab().selected_ids;
    let selected_items: Vec<MediaItem> = shell
        .visible_items
        .iter()
        .filter(|it| selected_set.contains(&it.id))
        .cloned()
        .collect();
    let total_bytes: i64 = selected_items.iter().map(|it| it.byte_size.max(0)).sum();
    let mut selected_ratings = selected_items.iter().map(|it| it.rating.as_deref());
    let common_rating = selected_ratings
        .next()
        .filter(|&first| selected_ratings.all(|r| r == first));
    let common_tags: Vec<TagLink> = shell
        .preview_common_tags
        .as_ref()
        .map(|(_, tags)| tags.clone())
        .unwrap_or_default();

    let collage = render_multi_collage(shell, &selected_items, count, p, cx);
    let summary = format!(
        "{} items • {}",
        format_count(count),
        format_bytes(total_bytes)
    );

    let stack = v_flex()
        .id("preview-multi-scroll")
        .flex_1()
        .min_h_0()
        .p(px(12.))
        .gap(px(10.))
        .overflow_y_scroll()
        .track_scroll(&shell.preview_scroll)
        .child(collage)
        .child(
            div()
                .px(px(2.))
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(p.text_secondary)
                .child(summary),
        )
        .when(
            shell.settings.gallery.when_inspector_open != InspectorActionBarMode::HideInspectorBar,
            |d| d.when_some(render_quick_action_row(shell, p, cx), |d, qa| d.child(qa)),
        )
        .child(render_tags_section(
            shell,
            ids,
            common_rating,
            &common_tags,
            p,
            cx,
        ));

    div()
        .relative()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(stack)
        .child(Scrollbar::vertical(
            "preview-bar",
            &shell.preview_scroll,
            ScrollbarMode::Hover,
        ))
        .into_any_element()
}

/// Diff computed from an [`InspectorTagDraft`] relative to its initial snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TagDraftDiff {
    pub added: Vec<(String, TagCategory)>,
    pub removed: Vec<String>,
    pub rating_change: Option<Option<String>>,
}

impl TagDraftDiff {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.rating_change.is_none()
    }
}

/// Staged tag & rating edits for Inspector Edit Mode (`Save` commits, `Reset` reverts).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct InspectorTagDraft {
    pub target_ids: Vec<i64>,
    pub original_tags: Vec<TagLink>,
    pub tags: Vec<TagLink>,
    pub original_rating: Option<Option<String>>,
    pub rating: Option<Option<String>>,
    pub rating_touched: bool,
}

impl InspectorTagDraft {
    #[must_use]
    pub fn new(
        mut target_ids: Vec<i64>,
        current_rating: Option<Option<&str>>,
        tags: &[TagLink],
    ) -> Self {
        target_ids.sort_unstable();
        target_ids.dedup();
        let orig_rating = current_rating.map(|opt| opt.map(str::to_string));
        Self {
            target_ids,
            original_tags: tags.to_vec(),
            tags: tags.to_vec(),
            original_rating: orig_rating.clone(),
            rating: orig_rating,
            rating_touched: false,
        }
    }

    #[must_use]
    pub fn is_dirty(&self) -> bool {
        !self.diff().is_empty()
    }

    #[must_use]
    pub fn diff(&self) -> TagDraftDiff {
        let orig_names: std::collections::BTreeSet<String> = self
            .original_tags
            .iter()
            .map(|t| seiri_core::normalize_tag_name(&t.name))
            .collect();
        let cur_names: std::collections::BTreeSet<String> = self
            .tags
            .iter()
            .map(|t| seiri_core::normalize_tag_name(&t.name))
            .collect();

        let added = self
            .tags
            .iter()
            .filter(|t| !orig_names.contains(&seiri_core::normalize_tag_name(&t.name)))
            .map(|t| (t.name.clone(), t.category))
            .collect();
        let removed = self
            .original_tags
            .iter()
            .filter(|t| !cur_names.contains(&seiri_core::normalize_tag_name(&t.name)))
            .map(|t| t.name.clone())
            .collect();
        let rating_change = if self.rating_touched && self.rating != self.original_rating {
            self.rating.clone()
        } else {
            None
        };
        TagDraftDiff {
            added,
            removed,
            rating_change,
        }
    }

    pub fn add_tag(&mut self, name: &str, category: TagCategory) -> bool {
        let canonical = seiri_core::normalize_tag_name(name);
        if canonical.is_empty()
            || self
                .tags
                .iter()
                .any(|t| seiri_core::normalize_tag_name(&t.name) == canonical)
        {
            return false;
        }
        self.tags.push(TagLink {
            name: canonical,
            category,
            source: TagSource::Manual,
            model_id: None,
            confidence: None,
        });
        true
    }

    pub fn remove_tag(&mut self, name: &str) {
        let canonical = seiri_core::normalize_tag_name(name);
        self.tags
            .retain(|t| seiri_core::normalize_tag_name(&t.name) != canonical);
    }

    pub fn set_rating(&mut self, rating: Option<String>) {
        self.rating = Some(rating);
        self.rating_touched = true;
    }

    pub fn reset(&mut self) {
        self.tags = self.original_tags.clone();
        self.rating = self.original_rating.clone();
        self.rating_touched = false;
    }
}

/// Sort tag chips inside a category section according to `order`.
pub(crate) fn sort_tag_group(group: &mut [&TagLink], order: TagSortOrder) {
    match order {
        TagSortOrder::Alpha => {
            group.sort_by(|a, b| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
                    .then_with(|| a.name.cmp(&b.name))
            });
        }
        TagSortOrder::Confidence => {
            group.sort_by(|a, b| match (a.confidence, b.confidence) {
                (Some(ca), Some(cb)) => cb.total_cmp(&ca).then_with(|| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                }),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a
                    .name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase()),
            });
        }
    }
}

/// Default demo tags for the **Settings → Sidebar** live preview.
#[must_use]
pub(crate) fn default_settings_preview_tags() -> Vec<TagLink> {
    let mk = |name: &str, category: TagCategory, confidence: Option<f32>| TagLink {
        name: name.to_string(),
        category,
        source: if confidence.is_some() {
            TagSource::Model
        } else {
            TagSource::Manual
        },
        model_id: confidence.map(|_| "pixai-tagger-v1.0".to_string()),
        confidence,
    };
    vec![
        mk("original", TagCategory::Franchise, Some(0.58)),
        mk("Ako", TagCategory::Artist, None),
        mk("1other", TagCategory::General, Some(0.71)),
        mk("grey background", TagCategory::General, Some(0.92)),
        mk("looking up", TagCategory::General, Some(0.64)),
        mk("silhouette", TagCategory::General, Some(0.49)),
        mk("solo", TagCategory::General, Some(0.97)),
        mk("standing", TagCategory::General, Some(0.83)),
        mk("highres", TagCategory::Meta, Some(0.54)),
    ]
}

fn rating_display_label(current: Option<Option<&str>>) -> &'static str {
    match current {
        Some(Some(raw)) => match Rating::parse(raw) {
            Some(Rating::General) => "General",
            Some(Rating::Sensitive) => "Sensitive",
            Some(Rating::Questionable) => "Questionable",
            Some(Rating::Explicit) => "Explicit",
            None => "None",
        },
        Some(None) => "None",
        None => "Mixed",
    }
}

fn render_rating_bar_inner(
    target_ids: Vec<i64>,
    current: Option<Option<&str>>,
    readonly_only_active: bool,
    stage_in_draft: bool,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let mut row = h_flex()
        .flex_shrink_0()
        .gap(px(4.))
        .items_center()
        .flex_wrap()
        .child(
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(p.text_secondary)
                .pr(px(4.))
                .child("Rating"),
        );

    if readonly_only_active {
        let label = rating_display_label(current);
        return row
            .child(
                div()
                    .h(px(24.))
                    .px(px(8.))
                    .rounded(radius::SMALL)
                    .border(BORDER)
                    .border_color(p.selection_border)
                    .bg(p.selection)
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(p.accent)
                    .flex()
                    .items_center()
                    .child(label),
            )
            .into_any_element();
    }

    let options: &[(
        Option<&'static str>,
        &'static str,
        &'static str,
        &'static str,
    )] = &[
        (Some(Rating::General.as_str()), "G", "General", "General"),
        (
            Some(Rating::Sensitive.as_str()),
            "S",
            "Sensitive",
            "Sensitive",
        ),
        (
            Some(Rating::Questionable.as_str()),
            "Q",
            "Questionable",
            "Questionable",
        ),
        (Some(Rating::Explicit.as_str()), "E", "Explicit", "Explicit"),
        (None, "None", "None", "Clear rating (None)"),
    ];
    for (ix, &(val, short_label, full_label, tip)) in options.iter().enumerate() {
        let active = current == Some(val);
        let display_label = if active { full_label } else { short_label };
        let ids = target_ids.clone();
        row = row.child(
            div()
                .id(("pv-rate", ix))
                .role(Role::Button)
                .aria_label(tip)
                .h(px(24.))
                .px(px(8.))
                .rounded(radius::SMALL)
                .border(BORDER)
                .border_color(if active { p.selection_border } else { p.border })
                .bg(if active { p.selection } else { p.tile_bg })
                .text_xs()
                .when(active, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                .text_color(if active { p.accent } else { p.text })
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(|s| s.bg(p.hover))
                .tooltip(move |_, cx| seiri_ui::tooltip::label(tip, cx))
                .child(display_label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if stage_in_draft {
                        if let Some(draft) = this.preview_tag_draft.as_mut() {
                            draft.set_rating(val.map(str::to_string));
                            cx.notify();
                        }
                    } else {
                        this.apply_rating_edit(ids.clone(), val.map(str::to_string), cx);
                    }
                })),
        );
    }
    row.into_any_element()
}

fn render_tag_input_editor(
    shell: &SeiriShell,
    target_ids: Vec<i64>,
    multi: bool,
    draft_mode: bool,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let cat_cycle = [
        TagCategory::General,
        TagCategory::Character,
        TagCategory::Franchise,
        TagCategory::Artist,
        TagCategory::Meta,
        TagCategory::Rating,
    ];
    let active_cat = shell.preview_tag_category;
    let next_cat = cat_cycle
        .iter()
        .position(|&c| c == active_cat)
        .map_or(TagCategory::General, |ix| {
            cat_cycle[(ix + 1) % cat_cycle.len()]
        });

    let add_ids = target_ids.clone();
    let rm_ids = target_ids.clone();
    let mut input_row = h_flex()
        .gap(px(4.))
        .items_center()
        .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
            if ev.keystroke.key == "escape" {
                this.preview_add_tag_open = false;
                this.preview_tag_suggestions.clear();
                cx.notify();
            }
        }))
        .child(
            h_flex()
                .id("pv-tag-cat-btn")
                .h(px(28.))
                .px(px(7.))
                .items_center()
                .rounded(radius::SMALL)
                .border(BORDER)
                .border_color(p.border)
                .bg(p.hover)
                .cursor_pointer()
                .text_xs()
                .text_color(p.text)
                .tooltip(|_, cx| seiri_ui::tooltip::label("Switch tag category", cx))
                .child(match active_cat {
                    TagCategory::General => "gen",
                    TagCategory::Artist => "art",
                    TagCategory::Franchise => "fran",
                    TagCategory::Character => "char",
                    TagCategory::Meta => "meta",
                    TagCategory::Rating => "rate",
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.preview_tag_category = next_cat;
                    cx.notify();
                })),
        )
        .child(
            div().flex_1().min_w_0().child(
                Input::new(&shell.preview_tag_input, noop_ctx_menu)
                    .filled(px(28.), p.hover)
                    .clear_button("Clear tag"),
            ),
        )
        .child(
            div()
                .id("pv-tag-add-btn")
                .h(px(28.))
                .px(px(8.))
                .rounded(radius::SMALL)
                .bg(p.accent)
                .text_xs()
                .text_color(p.accent_text)
                .flex()
                .items_center()
                .cursor_pointer()
                .child("Add")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.submit_manual_tag_input(add_ids.clone(), window, cx);
                })),
        );

    if multi && !draft_mode {
        input_row = input_row.child(
            div()
                .id("pv-tag-rm-batch-btn")
                .h(px(28.))
                .px(px(7.))
                .rounded(radius::SMALL)
                .border(BORDER)
                .border_color(p.border)
                .text_xs()
                .text_color(p.danger)
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(|s| s.bg(p.hover))
                .child("Remove")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.remove_manual_tag_from_input(rm_ids.clone(), window, cx);
                })),
        );
    }

    input_row = input_row.child(
        div()
            .id("pv-tag-collapse-btn")
            .role(Role::Button)
            .aria_label("Close add tag input")
            .size(px(24.))
            .rounded(radius::SMALL)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(p.hover))
            .tooltip(|_, cx| seiri_ui::tooltip::label("Close (Esc)", cx))
            .child(
                Icon::new(IconName::X)
                    .size(icon::XS)
                    .text_color(p.text_tertiary),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.preview_add_tag_open = false;
                this.preview_tag_suggestions.clear();
                cx.notify();
            })),
    );

    let mut wrap = v_flex().gap(px(6.)).child(input_row);
    if !shell.preview_tag_suggestions.is_empty() {
        let mut sug_wrap = h_flex().gap(px(4.)).flex_wrap();
        for (ix, sug) in shell.preview_tag_suggestions.iter().enumerate() {
            let sug_name = sug.name.clone();
            let sug_cat = sug.category;
            let ids = target_ids.clone();
            let (tint_bg, tint_border, tint_fg) = chip_tint(sug_cat, &shell.settings.gallery, p);
            sug_wrap = sug_wrap.child(
                h_flex()
                    .id(("pv-tag-sug", ix))
                    .h(px(22.))
                    .px(px(8.))
                    .items_center()
                    .rounded(px(11.))
                    .bg(tint_bg)
                    .border(BORDER)
                    .border_color(tint_border)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.selection).border_color(p.selection_border))
                    .child(div().text_xs().text_color(tint_fg).child(sug.name.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.add_manual_tag_direct(ids.clone(), &sug_name, sug_cat, window, cx);
                    })),
            );
        }
        wrap = wrap.child(sug_wrap);
    }
    wrap.into_any_element()
}

pub(crate) fn render_tags_section(
    shell: &SeiriShell,
    mut target_ids: Vec<i64>,
    current_rating: Option<Option<&str>>,
    tags: &[TagLink],
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    target_ids.sort_unstable();
    target_ids.dedup();
    let multi = target_ids.len() > 1;
    let edit_mode_enabled = shell.settings.gallery.inspector_edit_mode;
    let active_draft = if edit_mode_enabled {
        shell
            .preview_tag_draft
            .as_ref()
            .filter(|d| d.target_ids == target_ids)
    } else {
        None
    };
    let is_editing = active_draft.is_some();
    let is_dirty = active_draft.is_some_and(InspectorTagDraft::is_dirty);
    let read_only = edit_mode_enabled && !is_editing;

    let display_tags: &[TagLink] = active_draft.map_or(tags, |d| d.tags.as_slice());
    let display_rating: Option<Option<&str>> =
        active_draft.map_or(current_rating, |d| d.rating.as_ref().map(|r| r.as_deref()));

    let header_actions: AnyElement = if !edit_mode_enabled {
        if shell.preview_add_tag_open {
            div().into_any_element()
        } else {
            h_flex()
                .id("pv-expand-add-tag")
                .role(Role::Button)
                .h(px(24.))
                .px(px(8.))
                .gap(px(4.))
                .items_center()
                .rounded(radius::SMALL)
                .border(BORDER)
                .border_color(p.border)
                .bg(p.hover.opacity(0.65))
                .text_xs()
                .text_color(p.text)
                .cursor_pointer()
                .hover(|s| s.bg(p.hover))
                .child(
                    Icon::new(IconName::Plus)
                        .size(icon::XS)
                        .text_color(p.accent),
                )
                .child("Add tag")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.preview_add_tag_open = true;
                    this.preview_tag_input
                        .update(cx, |s, cx| s.focus(window, cx));
                    cx.notify();
                }))
                .into_any_element()
        }
    } else if !is_editing {
        let edit_ids = target_ids.clone();
        let edit_rating = current_rating.map(|opt| opt.map(str::to_string));
        let edit_tags = tags.to_vec();
        h_flex()
            .id("pv-enter-edit-mode")
            .role(Role::Button)
            .h(px(24.))
            .px(px(8.))
            .gap(px(4.))
            .items_center()
            .rounded(radius::SMALL)
            .border(BORDER)
            .border_color(p.border)
            .bg(p.hover.opacity(0.65))
            .text_xs()
            .text_color(p.text)
            .cursor_pointer()
            .hover(|s| s.bg(p.hover))
            .child(
                Icon::new(IconName::Pencil)
                    .size(icon::XS)
                    .text_color(p.accent),
            )
            .child("Edit")
            .on_click(cx.listener(move |this, _, _, cx| {
                let rating_ref = edit_rating.as_ref().map(|r| r.as_deref());
                this.begin_inspector_tag_edit(edit_ids.clone(), rating_ref, &edit_tags, cx);
            }))
            .into_any_element()
    } else if !is_dirty {
        h_flex()
            .gap(px(8.))
            .items_center()
            .child(
                div()
                    .text_xs()
                    .text_color(p.text_tertiary)
                    .child("no changes"),
            )
            .child(
                h_flex()
                    .id("pv-edit-cancel")
                    .role(Role::Button)
                    .h(px(24.))
                    .px(px(8.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .border(BORDER)
                    .border_color(p.border)
                    .bg(p.hover.opacity(0.65))
                    .text_xs()
                    .text_color(p.text)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover))
                    .child("Cancel")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_inspector_tag_edit(cx);
                    })),
            )
            .into_any_element()
    } else {
        h_flex()
            .gap(px(6.))
            .items_center()
            .child(
                h_flex()
                    .id("pv-edit-reset")
                    .role(Role::Button)
                    .h(px(24.))
                    .px(px(8.))
                    .gap(px(4.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .border(BORDER)
                    .border_color(p.border)
                    .bg(p.hover.opacity(0.65))
                    .text_xs()
                    .text_color(p.text)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover))
                    .child(
                        Icon::new(IconName::RotateCcw)
                            .size(icon::XS)
                            .text_color(p.text_secondary),
                    )
                    .child("Reset")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reset_inspector_tag_edit(cx);
                    })),
            )
            .child(
                h_flex()
                    .id("pv-edit-save")
                    .role(Role::Button)
                    .h(px(24.))
                    .px(px(9.))
                    .gap(px(4.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .bg(p.accent)
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(p.accent_text)
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.92))
                    .child(
                        Icon::new(IconName::Save)
                            .size(icon::XS)
                            .text_color(p.accent_text),
                    )
                    .child("Save")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.save_inspector_tag_edits(cx);
                    })),
            )
            .into_any_element()
    };

    let mut box_div = v_flex()
        .flex_shrink_0()
        .gap(px(8.))
        .p(px(10.))
        .rounded(radius::MEDIUM)
        .bg(p.tile_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child(if multi {
                            format!("Common tags ({})", display_tags.len())
                        } else {
                            format!("Tags ({})", display_tags.len())
                        }),
                )
                .child(
                    h_flex()
                        .gap(px(5.))
                        .items_center()
                        .child({
                            let cur_sort = shell.settings.gallery.inspector_tag_sort;
                            let next_sort = match cur_sort {
                                TagSortOrder::Alpha => TagSortOrder::Confidence,
                                TagSortOrder::Confidence => TagSortOrder::Alpha,
                            };
                            h_flex()
                                .id("pv-toggle-tag-sort")
                                .role(Role::Button)
                                .aria_label("Toggle tag sort order")
                                .h(px(24.))
                                .px(px(7.))
                                .items_center()
                                .rounded(radius::SMALL)
                                .border(BORDER)
                                .border_color(p.border)
                                .bg(p.hover.opacity(0.65))
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(p.text_secondary)
                                .cursor_pointer()
                                .hover(|s| s.bg(p.hover).text_color(p.text))
                                .tooltip(move |_, cx| {
                                    seiri_ui::tooltip::label(
                                        match cur_sort {
                                            TagSortOrder::Alpha => {
                                                "Sorted A–Z (click for Confidence)"
                                            }
                                            TagSortOrder::Confidence => {
                                                "Sorted by Confidence (click for A–Z)"
                                            }
                                        },
                                        cx,
                                    )
                                })
                                .child(cur_sort.short_label())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.settings.gallery.inspector_tag_sort = next_sort;
                                    this.persist_settings();
                                    cx.notify();
                                }))
                        })
                        .when(!multi, |d| {
                            let pct_on = shell.preview_show_confidence_pct;
                            d.child(
                                h_flex()
                                    .id("pv-toggle-conf-pct")
                                    .role(Role::Button)
                                    .aria_label("Toggle confidence percentages")
                                    .h(px(24.))
                                    .px(px(7.))
                                    .items_center()
                                    .rounded(radius::SMALL)
                                    .border(BORDER)
                                    .border_color(if pct_on { p.accent } else { p.border })
                                    .bg(if pct_on {
                                        p.selection
                                    } else {
                                        p.hover.opacity(0.65)
                                    })
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(if pct_on { p.accent } else { p.text_secondary })
                                    .cursor_pointer()
                                    .hover(|s| s.bg(if pct_on { p.selection } else { p.hover }))
                                    .tooltip(move |_, cx| {
                                        seiri_ui::tooltip::label(
                                            if pct_on {
                                                "Hide confidence percentages"
                                            } else {
                                                "Show confidence percentages"
                                            },
                                            cx,
                                        )
                                    })
                                    .child("%")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.preview_show_confidence_pct =
                                            !this.preview_show_confidence_pct;
                                        cx.notify();
                                    })),
                            )
                        })
                        .child(header_actions),
                ),
        );

    if !edit_mode_enabled && shell.preview_add_tag_open {
        box_div = box_div.child(render_tag_input_editor(
            shell,
            target_ids.clone(),
            multi,
            false,
            p,
            cx,
        ));
    }

    box_div = box_div.child(div().h(px(1.)).bg(p.divider));

    if edit_mode_enabled && is_editing {
        if shell.preview_add_tag_open {
            box_div = box_div.child(render_tag_input_editor(
                shell,
                target_ids.clone(),
                multi,
                true,
                p,
                cx,
            ));
        } else {
            box_div = box_div.child(
                h_flex()
                    .id("pv-dashed-add-tag")
                    .role(Role::Button)
                    .w_full()
                    .h(px(28.))
                    .gap(px(5.))
                    .items_center()
                    .justify_center()
                    .rounded(radius::SMALL)
                    .border(BORDER)
                    .border_dashed()
                    .border_color(p.border)
                    .bg(gpui::transparent_black())
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(p.text_secondary)
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(p.hover)
                            .border_color(p.accent.opacity(0.7))
                            .text_color(p.text)
                    })
                    .child(
                        Icon::new(IconName::Plus)
                            .size(icon::XS)
                            .text_color(p.accent),
                    )
                    .child("Tag")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.preview_add_tag_open = true;
                        this.preview_tag_input
                            .update(cx, |s, cx| s.focus(window, cx));
                        cx.notify();
                    })),
            );
        }
    }

    box_div = box_div
        .child(render_rating_bar_inner(
            target_ids.clone(),
            display_rating,
            read_only,
            is_editing,
            p,
            cx,
        ))
        .child(div().h(px(1.)).bg(p.divider));

    let single_id = (!multi).then(|| target_ids.first().copied()).flatten();

    if display_tags.is_empty() {
        box_div = box_div.child(div().text_xs().text_color(p.text_tertiary).child(if multi {
            "No common tags shared by all selected items."
        } else {
            "No tags yet."
        }));
    }

    for &cat in &shell.settings.gallery.inspector_tag_category_order {
        if cat == TagCategory::Rating {
            continue;
        }
        let label = cat.label();
        let mut group: Vec<&TagLink> = display_tags.iter().filter(|t| t.category == cat).collect();
        if group.is_empty() {
            continue;
        }
        sort_tag_group(&mut group, shell.settings.gallery.inspector_tag_sort);
        let show_bars = !multi && shell.settings.gallery.inspector_show_confidence_bars;
        let bar_style = shell.settings.gallery.inspector_confidence_bar_style;
        let show_pct_btn = !multi && shell.preview_show_confidence_pct;
        let mut chips = h_flex().gap(px(5.)).flex_wrap();
        for (ix, tag) in group.into_iter().enumerate() {
            let (tint_bg, tint_border, tint_fg) =
                chip_tint(tag.category, &shell.settings.gallery, p);
            let base_color = configured_category_color(tag.category, &shell.settings.gallery, p);
            let conf = if !multi {
                tag.confidence.map(|c| c.clamp(0.0, 1.0))
            } else {
                None
            };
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
            let tooltip_text = match conf_pct_label.as_deref() {
                Some(pct) => format!("Filter by this tag • {pct}"),
                None => "Filter by this tag".to_string(),
            };
            let search_name = tag.name.clone();
            let search_cat = tag.category;
            let remove_name = tag.name.clone();
            let remove_ids = target_ids.clone();

            chips = chips.child(
                h_flex()
                    .id(("pv-chip", (cat as usize) * 10_000 + ix))
                    .relative()
                    .overflow_hidden()
                    .h(px(24.))
                    .pl(px(9.))
                    .pr(if read_only { px(9.) } else { px(4.) })
                    .gap(px(4.))
                    .items_center()
                    .rounded(px(12.))
                    .bg(if show_fill {
                        base_color.opacity(if p.dark { 0.08 } else { 0.07 })
                    } else {
                        tint_bg
                    })
                    .border(BORDER)
                    .border_color(tint_border)
                    .when(show_fill, |d| {
                        let frac = conf.unwrap_or(0.0);
                        d.child(
                            div().absolute().inset(px(1.)).rounded(px(11.)).child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(frac))
                                    .rounded(px(11.))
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
                                .left(px(9.))
                                .right(px(9.))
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
                    .child(
                        div()
                            .id(("pv-chip-search", (cat as usize) * 10_000 + ix))
                            .relative()
                            .text_xs()
                            .text_color(tint_fg)
                            .cursor_pointer()
                            .hover(|s| s.text_color(p.accent))
                            .tooltip(move |_, cx| seiri_ui::tooltip::text(tooltip_text.clone(), cx))
                            .child(tag.name.clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.commit_tag_chip(
                                    SearchTagChip {
                                        name: search_name.clone(),
                                        category: Some(search_cat),
                                        polarity: SearchChipPolarity::Include,
                                    },
                                    true,
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .when(show_pct_text, |d| {
                        d.child(
                            div()
                                .relative()
                                .text_size(px(10.))
                                .text_color(p.text_secondary)
                                .child(conf_pct_label.clone().unwrap_or_default()),
                        )
                    })
                    .when(!read_only, |d| {
                        d.child(
                            div()
                                .id(("pv-chip-del", (cat as usize) * 10_000 + ix))
                                .relative()
                                .role(Role::Button)
                                .aria_label("Remove tag")
                                .size(px(16.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.bg(p.pressed))
                                .tooltip(|_, cx| seiri_ui::tooltip::label("Remove tag", cx))
                                .child(
                                    Icon::new(IconName::X)
                                        .size(px(10.))
                                        .text_color(p.text_secondary),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if is_editing {
                                        if let Some(draft) = this.preview_tag_draft.as_mut() {
                                            draft.remove_tag(&remove_name);
                                            cx.notify();
                                        }
                                    } else if let Some(mid) = single_id {
                                        this.remove_single_tag(mid, remove_name.clone(), None, cx);
                                    } else {
                                        this.batch_remove_common_tag(
                                            remove_ids.clone(),
                                            remove_name.clone(),
                                            cx,
                                        );
                                    }
                                })),
                        )
                    }),
            );
        }
        box_div = box_div.child(
            v_flex()
                .gap(px(4.))
                .child(div().text_xs().text_color(p.text_tertiary).child(label))
                .child(chips),
        );
    }

    box_div.into_any_element()
}

pub(crate) fn render_video_controls(
    snap: &video_host::VideoSnapshot,
    media_path: Option<&std::path::Path>,
    owner: isize,
    bounds: video_host::VideoSlotBounds,
    window: &Window,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let active_matches = media_path.is_some_and(|m| snap.active_path.as_deref() == Some(m));
    let playing = active_matches && snap.playing;
    let snap_converting = snap.converting;
    let snap_error_free = snap.error.is_none();
    let pos = if active_matches { snap.position } else { 0.0 };
    let dur = if active_matches { snap.duration } else { 0.0 };
    let frac = if dur > 0.01 {
        (pos / dur).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let path_owned = media_path.map(std::path::Path::to_path_buf);
    let rect_opt = video_host::clipped_screen_rects(bounds, window);

    let bar_bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
    let bar_bounds_paint = bar_bounds.clone();

    v_flex()
        .gap(px(6.))
        .p(px(8.))
        .rounded(radius::SMALL)
        .bg(p.tile_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            div()
                .id("video-scrub-bar")
                .relative()
                .w_full()
                .h(px(14.))
                .flex()
                .items_center()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        let b = bar_bounds.get();
                        if f32::from(b.size.width) > 1.0 {
                            let t = ((f32::from(ev.position.x - b.left()))
                                / f32::from(b.size.width))
                            .clamp(0.0, 1.0);
                            video_host::seek(f64::from(t));
                            this.ensure_video_poll(cx);
                        }
                    }),
                )
                .child(
                    div().w_full().h(px(4.)).rounded_full().bg(p.hover).child(
                        div()
                            .h_full()
                            .w(gpui::relative(frac))
                            .rounded_full()
                            .bg(p.accent),
                    ),
                )
                .child(
                    canvas(move |b, _, _| bar_bounds_paint.set(b), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                ),
        )
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .gap(px(4.))
                .items_center()
                .child(video_icon_btn(
                    "vid-play-pause",
                    if playing {
                        IconName::Pause
                    } else {
                        IconName::Play
                    },
                    if playing { "Pause" } else { "Play" },
                    false,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        let converting_this = active_matches && snap_converting;
                        if converting_this {
                            this.ensure_video_poll(cx);
                            return;
                        }
                        if active_matches && snap_error_free {
                            video_host::toggle();
                        } else if let (Some(path), Some((rect, clip))) =
                            (path_owned.as_ref(), rect_opt)
                            && owner != 0
                        {
                            video_host::play_or_attach(owner, path, rect, clip);
                        }
                        this.ensure_video_poll(cx);
                        cx.notify();
                    }),
                ))
                .child(
                    div()
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .text_size(px(11.))
                        .text_color(p.text_secondary)
                        .child(format!(
                            "{} / {}",
                            format_duration((pos * 1000.0) as i64),
                            format_duration((dur * 1000.0) as i64)
                        )),
                )
                .child(video_icon_btn(
                    "vid-mute",
                    if snap.muted {
                        IconName::VolumeX
                    } else {
                        IconName::Volume2
                    },
                    if snap.muted { "Unmute" } else { "Mute" },
                    false,
                    p,
                    cx.listener(|_, _, _, cx| {
                        let s = video_host::snapshot();
                        video_host::set_sound(s.volume, !s.muted);
                        cx.notify();
                    }),
                ))
                .child(video_icon_btn(
                    "vid-loop",
                    IconName::Repeat,
                    if snap.loop_enabled {
                        "Loop on"
                    } else {
                        "Loop off"
                    },
                    snap.loop_enabled,
                    p,
                    cx.listener(|_, _, _, cx| {
                        let s = video_host::snapshot();
                        video_host::set_loop(!s.loop_enabled);
                        cx.notify();
                    }),
                )),
        )
        .when(active_matches && snap.converting, |d| {
            d.child(
                div()
                    .text_xs()
                    .text_color(p.text_secondary)
                    .child("Converting for playback…"),
            )
        })
        .when_some(
            snap.error.as_ref().filter(|_| !snap.converting),
            |d, err| d.child(div().text_xs().text_color(p.danger).child(err.clone())),
        )
        .into_any_element()
}

fn video_icon_btn(
    id: &'static str,
    icon_name: IconName,
    label: &'static str,
    active: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let tip: gpui::SharedString = label.into();
    let hover = p.pressed;
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(tip.clone())
        .size(px(24.))
        .flex_shrink_0()
        .justify_center()
        .items_center()
        .rounded(radius::SMALL)
        .border(BORDER)
        .border_color(if active { p.selection_border } else { p.border })
        .bg(if active { p.selection } else { p.hover })
        .cursor_pointer()
        .hover(move |s| s.bg(if active { p.selection } else { hover }))
        .tooltip(move |_, cx| seiri_ui::tooltip::text(tip.clone(), cx))
        .child(Icon::new(icon_name).size(icon::SM).text_color(if active {
            p.accent
        } else {
            p.text
        }))
        .on_click(on_click)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_tag(name: &str, category: TagCategory, source: TagSource) -> TagLink {
        TagLink {
            name: name.to_string(),
            category,
            source,
            model_id: None,
            confidence: None,
        }
    }

    #[test]
    fn inspector_tag_draft_tracks_add_remove_rating_dirty_and_reset() {
        let orig = vec![
            mk_tag("solo", TagCategory::General, TagSource::Model),
            mk_tag("original", TagCategory::Franchise, TagSource::Sidecar),
        ];
        let mut draft = InspectorTagDraft::new(vec![2, 1, 2], Some(Some("general")), &orig);
        assert_eq!(draft.target_ids, vec![1, 2]);
        assert!(!draft.is_dirty());

        // Duplicate normalization prevents double entry.
        assert!(!draft.add_tag("  SOLO ", TagCategory::General));
        assert!(!draft.is_dirty());

        assert!(draft.add_tag("Grey_Background", TagCategory::General));
        assert!(draft.is_dirty());
        draft.remove_tag("solo");
        draft.set_rating(Some("sensitive".to_string()));

        let diff = draft.diff();
        assert_eq!(
            diff.added,
            vec![("grey background".to_string(), TagCategory::General)]
        );
        assert_eq!(diff.removed, vec!["solo".to_string()]);
        assert_eq!(diff.rating_change, Some(Some("sensitive".to_string())));

        draft.reset();
        assert!(!draft.is_dirty());
        assert_eq!(draft.tags.len(), 2);
        assert_eq!(draft.rating, Some(Some("general".to_string())));
    }

    #[test]
    fn default_settings_preview_tags_match_expected_demo_set() {
        let tags = default_settings_preview_tags();
        let names: Vec<(&str, TagCategory)> =
            tags.iter().map(|t| (t.name.as_str(), t.category)).collect();
        assert_eq!(
            names,
            vec![
                ("original", TagCategory::Franchise),
                ("Ako", TagCategory::Artist),
                ("1other", TagCategory::General),
                ("grey background", TagCategory::General),
                ("looking up", TagCategory::General),
                ("silhouette", TagCategory::General),
                ("solo", TagCategory::General),
                ("standing", TagCategory::General),
                ("highres", TagCategory::Meta),
            ]
        );
    }

    #[test]
    fn sort_tag_group_orders_alpha_and_confidence() {
        let mk = |name: &str, conf: Option<f32>| TagLink {
            name: name.to_string(),
            category: TagCategory::General,
            source: if conf.is_some() {
                TagSource::Model
            } else {
                TagSource::Manual
            },
            model_id: None,
            confidence: conf,
        };
        let all = [
            mk("zebra", Some(0.50)),
            mk("alpha", Some(0.95)),
            mk("manual_b", None),
            mk("mid", Some(0.75)),
            mk("manual_a", None),
        ];
        let mut refs: Vec<&TagLink> = all.iter().collect();

        sort_tag_group(&mut refs, TagSortOrder::Alpha);
        let alpha_names: Vec<&str> = refs.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            alpha_names,
            vec!["alpha", "manual_a", "manual_b", "mid", "zebra"]
        );

        sort_tag_group(&mut refs, TagSortOrder::Confidence);
        let conf_names: Vec<&str> = refs.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            conf_names,
            vec!["alpha", "mid", "zebra", "manual_a", "manual_b"]
        );
    }
}
