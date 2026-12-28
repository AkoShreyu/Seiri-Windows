//! Organize tab (`Phase B1` + `Phase B2`): Exact Duplicates, Perceptual Hash Near-Duplicates,
//! CLIP Visual Similar Images, Side-by-Side Review, Cleanup Finders, Smart Albums,
//! and Safe Paired-Sidecar Recycling.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, ImageFrame, InteractiveElement, IntoElement,
    MouseButton, ObjectFit, ParentElement, RenderImage, Role, ScrollHandle,
    StatefulInteractiveElement, Styled, StyledImage as _, Window, canvas, div, hsla, img, px,
};
use seiri_core::Rating;
use seiri_db::{
    DuplicateItem, ExactDuplicateGroup, SmartAlbumChip, SmartAlbumChipMode, SmartAlbumMediaType,
    TagSuggestion, phash_distance, similarity_percent,
};
use seiri_media::decode_preview_frames;
use seiri_tagger::catalog::{is_model_installed, merged_catalog};
use seiri_tagger::models_directory;
use seiri_ui::input::InputState;
use seiri_ui::scrollbar::{Scrollbar, ScrollbarMode};
use seiri_ui::tokens::{BORDER, icon, radius, space, typography};
use seiri_ui::{FluentBuilder as _, Icon, IconName, Palette, h_flex, v_flex};

use crate::organize_cleanup::render_cleanup_tab;
use crate::organize_smart_albums::render_smart_albums_tab;
use crate::settings_view::{SettingsSection, action_chip, icon_action_btn};
use crate::shell::SeiriShell;
use crate::tagging_view::ActiveTaggerJob;
use seiri_app::library::{
    CleanupCategory, CleanupScanResult, OrganizeSnapshot, PhashScanProgress,
    compute_missing_phashes, duplicate_abs_path, duplicate_to_media_item,
    ignore_near_duplicate_group, load_organize_snapshot, load_similar_groups_only,
    recycle_cleanup_candidates,
};
use seiri_app::state::{NavSection, format_bytes, format_count};
use seiri_app::thumb_cache::rgba_to_bgra;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum OrganizeTab {
    #[default]
    ExactDuplicates,
    NearDuplicates,
    Similar,
    Cleanup,
    SmartAlbums,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DuplicateReviewKind {
    NearDuplicate,
    SimilarImage,
}

#[derive(Debug, Clone)]
pub(crate) struct OrganizeConfirmRecycle {
    pub title: String,
    /// `(optional_media_id, path, is_dir)`
    pub targets: Vec<(Option<i64>, PathBuf, bool)>,
    pub total_bytes: u64,
}

pub(crate) struct OrganizeUiState {
    pub active_tab: OrganizeTab,
    pub snapshot: OrganizeSnapshot,
    pub loading: bool,
    pub recycling: bool,
    pub exact_keep_overrides: HashMap<String, HashSet<i64>>,
    pub near_threshold: u32,
    pub similar_threshold: f32,
    pub similar_loading: bool,
    pub phash_scanning: bool,
    pub phash_progress: Option<PhashScanProgress>,
    pub phash_cancel: Option<Arc<AtomicBool>>,
    pub review_target: Option<(DuplicateReviewKind, usize)>,
    pub review_images: HashMap<i64, Arc<RenderImage>>,
    pub review_loaded_key: Option<String>,
    pub confirm_recycle: Option<OrganizeConfirmRecycle>,
    pub cleanup_scanning: bool,
    pub cleanup_cancel: Option<Arc<AtomicBool>>,
    pub cleanup_result: Option<CleanupScanResult>,
    pub cleanup_category: CleanupCategory,
    pub cleanup_tiny_edge_px: u32,
    pub cleanup_huge_min_mb: u64,
    pub cleanup_selected_keys: HashSet<String>,
    pub sa_builder_open: bool,
    pub sa_name_input: Entity<InputState>,
    pub sa_tag_input: Entity<InputState>,
    pub sa_tag_draft: String,
    pub sa_tag_polarity: SmartAlbumChipMode,
    pub sa_tag_suggestions: Vec<TagSuggestion>,
    pub sa_chips: Vec<SmartAlbumChip>,
    pub sa_rating: Option<Rating>,
    pub sa_media_type: Option<SmartAlbumMediaType>,
    pub sa_favorites_only: bool,
    pub sa_preview_count: usize,
    pub sa_renaming_id: Option<i64>,
    pub sa_rename_input: Entity<InputState>,
    pub scroll: ScrollHandle,
}

impl OrganizeUiState {
    pub fn new(window: &mut Window, cx: &mut Context<SeiriShell>) -> Self {
        let sa_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. Miku Blue Hair"));
        let sa_tag_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Type tag name (supports -exclude, ~any, character:)…")
        });
        let sa_rename_input = cx.new(|cx| InputState::new(window, cx).placeholder("Album name…"));
        Self {
            active_tab: OrganizeTab::ExactDuplicates,
            snapshot: OrganizeSnapshot::default(),
            loading: false,
            recycling: false,
            exact_keep_overrides: HashMap::new(),
            near_threshold: 6,
            similar_threshold: 0.90,
            similar_loading: false,
            phash_scanning: false,
            phash_progress: None,
            phash_cancel: None,
            review_target: None,
            review_images: HashMap::new(),
            review_loaded_key: None,
            confirm_recycle: None,
            cleanup_scanning: false,
            cleanup_cancel: None,
            cleanup_result: None,
            cleanup_category: CleanupCategory::Tiny,
            cleanup_tiny_edge_px: 400,
            cleanup_huge_min_mb: 25,
            cleanup_selected_keys: HashSet::new(),
            sa_builder_open: false,
            sa_name_input,
            sa_tag_input,
            sa_tag_draft: String::new(),
            sa_tag_polarity: SmartAlbumChipMode::Include,
            sa_tag_suggestions: Vec::new(),
            sa_chips: Vec::new(),
            sa_rating: None,
            sa_media_type: None,
            sa_favorites_only: false,
            sa_preview_count: 0,
            sa_renaming_id: None,
            sa_rename_input,
            scroll: ScrollHandle::new(),
        }
    }

    pub fn clear_review_images(&mut self, cx: &mut Context<SeiriShell>) {
        self.review_loaded_key = None;
        if self.review_images.is_empty() {
            return;
        }
        let old: Vec<Arc<RenderImage>> = self.review_images.drain().map(|(_, v)| v).collect();
        cx.defer(move |cx| {
            for im in old {
                cx.drop_image(im, None);
            }
        });
    }
}

