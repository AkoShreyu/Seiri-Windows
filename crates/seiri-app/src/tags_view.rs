//! Virtualized Danbooru Tags Explorer (`M4-T05`, polished for Feedback #10).

use gpui::{
    AnyElement, AppContext as _, Context, InteractiveElement, IntoElement as _, ParentElement,
    Role, StatefulInteractiveElement, Styled, div, hsla, px, uniform_list,
};
use seiri_core::TagCategory;
use seiri_ui::input::Input;
use seiri_ui::scrollbar::{Scrollbar, ScrollbarMode};
use seiri_ui::tokens::{BORDER, icon, radius, typography};
use seiri_ui::{FluentBuilder as _, Icon, IconName, Palette, h_flex, v_flex};

use crate::preview_pane::chip_tint;
use crate::shell::SeiriShell;
use seiri_app::library::load_tags_directory;
use seiri_app::query_ux::{SearchChipPolarity, SearchTagChip};
use seiri_app::state::{NavSection, format_count};

fn input_context_menu(
    _: &gpui::Entity<seiri_ui::input::InputState>,
    _: gpui::Point<gpui::Pixels>,
    _: &mut gpui::Window,
    _: &mut gpui::App,
) {
}

pub(crate) fn reload_tags_directory(shell: &mut SeiriShell, cx: &mut Context<SeiriShell>) {
    let db_path = shell.db_path.clone();
    let filter = shell.tag_filter_text.clone();
    let category = shell.tag_category_filter;
    let sort_alpha = shell.tag_sort_alpha;
    cx.spawn(async move |this, cx| {
        let res = cx
            .background_spawn(async move {
                let mut rows = load_tags_directory(&db_path, &filter, category)?;
                if sort_alpha {
                    rows.sort_by(|a, b| a.name.cmp(&b.name));
                }
                Ok::<_, String>(rows)
            })
            .await;
        let _ = this.update(cx, |shell, cx| {
            match res {
                Ok(rows) => shell.tag_directory = rows,
                Err(err) => shell.status_notice = Some(format!("Failed to load tags: {err}")),
            }
            cx.notify();
        });
    })
    .detach();
}

