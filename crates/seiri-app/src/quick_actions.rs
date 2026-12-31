//! Shared quick-action metadata, execution, and overflow menu builder for both
//! the Inspector action row and the bottom floating selection bar.

use gpui::{Bounds, Context, Pixels, Point, Window};
use seiri_core::QuickAction;
use seiri_media::DeleteMode;
use seiri_ui::IconName;

use crate::menu::{MenuItem, OpenMenu};
use crate::shell::{ConfirmPermanentDelete, SeiriShell};
use seiri_app::library::abs_path_for;

#[must_use]
pub(crate) fn action_icon(action: QuickAction) -> IconName {
    match action {
        QuickAction::Lightbox => IconName::Maximize2,
        QuickAction::Open => IconName::ExternalLink,
        QuickAction::Favorite => IconName::Heart,
        QuickAction::Copy => IconName::Copy,
        QuickAction::Reveal => IconName::FolderOpen,
        QuickAction::FindSimilar => IconName::Sparkles,
        QuickAction::TagRetag => IconName::Tag,
        QuickAction::MoveToTrash => IconName::Trash,
        QuickAction::DeletePermanently => IconName::TrashOff,
        QuickAction::CopyJson => IconName::ClipboardCopy,
        QuickAction::OpenJson => IconName::FileCode,
        QuickAction::ClearTags => IconName::Eraser,
        QuickAction::CopyPath => IconName::Link,
    }
}

#[must_use]
pub(crate) fn action_label(
    action: QuickAction,
    selection_count: usize,
    any_unfavorited: bool,
    is_single_image: bool,
) -> &'static str {
    match action {
        QuickAction::Lightbox => "Lightbox",
        QuickAction::Open => "Open",
        QuickAction::Favorite => {
            if any_unfavorited {
                "Favorite"
            } else {
                "Unfavorite"
            }
        }
        QuickAction::Copy => {
            if selection_count == 1 && is_single_image {
                "Copy image"
            } else if selection_count > 1 {
                "Copy files"
            } else {
                "Copy file"
            }
        }
        QuickAction::Reveal => "Reveal in folder",
        QuickAction::FindSimilar => "Find Similar",
        QuickAction::TagRetag => "Tag / Retag",
        QuickAction::MoveToTrash => "Move to Trash",
        QuickAction::DeletePermanently => "Delete permanently",
        QuickAction::CopyJson => "Copy JSON",
        QuickAction::OpenJson => "Open JSON",
        QuickAction::ClearTags => "Clear tags",
        QuickAction::CopyPath => {
            if selection_count > 1 {
                "Copy paths"
            } else {
                "Copy path"
            }
        }
    }
}

#[must_use]
pub(crate) fn is_action_available(
    action: QuickAction,
    selection_count: usize,
    has_paths: bool,
) -> bool {
    if selection_count == 0 {
        return false;
    }
    if selection_count > 1 && !action.supports_multi() {
        return false;
    }
    match action {
        QuickAction::Open
        | QuickAction::Copy
        | QuickAction::Reveal
        | QuickAction::MoveToTrash
        | QuickAction::DeletePermanently
        | QuickAction::CopyJson
        | QuickAction::OpenJson
        | QuickAction::ClearTags
        | QuickAction::CopyPath => has_paths,
        QuickAction::Lightbox
        | QuickAction::Favorite
        | QuickAction::FindSimilar
        | QuickAction::TagRetag => true,
    }
}

pub(crate) fn selection_any_unfavorited(shell: &SeiriShell) -> bool {
    let selected = &shell.current_tab().selected_ids;
    shell
        .visible_items
        .iter()
        .any(|it| selected.contains(&it.id) && !it.is_favorite)
}