impl SeiriShell {
    pub(crate) fn refresh_organize_snapshot(&mut self, cx: &mut Context<Self>) {
        let db_path = self.db_path.clone();
        let threshold = self.organize_ui.near_threshold;
        let sim_threshold = self.organize_ui.similar_threshold;
        self.organize_ui.loading = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    load_organize_snapshot(&db_path, threshold, sim_threshold)
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                shell.organize_ui.loading = false;
                match res {
                    Ok(snap) => {
                        let valid_hashes: HashSet<String> = snap
                            .exact_groups
                            .iter()
                            .map(|g| g.content_hash.clone())
                            .collect();
                        shell
                            .organize_ui
                            .exact_keep_overrides
                            .retain(|k, _| valid_hashes.contains(k));

                        if let Some((kind, ix)) = shell.organize_ui.review_target {
                            let len = match kind {
                                DuplicateReviewKind::NearDuplicate => snap.near_groups.len(),
                                DuplicateReviewKind::SimilarImage => snap.similar_groups.len(),
                            };
                            if len == 0 {
                                shell.organize_ui.review_target = None;
                                shell.organize_ui.clear_review_images(cx);
                            } else {
                                shell.organize_ui.review_target = Some((kind, ix.min(len - 1)));
                            }
                        }
                        shell.snapshot.smart_albums = snap.smart_albums.clone();
                        shell.organize_ui.snapshot = snap;
                        if matches!(shell.current_tab().section, NavSection::Organize)
                            && shell.organize_ui.review_target.is_some()
                        {
                            shell.ensure_review_images_loaded(cx);
                        }
                    }
                    Err(err) => {
                        shell.status_notice = Some(format!("Organize load error: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn refresh_similar_groups(&mut self, cx: &mut Context<Self>) {
        let db_path = self.db_path.clone();
        let threshold = self.organize_ui.similar_threshold;
        self.organize_ui.similar_loading = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { load_similar_groups_only(&db_path, threshold) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                shell.organize_ui.similar_loading = false;
                match res {
                    Ok((indexed, total, groups)) => {
                        shell.organize_ui.snapshot.clip_indexed = indexed;
                        shell.organize_ui.snapshot.clip_total = total;
                        shell.organize_ui.snapshot.similar_groups = groups;
                        if let Some((DuplicateReviewKind::SimilarImage, ix)) =
                            shell.organize_ui.review_target
                        {
                            let len = shell.organize_ui.snapshot.similar_groups.len();
                            if len == 0 {
                                shell.organize_ui.review_target = None;
                                shell.organize_ui.clear_review_images(cx);
                            } else {
                                shell.organize_ui.review_target =
                                    Some((DuplicateReviewKind::SimilarImage, ix.min(len - 1)));
                                shell.ensure_review_images_loaded(cx);
                            }
                        }
                    }
                    Err(err) => {
                        shell.status_notice = Some(format!("Similarity cluster error: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn start_phash_scan(&mut self, cx: &mut Context<Self>) {
        if self.organize_ui.phash_scanning {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.organize_ui.phash_scanning = true;
        self.organize_ui.phash_cancel = Some(Arc::clone(&cancel));
        self.organize_ui.phash_progress = Some(PhashScanProgress {
            done: 0,
            total: self
                .organize_ui
                .snapshot
                .phash_total
                .saturating_sub(self.organize_ui.snapshot.phash_hashed),
            failed: 0,
            current_file: "Preparing image list…".to_string(),
        });
        cx.notify();

        let db_path = self.db_path.clone();
        let thumbs_dir = seiri_app::data_directory().join("thumbs");
        let (tx, rx) = mpsc::channel::<PhashScanProgress>();
        let cancel_bg = Arc::clone(&cancel);

        let bg_task = cx.background_spawn(async move {
            compute_missing_phashes(&db_path, &thumbs_dir, &cancel_bg, &mut |p| {
                let _ = tx.send(p);
            })
        });

        cx.spawn(async move |this, cx| {
            let mut task = Some(bg_task);
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let mut latest = None;
                while let Ok(p) = rx.try_recv() {
                    latest = Some(p);
                }
                let mut finished_res = None;
                if let Some(t) = task.as_mut()
                    && futures_poll_ready(t, &mut finished_res)
                {
                    task = None;
                }
                let _ = this.update(cx, |shell, cx| {
                    if let Some(prog) = latest {
                        shell.organize_ui.phash_progress = Some(prog);
                    }
                    if let Some(res) = finished_res.take() {
                        shell.organize_ui.phash_scanning = false;
                        shell.organize_ui.phash_cancel = None;
                        match res {
                            Ok((computed, failed)) => {
                                shell.status_notice = Some(if computed == 0 && failed == 0 {
                                    "All images already have perceptual hashes".to_string()
                                } else {
                                    format!(
                                        "Computed {computed} perceptual hash(es){}",
                                        if failed > 0 {
                                            format!(" ({failed} skipped)")
                                        } else {
                                            String::new()
                                        }
                                    )
                                });
                            }
                            Err(err) => {
                                shell.status_notice = Some(format!("Hash scan error: {err}"));
                            }
                        }
                        shell.refresh_organize_snapshot(cx);
                    }
                    cx.notify();
                });
                if task.is_none() {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn cancel_phash_scan(&mut self, cx: &mut Context<Self>) {
        if let Some(ref cancel) = self.organize_ui.phash_cancel {
            cancel.store(true, Ordering::SeqCst);
        }
        cx.notify();
    }

    pub(crate) fn open_review(
        &mut self,
        kind: DuplicateReviewKind,
        idx: usize,
        cx: &mut Context<Self>,
    ) {
        let len = match kind {
            DuplicateReviewKind::NearDuplicate => self.organize_ui.snapshot.near_groups.len(),
            DuplicateReviewKind::SimilarImage => self.organize_ui.snapshot.similar_groups.len(),
        };
        if idx >= len {
            return;
        }
        self.organize_ui.review_target = Some((kind, idx));
        self.organize_ui.clear_review_images(cx);
        self.ensure_review_images_loaded(cx);
        cx.notify();
    }

    pub(crate) fn close_review(&mut self, cx: &mut Context<Self>) {
        self.organize_ui.review_target = None;
        self.organize_ui.clear_review_images(cx);
        cx.notify();
    }

    pub(crate) fn ensure_review_images_loaded(&mut self, cx: &mut Context<Self>) {
        let Some((kind, idx)) = self.organize_ui.review_target else {
            return;
        };
        let (key, group_items): (String, &[DuplicateItem]) = match kind {
            DuplicateReviewKind::NearDuplicate => {
                let Some(g) = self.organize_ui.snapshot.near_groups.get(idx) else {
                    return;
                };
                (g.group_key.clone(), &g.items)
            }
            DuplicateReviewKind::SimilarImage => {
                let Some(g) = self.organize_ui.snapshot.similar_groups.get(idx) else {
                    return;
                };
                (g.group_key.clone(), &g.items)
            }
        };
        if self.organize_ui.review_loaded_key.as_deref() == Some(&key) {
            return;
        }
        let targets: Vec<(i64, PathBuf)> = group_items
            .iter()
            .take(4)
            .filter_map(|it| {
                duplicate_abs_path(it, &self.organize_ui.snapshot.folder_roots)
                    .map(|p| (it.media_id, p))
            })
            .collect();
        self.organize_ui.clear_review_images(cx);
        self.organize_ui.review_loaded_key = Some(key.clone());

        cx.spawn(async move |this, cx| {
            let decoded = cx
                .background_spawn(async move {
                    let mut out = Vec::with_capacity(targets.len());
                    for (id, path) in targets {
                        if let Ok(frames) = decode_preview_frames(&path, 960)
                            && let Some(first) = frames.into_iter().next()
                        {
                            let bgra = rgba_to_bgra(&first.rgba);
                            if let Ok(frame) = ImageFrame::from_bgra(
                                first.width,
                                first.height,
                                bgra,
                                Duration::ZERO,
                            ) {
                                out.push((id, Arc::new(RenderImage::from_frames(vec![frame]))));
                            }
                        }
                    }
                    out
                })
                .await;

            let _ = this.update(cx, |shell, cx| {
                if shell.organize_ui.review_loaded_key.as_deref() == Some(&key) {
                    shell.organize_ui.clear_review_images(cx);
                    shell.organize_ui.review_loaded_key = Some(key);
                    for (id, im) in decoded {
                        shell.organize_ui.review_images.insert(id, im);
                    }
                    cx.notify();
                } else {
                    cx.defer(move |cx| {
                        for (_, im) in decoded {
                            cx.drop_image(im, None);
                        }
                    });
                }
            });
        })
        .detach();
    }

    pub(crate) fn toggle_exact_keep(
        &mut self,
        group_hash: &str,
        best_id: i64,
        media_id: i64,
        all_ids: &[i64],
        cx: &mut Context<Self>,
    ) {
        let entry = self
            .organize_ui
            .exact_keep_overrides
            .entry(group_hash.to_string())
            .or_insert_with(|| {
                let mut set = HashSet::new();
                set.insert(best_id);
                set
            });
        if entry.contains(&media_id) {
            if entry.len() > 1 {
                entry.remove(&media_id);
            } else {
                self.status_notice = Some("Keep at least one copy in the group".to_string());
            }
        } else if all_ids.contains(&media_id) {
            entry.insert(media_id);
        }
        cx.notify();
    }

    pub(crate) fn request_recycle_confirm(
        &mut self,
        title: String,
        items: Vec<(i64, PathBuf, u64)>,
        cx: &mut Context<Self>,
    ) {
        let total_bytes = items.iter().map(|(_, _, b)| *b).sum();
        let targets = items
            .into_iter()
            .map(|(id, p, _)| (Some(id), p, false))
            .collect();
        self.request_recycle_confirm_targets(title, targets, total_bytes, cx);
    }

    pub(crate) fn request_recycle_confirm_targets(
        &mut self,
        title: String,
        targets: Vec<(Option<i64>, PathBuf, bool)>,
        total_bytes: u64,
        cx: &mut Context<Self>,
    ) {
        if targets.is_empty() {
            self.status_notice = Some("No items marked for Recycle Bin".to_string());
            cx.notify();
            return;
        }
        self.organize_ui.confirm_recycle = Some(OrganizeConfirmRecycle {
            title,
            targets,
            total_bytes,
        });
        cx.notify();
    }

    pub(crate) fn execute_confirmed_organize_recycle(&mut self, cx: &mut Context<Self>) {
        let Some(confirm) = self.organize_ui.confirm_recycle.take() else {
            return;
        };
        if self.organize_ui.recycling || confirm.targets.is_empty() {
            return;
        }
        self.organize_ui.recycling = true;
        cx.notify();

        let db_path = self.db_path.clone();
        let targets = confirm.targets;
        let recycled_paths: HashSet<PathBuf> = targets
            .iter()
            .map(|(_, p, _)| seiri_core::strip_verbatim_path(p))
            .collect();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { recycle_cleanup_candidates(&db_path, &targets) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                shell.organize_ui.recycling = false;
                match res {
                    Ok((removed_items, recycled_files)) => {
                        shell.status_notice = Some(format!(
                            "Moved {removed_items} item(s) ({recycled_files} total file(s)/folder(s) incl. sidecars) to Recycle Bin"
                        ));
                        // Prune recycled entries out of any open Cleanup scan immediately.
                        if let Some(ref mut clean) = shell.organize_ui.cleanup_result {
                            clean.items.retain(|it| !recycled_paths.contains(&it.path));
                            clean.counts_by_cat.clear();
                            for &cat in CleanupCategory::ALL {
                                clean.counts_by_cat.insert(cat, (0, 0));
                            }
                            for it in &clean.items {
                                let e = clean.counts_by_cat.entry(it.category).or_insert((0, 0));
                                e.0 += 1;
                                e.1 = e.1.saturating_add(it.byte_size);
                            }
                            let valid: HashSet<String> =
                                clean.items.iter().map(|i| i.key.clone()).collect();
                            shell
                                .organize_ui
                                .cleanup_selected_keys
                                .retain(|k| valid.contains(k));
                        }
                    }
                    Err(err) => {
                        shell.status_notice = Some(format!("Recycle failed: {err}"));
                    }
                }
                shell.organize_ui.clear_review_images(cx);
                shell.reload_active_tab(cx);
                shell.refresh_organize_snapshot(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn ignore_review_group(
        &mut self,
        kind: DuplicateReviewKind,
        idx: usize,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<i64> = match kind {
            DuplicateReviewKind::NearDuplicate => {
                let Some(g) = self.organize_ui.snapshot.near_groups.get(idx) else {
                    return;
                };
                g.items.iter().map(|it| it.media_id).collect()
            }
            DuplicateReviewKind::SimilarImage => {
                let Some(g) = self.organize_ui.snapshot.similar_groups.get(idx) else {
                    return;
                };
                g.items.iter().map(|it| it.media_id).collect()
            }
        };
        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { ignore_near_duplicate_group(&db_path, &ids) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(()) => {
                        shell.status_notice = Some(match kind {
                            DuplicateReviewKind::NearDuplicate => {
                                "Marked group as not duplicates".to_string()
                            }
                            DuplicateReviewKind::SimilarImage => {
                                "Ignored similarity group".to_string()
                            }
                        });
                        shell.organize_ui.clear_review_images(cx);
                        shell.refresh_organize_snapshot(cx);
                    }
                    Err(err) => {
                        shell.status_notice = Some(format!("Ignore failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn futures_poll_ready<T: Unpin + 'static>(task: &mut gpui::Task<T>, out: &mut Option<T>) -> bool {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context as StdContext, Poll, Waker};

    let waker = Waker::noop();
    let mut cx = StdContext::from_waker(waker);
    match Pin::new(task).poll(&mut cx) {
        Poll::Ready(val) => {
            *out = Some(val);
            true
        }
        Poll::Pending => false,
    }
}

fn keep_set_for_exact_group(
    group: &ExactDuplicateGroup,
    overrides: &HashMap<String, HashSet<i64>>,
) -> HashSet<i64> {
    if let Some(custom) = overrides.get(&group.content_hash) {
        let mut valid: HashSet<i64> = custom
            .iter()
            .copied()
            .filter(|id| group.items.iter().any(|it| it.media_id == *id))
            .collect();
        if !valid.is_empty() {
            return valid;
        }
        valid.insert(group.best_media_id);
        return valid;
    }
    let mut default = HashSet::new();
    default.insert(group.best_media_id);
    default
}

pub(crate) fn render_organize_view(
    shell: &mut SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let exact_count = shell.organize_ui.snapshot.exact_groups.len();
    let near_count = shell.organize_ui.snapshot.near_groups.len();
    let sim_count = shell.organize_ui.snapshot.similar_groups.len();
    let clean_count = shell
        .organize_ui
        .cleanup_result
        .as_ref()
        .map(|r| r.items.len());
    let sa_count = shell.organize_ui.snapshot.smart_albums.len();
    let active_tab = shell.organize_ui.active_tab;

    let subnav = h_flex()
        .w_full()
        .gap(px(2.))
        .items_end()
        .border_b(BORDER)
        .border_color(p.border)
        .child(organize_tab_item(
            "org-tab-exact",
            "Exact Duplicates",
            Some(exact_count),
            active_tab == OrganizeTab::ExactDuplicates,
            p,
            cx.listener(|this, _, _, cx| {
                this.organize_ui.active_tab = OrganizeTab::ExactDuplicates;
                this.close_review(cx);
            }),
        ))
        .child(organize_tab_item(
            "org-tab-near",
            "Near-Duplicates",
            Some(near_count),
            active_tab == OrganizeTab::NearDuplicates,
            p,
            cx.listener(|this, _, _, cx| {
                this.organize_ui.active_tab = OrganizeTab::NearDuplicates;
                this.close_review(cx);
            }),
        ))
        .child(organize_tab_item(
            "org-tab-similar",
            "Similar",
            Some(sim_count),
            active_tab == OrganizeTab::Similar,
            p,
            cx.listener(|this, _, _, cx| {
                this.organize_ui.active_tab = OrganizeTab::Similar;
                this.close_review(cx);
            }),
        ))
        .child(organize_tab_item(
            "org-tab-cleanup",
            "Cleanup",
            clean_count,
            active_tab == OrganizeTab::Cleanup,
            p,
            cx.listener(|this, _, _, cx| {
                this.organize_ui.active_tab = OrganizeTab::Cleanup;
                this.close_review(cx);
            }),
        ))
        .child(organize_tab_item(
            "org-tab-smart",
            "Smart Albums",
            Some(sa_count),
            active_tab == OrganizeTab::SmartAlbums,
            p,
            cx.listener(|this, _, _, cx| {
                this.organize_ui.active_tab = OrganizeTab::SmartAlbums;
                this.close_review(cx);
                this.refresh_smart_albums(cx);
            }),
        ));

    let body: AnyElement = match active_tab {
        OrganizeTab::ExactDuplicates => render_exact_duplicates(shell, p, cx),
        OrganizeTab::NearDuplicates => {
            if let Some((DuplicateReviewKind::NearDuplicate, review_ix)) =
                shell.organize_ui.review_target
            {
                render_similarity_review(
                    shell,
                    DuplicateReviewKind::NearDuplicate,
                    review_ix,
                    p,
                    cx,
                )
            } else {
                render_near_duplicates_list(shell, p, cx)
            }
        }
        OrganizeTab::Similar => {
            if let Some((DuplicateReviewKind::SimilarImage, review_ix)) =
                shell.organize_ui.review_target
            {
                render_similarity_review(shell, DuplicateReviewKind::SimilarImage, review_ix, p, cx)
            } else {
                render_similar_tab(shell, p, cx)
            }
        }
        OrganizeTab::Cleanup => render_cleanup_tab(shell, p, cx),
        OrganizeTab::SmartAlbums => render_smart_albums_tab(shell, p, cx),
    };

    let content = v_flex()
        .id("organize-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&shell.organize_ui.scroll)
        .p(px(22.))
        .items_center()
        .child(
            v_flex()
                .w_full()
                .max_w(px(1140.))
                .gap(space::LG)
                .child(
                    v_flex()
                        .w_full()
                        .gap(px(10.))
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .gap(space::MD)
                                .child(
                                    v_flex()
                                        .gap(px(2.))
                                        .child(
                                            typography::TITLE
                                                .apply(div())
                                                .text_color(p.text)
                                                .child("Organize"),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(p.text_secondary)
                                                .child("Find exact, near-duplicate, and visually similar media, clean up clutter, and curate Smart Albums. Removed files move to the Recycle Bin."),
                                        ),
                                )
                                .child(action_chip(
                                    "org-refresh",
                                    if shell.organize_ui.loading {
                                        "Refreshing…"
                                    } else {
                                        "Refresh"
                                    },
                                    IconName::RefreshCw,
                                    false,
                                    p,
                                    cx.listener(|this, _, _, cx| this.refresh_organize_snapshot(cx)),
                                )),
                        )
                        .child(subnav),
                )
                .child(body),
        );

    div()
        .relative()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(content)
        .child(Scrollbar::vertical(
            "organize-bar",
            &shell.organize_ui.scroll,
            ScrollbarMode::Hover,
        ))
        .when_some(shell.organize_ui.confirm_recycle.as_ref(), |d, confirm| {
            d.child(render_recycle_confirm_modal(
                confirm,
                shell.organize_ui.recycling,
                p,
                cx,
            ))
        })
        .into_any_element()
}

fn render_exact_duplicates(
    shell: &mut SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let groups = shell.organize_ui.snapshot.exact_groups.clone();
    let folder_roots = shell.organize_ui.snapshot.folder_roots.clone();
    let folder_names = shell.organize_ui.snapshot.folder_names.clone();
    let overrides = shell.organize_ui.exact_keep_overrides.clone();
    let recycling = shell.organize_ui.recycling;
    let thumb_edge = shell.settings.gallery.thumbnail_px;

    let mut total_dup_files = 0usize;
    let mut total_reclaimable = 0u64;
    let mut all_non_kept: Vec<(i64, PathBuf, u64)> = Vec::new();

    for group in &groups {
        let keep_set = keep_set_for_exact_group(group, &overrides);
        for item in &group.items {
            if !keep_set.contains(&item.media_id) {
                total_dup_files += 1;
                let sz = u64::try_from(item.byte_size.max(0)).unwrap_or(0);
                total_reclaimable += sz;
                if let Some(abs) = duplicate_abs_path(item, &folder_roots) {
                    all_non_kept.push((item.media_id, abs, sz));
                }
            }
        }
    }

    let has_overrides = !overrides.is_empty();
    let summary_card = h_flex()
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
                .gap(px(2.))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child(if groups.is_empty() {
                            "No exact duplicates found".to_string()
                        } else {
                            format!(
                                "{} duplicate group{} • {} extra file{}",
                                format_count(groups.len()),
                                if groups.len() == 1 { "" } else { "s" },
                                format_count(total_dup_files),
                                if total_dup_files == 1 { "" } else { "s" }
                            )
                        }),
                )
                .child(div().text_xs().text_color(p.text_secondary).child(format!(
                    "{} reclaimable • Best-pick keeps highest resolution, least compressed, tagged copies",
                    format_bytes(i64::try_from(total_reclaimable).unwrap_or(i64::MAX))
                ))),
        )
        .child(
            h_flex()
                .gap(px(8.))
                .flex_wrap()
                .when(has_overrides && !groups.is_empty(), |d| {
                    d.child(org_action_btn(
                        "org-exact-auto-best",
                        "Auto-select best",
                        IconName::Sparkles,
                        false,
                        false,
                        p,
                        cx.listener(|this, _, _, cx| {
                            this.organize_ui.exact_keep_overrides.clear();
                            cx.notify();
                        }),
                    ))
                })
                .when(!all_non_kept.is_empty(), |d| {
                    let payload = all_non_kept.clone();
                    let count = payload.len();
                    d.child(org_action_btn(
                        "org-recycle-all-exact",
                        &format!("Recycle all non-best ({})", format_count(count)),
                        IconName::Trash,
                        true,
                        recycling,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            this.request_recycle_confirm(
                                format!(
                                    "Move {} non-best duplicate file{} to Recycle Bin?",
                                    format_count(payload.len()),
                                    if payload.len() == 1 { "" } else { "s" }
                                ),
                                payload.clone(),
                                cx,
                            );
                        }),
                    ))
                }),
        );

    let mut stack = v_flex().w_full().gap(px(12.)).child(summary_card);

    if groups.is_empty() {
        stack = stack.child(
            v_flex()
                .p(px(32.))
                .gap(px(8.))
                .items_center()
                .justify_center()
                .rounded(radius::MEDIUM)
                .bg(p.card_bg)
                .border(BORDER)
                .border_color(p.border)
                .child(
                    Icon::new(IconName::CopyCheck)
                        .size(px(32.))
                        .text_color(p.accent),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child("Your library has no byte-identical duplicates"),
                ),
        );
        return stack.into_any_element();
    }

    for (g_ix, group) in groups.iter().take(100).enumerate() {
        let keep_set = keep_set_for_exact_group(group, &overrides);
        let all_ids: Vec<i64> = group.items.iter().map(|it| it.media_id).collect();
        let mut group_recycle: Vec<(i64, PathBuf, u64)> = Vec::new();
        let mut group_reclaim = 0u64;
        for item in &group.items {
            if !keep_set.contains(&item.media_id) {
                let sz = u64::try_from(item.byte_size.max(0)).unwrap_or(0);
                group_reclaim += sz;
                if let Some(abs) = duplicate_abs_path(item, &folder_roots) {
                    group_recycle.push((item.media_id, abs, sz));
                }
            }
        }

        let mut card = v_flex()
            .p(px(14.))
            .gap(px(8.))
            .rounded(radius::MEDIUM)
            .bg(p.card_bg)
            .border(BORDER)
            .border_color(p.border)
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .items_baseline()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child(format!("{} copies", group.items.len())),
                            )
                            .child(div().text_xs().text_color(p.text_secondary).child(format!(
                                "{} reclaimable",
                                format_bytes(i64::try_from(group_reclaim).unwrap_or(i64::MAX))
                            ))),
                    )
                    .child(org_action_btn(
                        ("org-exact-rec", g_ix),
                        &format!("Recycle duplicates ({})", group_recycle.len()),
                        IconName::Trash,
                        false,
                        recycling || group_recycle.is_empty(),
                        p,
                        cx.listener(move |this, _, _, cx| {
                            this.request_recycle_confirm(
                                format!(
                                    "Move {} duplicate file{} to Recycle Bin?",
                                    group_recycle.len(),
                                    if group_recycle.len() == 1 { "" } else { "s" }
                                ),
                                group_recycle.clone(),
                                cx,
                            );
                        }),
                    )),
            );

        let mut copies_grid = h_flex().gap(px(8.)).flex_wrap().items_stretch();
        for (i_ix, item) in group.items.iter().enumerate() {
            let abs = duplicate_abs_path(item, &folder_roots);
            let media_stub = duplicate_to_media_item(item);
            let thumb = shell.thumb_cache.as_ref().and_then(|cache| {
                cache.update(cx, |c, cx| {
                    c.get_or_request(&media_stub, abs.as_deref(), thumb_edge, cx)
                })
            });
            let is_best = item.media_id == group.best_media_id;
            let is_kept = keep_set.contains(&item.media_id);
            let hash_key = group.content_hash.clone();
            let best_id = group.best_media_id;
            let mid = item.media_id;
            let ids_clone = all_ids.clone();
            let folder_label = item
                .folder_id
                .and_then(|fid| folder_names.get(&fid))
                .cloned()
                .unwrap_or_else(|| "Library".to_string());
            let clean_rel = seiri_core::strip_verbatim_str(&item.rel_path);
            let res_str = match (item.width, item.height) {
                (Some(w), Some(h)) => format!("{w}×{h}"),
                _ => "—".to_string(),
            };
            let abs_open = abs.clone();

            copies_grid = copies_grid.child(
                h_flex()
                    .flex_1()
                    .min_w(px(420.))
                    .p(px(8.))
                    .gap(px(10.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .bg(if is_kept {
                        p.selection.opacity(0.35)
                    } else {
                        p.tile_bg
                    })
                    .border(BORDER)
                    .border_color(if is_kept {
                        p.selection_border
                    } else {
                        p.border
                    })
                    .child(
                        div()
                            .size(px(64.))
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
                                None => Icon::new(IconName::FileImage)
                                    .size(icon::MD)
                                    .text_color(p.text_tertiary)
                                    .into_any_element(),
                            }),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .items_center()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(p.text)
                                            .truncate()
                                            .child(item.file_name.clone()),
                                    )
                                    .when(is_best, |d| {
                                        d.child(
                                            div()
                                                .px(px(6.))
                                                .py(px(1.))
                                                .rounded(px(8.))
                                                .bg(hsla(0.36, 0.55, 0.45, 0.20))
                                                .border(BORDER)
                                                .border_color(hsla(0.36, 0.55, 0.55, 0.45))
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(hsla(0.36, 0.65, 0.68, 1.0))
                                                .child("Keep (Best)"),
                                        )
                                    }),
                            )
                            .child(
                                h_flex().gap(px(4.)).flex_wrap().items_center().children(
                                    [
                                        res_str,
                                        format_bytes(item.byte_size),
                                        item.ext.to_ascii_uppercase(),
                                        format!("{} tags", item.tag_count),
                                        folder_label,
                                    ]
                                    .into_iter()
                                    .map(|pill| {
                                        div()
                                            .px(px(5.))
                                            .py(px(1.))
                                            .rounded(px(6.))
                                            .bg(p.hover)
                                            .text_xs()
                                            .text_color(p.text_secondary)
                                            .child(pill)
                                    }),
                                ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.text_tertiary)
                                    .truncate()
                                    .child(clean_rel),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .items_center()
                            .when_some(abs_open, |d, path| {
                                d.child(icon_action_btn(
                                    ("org-exact-open", g_ix * 1000 + i_ix),
                                    IconName::ExternalLink,
                                    "Open file",
                                    false,
                                    false,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        this.run_open_path(path.clone(), cx);
                                    }),
                                ))
                            })
                            .child(
                                h_flex()
                                    .id(("org-exact-keep", g_ix * 1000 + i_ix))
                                    .role(Role::Button)
                                    .h(px(28.))
                                    .px(px(10.))
                                    .gap(px(5.))
                                    .items_center()
                                    .rounded(radius::SMALL)
                                    .bg(if is_kept {
                                        p.selection
                                    } else {
                                        p.danger.opacity(0.14)
                                    })
                                    .border(BORDER)
                                    .border_color(if is_kept {
                                        p.selection_border
                                    } else {
                                        p.danger.opacity(0.45)
                                    })
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(if is_kept { p.accent } else { p.danger })
                                    .cursor_pointer()
                                    .child(
                                        Icon::new(if is_kept {
                                            IconName::Check
                                        } else {
                                            IconName::Trash
                                        })
                                        .size(icon::XS),
                                    )
                                    .child(if is_kept { "Keep" } else { "Recycle" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_exact_keep(
                                            &hash_key, best_id, mid, &ids_clone, cx,
                                        );
                                    })),
                            ),
                    ),
            );
        }
        card = card.child(copies_grid);
        stack = stack.child(card);
    }

    stack.into_any_element()
}

fn render_near_duplicates_list(
    shell: &mut SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let hashed = shell.organize_ui.snapshot.phash_hashed;
    let total = shell.organize_ui.snapshot.phash_total;
    let scanning = shell.organize_ui.phash_scanning;
    let threshold = shell.organize_ui.near_threshold;
    let groups = shell.organize_ui.snapshot.near_groups.clone();
    let potential_bytes: u64 = groups.iter().map(|g| g.reclaimable_bytes).sum();
    let thumb_edge = shell.settings.gallery.thumbnail_px;

    let unhashed = total.saturating_sub(hashed);
    let scan_pct = if total > 0 {
        if let Some(ref prog) = shell.organize_ui.phash_progress
            && scanning
            && prog.total > 0
        {
            ((prog.done as f32 / prog.total as f32) * 100.0).clamp(0.0, 100.0)
        } else {
            ((hashed as f32 / total as f32) * 100.0).clamp(0.0, 100.0)
        }
    } else {
        100.0
    };

    let thresh_label = if threshold <= 3 {
        format!("Strict ({threshold} bits)")
    } else if threshold <= 7 {
        format!("Balanced ({threshold} bits)")
    } else {
        format!("Loose ({threshold} bits)")
    };

    let track_bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
    let track_paint = track_bounds.clone();
    let frac = ((threshold.clamp(2, 12) - 2) as f32 / 10.0).clamp(0.0, 1.0);

    let mut controls_card = v_flex()
        .w_full()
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
                .flex_wrap()
                .gap(px(10.))
                .child(
                    v_flex()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(if scanning {
                                    if let Some(ref prog) = shell.organize_ui.phash_progress {
                                        format!(
                                            "Computing perceptual hashes • {} / {}",
                                            format_count(prog.done),
                                            format_count(prog.total)
                                        )
                                    } else {
                                        "Computing perceptual hashes…".to_string()
                                    }
                                } else {
                                    format!(
                                        "{} of {} images hashed • {} near-duplicate group{}",
                                        format_count(hashed),
                                        format_count(total),
                                        format_count(groups.len()),
                                        if groups.len() == 1 { "" } else { "s" }
                                    )
                                }),
                        )
                        .child(div().text_xs().text_color(p.text_secondary).child(
                            if scanning {
                                shell
                                    .organize_ui
                                    .phash_progress
                                    .as_ref()
                                    .map(|pr| pr.current_file.clone())
                                    .unwrap_or_default()
                            } else {
                                format!(
                                    "{} potential savings • Click any group for side-by-side comparison",
                                    format_bytes(i64::try_from(potential_bytes).unwrap_or(i64::MAX))
                                )
                            },
                        )),
                )
                .child(
                    h_flex()
                        .gap(px(8.))
                        .when(scanning, |d| {
                            d.child(org_action_btn(
                                "org-phash-cancel",
                                "Cancel",
                                IconName::X,
                                false,
                                false,
                                p,
                                cx.listener(|this, _, _, cx| this.cancel_phash_scan(cx)),
                            ))
                        })
                        .when(!scanning, |d| {
                            d.child(org_action_btn(
                                "org-phash-scan",
                                &if unhashed > 0 {
                                    format!("Scan perceptual hashes ({})", format_count(unhashed))
                                } else {
                                    "All images hashed".to_string()
                                },
                                IconName::Sparkles,
                                unhashed > 0,
                                unhashed == 0,
                                p,
                                cx.listener(|this, _, _, cx| this.start_phash_scan(cx)),
                            ))
                        }),
                ),
        );

    if scanning || (total > 0 && hashed < total) {
        controls_card = controls_card.child(
            div()
                .w_full()
                .h(px(5.))
                .rounded_full()
                .bg(p.hover)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .rounded_full()
                        .w(gpui::relative(scan_pct / 100.0))
                        .bg(p.accent),
                ),
        );
    }

    controls_card = controls_card.child(
        h_flex()
            .gap(px(10.))
            .items_center()
            .flex_wrap()
            .child(
                div()
                    .text_xs()
                    .text_color(p.text_secondary)
                    .child("Sensitivity"),
            )
            .child(
                div()
                    .id("org-thresh-dec")
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(radius::SMALL)
                    .bg(p.hover)
                    .text_xs()
                    .text_color(p.text)
                    .cursor_pointer()
                    .child("−")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let next = threshold.saturating_sub(1).max(2);
                        if next != threshold {
                            this.organize_ui.near_threshold = next;
                            this.refresh_organize_snapshot(cx);
                        }
                    })),
            )
            .child(
                div()
                    .id("org-thresh-track")
                    .relative()
                    .w(px(200.))
                    .h(px(16.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            let b = track_bounds.get();
                            if f32::from(b.size.width) > 1.0 {
                                let t = ((f32::from(ev.position.x - b.left()))
                                    / f32::from(b.size.width))
                                .clamp(0.0, 1.0);
                                let next = (2.0 + t * 10.0).round() as u32;
                                let next = next.clamp(2, 12);
                                if next != threshold {
                                    this.organize_ui.near_threshold = next;
                                    this.refresh_organize_snapshot(cx);
                                }
                            }
                        }),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(6.))
                            .rounded_full()
                            .bg(p.hover)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .w(gpui::relative(frac))
                                    .bg(p.accent),
                            ),
                    )
                    .child(
                        canvas(move |b, _, _| track_paint.set(b), |_, _, _, _| {})
                            .absolute()
                            .inset_0(),
                    ),
            )
            .child(
                div()
                    .id("org-thresh-inc")
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(radius::SMALL)
                    .bg(p.hover)
                    .text_xs()
                    .text_color(p.text)
                    .cursor_pointer()
                    .child("+")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let next = (threshold + 1).min(12);
                        if next != threshold {
                            this.organize_ui.near_threshold = next;
                            this.refresh_organize_snapshot(cx);
                        }
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(p.text)
                    .child(thresh_label),
            ),
    );

    let mut stack = v_flex().w_full().gap(px(12.)).child(controls_card);

    if groups.is_empty() {
        let empty_msg = if hashed == 0 && total > 0 {
            "Scan perceptual hashes to detect cropped, resized, or re-compressed near-duplicates."
        } else {
            "No near-duplicates found at the current sensitivity threshold."
        };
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
                    Icon::new(IconName::Layers)
                        .size(px(32.))
                        .text_color(p.accent),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(p.text_secondary)
                        .child(empty_msg),
                )
                .when(hashed == 0 && total > 0 && !scanning, |d| {
                    d.child(org_action_btn(
                        "org-phash-empty-scan",
                        "Compute perceptual hashes",
                        IconName::Sparkles,
                        true,
                        false,
                        p,
                        cx.listener(|this, _, _, cx| this.start_phash_scan(cx)),
                    ))
                }),
        );
        return stack.into_any_element();
    }

