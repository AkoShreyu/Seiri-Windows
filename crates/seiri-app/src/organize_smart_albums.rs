//! `Organize -> Smart Albums` view: builder with strict tag autocomplete & polarity chips,
//! saved Smart Albums grid with live counts/previews/rename/delete, and top Character/Artist suggestions.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, Pixels, Point, StatefulInteractiveElement, Styled, StyledImage as _, Window,
    div, img, px,
};
use seiri_core::{Rating, TagCategory, normalize_tag_name};
use seiri_db::{
    LibraryDb, SmartAlbumChip, SmartAlbumChipMode, SmartAlbumMediaType, SmartAlbumQuery,
    SmartAlbumSummary,
};
use seiri_ui::input::{Input, InputState};

fn sa_input_menu(_: &Entity<InputState>, _: Point<Pixels>, _: &mut Window, _: &mut App) {}
use seiri_ui::tokens::{BORDER, icon, radius};
use seiri_ui::{FluentBuilder as _, Icon, IconName, Palette, h_flex, v_flex};

use crate::organize_view::org_action_btn;
use crate::preview_pane::chip_tint;
use crate::settings_view::{dashed_border_overlay, icon_action_btn};
use crate::shell::SeiriShell;
use seiri_app::library::{
    abs_path_for, count_smart_album_preview, load_smart_albums_bundle, suggest_query_tags,
};
use seiri_app::query_ux::{SearchChipPolarity, SearchTagChip, extract_tag_draft};
use seiri_app::state::{FileTypeFilter, NavSection, QuickFilters, RatingFilter, format_count};

