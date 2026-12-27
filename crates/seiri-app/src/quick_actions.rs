//! Shared quick-action metadata, execution, and overflow menu builder for both
//! the Inspector action row and the bottom floating selection bar.

use gpui::{Context, Pixels, Point, Window};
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
        QuickAction::ExportSidecar => IconName::FileText,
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
        QuickAction::ExportSidecar => "Export .txt",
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
        | QuickAction::ExportSidecar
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
        QuickAction::ExportSidecar => {
            if !pairs.is_empty() {
                shell.batch_export_sidecars(pairs, cx);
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

pub(crate) fn open_overflow_menu(
    shell: &mut SeiriShell,
    visible_actions: &[QuickAction],
    pos: Point<Pixels>,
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
    for &action in QuickAction::ALL {
        if visible_actions.contains(&action)
            || !is_action_available(action, selection_count, has_paths)
        {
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
            QuickAction::MoveToTrash | QuickAction::DeletePermanently
        ) {
            if action == QuickAction::DeletePermanently {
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

    shell.open_popover = None;
    shell.search_popup_open = false;
    shell.open_menu = Some(OpenMenu::new(pos, menu_items).with_width(px_width()));
    cx.notify();
}

const fn px_width() -> Pixels {
    gpui::px(220.)
}