    let mut cards_grid = h_flex().gap(px(10.)).flex_wrap().items_stretch();
    for (g_ix, group) in groups.iter().take(100).enumerate() {
        let sim_pct = similarity_percent(group.max_distance);
        cards_grid = cards_grid.child(render_similarity_group_card(
            shell,
            DuplicateReviewKind::NearDuplicate,
            g_ix,
            format!("{sim_pct}% similar"),
            group.best_media_id,
            group.reclaimable_bytes,
            &group.items,
            thumb_edge,
            p,
            cx,
        ));
    }
    stack = stack.child(cards_grid);

    stack.into_any_element()
}

fn render_similar_tab(
    shell: &mut SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let indexed = shell.organize_ui.snapshot.clip_indexed;
    let total = shell.organize_ui.snapshot.clip_total;
    let groups = shell.organize_ui.snapshot.similar_groups.clone();
    let threshold = shell.organize_ui.similar_threshold.clamp(0.82, 0.98);
    let sim_loading = shell.organize_ui.similar_loading;
    let thumb_edge = shell.settings.gallery.thumbnail_px;
    let potential_bytes: u64 = groups.iter().map(|g| g.reclaimable_bytes).sum();

    let models_dir = models_directory(&seiri_app::data_directory());
    let catalog = merged_catalog(&shell.settings.tagger.custom_models);
    let clip_entry = catalog
        .iter()
        .find(|m| m.id == "clip-vit-b32-openai")
        .cloned();
    let clip_installed = clip_entry
        .as_ref()
        .is_some_and(|e| is_model_installed(&models_dir, e));
    let clip_downloading = shell
        .tagger_ui
        .downloads
        .get("clip-vit-b32-openai")
        .cloned();
    let clip_job_running = shell.tagger_ui.running_job == Some(ActiveTaggerJob::ClipEmbedding);
    let any_tagger_busy = shell.tagger_ui.running_job.is_some();
    let unindexed = total.saturating_sub(indexed);

    let thresh_label = if threshold >= 0.94 {
        format!("Strict ({:.2})", threshold)
    } else if threshold >= 0.88 {
        format!("Balanced ({:.2})", threshold)
    } else {
        format!("Broad ({:.2})", threshold)
    };

    let track_bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
    let track_paint = track_bounds.clone();
    let frac = ((threshold - 0.82) / 0.16).clamp(0.0, 1.0);

    let status_headline = if let Some(ref dl) = clip_downloading {
        let bytes = format_bytes(i64::try_from(dl.received).unwrap_or(i64::MAX));
        match dl.total {
            Some(t) if t > 0 => {
                let pct = ((dl.received as f64 / t as f64) * 100.0).clamp(0.0, 100.0);
                format!("Downloading CLIP ViT-B/32: {bytes} ({pct:.0}%)")
            }
            _ => format!("Downloading CLIP ViT-B/32: {bytes}"),
        }
    } else if clip_job_running && let Some(ref prog) = shell.tagger_ui.progress {
        format!(
            "Computing CLIP embeddings • {} / {}",
            format_count(prog.done),
            format_count(prog.total)
        )
    } else {
        format!(
            "{} of {} images indexed for similarity • {} similar group{}",
            format_count(indexed),
            format_count(total),
            format_count(groups.len()),
            if groups.len() == 1 { "" } else { "s" }
        )
    };

    let status_subline = if !clip_installed && clip_downloading.is_none() {
        "Download CLIP ViT-B/32 (~340 MB) to enable semantic visual similarity clustering."
            .to_string()
    } else if clip_job_running {
        shell
            .tagger_ui
            .progress
            .as_ref()
            .map(|pr| pr.current_file.clone())
            .unwrap_or_default()
    } else if sim_loading {
        "Clustering visual embeddings in background…".to_string()
    } else {
        format!(
            "{} potential savings • Click any group for side-by-side comparison",
            format_bytes(i64::try_from(potential_bytes).unwrap_or(i64::MAX))
        )
    };

    let mut controls_card = v_flex()
        .w_full()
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
                .flex_wrap()
                .gap(px(10.))
                .child(
                    v_flex()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(status_headline),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .truncate()
                                .child(status_subline),
                        ),
                )
                .child(
                    h_flex()
                        .gap(px(8.))
                        .flex_wrap()
                        .when(!clip_installed && clip_downloading.is_none(), |d| {
                            d.when_some(clip_entry.clone(), |row, entry| {
                                row.child(org_action_btn(
                                    "org-sim-dl-clip",
                                    "Download CLIP",
                                    IconName::Download,
                                    true,
                                    false,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        this.start_model_download(entry.clone(), cx);
                                    }),
                                ))
                            })
                            .child(org_action_btn(
                                "org-sim-open-settings",
                                "Open Tagging & Models",
                                IconName::SlidersHorizontal,
                                false,
                                false,
                                p,
                                cx.listener(|this, _, window, cx| {
                                    this.open_settings_section(
                                        SettingsSection::Tagging,
                                        window,
                                        cx,
                                    );
                                }),
                            ))
                        })
                        .when(clip_downloading.is_some(), |d| {
                            d.child(org_action_btn(
                                "org-sim-dl-cancel",
                                "Cancel download",
                                IconName::X,
                                false,
                                false,
                                p,
                                cx.listener(|this, _, _, cx| {
                                    if let Some(dl) =
                                        this.tagger_ui.downloads.get("clip-vit-b32-openai")
                                    {
                                        dl.cancel.store(true, Ordering::SeqCst);
                                    }
                                    cx.notify();
                                }),
                            ))
                        })
                        .when(clip_installed && !clip_job_running, |d| {
                            d.child(org_action_btn(
                                "org-sim-compute-clip",
                                &if unindexed > 0 {
                                    format!("Compute CLIP Embeddings ({})", format_count(unindexed))
                                } else {
                                    "All images indexed".to_string()
                                },
                                IconName::Sparkles,
                                unindexed > 0 && !any_tagger_busy,
                                unindexed == 0 || any_tagger_busy,
                                p,
                                cx.listener(|this, _, _, cx| {
                                    this.start_clip_embeddings(cx);
                                }),
                            ))
                        })
                        .when(clip_job_running, |d| {
                            d.child(org_action_btn(
                                "org-sim-cancel-clip",
                                "Cancel indexing",
                                IconName::X,
                                false,
                                false,
                                p,
                                cx.listener(|this, _, _, cx| {
                                    if let Some(ref handle) = this.tagger_ui.queue_handle {
                                        handle.cancel();
                                    }
                                    cx.notify();
                                }),
                            ))
                        }),
                ),
        );

    let progress_frac = if let Some(ref dl) = clip_downloading {
        dl.total
            .filter(|&t| t > 0)
            .map(|t| (dl.received as f32 / t as f32).clamp(0.0, 1.0))
    } else if clip_job_running && let Some(ref prog) = shell.tagger_ui.progress {
        (prog.total > 0).then_some((prog.done as f32 / prog.total as f32).clamp(0.0, 1.0))
    } else if total > 0 && indexed < total && clip_installed {
        Some((indexed as f32 / total as f32).clamp(0.0, 1.0))
    } else {
        None
    };

    if let Some(pct) = progress_frac {
        controls_card = controls_card.child(
            div()
                .w_full()
                .h(px(5.))
                .rounded_full()
                .bg(p.hover)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .rounded_full()
                        .w(gpui::relative(pct))
                        .bg(p.accent),
                ),
        );
    }

    controls_card = controls_card.child(
        h_flex()
            .gap(px(10.))
            .items_center()
            .flex_wrap()
            .child(
                div()
                    .text_xs()
                    .text_color(p.text_secondary)
                    .child("Similarity threshold"),
            )
            .child(
                div()
                    .id("org-sim-thresh-dec")
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(radius::SMALL)
                    .bg(p.hover)
                    .text_xs()
                    .text_color(p.text)
                    .cursor_pointer()
                    .child("−")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let next = ((threshold - 0.01) * 100.0).round() / 100.0;
                        let next = next.clamp(0.82, 0.98);
                        if (next - threshold).abs() >= 0.005 {
                            this.organize_ui.similar_threshold = next;
                            this.refresh_similar_groups(cx);
                        }
                    })),
            )
            .child(
                div()
                    .id("org-sim-thresh-track")
                    .relative()
                    .w(px(200.))
                    .h(px(16.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            let b = track_bounds.get();
                            if f32::from(b.size.width) > 1.0 {
                                let t = ((f32::from(ev.position.x - b.left()))
                                    / f32::from(b.size.width))
                                .clamp(0.0, 1.0);
                                let next = ((0.82 + t * 0.16) * 100.0).round() / 100.0;
                                let next = next.clamp(0.82, 0.98);
                                if (next - threshold).abs() >= 0.005 {
                                    this.organize_ui.similar_threshold = next;
                                    this.refresh_similar_groups(cx);
                                }
                            }
                        }),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(6.))
                            .rounded_full()
                            .bg(p.hover)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .w(gpui::relative(frac))
                                    .bg(p.accent),
                            ),
                    )
                    .child(
                        canvas(move |b, _, _| track_paint.set(b), |_, _, _, _| {})
                            .absolute()
                            .inset_0(),
                    ),
            )
            .child(
                div()
                    .id("org-sim-thresh-inc")
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(radius::SMALL)
                    .bg(p.hover)
                    .text_xs()
                    .text_color(p.text)
                    .cursor_pointer()
                    .child("+")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let next = ((threshold + 0.01) * 100.0).round() / 100.0;
                        let next = next.clamp(0.82, 0.98);
                        if (next - threshold).abs() >= 0.005 {
                            this.organize_ui.similar_threshold = next;
                            this.refresh_similar_groups(cx);
                        }
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(p.text)
                    .child(thresh_label),
            ),
    );

    let mut stack = v_flex().w_full().gap(px(12.)).child(controls_card);

    if groups.is_empty() {
        let msg = if indexed == 0 {
            if clip_installed {
                "Click Compute CLIP Embeddings to index your images for visual similarity grouping."
            } else {
                "Download CLIP ViT-B/32 to index your images and discover visually similar artwork."
            }
        } else {
            "No similar image groups found at the current similarity threshold."
        };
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
                    Icon::new(IconName::Images)
                        .size(px(32.))
                        .text_color(p.accent),
                )
                .child(div().text_sm().text_color(p.text_secondary).child(msg)),
        );
        return stack.into_any_element();
    }

    let mut cards_grid = h_flex().gap(px(10.)).flex_wrap().items_stretch();
    for (g_ix, group) in groups.iter().take(100).enumerate() {
        let sim_pct = (group.max_similarity * 100.0).round() as u32;
        cards_grid = cards_grid.child(render_similarity_group_card(
            shell,
            DuplicateReviewKind::SimilarImage,
            g_ix,
            format!("{sim_pct}% CLIP similar"),
            group.best_media_id,
            group.reclaimable_bytes,
            &group.items,
            thumb_edge,
            p,
            cx,
        ));
    }
    stack = stack.child(cards_grid);

    stack.into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_similarity_group_card(
    shell: &mut SeiriShell,
    kind: DuplicateReviewKind,
    g_ix: usize,
    badge_text: String,
    best_media_id: i64,
    reclaimable_bytes: u64,
    items: &[DuplicateItem],
    thumb_edge: u32,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let folder_roots = &shell.organize_ui.snapshot.folder_roots;
    let id_tag = match kind {
        DuplicateReviewKind::NearDuplicate => "near",
        DuplicateReviewKind::SimilarImage => "sim",
    };

    let mut thumbs_row = h_flex().gap(px(8.)).items_center();
    for item in items.iter().take(4) {
        let abs = duplicate_abs_path(item, folder_roots);
        let media_stub = duplicate_to_media_item(item);
        let thumb = shell.thumb_cache.as_ref().and_then(|cache| {
            cache.update(cx, |c, cx| {
                c.get_or_request(&media_stub, abs.as_deref(), thumb_edge, cx)
            })
        });
        let is_best = item.media_id == best_media_id;
        thumbs_row = thumbs_row.child(
            div()
                .relative()
                .size(px(64.))
                .rounded(radius::SMALL)
                .overflow_hidden()
                .bg(p.hover)
                .border(BORDER)
                .border_color(if is_best {
                    hsla(0.36, 0.55, 0.55, 0.7)
                } else {
                    p.border
                })
                .flex()
                .items_center()
                .justify_center()
                .child(match thumb {
                    Some(im) => img(im)
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .into_any_element(),
                    None => Icon::new(IconName::FileImage)
                        .size(icon::MD)
                        .text_color(p.text_tertiary)
                        .into_any_element(),
                })
                .when(is_best, |d| {
                    d.child(
                        div()
                            .absolute()
                            .bottom(px(3.))
                            .left(px(3.))
                            .px(px(4.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(hsla(0.36, 0.60, 0.25, 0.88))
                            .text_xs()
                            .text_color(hsla(0.36, 0.75, 0.78, 1.0))
                            .child("Best"),
                    )
                }),
        );
    }

    let summary_names: String = items
        .iter()
        .take(3)
        .map(|it| {
            let res = match (it.width, it.height) {
                (Some(w), Some(h)) => format!("{w}×{h}"),
                _ => "—".to_string(),
            };
            format!("{} ({res}, {})", it.file_name, format_bytes(it.byte_size))
        })
        .collect::<Vec<_>>()
        .join("  •  ");

    let best_item = items
        .iter()
        .find(|it| it.media_id == best_media_id)
        .or_else(|| items.first());
    let gallery_target = best_item.map(|it| (it.media_id, it.file_name.clone()));

    v_flex()
        .id((
            if id_tag == "near" {
                "org-near-card"
            } else {
                "org-sim-card"
            },
            g_ix,
        ))
        .flex_1()
        .min_w(px(440.))
        .p(px(12.))
        .gap(px(10.))
        .justify_between()
        .rounded(radius::MEDIUM)
        .bg(p.card_bg)
        .border(BORDER)
        .border_color(p.border)
        .cursor_pointer()
        .hover(|s| s.bg(p.hover.opacity(0.6)))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.open_review(kind, g_ix, cx);
        }))
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .gap(px(8.))
                .child(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .child(
                            div()
                                .px(px(7.))
                                .py(px(2.))
                                .rounded(px(8.))
                                .bg(p.selection)
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.accent)
                                .child(badge_text),
                        )
                        .child(div().text_xs().text_color(p.text_secondary).child(format!(
                            "{} candidates • {}",
                            items.len(),
                            format_bytes(i64::try_from(reclaimable_bytes).unwrap_or(i64::MAX))
                        ))),
                )
                .child(
                    h_flex()
                        .gap(px(4.))
                        .items_center()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .when(kind == DuplicateReviewKind::SimilarImage, |d| {
                            d.when_some(gallery_target.clone(), |d2, (mid, fname)| {
                                d2.child(icon_action_btn(
                                    ("org-sim-gallery", g_ix),
                                    IconName::Search,
                                    "Filter similar in Gallery",
                                    false,
                                    false,
                                    p,
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.open_similar_in_gallery(
                                            mid,
                                            fname.clone(),
                                            window,
                                            cx,
                                        );
                                    }),
                                ))
                            })
                        })
                        .child(icon_action_btn(
                            (
                                if id_tag == "near" {
                                    "org-near-ignore"
                                } else {
                                    "org-sim-ignore"
                                },
                                g_ix,
                            ),
                            IconName::EyeOff,
                            "Ignore group",
                            false,
                            false,
                            p,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.ignore_review_group(kind, g_ix, cx);
                            }),
                        ))
                        .child(org_action_btn(
                            (
                                if id_tag == "near" {
                                    "org-near-review"
                                } else {
                                    "org-sim-review"
                                },
                                g_ix,
                            ),
                            "Review",
                            IconName::Columns2,
                            true,
                            false,
                            p,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.open_review(kind, g_ix, cx);
                            }),
                        )),
                ),
        )
        .child(thumbs_row)
        .child(
            div()
                .text_xs()
                .text_color(p.text_tertiary)
                .truncate()
                .child(summary_names),
        )
        .into_any_element()
}