pub(crate) fn render_tags_explorer(
    shell: &mut SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let cats: &[(Option<TagCategory>, &'static str)] = &[
        (None, "All"),
        (Some(TagCategory::General), "General"),
        (Some(TagCategory::Character), "Character"),
        (Some(TagCategory::Copyright), "Copyright"),
        (Some(TagCategory::Artist), "Artist"),
        (Some(TagCategory::Meta), "Meta"),
        (Some(TagCategory::Rating), "Rating"),
    ];
    let active_cat = shell.tag_category_filter;
    let sort_alpha = shell.tag_sort_alpha;
    let total_shown = shell.tag_directory.len();

    let mut header = v_flex()
        .px(px(18.))
        .pt(px(14.))
        .pb(px(10.))
        .gap(px(10.))
        .border_b(BORDER)
        .border_color(p.divider)
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(
                    h_flex()
                        .gap(px(10.))
                        .items_baseline()
                        .child(
                            typography::TITLE
                                .apply(div())
                                .text_color(p.text)
                                .child("Tags"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .child(format!("{} tags", format_count(total_shown))),
                        ),
                )
                .child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .child(
                            h_flex()
                                .id("tag-sort-toggle")
                                .role(Role::Button)
                                .h(px(30.))
                                .px(px(10.))
                                .gap(px(5.))
                                .items_center()
                                .rounded(radius::SMALL)
                                .border(BORDER)
                                .border_color(p.border)
                                .bg(p.tile_bg)
                                .text_xs()
                                .text_color(p.text_secondary)
                                .cursor_pointer()
                                .hover(|s| s.bg(p.hover).text_color(p.text))
                                .tooltip(|_, cx| {
                                    seiri_ui::tooltip::label("Switch tag sort order", cx)
                                })
                                .child(Icon::new(IconName::ArrowUpDown).size(icon::XS))
                                .child(if sort_alpha { "A–Z" } else { "Most used" })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.tag_sort_alpha = !this.tag_sort_alpha;
                                    reload_tags_directory(this, cx);
                                })),
                        )
                        .child(
                            div().w(px(240.)).child(
                                Input::new(&shell.tag_search_input, input_context_menu)
                                    .filled(px(30.), p.hover)
                                    .prefix(
                                        Icon::new(IconName::Search)
                                            .size(icon::XS)
                                            .text_color(p.text_secondary),
                                    )
                                    .clear_button("Clear tag filter"),
                            ),
                        ),
                ),
        );

    let mut pills = h_flex().gap(px(6.)).flex_wrap();
    for (cat_ix, &(cat, label)) in cats.iter().enumerate() {
        let selected = active_cat == cat;
        let (bg, border, fg) = match cat {
            Some(c) if selected => {
                let (t_bg, t_border, t_fg) = chip_tint(c, &shell.settings.gallery, p);
                (t_bg, t_border, t_fg)
            }
            Some(c) => {
                let (t_bg, _, _) = chip_tint(c, &shell.settings.gallery, p);
                (t_bg.opacity(0.45), p.border, p.text_secondary)
            }
            None if selected => (p.selection, p.selection_border, p.accent),
            None => (p.tile_bg, p.border, p.text_secondary),
        };
        pills = pills.child(
            h_flex()
                .id(("tag-cat", cat_ix))
                .role(Role::Button)
                .h(px(24.))
                .px(px(10.))
                .items_center()
                .rounded(px(12.))
                .border(BORDER)
                .border_color(border)
                .bg(bg)
                .text_xs()
                .when(selected, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                .text_color(fg)
                .cursor_pointer()
                .hover(|s| s.bg(p.hover))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tag_category_filter = cat;
                    reload_tags_directory(this, cx);
                })),
        );
    }
    header = header.child(pills);

    if !shell.current_tab().search_chips.is_empty() {
        let mut staged_row = h_flex().gap(px(6.)).items_center().flex_wrap();
        staged_row = shell.append_search_chip_pills(staged_row, "tags-staged", true, p, cx);
        staged_row = staged_row.child(
            h_flex()
                .id("tags-view-in-gallery")
                .role(Role::Button)
                .aria_label("View in Gallery")
                .h(px(24.))
                .px(px(10.))
                .gap(px(5.))
                .items_center()
                .rounded(radius::SMALL)
                .bg(p.accent)
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(p.accent_text)
                .cursor_pointer()
                .hover(|s| s.opacity(0.9))
                .tooltip(|_, cx| seiri_ui::tooltip::label("View matching items in Gallery", cx))
                .child(
                    Icon::new(IconName::Search)
                        .size(icon::XS)
                        .text_color(p.accent_text),
                )
                .child("View in Gallery")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_staged_search_in_gallery(window, cx);
                })),
        );
        header = header.child(staged_row);
    }

    let body: AnyElement = if shell.tag_directory.is_empty() {
        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .p(px(32.))
            .child(
                Icon::new(IconName::Tag)
                    .size(px(32.))
                    .text_color(p.text_tertiary),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(p.text_secondary)
                    .child("No matching tags"),
            )
            .into_any_element()
    } else {
        let vp_w = f32::from(shell.viewport.get().size.width).max(960.0);
        let sidebar_w = if shell.sidebar_collapsed { 16.0 } else { 228.0 };
        let content_w = (vp_w - sidebar_w - 36.0).max(460.0);
        let cols = (content_w / 228.0).floor().clamp(2.0, 5.0) as usize;
        let row_count = shell.tag_directory.len().div_ceil(cols);
        let rows_data = shell.tag_directory.clone();
        let p_copy = *p;

        let gallery_cfg = shell.settings.gallery.clone();

        let list = uniform_list(
            "tags-explorer-list",
            row_count,
            cx.processor(move |_this, range: std::ops::Range<usize>, _window, cx| {
                let p = p_copy;
                let mut out = Vec::with_capacity(range.len());
                for row_ix in range {
                    let start = row_ix * cols;
                    if start >= rows_data.len() {
                        break;
                    }
                    let end = (start + cols).min(rows_data.len());
                    let mut row = h_flex().w_full().h(px(38.)).px(px(18.)).gap(px(6.));
                    for (offset, tag) in rows_data[start..end].iter().enumerate() {
                        let idx = start + offset;
                        let (tint_bg, tint_border, tint_fg) =
                            chip_tint(tag.category, &gallery_cfg, &p);
                        let tag_cat = tag.category;
                        let tag_name_search = tag.name.clone();
                        let tag_name_inc = tag.name.clone();
                        let tag_name_any = tag.name.clone();
                        let tag_name_exc = tag.name.clone();
                        let count_str = format_count(tag.use_count.max(0) as usize);

                        let mode_btn =
                            |btn_id: (&'static str, usize),
                             sym: &'static str,
                             tip: &'static str,
                             hover_color: gpui::Hsla,
                             name_val: String,
                             polarity: SearchChipPolarity| {
                                div()
                                    .id(btn_id)
                                    .role(Role::Button)
                                    .aria_label(tip)
                                    .w(px(20.))
                                    .h(px(22.))
                                    .rounded(px(6.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(p.text_tertiary)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(p.hover).text_color(hover_color))
                                    .tooltip(move |_, cx| seiri_ui::tooltip::label(tip, cx))
                                    .child(sym)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.commit_tag_chip(
                                            SearchTagChip {
                                                name: name_val.clone(),
                                                category: Some(tag_cat),
                                                polarity,
                                            },
                                            false,
                                            window,
                                            cx,
                                        );
                                    }))
                            };

                        row = row.child(
                            h_flex()
                                .id(("tag-card", idx as u64))
                                .flex_1()
                                .min_w_0()
                                .h(px(32.))
                                .pl(px(10.))
                                .pr(px(4.))
                                .gap(px(4.))
                                .items_center()
                                .rounded(px(10.))
                                .border(BORDER)
                                .border_color(tint_border)
                                .bg(tint_bg)
                                .hover(|s| s.bg(p.selection))
                                .child(
                                    h_flex()
                                        .id(("tag-go", idx as u64))
                                        .flex_1()
                                        .min_w_0()
                                        .h_full()
                                        .gap(px(6.))
                                        .items_center()
                                        .cursor_pointer()
                                        .tooltip(|_, cx| {
                                            seiri_ui::tooltip::label("Search this tag", cx)
                                        })
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_xs()
                                                .text_color(tint_fg)
                                                .child(tag.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_xs()
                                                .text_color(p.text_tertiary)
                                                .child(count_str),
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.commit_tag_chip(
                                                SearchTagChip {
                                                    name: tag_name_search.clone(),
                                                    category: Some(tag_cat),
                                                    polarity: SearchChipPolarity::Include,
                                                },
                                                true,
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                                .child(mode_btn(
                                    ("tag-inc", idx),
                                    "+",
                                    "Include tag",
                                    p.accent,
                                    tag_name_inc,
                                    SearchChipPolarity::Include,
                                ))
                                .child(mode_btn(
                                    ("tag-any", idx),
                                    "~",
                                    "Any of (~tag)",
                                    hsla(0.76, 0.68, 0.72, 1.0),
                                    tag_name_any,
                                    SearchChipPolarity::AnyOf,
                                ))
                                .child(mode_btn(
                                    ("tag-exc", idx),
                                    "−",
                                    "Exclude (-tag)",
                                    p.danger,
                                    tag_name_exc,
                                    SearchChipPolarity::Exclude,
                                )),
                        );
                    }
                    for _ in (end - start)..cols {
                        row = row.child(div().flex_1().min_w_0());
                    }
                    out.push(row.into_any_element());
                }
                out
            }),
        )
        .flex_1()
        .w_full()
        .track_scroll(&shell.tags_scroll);

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(list)
            .child(Scrollbar::list(
                "tags-explorer-bar",
                &shell.tags_scroll,
                ScrollbarMode::Hover,
            ))
            .into_any_element()
    };

    v_flex()
        .flex_1()
        .min_h_0()
        .child(header)
        .child(body)
        .into_any_element()
}

pub(crate) fn ensure_tags_loaded(shell: &mut SeiriShell, cx: &mut Context<SeiriShell>) {
    if matches!(shell.current_tab().section, NavSection::Tags) && shell.tag_directory.is_empty() {
        reload_tags_directory(shell, cx);
    }
}