impl SeiriShell {
    pub(crate) fn refresh_smart_albums(&mut self, cx: &mut Context<Self>) {
        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { load_smart_albums_bundle(&db_path) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                if let Ok((albums, suggested)) = res {
                    shell.publish_smart_albums(&albums);
                    shell.organize_ui.snapshot.smart_albums = albums;
                    shell.organize_ui.snapshot.suggested_albums = suggested;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn refresh_smart_album_draft_count(&mut self, cx: &mut Context<Self>) {
        let query = self.current_smart_album_draft_query();
        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { count_smart_album_preview(&db_path, &query) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                if let Ok(cnt) = res {
                    shell.organize_ui.sa_preview_count = cnt;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn refresh_sa_tag_suggestions(&mut self, draft: &str, cx: &mut Context<Self>) {
        self.organize_ui.sa_tag_draft = draft.to_string();
        let Some(parsed) = extract_tag_draft(draft) else {
            self.organize_ui.sa_tag_suggestions.clear();
            cx.notify();
            return;
        };
        let db_path = self.db_path.clone();
        let prefix = parsed.prefix;
        let cat = parsed.category;
        let expected = draft.to_string();
        cx.spawn(async move |this, cx| {
            let hits = cx
                .background_spawn(async move { suggest_query_tags(&db_path, &prefix, cat, 8) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                if shell.organize_ui.sa_tag_draft == expected
                    && let Ok(list) = hits
                {
                    shell.organize_ui.sa_tag_suggestions = list;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn add_sa_tag_chip(
        &mut self,
        name: String,
        category: Option<TagCategory>,
        mode_override: Option<SmartAlbumChipMode>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let canonical = normalize_tag_name(&name);
        if canonical.is_empty() {
            return;
        }
        let mode = mode_override.unwrap_or(self.organize_ui.sa_tag_polarity);
        if let Some(existing) = self
            .organize_ui
            .sa_chips
            .iter_mut()
            .find(|c| normalize_tag_name(&c.name) == canonical)
        {
            existing.mode = mode;
            if existing.category.is_none() {
                existing.category = category;
            }
        } else {
            self.organize_ui.sa_chips.push(SmartAlbumChip {
                name: canonical,
                category,
                mode,
            });
        }
        self.organize_ui.sa_tag_draft.clear();
        self.organize_ui.sa_tag_suggestions.clear();
        self.organize_ui
            .sa_tag_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.refresh_smart_album_draft_count(cx);
        cx.notify();
    }

    pub(crate) fn commit_first_sa_suggestion(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(first) = self.organize_ui.sa_tag_suggestions.first().cloned() else {
            return;
        };
        let parsed_mode =
            extract_tag_draft(&self.organize_ui.sa_tag_draft).map(|d| match d.polarity {
                SearchChipPolarity::Include => SmartAlbumChipMode::Include,
                SearchChipPolarity::AnyOf => SmartAlbumChipMode::AnyOf,
                SearchChipPolarity::Exclude => SmartAlbumChipMode::Exclude,
            });
        self.add_sa_tag_chip(first.name, Some(first.category), parsed_mode, window, cx);
    }

    fn current_smart_album_draft_query(&self) -> SmartAlbumQuery {
        SmartAlbumQuery {
            chips: self.organize_ui.sa_chips.clone(),
            rating: self.organize_ui.sa_rating,
            media_type: self.organize_ui.sa_media_type,
            favorites_only: self.organize_ui.sa_favorites_only,
        }
    }

    pub(crate) fn save_new_smart_album(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw_name = self
            .organize_ui
            .sa_name_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        if raw_name.is_empty() {
            self.status_notice = Some("Enter a name for the Smart Album".to_string());
            cx.notify();
            return;
        }
        let query = self.current_smart_album_draft_query();
        if !query.has_any_rule() {
            self.status_notice =
                Some("Add at least one tag chip or filter to the Smart Album".to_string());
            cx.notify();
            return;
        }
        let db_path = self.db_path.clone();
        self.organize_ui
            .sa_name_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.organize_ui.sa_chips.clear();
        self.organize_ui.sa_rating = None;
        self.organize_ui.sa_media_type = None;
        self.organize_ui.sa_favorites_only = false;
        self.organize_ui.sa_preview_count = 0;

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let db = LibraryDb::open(&db_path).map_err(|e| e.to_string())?;
                    db.create_smart_album(&raw_name, &query)
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(rec) => {
                        shell.status_notice = Some(format!("Saved Smart Album \"{}\"", rec.name));
                        shell.organize_ui.sa_builder_open = false;
                        shell.refresh_smart_albums(cx);
                    }
                    Err(err) => {
                        shell.status_notice = Some(format!("Could not save Smart Album: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn save_suggested_smart_album(
        &mut self,
        title: String,
        tag_name: String,
        category: TagCategory,
        cx: &mut Context<Self>,
    ) {
        let query = SmartAlbumQuery {
            chips: vec![SmartAlbumChip {
                name: tag_name,
                category: Some(category),
                mode: SmartAlbumChipMode::Include,
            }],
            rating: None,
            media_type: None,
            favorites_only: false,
        };
        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let db = LibraryDb::open(&db_path).map_err(|e| e.to_string())?;
                    db.create_smart_album(&title, &query)
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(rec) => {
                        shell.status_notice = Some(format!("Saved Smart Album \"{}\"", rec.name));
                        shell.refresh_smart_albums(cx);
                    }
                    Err(err) => {
                        shell.status_notice = Some(format!("Could not save Smart Album: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn begin_rename_smart_album(
        &mut self,
        id: i64,
        current_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.organize_ui.sa_renaming_id = Some(id);
        self.organize_ui
            .sa_rename_input
            .update(cx, |s, cx| s.set_value(current_name, window, cx));
        cx.notify();
    }

    pub(crate) fn commit_rename_smart_album(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.organize_ui.sa_renaming_id.take() else {
            return;
        };
        let new_name = self
            .organize_ui
            .sa_rename_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        self.organize_ui
            .sa_rename_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        if new_name.is_empty() {
            cx.notify();
            return;
        }
        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let db = LibraryDb::open(&db_path).map_err(|e| e.to_string())?;
                    db.rename_smart_album(id, &new_name)
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(()) => {
                        shell.refresh_smart_albums(cx);
                    }
                    Err(err) => {
                        shell.status_notice = Some(format!("Rename failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn delete_smart_album_by_id(&mut self, id: i64, cx: &mut Context<Self>) {
        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let db = LibraryDb::open(&db_path).map_err(|e| e.to_string())?;
                    db.delete_smart_album(id).map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(()) => {
                        shell.status_notice = Some("Deleted Smart Album".to_string());
                        shell.refresh_smart_albums(cx);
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

    pub(crate) fn open_smart_album_in_gallery(
        &mut self,
        summary: &SmartAlbumSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lightbox.is_some() {
            self.close_lightbox(window, cx);
        }
        let query = &summary.album.query;
        let idx = self.active_tab;
        self.tabs[idx].section = if query.favorites_only {
            NavSection::Favorites
        } else {
            NavSection::AllMedia
        };
        self.tabs[idx].selected_ids.clear();
        self.tabs[idx].anchor_id = None;
        self.tabs[idx].similar_to = None;
        self.tabs[idx].filters = QuickFilters {
            tagged: Default::default(),
            rating: match query.rating {
                None => RatingFilter::All,
                Some(Rating::General) => RatingFilter::General,
                Some(Rating::Sensitive) => RatingFilter::Sensitive,
                Some(Rating::Questionable) => RatingFilter::Questionable,
                Some(Rating::Explicit) => RatingFilter::Explicit,
            },
            file_type: match query.media_type {
                None => FileTypeFilter::All,
                Some(SmartAlbumMediaType::Images) => FileTypeFilter::Images,
                Some(SmartAlbumMediaType::Videos) => FileTypeFilter::Videos,
                Some(SmartAlbumMediaType::Animated) => FileTypeFilter::Animated,
            },
        };
        let chips: Vec<SearchTagChip> = query
            .chips
            .iter()
            .map(|c| SearchTagChip {
                name: c.name.clone(),
                category: c.category,
                polarity: match c.mode {
                    SmartAlbumChipMode::Include => SearchChipPolarity::Include,
                    SmartAlbumChipMode::AnyOf => SearchChipPolarity::AnyOf,
                    SmartAlbumChipMode::Exclude => SearchChipPolarity::Exclude,
                },
            })
            .collect();
        self.gallery_focus.focus(window, cx);
        self.replace_search_chips_and_reload(chips, window, cx);
    }
}

pub(crate) fn render_smart_albums_tab(
    shell: &mut SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let saved = shell.organize_ui.snapshot.smart_albums.clone();
    let suggested = shell.organize_ui.snapshot.suggested_albums.clone();
    let builder_open = shell.organize_ui.sa_builder_open || saved.is_empty();
    let thumb_edge = shell.settings.gallery.thumbnail_px;
    let folder_roots = shell.organize_ui.snapshot.folder_roots.clone();

    let header = h_flex()
        .w_full()
        .p(px(14.))
        .justify_between()
        .items_center()
        .flex_wrap()
        .gap(px(10.))
        .rounded(radius::MEDIUM)
        .bg(p.card_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child(if saved.is_empty() {
                            "Smart Albums".to_string()
                        } else {
                            format!(
                                "{} saved Smart Album{}",
                                format_count(saved.len()),
                                if saved.len() == 1 { "" } else { "s" }
                            )
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_secondary)
                        .child("Dynamic collections backed by tag chips and rating/type filters. Saved Smart Albums also appear in the sidebar."),
                ),
        )
        .when(builder_open && !saved.is_empty(), |d| {
            d.child(org_action_btn(
                "org-sa-toggle-builder",
                "Close builder",
                IconName::X,
                false,
                false,
                p,
                cx.listener(|this, _, _, cx| {
                    this.organize_ui.sa_builder_open = false;
                    cx.notify();
                }),
            ))
        });

    let mut stack = v_flex().w_full().gap(px(14.)).child(header);

    if builder_open {
        stack = stack.child(render_builder_card(shell, p, cx));
    }

    // Saved Smart Albums visual card grid + dashed-outline New Smart Album card
    if !saved.is_empty() {
        let mut grid = h_flex().gap(px(10.)).flex_wrap().items_stretch();
        for (ix, summary) in saved.iter().enumerate() {
            let album = &summary.album;
            let renaming = shell.organize_ui.sa_renaming_id == Some(album.id);
            let preview_thumb = summary.preview.as_ref().and_then(|item| {
                let abs = abs_path_for(item, &folder_roots);
                shell.thumb_cache.as_ref().and_then(|cache| {
                    cache.update(cx, |c, cx| {
                        c.get_or_request(item, abs.as_deref(), thumb_edge, cx)
                    })
                })
            });

            let mut rule_chips = h_flex().gap(px(4.)).flex_wrap().items_center();
            for chip in &album.query.chips {
                let prefix = match chip.mode {
                    SmartAlbumChipMode::Include => "+",
                    SmartAlbumChipMode::AnyOf => "~",
                    SmartAlbumChipMode::Exclude => "-",
                };
                let (bg, _bd, fg) = chip_tint(
                    chip.category.unwrap_or(TagCategory::General),
                    &shell.settings.gallery,
                    p,
                );
                rule_chips = rule_chips.child(
                    div()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(8.))
                        .bg(bg)
                        .text_xs()
                        .text_color(fg)
                        .child(format!("{prefix}{}", chip.name)),
                );
            }
            if let Some(r) = album.query.rating {
                rule_chips = rule_chips.child(
                    div()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(8.))
                        .bg(p.hover)
                        .text_xs()
                        .text_color(p.text_secondary)
                        .child(format!("rating:{}", r.as_str())),
                );
            }
            if let Some(mt) = album.query.media_type {
                let label = match mt {
                    SmartAlbumMediaType::Images => "images",
                    SmartAlbumMediaType::Videos => "videos",
                    SmartAlbumMediaType::Animated => "animated",
                };
                rule_chips = rule_chips.child(
                    div()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(8.))
                        .bg(p.hover)
                        .text_xs()
                        .text_color(p.text_secondary)
                        .child(format!("type:{label}")),
                );
            }
            if album.query.favorites_only {
                rule_chips = rule_chips.child(
                    div()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(8.))
                        .bg(p.hover)
                        .text_xs()
                        .text_color(p.text_secondary)
                        .child("favorites"),
                );
            }

            let summary_for_open = summary.clone();
            let id_for_ren = album.id;
            let name_for_ren = album.name.clone();
            let id_for_del = album.id;

            grid = grid.child(
                h_flex()
                    .id(("org-sa-card", ix))
                    .flex_1()
                    .min_w(px(320.))
                    .max_w(px(510.))
                    .p(px(12.))
                    .gap(px(12.))
                    .items_center()
                    .justify_between()
                    .rounded(radius::MEDIUM)
                    .bg(p.card_bg)
                    .border(BORDER)
                    .border_color(p.border)
                    .when(!renaming, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(p.hover.opacity(0.6)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_smart_album_in_gallery(&summary_for_open, window, cx);
                            }))
                    })
                    .child(
                        div()
                            .size(px(56.))
                            .flex_shrink_0()
                            .rounded(radius::SMALL)
                            .overflow_hidden()
                            .bg(p.hover)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(match preview_thumb {
                                Some(im) => img(im)
                                    .size_full()
                                    .object_fit(ObjectFit::Cover)
                                    .into_any_element(),
                                None => Icon::new(IconName::Bookmark)
                                    .size(icon::MD)
                                    .text_color(p.accent)
                                    .into_any_element(),
                            }),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(5.))
                            .child(if renaming {
                                h_flex()
                                    .gap(px(6.))
                                    .items_center()
                                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .child(div().w(px(180.)).child(Input::new(
                                        &shell.organize_ui.sa_rename_input,
                                        sa_input_menu,
                                    )))
                                    .child(icon_action_btn(
                                        ("org-sa-ren-save", ix),
                                        IconName::Check,
                                        "Save name",
                                        true,
                                        false,
                                        p,
                                        cx.listener(|this, _, window, cx| {
                                            this.commit_rename_smart_album(window, cx);
                                        }),
                                    ))
                                    .child(icon_action_btn(
                                        ("org-sa-ren-cancel", ix),
                                        IconName::X,
                                        "Cancel rename",
                                        false,
                                        false,
                                        p,
                                        cx.listener(|this, _, _, cx| {
                                            this.organize_ui.sa_renaming_id = None;
                                            cx.notify();
                                        }),
                                    ))
                                    .into_any_element()
                            } else {
                                h_flex()
                                    .gap(px(8.))
                                    .items_center()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(p.text)
                                            .truncate()
                                            .child(album.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .px(px(7.))
                                            .py(px(1.))
                                            .rounded(px(8.))
                                            .bg(p.selection)
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(p.accent)
                                            .child(format!(
                                                "{} items",
                                                format_count(summary.item_count)
                                            )),
                                    )
                                    .into_any_element()
                            })
                            .child(rule_chips),
                    )
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .when(!renaming, |d| {
                                d.child(icon_action_btn(
                                    ("org-sa-rename", ix),
                                    IconName::Pencil,
                                    "Rename Smart Album",
                                    false,
                                    false,
                                    p,
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.begin_rename_smart_album(
                                            id_for_ren,
                                            &name_for_ren,
                                            window,
                                            cx,
                                        );
                                    }),
                                ))
                            })
                            .child(icon_action_btn(
                                ("org-sa-delete", ix),
                                IconName::Trash,
                                "Delete Smart Album",
                                false,
                                true,
                                p,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.delete_smart_album_by_id(id_for_del, cx);
                                }),
                            )),
                    ),
            );
        }

        if !builder_open {
            grid = grid.child(
                h_flex()
                    .id("org-sa-new-card")
                    .relative()
                    .flex_1()
                    .min_w(px(320.))
                    .max_w(px(510.))
                    .min_h(px(80.))
                    .p(px(12.))
                    .gap(px(10.))
                    .items_center()
                    .justify_center()
                    .rounded(radius::MEDIUM)
                    .bg(p.tile_bg.opacity(0.45))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover.opacity(0.6)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.organize_ui.sa_builder_open = true;
                        this.refresh_smart_album_draft_count(cx);
                        cx.notify();
                    }))
                    .child(dashed_border_overlay(p.border))
                    .child(
                        Icon::new(IconName::Plus)
                            .size(icon::SM)
                            .text_color(p.accent),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(p.text_secondary)
                            .child("New Smart Album"),
                    ),
            );
        }

        stack = stack.child(grid);
    }

    // Suggested Smart Albums from top Characters / Artists
    if !suggested.is_empty() {
        let mut sug_row = h_flex().gap(px(8.)).flex_wrap();
        for (ix, s) in suggested.iter().enumerate() {
            let (bg, _bd, fg) = chip_tint(s.category, &shell.settings.gallery, p);
            let title = s.title.clone();
            let tag_name = s.tag_name.clone();
            let cat = s.category;
            sug_row = sug_row.child(
                h_flex()
                    .p(px(10.))
                    .gap(px(8.))
                    .items_center()
                    .rounded(radius::MEDIUM)
                    .bg(p.card_bg)
                    .border(BORDER)
                    .border_color(p.border)
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child(s.title.clone()),
                            )
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .items_center()
                                    .child(
                                        div()
                                            .px(px(6.))
                                            .py(px(1.))
                                            .rounded(px(8.))
                                            .bg(bg)
                                            .text_xs()
                                            .text_color(fg)
                                            .child(s.tag_name.clone()),
                                    )
                                    .child(div().text_xs().text_color(p.text_tertiary).child(
                                        format!("{} items", format_count(s.use_count as usize)),
                                    )),
                            ),
                    )
                    .child(org_action_btn(
                        ("org-sa-save-sug", ix),
                        "Save",
                        IconName::Plus,
                        false,
                        false,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            this.save_suggested_smart_album(
                                title.clone(),
                                tag_name.clone(),
                                cat,
                                cx,
                            );
                        }),
                    )),
            );
        }

        stack = stack.child(
            v_flex()
                .gap(px(8.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child("Suggested Albums (top characters & artists)"),
                )
                .child(sug_row),
        );
    }

    stack.into_any_element()
}

fn render_builder_card(
    shell: &mut SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let polarity = shell.organize_ui.sa_tag_polarity;
    let chips = shell.organize_ui.sa_chips.clone();
    let suggestions = shell.organize_ui.sa_tag_suggestions.clone();
    let rating = shell.organize_ui.sa_rating;
    let media_type = shell.organize_ui.sa_media_type;
    let fav_only = shell.organize_ui.sa_favorites_only;
    let preview_count = shell.organize_ui.sa_preview_count;

    let polarity_btns = h_flex()
        .gap(px(4.))
        .child(polarity_btn(
            "org-sa-pol-inc",
            "+ Include",
            polarity == SmartAlbumChipMode::Include,
            p,
            cx.listener(|this, _, _, cx| {
                this.organize_ui.sa_tag_polarity = SmartAlbumChipMode::Include;
                cx.notify();
            }),
        ))
        .child(polarity_btn(
            "org-sa-pol-any",
            "~ Any of",
            polarity == SmartAlbumChipMode::AnyOf,
            p,
            cx.listener(|this, _, _, cx| {
                this.organize_ui.sa_tag_polarity = SmartAlbumChipMode::AnyOf;
                cx.notify();
            }),
        ))
        .child(polarity_btn(
            "org-sa-pol-exc",
            "- Exclude",
            polarity == SmartAlbumChipMode::Exclude,
            p,
            cx.listener(|this, _, _, cx| {
                this.organize_ui.sa_tag_polarity = SmartAlbumChipMode::Exclude;
                cx.notify();
            }),
        ));

    let mut card = v_flex()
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
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child("Create Smart Album"),
                )
                .child(
                    div()
                        .px(px(8.))
                        .py(px(2.))
                        .rounded(px(10.))
                        .bg(p.selection)
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.accent)
                        .child(format!(
                            "{} matching item{}",
                            format_count(preview_count),
                            if preview_count == 1 { "" } else { "s" }
                        )),
                ),
        )
        .child(
            v_flex()
                .gap(px(4.))
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_secondary)
                        .child("Album name"),
                )
                .child(Input::new(&shell.organize_ui.sa_name_input, sa_input_menu)),
        )
        .child(
            v_flex()
                .gap(px(6.))
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .child("Tag rules"),
                        )
                        .child(polarity_btns),
                )
                .child(Input::new(&shell.organize_ui.sa_tag_input, sa_input_menu)),
        );

    if !suggestions.is_empty() {
        let mut sug_box = v_flex()
            .p(px(4.))
            .gap(px(2.))
            .rounded(radius::SMALL)
            .bg(p.tile_bg)
            .border(BORDER)
            .border_color(p.border);
        for (ix, sug) in suggestions.iter().enumerate() {
            let sname = sug.name.clone();
            let scat = sug.category;
            let (bg, _bd, fg) = chip_tint(scat, &shell.settings.gallery, p);
            sug_box = sug_box.child(
                h_flex()
                    .id(("org-sa-sug", ix))
                    .px(px(8.))
                    .py(px(5.))
                    .justify_between()
                    .items_center()
                    .rounded(radius::SMALL)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .items_center()
                            .child(
                                div()
                                    .px(px(6.))
                                    .py(px(1.))
                                    .rounded(px(6.))
                                    .bg(bg)
                                    .text_xs()
                                    .text_color(fg)
                                    .child(scat.as_str()),
                            )
                            .child(div().text_xs().text_color(p.text).child(sug.name.clone())),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.text_tertiary)
                            .child(format_count(sug.use_count.max(0) as usize)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.add_sa_tag_chip(sname.clone(), Some(scat), None, window, cx);
                    })),
            );
        }
        card = card.child(sug_box);
    }

    if !chips.is_empty() {
        let mut chip_row = h_flex().gap(px(6.)).flex_wrap().items_center();
        for (ix, chip) in chips.iter().enumerate() {
            let prefix = match chip.mode {
                SmartAlbumChipMode::Include => "+",
                SmartAlbumChipMode::AnyOf => "~",
                SmartAlbumChipMode::Exclude => "-",
            };
            let (bg, _bd, fg) = chip_tint(
                chip.category.unwrap_or(TagCategory::General),
                &shell.settings.gallery,
                p,
            );
            chip_row = chip_row.child(
                h_flex()
                    .gap(px(4.))
                    .px(px(8.))
                    .py(px(3.))
                    .items_center()
                    .rounded(px(10.))
                    .bg(bg)
                    .text_xs()
                    .text_color(fg)
                    .child(format!("{prefix} {}", chip.name))
                    .child(
                        div()
                            .id(("org-sa-chip-rm", ix))
                            .cursor_pointer()
                            .child(Icon::new(IconName::X).size(icon::XS))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if ix < this.organize_ui.sa_chips.len() {
                                    this.organize_ui.sa_chips.remove(ix);
                                    this.refresh_smart_album_draft_count(cx);
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }
        card = card.child(chip_row);
    }

    // Optional rating + media type + favorites filters
    let mut ratings_row = h_flex().gap(px(4.)).items_center().child(
        div()
            .text_xs()
            .text_color(p.text_secondary)
            .child("Rating:"),
    );
    for (ix, &(lbl, val)) in [
        ("Any", None),
        ("General", Some(Rating::General)),
        ("Sensitive", Some(Rating::Sensitive)),
        ("Questionable", Some(Rating::Questionable)),
        ("Explicit", Some(Rating::Explicit)),
    ]
    .iter()
    .enumerate()
    {
        let active = rating == val;
        ratings_row = ratings_row.child(polarity_btn(
            ("org-sa-rat", ix),
            lbl,
            active,
            p,
            cx.listener(move |this, _, _, cx| {
                this.organize_ui.sa_rating = val;
                this.refresh_smart_album_draft_count(cx);
                cx.notify();
            }),
        ));
    }

    let mut types_row = h_flex()
        .gap(px(4.))
        .items_center()
        .child(div().text_xs().text_color(p.text_secondary).child("Type:"));
    for (ix, &(lbl, val)) in [
        ("All", None),
        ("Images", Some(SmartAlbumMediaType::Images)),
        ("Videos", Some(SmartAlbumMediaType::Videos)),
        ("Animated", Some(SmartAlbumMediaType::Animated)),
    ]
    .iter()
    .enumerate()
    {
        let active = media_type == val;
        types_row = types_row.child(polarity_btn(
            ("org-sa-type", ix),
            lbl,
            active,
            p,
            cx.listener(move |this, _, _, cx| {
                this.organize_ui.sa_media_type = val;
                this.refresh_smart_album_draft_count(cx);
                cx.notify();
            }),
        ));
    }
    types_row = types_row.child(polarity_btn(
        "org-sa-fav",
        "Favorites only",
        fav_only,
        p,
        cx.listener(|this, _, _, cx| {
            this.organize_ui.sa_favorites_only = !this.organize_ui.sa_favorites_only;
            this.refresh_smart_album_draft_count(cx);
            cx.notify();
        }),
    ));

    card = card
        .child(
            h_flex()
                .gap(px(12.))
                .flex_wrap()
                .child(ratings_row)
                .child(types_row),
        )
        .child(h_flex().justify_end().gap(px(8.)).child(org_action_btn(
            "org-sa-save",
            "Save Smart Album",
            IconName::Bookmark,
            true,
            false,
            p,
            cx.listener(|this, _, window, cx| this.save_new_smart_album(window, cx)),
        )));

    card.into_any_element()
}

fn polarity_btn(
    id: impl Into<gpui::ElementId>,
    label: &str,
    active: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px(px(8.))
        .py(px(2.))
        .rounded(radius::SMALL)
        .bg(if active { p.selection } else { p.tile_bg })
        .border(BORDER)
        .border_color(if active { p.selection_border } else { p.border })
        .text_xs()
        .text_color(if active { p.accent } else { p.text_secondary })
        .cursor_pointer()
        .hover(|s| s.bg(if active { p.selection } else { p.hover }))
        .child(label.to_string())
        .on_click(on_click)
}