fn render_similarity_review(
    shell: &mut SeiriShell,
    kind: DuplicateReviewKind,
    review_ix: usize,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let (total_groups, best_media_id, items, header_summary, sim_labels, ignore_label) = match kind
    {
        DuplicateReviewKind::NearDuplicate => {
            let groups = &shell.organize_ui.snapshot.near_groups;
            let Some(group) = groups.get(review_ix) else {
                return div().into_any_element();
            };
            let sim_pct = similarity_percent(group.max_distance);
            let best_phash = group
                .items
                .iter()
                .find(|it| it.media_id == group.best_media_id)
                .unwrap_or(&group.items[0])
                .perceptual_hash;
            let labels: Vec<String> = group
                .items
                .iter()
                .map(|it| {
                    if it.media_id == group.best_media_id {
                        "Reference (Best)".to_string()
                    } else {
                        let d = match (best_phash, it.perceptual_hash) {
                            (Some(a), Some(b)) => phash_distance(a, b),
                            _ => 0,
                        };
                        format!("{}% ({d} bits)", similarity_percent(d))
                    }
                })
                .collect();
            (
                groups.len(),
                group.best_media_id,
                group.items.clone(),
                format!(
                    "Group {} of {} • {sim_pct}% similar ({} bits)",
                    review_ix + 1,
                    groups.len(),
                    group.max_distance
                ),
                labels,
                "Not duplicates",
            )
        }
        DuplicateReviewKind::SimilarImage => {
            let groups = &shell.organize_ui.snapshot.similar_groups;
            let Some(group) = groups.get(review_ix) else {
                return div().into_any_element();
            };
            let sim_pct = (group.max_similarity * 100.0).round() as u32;
            let labels: Vec<String> = group
                .items
                .iter()
                .enumerate()
                .map(|(ix, it)| {
                    if it.media_id == group.best_media_id {
                        "Reference (Best)".to_string()
                    } else {
                        let s = group
                            .similarity_vs_best
                            .get(ix)
                            .copied()
                            .unwrap_or(group.min_similarity);
                        format!("{:.1}% CLIP match", s * 100.0)
                    }
                })
                .collect();
            (
                groups.len(),
                group.best_media_id,
                group.items.clone(),
                format!(
                    "Group {} of {} • {sim_pct}% CLIP similar",
                    review_ix + 1,
                    groups.len(),
                ),
                labels,
                "Not similar",
            )
        }
    };

    let folder_roots = shell.organize_ui.snapshot.folder_roots.clone();
    let folder_names = shell.organize_ui.snapshot.folder_names.clone();
    let recycling = shell.organize_ui.recycling;
    let max_pixels = items
        .iter()
        .map(DuplicateItem::pixel_count)
        .max()
        .unwrap_or(0);

    let mut non_best_recycle: Vec<(i64, PathBuf, u64)> = Vec::new();
    for item in &items {
        if item.media_id != best_media_id
            && let Some(abs) = duplicate_abs_path(item, &folder_roots)
        {
            non_best_recycle.push((
                item.media_id,
                abs,
                u64::try_from(item.byte_size.max(0)).unwrap_or(0),
            ));
        }
    }

    let header = h_flex()
        .max_w(px(1100.))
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
            h_flex()
                .gap(px(8.))
                .items_center()
                .child(org_action_btn(
                    "org-rev-back",
                    "Back",
                    IconName::ArrowLeft,
                    false,
                    false,
                    p,
                    cx.listener(|this, _, _, cx| this.close_review(cx)),
                ))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child(header_summary),
                ),
        )
        .child(
            h_flex()
                .gap(px(6.))
                .flex_wrap()
                .child(org_action_btn(
                    "org-rev-prev",
                    "Prev",
                    IconName::ChevronLeft,
                    false,
                    review_ix == 0,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        if review_ix > 0 {
                            this.open_review(kind, review_ix - 1, cx);
                        }
                    }),
                ))
                .child(org_action_btn(
                    "org-rev-next",
                    "Next",
                    IconName::ChevronRight,
                    false,
                    review_ix + 1 >= total_groups,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        if review_ix + 1 < total_groups {
                            this.open_review(kind, review_ix + 1, cx);
                        }
                    }),
                ))
                .child(org_action_btn(
                    "org-rev-ignore",
                    ignore_label,
                    IconName::EyeOff,
                    false,
                    recycling,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        this.ignore_review_group(kind, review_ix, cx);
                    }),
                ))
                .child(org_action_btn(
                    "org-rev-keep-best",
                    "Keep Best & Recycle Rest",
                    IconName::Trash,
                    true,
                    recycling || non_best_recycle.is_empty(),
                    p,
                    cx.listener(move |this, _, _, cx| {
                        this.request_recycle_confirm(
                            format!(
                                "Keep Best and move {} other file{} to Recycle Bin?",
                                non_best_recycle.len(),
                                if non_best_recycle.len() == 1 { "" } else { "s" }
                            ),
                            non_best_recycle.clone(),
                            cx,
                        );
                    }),
                )),
        );

    let thumb_edge = shell.settings.gallery.thumbnail_px;
    let mut columns = h_flex().max_w(px(1100.)).gap(px(12.)).items_stretch();

    for (ix, item) in items.iter().take(3).enumerate() {
        let abs = duplicate_abs_path(item, &folder_roots);
        let hi_res = shell
            .organize_ui
            .review_images
            .get(&item.media_id)
            .cloned()
            .or_else(|| {
                let stub = duplicate_to_media_item(item);
                shell.thumb_cache.as_ref().and_then(|cache| {
                    cache.update(cx, |c, cx| {
                        c.get_or_request(&stub, abs.as_deref(), thumb_edge, cx)
                    })
                })
            });

        let is_best = item.media_id == best_media_id;
        let is_max_res = item.pixel_count() == max_pixels && max_pixels > 0;
        let sim_txt = sim_labels
            .get(ix)
            .cloned()
            .unwrap_or_else(|| "—".to_string());
        let folder_label = item
            .folder_id
            .and_then(|fid| folder_names.get(&fid))
            .cloned()
            .unwrap_or_else(|| "Library".to_string());
        let clean_path = abs
            .as_ref()
            .map(|p| seiri_core::display_path(p))
            .unwrap_or_else(|| seiri_core::strip_verbatim_str(&item.rel_path));

        let mut others_payload = Vec::new();
        for other in &items {
            if other.media_id != item.media_id
                && let Some(op) = duplicate_abs_path(other, &folder_roots)
            {
                others_payload.push((
                    other.media_id,
                    op,
                    u64::try_from(other.byte_size.max(0)).unwrap_or(0),
                ));
            }
        }
        let single_payload: Vec<(i64, PathBuf, u64)> = abs
            .as_ref()
            .map(|p| {
                vec![(
                    item.media_id,
                    p.clone(),
                    u64::try_from(item.byte_size.max(0)).unwrap_or(0),
                )]
            })
            .unwrap_or_default();
        let can_recycle_single = items.len() > 1 && !single_payload.is_empty();
        let item_name = item.file_name.clone();

        columns = columns.child(
            v_flex()
                .flex_1()
                .min_w_0()
                .p(px(12.))
                .gap(px(10.))
                .rounded(radius::MEDIUM)
                .bg(p.card_bg)
                .border(BORDER)
                .border_color(if is_best {
                    hsla(0.36, 0.55, 0.55, 0.65)
                } else {
                    p.border
                })
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .truncate()
                                .child(item.file_name.clone()),
                        )
                        .when(is_best, |d| {
                            d.child(
                                div()
                                    .px(px(7.))
                                    .py(px(2.))
                                    .rounded(px(8.))
                                    .bg(hsla(0.36, 0.55, 0.45, 0.20))
                                    .border(BORDER)
                                    .border_color(hsla(0.36, 0.55, 0.55, 0.45))
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(hsla(0.36, 0.65, 0.68, 1.0))
                                    .child("Keep (Best)"),
                            )
                        }),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(340.))
                        .rounded(radius::SMALL)
                        .overflow_hidden()
                        .bg(p.tile_bg)
                        .border(BORDER)
                        .border_color(p.border)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(match hi_res {
                            Some(im) => img(im)
                                .size_full()
                                .object_fit(ObjectFit::Contain)
                                .into_any_element(),
                            None => Icon::new(IconName::FileImage)
                                .size(px(36.))
                                .text_color(p.text_tertiary)
                                .into_any_element(),
                        }),
                )
                .child(
                    v_flex()
                        .p(px(10.))
                        .gap(px(4.))
                        .rounded(radius::SMALL)
                        .bg(p.tile_bg)
                        .border(BORDER)
                        .border_color(p.border)
                        .child(meta_strip_row(
                            "Resolution",
                            match (item.width, item.height) {
                                (Some(w), Some(h)) => format!("{w} × {h}"),
                                _ => "—".to_string(),
                            },
                            is_max_res,
                            p,
                        ))
                        .child(meta_strip_row(
                            "File size",
                            format_bytes(item.byte_size),
                            false,
                            p,
                        ))
                        .child(meta_strip_row(
                            "Format",
                            item.ext.to_ascii_uppercase(),
                            false,
                            p,
                        ))
                        .child(meta_strip_row(
                            "Tags",
                            format!("{} ({} manual)", item.tag_count, item.manual_tag_count),
                            item.tag_count > 0,
                            p,
                        ))
                        .child(meta_strip_row("Folder", folder_label, false, p))
                        .child(meta_strip_row("Similarity", sim_txt, false, p))
                        .child(
                            div()
                                .pt(px(2.))
                                .text_xs()
                                .text_color(p.text_tertiary)
                                .truncate()
                                .child(clean_path),
                        ),
                )
                .child(
                    h_flex()
                        .gap(px(8.))
                        .child(org_action_btn(
                            ("org-sbs-keep", ix),
                            "Keep this",
                            IconName::Check,
                            true,
                            recycling || others_payload.is_empty(),
                            p,
                            cx.listener(move |this, _, _, cx| {
                                this.request_recycle_confirm(
                                    format!(
                                        "Keep {item_name} and move {} other file{} to Recycle Bin?",
                                        others_payload.len(),
                                        if others_payload.len() == 1 { "" } else { "s" }
                                    ),
                                    others_payload.clone(),
                                    cx,
                                );
                            }),
                        ))
                        .child(
                            h_flex()
                                .id(("org-sbs-rec", ix))
                                .role(Role::Button)
                                .h(px(28.))
                                .px(px(10.))
                                .gap(px(5.))
                                .items_center()
                                .rounded(radius::SMALL)
                                .bg(p.danger.opacity(0.14))
                                .border(BORDER)
                                .border_color(p.danger.opacity(0.45))
                                .text_xs()
                                .text_color(if can_recycle_single && !recycling {
                                    p.danger
                                } else {
                                    p.text_tertiary
                                })
                                .when(can_recycle_single && !recycling, |d| {
                                    d.cursor_pointer().on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.request_recycle_confirm(
                                                format!(
                                                    "Move {} to Recycle Bin?",
                                                    single_payload[0]
                                                        .1
                                                        .file_name()
                                                        .map(|n| n.to_string_lossy().into_owned())
                                                        .unwrap_or_else(|| "file".to_string())
                                                ),
                                                single_payload.clone(),
                                                cx,
                                            );
                                        },
                                    ))
                                })
                                .child(Icon::new(IconName::Trash).size(icon::XS))
                                .child("Move to Recycle Bin"),
                        ),
                ),
        );
    }

    v_flex()
        .max_w(px(1100.))
        .gap(px(12.))
        .child(header)
        .child(columns)
        .into_any_element()
}

