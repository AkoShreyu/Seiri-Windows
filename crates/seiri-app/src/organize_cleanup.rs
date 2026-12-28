//! `Organize -> Cleanup` view: Tiny/Low-Res, Huge Files, Corrupt/Unreadable,
//! Screenshots (smart suggestion), Orphaned `.txt` sidecars, and Empty Folders.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{
    AnyElement, AppContext as _, Context, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, Role, StatefulInteractiveElement, Styled, StyledImage as _, div, img, px,
};
use seiri_ui::tokens::{BORDER, icon, radius};
use seiri_ui::{FluentBuilder as _, Icon, IconName, Palette, h_flex, v_flex};

use crate::organize_view::org_action_btn;
use crate::settings_view::icon_action_btn;
use crate::shell::SeiriShell;
use seiri_app::library::{CleanupCandidate, CleanupCategory, run_cleanup_scan};
use seiri_app::state::{format_bytes, format_count};

impl SeiriShell {
    pub(crate) fn start_cleanup_scan(&mut self, cx: &mut Context<Self>) {
        if self.organize_ui.cleanup_scanning {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.organize_ui.cleanup_scanning = true;
        self.organize_ui.cleanup_cancel = Some(Arc::clone(&cancel));
        cx.notify();

        let db_path = self.db_path.clone();
        let tiny_px = self.organize_ui.cleanup_tiny_edge_px;
        let huge_bytes = self.organize_ui.cleanup_huge_min_mb * 1024 * 1024;
        let cancel_bg = Arc::clone(&cancel);

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    run_cleanup_scan(&db_path, tiny_px, huge_bytes, &cancel_bg)
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                shell.organize_ui.cleanup_scanning = false;
                shell.organize_ui.cleanup_cancel = None;
                match res {
                    Ok(scan) => {
                        let valid_keys: std::collections::HashSet<String> =
                            scan.items.iter().map(|i| i.key.clone()).collect();
                        shell
                            .organize_ui
                            .cleanup_selected_keys
                            .retain(|k| valid_keys.contains(k));
                        if !scan.errors.is_empty() {
                            shell.status_notice = Some(format!(
                                "Cleanup scan finished with {} folder warning(s)",
                                scan.errors.len()
                            ));
                        }
                        shell.organize_ui.cleanup_result = Some(scan);
                    }
                    Err(err) => {
                        shell.status_notice = Some(format!("Cleanup scan failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn cancel_cleanup_scan(&mut self, cx: &mut Context<Self>) {
        if let Some(ref c) = self.organize_ui.cleanup_cancel {
            c.store(true, Ordering::SeqCst);
        }
        cx.notify();
    }

    pub(crate) fn toggle_cleanup_item_key(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.organize_ui.cleanup_selected_keys.remove(&key) {
            self.organize_ui.cleanup_selected_keys.insert(key);
        }
        cx.notify();
    }

    pub(crate) fn select_all_cleanup_in_category(&mut self, cx: &mut Context<Self>) {
        let cat = self.organize_ui.cleanup_category;
        if let Some(ref res) = self.organize_ui.cleanup_result {
            for item in &res.items {
                if item.category == cat {
                    self.organize_ui
                        .cleanup_selected_keys
                        .insert(item.key.clone());
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn clear_cleanup_selection_in_category(&mut self, cx: &mut Context<Self>) {
        let cat = self.organize_ui.cleanup_category;
        if let Some(ref res) = self.organize_ui.cleanup_result {
            for item in &res.items {
                if item.category == cat {
                    self.organize_ui.cleanup_selected_keys.remove(&item.key);
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn request_cleanup_recycle_selected(&mut self, cx: &mut Context<Self>) {
        let Some(ref res) = self.organize_ui.cleanup_result else {
            return;
        };
        let selected_keys = &self.organize_ui.cleanup_selected_keys;
        let targets: Vec<_> = res
            .items
            .iter()
            .filter(|it| selected_keys.contains(&it.key))
            .map(|it| (it.media_id, it.path.clone(), it.is_dir, it.byte_size))
            .collect();
        if targets.is_empty() {
            self.status_notice =
                Some("Select one or more items to move to Recycle Bin".to_string());
            cx.notify();
            return;
        }
        let count = targets.len();
        let bytes: u64 = targets.iter().map(|(_, _, _, b)| *b).sum();
        let pairs = targets
            .into_iter()
            .map(|(id, path, is_dir, _)| (id, path, is_dir))
            .collect();
        let title = format!(
            "Move {count} cleanup item{} to Recycle Bin?",
            if count == 1 { "" } else { "s" }
        );
        self.request_recycle_confirm_targets(title, pairs, bytes, cx);
    }
}

pub(crate) fn render_cleanup_tab(
    shell: &mut SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let scanning = shell.organize_ui.cleanup_scanning;
    let active_cat = shell.organize_ui.cleanup_category;
    let tiny_px = shell.organize_ui.cleanup_tiny_edge_px;
    let huge_mb = shell.organize_ui.cleanup_huge_min_mb;
    let result_opt = shell.organize_ui.cleanup_result.clone();
    let recycling = shell.organize_ui.recycling;
    let thumb_edge = shell.settings.gallery.thumbnail_px;

    let (total_items, total_bytes) = if let Some(ref res) = result_opt {
        res.items.iter().fold((0usize, 0u64), |(c, b), it| {
            (c + 1, b.saturating_add(it.byte_size))
        })
    } else {
        (0, 0)
    };

    let selected_count = if let Some(ref res) = result_opt {
        res.items
            .iter()
            .filter(|it| shell.organize_ui.cleanup_selected_keys.contains(&it.key))
            .count()
    } else {
        0
    };

    let mut header_card = v_flex()
        .max_w(px(980.))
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
                .gap(px(10.))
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
                                .child(if scanning {
                                    "Scanning library for cleanup candidates…".to_string()
                                } else if result_opt.is_some() {
                                    format!(
                                        "{} cleanup candidate{} • {} reclaimable",
                                        format_count(total_items),
                                        if total_items == 1 { "" } else { "s" },
                                        format_bytes(
                                            i64::try_from(total_bytes).unwrap_or(i64::MAX)
                                        )
                                    )
                                } else {
                                    "Cleanup Finders".to_string()
                                }),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .child("Review tiny images, huge files, corrupt media, screenshots, orphaned .txt sidecars, and empty folders. Everything moves safely to the Recycle Bin."),
                        ),
                )
                .child(
                    h_flex()
                        .gap(px(8.))
                        .when(scanning, |d| {
                            d.child(org_action_btn(
                                "org-cleanup-cancel",
                                "Cancel scan",
                                IconName::X,
                                false,
                                false,
                                p,
                                cx.listener(|this, _, _, cx| this.cancel_cleanup_scan(cx)),
                            ))
                        })
                        .when(!scanning, |d| {
                            d.child(org_action_btn(
                                "org-cleanup-scan",
                                if result_opt.is_some() {
                                    "Rescan for cleanup"
                                } else {
                                    "Scan for cleanup"
                                },
                                IconName::Search,
                                true,
                                false,
                                p,
                                cx.listener(|this, _, _, cx| this.start_cleanup_scan(cx)),
                            ))
                        }),
                ),
        );

    // Adjustable presets for Tiny & Huge thresholds
    header_card = header_card.child(
        h_flex()
            .gap(px(14.))
            .flex_wrap()
            .items_center()
            .child(preset_group(
                "org-tiny-preset",
                "Tiny longest edge <",
                &[256u32, 400, 600, 800],
                tiny_px,
                |v| format!("{v} px"),
                cx,
                |this, v, cx| {
                    this.organize_ui.cleanup_tiny_edge_px = v;
                    if this.organize_ui.cleanup_result.is_some() {
                        this.start_cleanup_scan(cx);
                    } else {
                        cx.notify();
                    }
                },
            ))
            .child(preset_group(
                "org-huge-preset",
                "Huge files >=",
                &[10u64, 25, 50, 100],
                huge_mb,
                |v| format!("{v} MB"),
                cx,
                |this, v, cx| {
                    this.organize_ui.cleanup_huge_min_mb = v;
                    if this.organize_ui.cleanup_result.is_some() {
                        this.start_cleanup_scan(cx);
                    } else {
                        cx.notify();
                    }
                },
            )),
    );

    let mut stack = v_flex().w_full().gap(px(12.)).child(header_card);

    let Some(ref res) = result_opt else {
        stack = stack.child(
            v_flex()
                .p(px(32.))
                .gap(px(10.))
                .items_center()
                .justify_center()
                .rounded(radius::MEDIUM)
                .bg(p.card_bg)
                .border(BORDER)
                .border_color(p.border)
                .child(
                    Icon::new(IconName::SlidersHorizontal)
                        .size(px(32.))
                        .text_color(p.accent),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(p.text_secondary)
                        .child("Run a background cleanup scan to find low-resolution images, huge files, corrupt files, screenshots, orphaned .txt sidecars, and empty folders."),
                )
                .when(!scanning, |d| {
                    d.child(org_action_btn(
                        "org-cleanup-empty-scan",
                        "Scan for cleanup",
                        IconName::Search,
                        true,
                        false,
                        p,
                        cx.listener(|this, _, _, cx| this.start_cleanup_scan(cx)),
                    ))
                }),
        );
        return stack.into_any_element();
    };

    // Summary category card grid with item counts + reclaimable size
    let mut cat_grid = h_flex().gap(px(8.)).flex_wrap().items_stretch();
    for (ix, &cat) in CleanupCategory::ALL.iter().enumerate() {
        let (cnt, bytes) = res.counts_by_cat.get(&cat).copied().unwrap_or((0, 0));
        let active = cat == active_cat;
        let cat_icon = match cat {
            CleanupCategory::Tiny => IconName::Images,
            CleanupCategory::Huge => IconName::Layers,
            CleanupCategory::Corrupt => IconName::TriangleAlert,
            CleanupCategory::Screenshot => IconName::FileImage,
            CleanupCategory::OrphanedSidecar => IconName::FileText,
            CleanupCategory::EmptyFolder => IconName::Folder,
        };
        cat_grid = cat_grid.child(
            v_flex()
                .id(("org-clean-cat", ix))
                .role(Role::Tab)
                .aria_selected(active)
                .flex_1()
                .min_w(px(156.))
                .p(px(10.))
                .gap(px(6.))
                .rounded(radius::MEDIUM)
                .bg(if active { p.selection } else { p.card_bg })
                .border(BORDER)
                .border_color(if active { p.selection_border } else { p.border })
                .cursor_pointer()
                .hover(|s| s.bg(if active { p.selection } else { p.hover }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.organize_ui.cleanup_category = cat;
                    cx.notify();
                }))
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .child(Icon::new(cat_icon).size(icon::XS).text_color(if active {
                            p.accent
                        } else {
                            p.text_secondary
                        }))
                        .child(
                            div()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded(px(8.))
                                .bg(if active { p.card_bg } else { p.hover })
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(if cnt == 0 {
                                    p.text_tertiary
                                } else if active {
                                    p.accent
                                } else {
                                    p.text
                                })
                                .child(format_count(cnt)),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(if active { p.text } else { p.text_secondary })
                        .truncate()
                        .child(cat.label()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_tertiary)
                        .child(if bytes > 0 {
                            format_bytes(i64::try_from(bytes).unwrap_or(i64::MAX))
                        } else if cnt > 0 {
                            "Review list".to_string()
                        } else {
                            "Clean".to_string()
                        }),
                ),
        );
    }
    stack = stack.child(cat_grid);

    let cat_items: Vec<&CleanupCandidate> = res
        .items
        .iter()
        .filter(|it| it.category == active_cat)
        .collect();
    let cat_selected = cat_items
        .iter()
        .filter(|it| shell.organize_ui.cleanup_selected_keys.contains(&it.key))
        .count();

    // Category action toolbar + smart suggestion banner
    let toolbar = h_flex()
        .p(px(12.))
        .justify_between()
        .items_center()
        .flex_wrap()
        .gap(px(8.))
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
                        .child(format!(
                            "{} • {} item{} ({} selected in view, {} total selected)",
                            active_cat.label(),
                            format_count(cat_items.len()),
                            if cat_items.len() == 1 { "" } else { "s" },
                            format_count(cat_selected),
                            format_count(selected_count)
                        )),
                )
                .when_some(active_cat.hint(), |d, hint| {
                    d.child(
                        h_flex()
                            .gap(px(5.))
                            .items_center()
                            .when(active_cat == CleanupCategory::Screenshot, |h| {
                                h.child(
                                    Icon::new(IconName::TriangleAlert)
                                        .size(icon::XS)
                                        .text_color(p.accent),
                                )
                            })
                            .child(div().text_xs().text_color(p.text_secondary).child(hint)),
                    )
                }),
        )
        .child(
            h_flex()
                .gap(px(6.))
                .flex_wrap()
                .child(org_action_btn(
                    "org-clean-sel-all",
                    "Select all",
                    IconName::Check,
                    false,
                    cat_items.is_empty(),
                    p,
                    cx.listener(|this, _, _, cx| this.select_all_cleanup_in_category(cx)),
                ))
                .child(org_action_btn(
                    "org-clean-sel-clear",
                    "Clear",
                    IconName::X,
                    false,
                    cat_selected == 0,
                    p,
                    cx.listener(|this, _, _, cx| this.clear_cleanup_selection_in_category(cx)),
                ))
                .child(org_action_btn(
                    "org-clean-recycle",
                    &format!(
                        "Move selected to Recycle Bin ({})",
                        format_count(selected_count)
                    ),
                    IconName::Trash,
                    true,
                    recycling || selected_count == 0,
                    p,
                    cx.listener(|this, _, _, cx| this.request_cleanup_recycle_selected(cx)),
                )),
        );
    stack = stack.child(toolbar);

    if cat_items.is_empty() {
        stack = stack.child(
            v_flex()
                .p(px(28.))
                .gap(px(8.))
                .items_center()
                .justify_center()
                .rounded(radius::MEDIUM)
                .bg(p.card_bg)
                .border(BORDER)
                .border_color(p.border)
                .child(
                    Icon::new(IconName::Check)
                        .size(px(28.))
                        .text_color(p.accent),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(p.text_secondary)
                        .child(format!("Nothing flagged in {}.", active_cat.label())),
                ),
        );
        return stack.into_any_element();
    }

    for (ix, item) in cat_items.iter().take(150).enumerate() {
        let key = item.key.clone();
        let selected = shell.organize_ui.cleanup_selected_keys.contains(&key);
        let thumb = item.media_stub.as_ref().and_then(|stub| {
            shell.thumb_cache.as_ref().and_then(|cache| {
                cache.update(cx, |c, cx| {
                    c.get_or_request(stub, Some(&item.path), thumb_edge, cx)
                })
            })
        });
        let reveal_path = item.path.clone();
        let open_path = item.path.clone();
        let fallback_icon = match item.category {
            CleanupCategory::OrphanedSidecar => IconName::FileText,
            CleanupCategory::EmptyFolder => IconName::Folder,
            CleanupCategory::Corrupt => IconName::TriangleAlert,
            _ => IconName::FileImage,
        };

        stack = stack.child(
            h_flex()
                .id(("org-clean-row", ix))
                .p(px(10.))
                .gap(px(10.))
                .items_center()
                .rounded(radius::MEDIUM)
                .bg(if selected {
                    p.selection.opacity(0.45)
                } else {
                    p.card_bg
                })
                .border(BORDER)
                .border_color(if selected {
                    p.selection_border
                } else {
                    p.border
                })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_cleanup_item_key(key.clone(), cx);
                }))
                .child(
                    div()
                        .size(px(18.))
                        .flex_shrink_0()
                        .rounded(px(4.))
                        .border(BORDER)
                        .border_color(if selected { p.accent } else { p.border })
                        .bg(if selected {
                            p.accent
                        } else {
                            gpui::transparent_black()
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(selected, |d| {
                            d.child(
                                Icon::new(IconName::Check)
                                    .size(icon::XS)
                                    .text_color(p.accent_text),
                            )
                        }),
                )
                .child(
                    div()
                        .size(px(46.))
                        .flex_shrink_0()
                        .rounded(radius::SMALL)
                        .overflow_hidden()
                        .bg(p.hover)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(match thumb {
                            Some(im) => img(im)
                                .size_full()
                                .object_fit(ObjectFit::Cover)
                                .into_any_element(),
                            None => Icon::new(fallback_icon)
                                .size(icon::MD)
                                .text_color(p.text_tertiary)
                                .into_any_element(),
                        }),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(p.text)
                                .truncate()
                                .child(item.display_name.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .truncate()
                                .child(item.detail.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_tertiary)
                                .truncate()
                                .child(seiri_core::display_path(&item.path)),
                        ),
                )
                .child(
                    h_flex()
                        .gap(px(4.))
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(icon_action_btn(
                            ("org-clean-reveal", ix),
                            IconName::FolderOpen,
                            "Reveal in Explorer",
                            false,
                            false,
                            p,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.run_reveal_path(reveal_path.clone(), cx);
                            }),
                        ))
                        .when(!item.is_dir, |d| {
                            d.child(icon_action_btn(
                                ("org-clean-open", ix),
                                IconName::ExternalLink,
                                "Open file",
                                false,
                                false,
                                p,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.run_open_path(open_path.clone(), cx);
                                }),
                            ))
                        }),
                ),
        );
    }

    stack.into_any_element()
}

fn preset_group<T: Copy + PartialEq + 'static>(
    id_prefix: &'static str,
    label: &'static str,
    values: &[T],
    current: T,
    format_val: impl Fn(T) -> String,
    cx: &mut Context<SeiriShell>,
    on_select: fn(&mut SeiriShell, T, &mut Context<SeiriShell>),
) -> impl IntoElement {
    let p = *cx.global::<Palette>();
    let mut row = h_flex()
        .gap(px(4.))
        .items_center()
        .child(div().text_xs().text_color(p.text_secondary).child(label));
    for (ix, &val) in values.iter().enumerate() {
        let active = val == current;
        row = row.child(
            div()
                .id((id_prefix, ix))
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
                .child(format_val(val))
                .on_click(cx.listener(move |this, _, _, cx| on_select(this, val, cx))),
        );
    }
    row
}
