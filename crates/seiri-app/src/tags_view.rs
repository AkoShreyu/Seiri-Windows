//! Virtualized Danbooru Tags Explorer (`M4-T05`).

use gpui::{
    AnyElement, AppContext as _, Context, InteractiveElement, IntoElement as _, ParentElement,
    StatefulInteractiveElement, Styled, div, hsla, px, uniform_list,
};
use seiri_core::TagCategory;
use seiri_ui::input::Input;
use seiri_ui::scrollbar::{Scrollbar, ScrollbarMode};
use seiri_ui::tokens::{BORDER, icon, radius, space, typography};
use seiri_ui::{FluentBuilder as _, Icon, IconName, Palette, h_flex, v_flex};

use crate::shell::{SeiriShell, category_color};
use seiri_app::library::load_tags_directory;
use seiri_app::query_ux::{SearchChipPolarity, SearchTagChip};
use seiri_app::state::NavSection;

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
    cx.spawn(async move |this, cx| {
        let res = cx
            .background_spawn(async move { load_tags_directory(&db_path, &filter, category) })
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
    let total_shown = shell.tag_directory.len();

    let mut header = v_flex()
        .px(px(20.))
        .pt(px(16.))
        .pb(px(12.))
        .gap(space::SM)
        .border_b(BORDER)
        .border_color(p.divider)
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .child(
                    v_flex()
                        .gap(px(2.))
                        .child(
                            typography::TITLE
                                .apply(div())
                                .text_color(p.text)
                                .child("Tags Explorer"),
                        )
                        .child(div().text_xs().text_color(p.text_secondary).child(format!(
                            "{total_shown} tags · click tag to search, + to include, − to exclude"
                        ))),
                )
                .child(
                    div().w(px(260.)).child(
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
        );

    let mut pills = h_flex().gap(px(6.)).flex_wrap();
    for (cat_ix, &(cat, label)) in cats.iter().enumerate() {
        let selected = active_cat == cat;
        let dot_color = cat.map_or(p.accent, |c| category_color(c, p));
        pills = pills.child(
            h_flex()
                .id(("tag-cat", cat_ix))
                .h(px(26.))
                .px(px(10.))
                .gap(px(6.))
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
                .hover(|s| s.bg(p.hover))
                .child(div().size(px(7.)).rounded_full().bg(dot_color))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tag_category_filter = cat;
                    reload_tags_directory(this, cx);
                })),
        );
    }
    header = header.child(pills);

    let body: AnyElement = if shell.tag_directory.is_empty() {
        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(space::SM)
            .p(px(32.))
            .child(
                Icon::new(IconName::Tag)
                    .size(px(36.))
                    .text_color(p.text_tertiary),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(p.text_secondary)
                    .child("No tags match the current filter"),
            )
            .into_any_element()
    } else {
        let cols = 3usize;
        let row_count = shell.tag_directory.len().div_ceil(cols);
        let rows_data = shell.tag_directory.clone();
        let p_copy = *p;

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
                    let mut row = h_flex().w_full().h(px(50.)).px(px(20.)).gap(px(8.));
                    for (offset, tag) in rows_data[start..end].iter().enumerate() {
                        let cat_color = category_color(tag.category, &p);
                        let tag_cat = tag.category;
                        let tag_name_inc = tag.name.clone();
                        let tag_name_exc = tag.name.clone();
                        let tag_name_search = tag.name.clone();
                        let card_id = ("tag-card", (start + offset) as u64);

                        row = row.child(
                            h_flex()
                                .id(card_id)
                                .flex_1()
                                .min_w_0()
                                .h(px(42.))
                                .px(px(8.))
                                .gap(px(6.))
                                .items_center()
                                .rounded(radius::SMALL)
                                .border(BORDER)
                                .border_color(p.border)
                                .bg(p.tile_bg)
                                .hover(|s| s.bg(p.tile_hover))
                                .child(
                                    div()
                                        .id(("tag-exc", (start + offset) as u64))
                                        .role(gpui::Role::Button)
                                        .aria_label("Exclude tag")
                                        .w(px(24.))
                                        .h(px(26.))
                                        .rounded(radius::SMALL)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_xs()
                                        .text_color(p.text_secondary)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(p.hover).text_color(p.danger))
                                        .tooltip(|_, cx| {
                                            seiri_ui::tooltip::label("Exclude tag (-tag)", cx)
                                        })
                                        .child("−")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.commit_tag_chip(
                                                SearchTagChip {
                                                    name: tag_name_exc.clone(),
                                                    category: Some(tag_cat),
                                                    polarity: SearchChipPolarity::Exclude,
                                                },
                                                true,
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    h_flex()
                                        .id(("tag-go", (start + offset) as u64))
                                        .flex_1()
                                        .min_w_0()
                                        .h_full()
                                        .gap(px(6.))
                                        .items_center()
                                        .cursor_pointer()
                                        .child(
                                            div()
                                                .size(px(7.))
                                                .flex_shrink_0()
                                                .rounded_full()
                                                .bg(cat_color),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_xs()
                                                .text_color(p.text)
                                                .child(tag.name.clone()),
                                        )
                                        .when(tag.alias_count > 0, |d| {
                                            d.child(
                                                div()
                                                    .px(px(4.))
                                                    .rounded(px(3.))
                                                    .bg(hsla(0., 0., 1., 0.06))
                                                    .text_xs()
                                                    .text_color(p.text_tertiary)
                                                    .child(format!("{}a", tag.alias_count)),
                                            )
                                        })
                                        .when(tag.implication_count > 0, |d| {
                                            d.child(
                                                div()
                                                    .px(px(4.))
                                                    .rounded(px(3.))
                                                    .bg(hsla(0., 0., 1., 0.06))
                                                    .text_xs()
                                                    .text_color(p.text_tertiary)
                                                    .child(format!("{}i", tag.implication_count)),
                                            )
                                        })
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(p.text_tertiary)
                                                .child(tag.use_count.to_string()),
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
                                .child(
                                    div()
                                        .id(("tag-inc", (start + offset) as u64))
                                        .role(gpui::Role::Button)
                                        .aria_label("Include tag")
                                        .w(px(24.))
                                        .h(px(26.))
                                        .rounded(radius::SMALL)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_xs()
                                        .text_color(p.text_secondary)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(p.hover).text_color(p.accent))
                                        .tooltip(|_, cx| {
                                            seiri_ui::tooltip::label("Add tag to search", cx)
                                        })
                                        .child("+")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.commit_tag_chip(
                                                SearchTagChip {
                                                    name: tag_name_inc.clone(),
                                                    category: Some(tag_cat),
                                                    polarity: SearchChipPolarity::Include,
                                                },
                                                true,
                                                window,
                                                cx,
                                            );
                                        })),
                                ),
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