fn meta_strip_row(
    label: &'static str,
    value: String,
    highlight: bool,
    p: &Palette,
) -> impl IntoElement {
    h_flex()
        .justify_between()
        .items_center()
        .gap(px(8.))
        .text_xs()
        .child(div().text_color(p.text_tertiary).child(label))
        .child(
            div()
                .font_weight(if highlight {
                    gpui::FontWeight::SEMIBOLD
                } else {
                    gpui::FontWeight::NORMAL
                })
                .text_color(if highlight { p.accent } else { p.text })
                .truncate()
                .child(value),
        )
}

fn render_recycle_confirm_modal(
    confirm: &OrganizeConfirmRecycle,
    busy: bool,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let bytes_text = format_bytes(i64::try_from(confirm.total_bytes).unwrap_or(i64::MAX));
    div()
        .id("org-recycle-backdrop")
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
                if !this.organize_ui.recycling {
                    this.organize_ui.confirm_recycle = None;
                    cx.notify();
                }
            }),
        )
        .child(
            v_flex()
                .id("org-recycle-dialog")
                .role(Role::Dialog)
                .aria_label("Move duplicates to Recycle Bin")
                .w(px(460.))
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
                        .gap(px(8.))
                        .items_center()
                        .child(
                            Icon::new(IconName::Trash)
                                .size(icon::MD)
                                .text_color(p.accent),
                        )
                        .child(
                            div()
                                .text_base()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(confirm.title.clone()),
                        ),
                )
                .child(
                    v_flex()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .child(if confirm.total_bytes > 0 {
                                    format!("{bytes_text} will be reclaimed from disk.")
                                } else {
                                    "Selected items will be moved to the Windows Recycle Bin."
                                        .to_string()
                                }),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_tertiary)
                                .child("Matching .txt sidecars move with each recycled media file. Nothing is permanently deleted."),
                        ),
                )
                .child(
                    h_flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            h_flex()
                                .id("org-rec-cancel")
                                .role(Role::Button)
                                .h(px(32.))
                                .px(px(14.))
                                .items_center()
                                .rounded(radius::SMALL)
                                .bg(p.hover)
                                .border(BORDER)
                                .border_color(p.border)
                                .text_sm()
                                .text_color(p.text)
                                .cursor_pointer()
                                .child("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.organize_ui.confirm_recycle = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            h_flex()
                                .id("org-rec-ok")
                                .role(Role::Button)
                                .h(px(32.))
                                .px(px(14.))
                                .gap(px(6.))
                                .items_center()
                                .rounded(radius::SMALL)
                                .bg(p.accent)
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.accent_text)
                                .when(!busy, |d| {
                                    d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                        this.execute_confirmed_organize_recycle(cx);
                                    }))
                                })
                                .child(Icon::new(IconName::Trash).size(icon::XS))
                                .child(if busy {
                                    "Recycling…"
                                } else {
                                    "Move to Recycle Bin"
                                }),
                        ),
                ),
        )
        .into_any_element()
}

