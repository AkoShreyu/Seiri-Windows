//! Dockable, resizable right Preview Pane (`M5-T01`), inline manual Danbooru
//! tag & rating editor (`M5-T02`), and overlay-HWND video transport bar (`M5-T03`).

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ObjectFit, ParentElement,
    StatefulInteractiveElement, Styled, StyledImage as _, Window, canvas, div, hsla, img, px,
};
use seiri_core::{MediaItem, MediaKind, Rating, TagCategory, TagSource};
use seiri_db::TagLink;
use seiri_ui::input::Input;
use seiri_ui::scrollbar::{Scrollbar, ScrollbarMode};
use seiri_ui::tokens::{BORDER, icon, radius};
use seiri_ui::{FluentBuilder as _, Icon, IconName, Palette, h_flex, v_flex};

use crate::shell::{SeiriShell, category_color};
use crate::video_host;
use seiri_app::gallery_layout::format_duration;
use seiri_app::library::abs_path_for;
use seiri_app::state::format_bytes;

fn noop_ctx_menu(
    _: &gpui::Entity<seiri_ui::input::InputState>,
    _: gpui::Point<gpui::Pixels>,
    _: &mut Window,
    _: &mut gpui::App,
) {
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
        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .p(px(20.))
            .gap(px(8.))
            .child(
                Icon::new(IconName::PanelRight)
                    .size(px(28.))
                    .text_color(p.text_tertiary),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(p.text_secondary)
                    .child("Select a media item to inspect metadata"),
            )
            .into_any_element()
    };

    h_flex()
        .w(px(width))
        .flex_shrink_0()
        .h_full()
        .bg(p.sidebar_bg)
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
                                .role(gpui::Role::Button)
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
                                    cx.notify();
                                })),
                        ),
                )
                .child(body),
        )
        .into_any_element()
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
    let fav = item.is_favorite;

    let preview_visual: AnyElement = if item.kind == MediaKind::Video {
        let video_cell = shell.preview_video_bounds.clone();
        let owner = video_host::owner_hwnd(window).unwrap_or(0);
        let path_opt = abs.clone();
        let snap = video_host::snapshot();
        let snap_path = snap.active_path.clone();
        v_flex()
            .gap(px(6.))
            .child(
                div()
                    .id("preview-video-slot")
                    .relative()
                    .w_full()
                    .h(px(210.))
                    .rounded(radius::MEDIUM)
                    .overflow_hidden()
                    .bg(hsla(0., 0., 0., 0.85))
                    .border(BORDER)
                    .border_color(p.border)
                    .on_click(cx.listener(|this, _, _, cx| {
                        video_host::toggle();
                        this.ensure_video_poll(cx);
                    }))
                    .child(
                        canvas(
                            move |bounds, window, _| {
                                video_cell.set(bounds);
                                if owner != 0
                                    && let Some(rect) = video_host::screen_rect(bounds, window)
                                    && let Some(ref path) = path_opt
                                    && snap_path.as_ref() == Some(path)
                                {
                                    video_host::reposition(owner, rect);
                                }
                            },
                            |_, _, _, _| {},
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
            .h(px(220.))
            .rounded(radius::MEDIUM)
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
                    .size_full()
                    .object_fit(ObjectFit::Contain)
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

    let mut stack = v_flex()
        .id("preview-scroll")
        .flex_1()
        .min_h_0()
        .p(px(12.))
        .gap(px(10.))
        .overflow_y_scroll()
        .track_scroll(&shell.preview_scroll)
        .child(preview_visual)
        .child(
            div()
                .p(px(10.))
                .rounded(radius::MEDIUM)
                .bg(p.tile_bg)
                .border(BORDER)
                .border_color(p.border)
                .child(
                    v_flex()
                        .gap(px(5.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(item.file_name.clone()),
                        )
                        .child(div().text_xs().text_color(p.text_secondary).child(format!(
                            "{} · {} · {}",
                            item.ext.trim_start_matches('.').to_ascii_uppercase(),
                            match (item.width, item.height) {
                                (Some(w), Some(h)) => format!("{w}×{h}"),
                                _ => "—".to_string(),
                            },
                            format_bytes(item.byte_size),
                        )))
                        .when_some(item.taken_at.as_ref().or(Some(&item.mtime_utc)), |d, ts| {
                            d.child(
                                div()
                                    .text_xs()
                                    .text_color(p.text_tertiary)
                                    .child(format!("Date: {ts}")),
                            )
                        })
                        .when_some(item.color_bucket.as_ref(), |d, bucket| {
                            d.child(
                                div()
                                    .text_xs()
                                    .text_color(p.text_tertiary)
                                    .child(format!("Color: {bucket}")),
                            )
                        })
                        .when_some(abs.as_ref(), |d, path| {
                            d.child(
                                div()
                                    .text_xs()
                                    .text_color(p.text_tertiary)
                                    .child(path.display().to_string()),
                            )
                        }),
                ),
        )
        .child(
            h_flex()
                .gap(px(5.))
                .flex_wrap()
                .child(action_pill(
                    "pv-lightbox",
                    "Lightbox",
                    IconName::Maximize2,
                    p,
                    cx.listener(move |this, _, window, cx| {
                        this.open_lightbox_for(item_id, window, cx);
                    }),
                ))
                .when_some(abs.clone(), |d, path| {
                    let p1 = path.clone();
                    let p2 = path.clone();
                    d.child(action_pill(
                        "pv-open",
                        "Open",
                        IconName::ExternalLink,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            this.run_open_path(p1.clone(), cx);
                        }),
                    ))
                    .child(action_pill(
                        "pv-reveal",
                        "Reveal",
                        IconName::FolderOpen,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            this.run_reveal_path(p2.clone(), cx);
                        }),
                    ))
                    .child(action_pill(
                        "pv-copy",
                        "Copy",
                        IconName::Copy,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            this.run_copy_paths(vec![path.clone()], cx);
                        }),
                    ))
                })
                .child(action_pill(
                    "pv-fav",
                    if fav { "Unfavorite" } else { "Favorite" },
                    IconName::Heart,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        this.toggle_favorite(item_id, !fav, cx);
                    }),
                ))
                .child({
                    let sim_item = item.clone();
                    action_pill(
                        "pv-similar",
                        "Similar",
                        IconName::Sparkles,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            this.trigger_find_similar(&sim_item, cx);
                        }),
                    )
                }),
        )
        .child(render_rating_bar(
            vec![item_id],
            Some(item.rating.as_deref()),
            p,
            cx,
        ))
        .child(render_tags_section(
            shell,
            vec![item_id],
            abs.as_ref().map(|path| (item_id, path.clone())),
            &inspector.tags,
            p,
            cx,
        ));

    if !inspector.exif.is_empty() {
        let open = shell.preview_exif_open;
        let mut exif_box = v_flex()
            .p(px(10.))
            .gap(px(4.))
            .rounded(radius::MEDIUM)
            .bg(p.tile_bg)
            .border(BORDER)
            .border_color(p.border)
            .child(
                h_flex()
                    .id("pv-exif-toggle")
                    .justify_between()
                    .cursor_pointer()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(p.text_secondary)
                            .child(format!("EXIF Metadata ({})", inspector.exif.len())),
                    )
                    .child(
                        Icon::new(if open {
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
        if open {
            for (k, v) in &inspector.exif {
                exif_box = exif_box.child(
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
        stack = stack.child(exif_box);
    }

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

fn render_multi_inspector(
    shell: &SeiriShell,
    count: usize,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let pairs = shell.selected_items_with_paths();
    let ids: Vec<i64> = pairs.iter().map(|(id, _)| *id).collect();
    let selected_set = &shell.current_tab().selected_ids;
    let mut selected_ratings = shell
        .visible_items
        .iter()
        .filter(|it| selected_set.contains(&it.id))
        .map(|it| it.rating.as_deref());
    let common_rating = selected_ratings
        .next()
        .filter(|&first| selected_ratings.all(|r| r == first));
    let mut stack = v_flex()
        .id("preview-multi-scroll")
        .flex_1()
        .min_h_0()
        .p(px(12.))
        .gap(px(12.))
        .overflow_y_scroll()
        .track_scroll(&shell.preview_scroll)
        .child(
            div()
                .p(px(12.))
                .rounded(radius::MEDIUM)
                .bg(p.tile_bg)
                .border(BORDER)
                .border_color(p.border)
                .child(
                    v_flex()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(format!("{count} items selected")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .child("Manual tag & rating edits apply to every selected item."),
                        ),
                ),
        )
        .child(render_rating_bar(ids.clone(), common_rating, p, cx))
        .child(render_tags_section(shell, ids.clone(), None, &[], p, cx))
        .child(h_flex().gap(px(6.)).flex_wrap().child(action_pill(
            "multi-export-sidecar",
            "Sync .txt Sidecars",
            IconName::FileText,
            p,
            cx.listener(move |this, _, _, cx| {
                this.batch_export_sidecars(pairs.clone(), cx);
            }),
        )));

    if let Some(notice) = shell.status_notice.as_ref() {
        stack = stack.child(div().text_xs().text_color(p.accent).child(notice.clone()));
    }

    div()
        .relative()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(stack)
        .into_any_element()
}

pub(crate) fn render_rating_bar(
    target_ids: Vec<i64>,
    current: Option<Option<&str>>,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let options: &[(Option<&'static str>, &'static str)] = &[
        (None, "None"),
        (Some(Rating::General.as_str()), "G"),
        (Some(Rating::Sensitive.as_str()), "S"),
        (Some(Rating::Questionable.as_str()), "Q"),
        (Some(Rating::Explicit.as_str()), "E"),
    ];
    let mut row = h_flex().gap(px(4.)).items_center().flex_wrap().child(
        div()
            .text_xs()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(p.text_secondary)
            .pr(px(4.))
            .child("Rating"),
    );
    for (ix, &(val, label)) in options.iter().enumerate() {
        let active = current == Some(val);
        let ids = target_ids.clone();
        row = row.child(
            div()
                .id(("pv-rate", ix))
                .h(px(24.))
                .px(px(8.))
                .rounded(radius::SMALL)
                .border(BORDER)
                .border_color(if active { p.selection_border } else { p.border })
                .bg(if active { p.selection } else { p.tile_bg })
                .text_xs()
                .text_color(if active { p.accent } else { p.text })
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(|s| s.bg(p.hover))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.apply_rating_edit(ids.clone(), val.map(str::to_string), cx);
                })),
        );
    }
    row.into_any_element()
}

pub(crate) fn render_tags_section(
    shell: &SeiriShell,
    target_ids: Vec<i64>,
    single_sidecar: Option<(i64, std::path::PathBuf)>,
    tags: &[TagLink],
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let cat_cycle = [
        TagCategory::General,
        TagCategory::Character,
        TagCategory::Copyright,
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

    let mut box_div = v_flex()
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
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child(if target_ids.len() > 1 {
                            "Batch Manual Tags".to_string()
                        } else {
                            format!("Tags ({})", tags.len())
                        }),
                )
                .when_some(single_sidecar, |d, (id, path)| {
                    d.child(action_pill(
                        "pv-sync-sidecar",
                        "Sync .txt",
                        IconName::FileText,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            this.write_sidecar_file(id, path.clone(), cx);
                        }),
                    ))
                }),
        );

    // Inline manual tag input + category picker (`M5-T02`)
    let add_ids = target_ids.clone();
    let rm_ids = target_ids.clone();
    let multi = target_ids.len() > 1;
    let mut input_row = h_flex()
        .gap(px(5.))
        .items_center()
        .child(
            h_flex()
                .id("pv-tag-cat-btn")
                .h(px(28.))
                .px(px(7.))
                .gap(px(4.))
                .items_center()
                .rounded(radius::SMALL)
                .border(BORDER)
                .border_color(p.border)
                .bg(p.hover)
                .cursor_pointer()
                .text_xs()
                .text_color(p.text)
                .child(
                    div()
                        .size(px(7.))
                        .rounded_full()
                        .bg(category_color(active_cat, p)),
                )
                .child(match active_cat {
                    TagCategory::General => "gen",
                    TagCategory::Artist => "art",
                    TagCategory::Copyright => "copy",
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
                .px(px(9.))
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

    if multi {
        input_row = input_row.child(
            div()
                .id("pv-tag-rm-batch-btn")
                .h(px(28.))
                .px(px(8.))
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
    box_div = box_div.child(input_row);

    // Autocomplete suggestions for `+ Add tag…`
    if !shell.preview_tag_suggestions.is_empty() {
        let mut sug_wrap = h_flex().gap(px(4.)).flex_wrap();
        for (ix, sug) in shell.preview_tag_suggestions.iter().enumerate() {
            let sug_name = sug.name.clone();
            let sug_cat = sug.category;
            let ids = target_ids.clone();
            sug_wrap = sug_wrap.child(
                h_flex()
                    .id(("pv-tag-sug", ix))
                    .h(px(22.))
                    .px(px(7.))
                    .gap(px(4.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .bg(p.hover)
                    .border(BORDER)
                    .border_color(p.border)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.selection).border_color(p.selection_border))
                    .child(
                        div()
                            .size(px(6.))
                            .rounded_full()
                            .bg(category_color(sug_cat, p)),
                    )
                    .child(div().text_xs().text_color(p.text).child(sug.name.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.add_manual_tag_direct(ids.clone(), &sug_name, sug_cat, window, cx);
                    })),
            );
        }
        box_div = box_div.child(sug_wrap);
    }

    // Grouped Danbooru tag chips (`M5-T01`)
    let categories = [
        (TagCategory::Artist, "Artist"),
        (TagCategory::Copyright, "Copyright"),
        (TagCategory::Character, "Character"),
        (TagCategory::General, "General"),
        (TagCategory::Meta, "Meta"),
        (TagCategory::Rating, "Rating"),
    ];
    let single_id = target_ids.first().copied();

    for (cat, label) in categories {
        let group: Vec<&TagLink> = tags.iter().filter(|t| t.category == cat).collect();
        if group.is_empty() {
            continue;
        }
        let mut chips = h_flex().gap(px(4.)).flex_wrap();
        for (ix, tag) in group.into_iter().enumerate() {
            let dot = category_color(tag.category, p);
            let src_badge = match tag.source {
                TagSource::Manual => "M".to_string(),
                TagSource::Sidecar => "S".to_string(),
                TagSource::Model => match tag.confidence {
                    Some(c) => format!("AI {}%", (c * 100.0).round() as i32),
                    None => "AI".to_string(),
                },
            };
            let search_name = tag.name.clone();
            let remove_name = tag.name.clone();
            let remove_source = tag.source;
            chips = chips.child(
                h_flex()
                    .id(("pv-chip", (cat as usize) * 10_000 + ix))
                    .h(px(24.))
                    .pl(px(7.))
                    .pr(px(5.))
                    .gap(px(5.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .bg(p.hover)
                    .border(BORDER)
                    .border_color(p.border)
                    .child(div().size(px(6.)).rounded_full().bg(dot))
                    .child(
                        div()
                            .id(("pv-chip-search", (cat as usize) * 10_000 + ix))
                            .text_xs()
                            .text_color(p.text)
                            .cursor_pointer()
                            .hover(|s| s.text_color(p.accent))
                            .child(tag.name.clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let q =
                                    seiri_app::query_ux::append_query_term("", &search_name, false);
                                this.apply_tag_to_gallery(q, true, window, cx);
                            })),
                    )
                    .child(div().text_xs().text_color(p.text_tertiary).child(src_badge))
                    .when_some(single_id, |d, mid| {
                        d.child(
                            div()
                                .id(("pv-chip-del", (cat as usize) * 10_000 + ix))
                                .role(gpui::Role::Button)
                                .aria_label("Remove tag")
                                .size(px(16.))
                                .rounded(px(3.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.bg(p.pressed))
                                .tooltip(|_, cx| seiri_ui::tooltip::label("Remove tag", cx))
                                .child(
                                    Icon::new(IconName::X)
                                        .size(px(10.))
                                        .text_color(p.text_tertiary),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_single_tag(
                                        mid,
                                        remove_name.clone(),
                                        Some(remove_source),
                                        cx,
                                    );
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
    bounds: gpui::Bounds<gpui::Pixels>,
    window: &Window,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let active_matches = media_path.is_some_and(|m| snap.active_path.as_deref() == Some(m));
    let playing = active_matches && snap.playing;
    let pos = if active_matches { snap.position } else { 0.0 };
    let dur = if active_matches { snap.duration } else { 0.0 };
    let frac = if dur > 0.01 {
        (pos / dur).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let path_owned = media_path.map(std::path::Path::to_path_buf);
    let rect_opt = video_host::screen_rect(bounds, window);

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
                .gap(px(6.))
                .items_center()
                .child(action_pill(
                    "vid-play-pause",
                    if playing { "Pause" } else { "Play" },
                    if playing {
                        IconName::Pause
                    } else {
                        IconName::Play
                    },
                    p,
                    cx.listener(move |this, _, _, cx| {
                        if active_matches {
                            video_host::toggle();
                        } else if let (Some(path), Some(rect)) = (path_owned.as_ref(), rect_opt)
                            && owner != 0
                        {
                            video_host::play_or_attach(owner, path, rect);
                        }
                        this.ensure_video_poll(cx);
                        cx.notify();
                    }),
                ))
                .child(div().text_xs().text_color(p.text_secondary).child(format!(
                    "{} / {}",
                    format_duration((pos * 1000.0) as i64),
                    format_duration((dur * 1000.0) as i64)
                )))
                .child(div().flex_1())
                .child(action_pill(
                    "vid-mute",
                    if snap.muted { "Unmute" } else { "Mute" },
                    if snap.muted {
                        IconName::VolumeX
                    } else {
                        IconName::Volume2
                    },
                    p,
                    cx.listener(|_, _, _, cx| {
                        let s = video_host::snapshot();
                        video_host::set_sound(s.volume, !s.muted);
                        cx.notify();
                    }),
                ))
                .child(action_pill(
                    "vid-loop",
                    if snap.loop_enabled {
                        "Loop: On"
                    } else {
                        "Loop: Off"
                    },
                    IconName::Repeat,
                    p,
                    cx.listener(|_, _, _, cx| {
                        let s = video_host::snapshot();
                        video_host::set_loop(!s.loop_enabled);
                        cx.notify();
                    }),
                )),
        )
        .when_some(snap.error.as_ref(), |d, err| {
            d.child(div().text_xs().text_color(p.danger).child(err.clone()))
        })
        .into_any_element()
}

pub(crate) fn action_pill(
    id: &'static str,
    label: &'static str,
    icon_name: IconName,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .h(px(26.))
        .px(px(8.))
        .gap(px(4.))
        .items_center()
        .rounded(radius::SMALL)
        .border(BORDER)
        .border_color(p.border)
        .bg(p.hover.opacity(0.6))
        .text_xs()
        .text_color(p.text)
        .cursor_pointer()
        .hover(|s| s.bg(p.hover))
        .active(|s| s.bg(p.pressed))
        .child(Icon::new(icon_name).size(icon::XS).text_color(p.accent))
        .child(label)
        .on_click(on_click)
}