pub(crate) fn execute_quick_action(
    shell: &mut SeiriShell,
    action: QuickAction,
    window: &mut Window,
    cx: &mut Context<SeiriShell>,
) {
    let pairs = shell.selected_items_with_paths();
    let selected_ids: Vec<i64> = shell.current_tab().selected_ids.iter().copied().collect();
    if selected_ids.is_empty() {
        return;
    }
    match action {
        QuickAction::Lightbox => {
            if let Some(item) = shell.primary_selected_item() {
                let id = item.id;
                shell.open_lightbox_for(id, window, cx);
            }
        }
        QuickAction::Open => {
            if let Some(item) = shell.primary_selected_item().cloned()
                && let Some(path) = abs_path_for(&item, &shell.snapshot.folder_roots)
            {
                shell.run_open_path(path, cx);
            }
        }
        QuickAction::Favorite => {
            let fav = selection_any_unfavorited(shell);
            shell.batch_set_favorite(selected_ids, fav, cx);
        }
        QuickAction::Copy => {
            let paths: Vec<_> = pairs.into_iter().map(|(_, p)| p).collect();
            if !paths.is_empty() {
                shell.run_copy_paths(paths, cx);
            }
        }
        QuickAction::Reveal => {
            if let Some(item) = shell.primary_selected_item().cloned()
                && let Some(path) = abs_path_for(&item, &shell.snapshot.folder_roots)
            {
                shell.run_reveal_path(path, cx);
            }
        }
        QuickAction::FindSimilar => {
            if let Some(item) = shell.primary_selected_item().cloned() {
                shell.trigger_find_similar(&item, cx);
            }
        }
        QuickAction::TagRetag => {
            shell.start_tag_selection(selected_ids, cx);
        }
        QuickAction::MoveToTrash => {
            if !pairs.is_empty() {
                shell.run_delete(pairs, DeleteMode::Recycle, None, cx);
            }
        }
        QuickAction::DeletePermanently => {
            if !pairs.is_empty() {
                shell.confirm_delete = Some(ConfirmPermanentDelete { items: pairs });
                cx.notify();
            }
        }
        QuickAction::CopyJson => {
            if let Some(item) = shell.primary_selected_item().cloned()
                && let Some(path) = abs_path_for(&item, &shell.snapshot.folder_roots)
            {
                shell.run_copy_json_sidecar(path, cx);
            }
        }
        QuickAction::OpenJson => {
            if let Some(item) = shell.primary_selected_item().cloned()
                && let Some(path) = abs_path_for(&item, &shell.snapshot.folder_roots)
            {
                shell.run_open_json_sidecar(path, cx);
            }
        }
        QuickAction::ClearTags => {
            if !pairs.is_empty() {
                shell.confirm_clear_tags = Some(crate::shell::ConfirmClearTags { items: pairs });
                cx.notify();
            }
        }
        QuickAction::CopyPath => {
            let paths: Vec<_> = pairs.into_iter().map(|(_, p)| p).collect();
            if !paths.is_empty() {
                shell.run_copy_path_text(paths, cx);
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum OverflowPlacement {
    /// Open cleanly below the Inspector `⋯` button, right-aligned with it.
    BelowButton {
        bounds: Bounds<Pixels>,
        fallback: Point<Pixels>,
    },
    /// Open cleanly above the bottom floating bar, clear of its `⋯` button.
    AboveBar {
        bounds: Bounds<Pixels>,
        fallback: Point<Pixels>,
    },
}

pub(crate) fn open_overflow_menu(
    shell: &mut SeiriShell,
    overflow_actions: &[QuickAction],
    placement: OverflowPlacement,
    cx: &mut Context<SeiriShell>,
) {
    let selection_count = shell.current_tab().selected_ids.len();
    let pairs = shell.selected_items_with_paths();
    let has_paths = !pairs.is_empty();
    let any_unfav = selection_any_unfavorited(shell);
    let is_single_image = shell
        .primary_selected_item()
        .is_some_and(|i| i.kind == seiri_core::MediaKind::Image);
    let entity = cx.entity().downgrade();

    let mut standard = Vec::new();
    let mut destructive = Vec::new();
    for &action in overflow_actions {
        if !is_action_available(action, selection_count, has_paths) {
            continue;
        }
        let label = action_label(action, selection_count, any_unfav, is_single_image);
        let icon = action_icon(action);
        let ent = entity.clone();
        let mut item = MenuItem::action(label, Some(icon), move |window, cx| {
            let _ = ent.update(cx, |this, cx| {
                execute_quick_action(this, action, window, cx);
            });
        });
        if matches!(
            action,
            QuickAction::MoveToTrash | QuickAction::DeletePermanently | QuickAction::ClearTags
        ) {
            if matches!(
                action,
                QuickAction::DeletePermanently | QuickAction::ClearTags
            ) {
                item = item.danger();
            }
            destructive.push(item);
        } else {
            standard.push(item);
        }
    }

    let mut menu_items = standard;
    if !menu_items.is_empty() && !destructive.is_empty() {
        menu_items.push(MenuItem::Separator);
    }
    menu_items.extend(destructive);
    if menu_items.is_empty() {
        return;
    }

    let menu_w = f32::from(px_width());
    let est_h = crate::menu::estimate_menu_height(&menu_items);
    let pos = match placement {
        OverflowPlacement::BelowButton { bounds, fallback } => {
            if f32::from(bounds.size.width) > 0.0 && f32::from(bounds.size.height) > 0.0 {
                gpui::point(
                    gpui::px((f32::from(bounds.right()) - menu_w).max(8.0)),
                    gpui::px(f32::from(bounds.bottom()) + 6.0),
                )
            } else {
                gpui::point(
                    gpui::px((f32::from(fallback.x) - menu_w * 0.5).max(8.0)),
                    gpui::px(f32::from(fallback.y) + 18.0),
                )
            }
        }
        OverflowPlacement::AboveBar { bounds, fallback } => {
            if f32::from(bounds.size.width) > 0.0 && f32::from(bounds.size.height) > 0.0 {
                gpui::point(
                    gpui::px((f32::from(bounds.right()) - menu_w).max(8.0)),
                    gpui::px((f32::from(bounds.top()) - est_h - 8.0).max(8.0)),
                )
            } else {
                gpui::point(
                    gpui::px((f32::from(fallback.x) - menu_w * 0.5).max(8.0)),
                    gpui::px((f32::from(fallback.y) - est_h - 24.0).max(8.0)),
                )
            }
        }
    };

    shell.open_popover = None;
    shell.search_popup_open = false;
    shell.open_menu = Some(OpenMenu::new(pos, menu_items).with_width(px_width()));
    cx.notify();
}

const fn px_width() -> Pixels {
    gpui::px(220.)
}