fn organize_tab_item(
    id: impl Into<gpui::ElementId>,
    label: &str,
    count: Option<usize>,
    active: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let aria: gpui::SharedString = label.to_string().into();
    v_flex()
        .id(id)
        .role(Role::Tab)
        .aria_label(aria)
        .aria_selected(active)
        .cursor_pointer()
        .hover(|s| s.bg(p.hover.opacity(0.6)))
        .rounded_t(radius::SMALL)
        .on_click(on_click)
        .child(
            h_flex()
                .h(px(34.))
                .px(px(12.))
                .gap(px(6.))
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .font_weight(if active {
                            gpui::FontWeight::SEMIBOLD
                        } else {
                            gpui::FontWeight::MEDIUM
                        })
                        .text_color(if active { p.text } else { p.text_secondary })
                        .child(label.to_string()),
                )
                .when_some(count, |d, c| {
                    d.child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(8.))
                            .bg(if active { p.selection } else { p.hover })
                            .text_xs()
                            .text_color(if active { p.accent } else { p.text_tertiary })
                            .child(format_count(c)),
                    )
                }),
        )
        .child(div().w_full().h(px(2.5)).bg(if active {
            p.accent
        } else {
            gpui::transparent_black()
        }))
}

pub(crate) fn org_action_btn(
    id: impl Into<gpui::ElementId>,
    label: &str,
    icon_name: IconName,
    primary: bool,
    disabled: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let aria: gpui::SharedString = label.to_string().into();
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(aria)
        .h(px(28.))
        .px(px(10.))
        .gap(px(6.))
        .items_center()
        .rounded(radius::SMALL)
        .bg(if primary && !disabled {
            p.accent
        } else {
            p.hover
        })
        .border(BORDER)
        .border_color(if primary && !disabled {
            p.accent
        } else {
            p.border
        })
        .text_xs()
        .text_color(if disabled {
            p.text_tertiary
        } else if primary {
            p.accent_text
        } else {
            p.text
        })
        .when(!disabled, |d| {
            d.cursor_pointer()
                .hover(|s| {
                    if primary {
                        s.opacity(0.92)
                    } else {
                        s.bg(p.pressed)
                    }
                })
                .on_click(on_click)
        })
        .child(Icon::new(icon_name).size(icon::XS))
        .child(label.to_string())
}
