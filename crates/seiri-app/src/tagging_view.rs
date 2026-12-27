//! Tagging Queue & Model Manager view (`M6-T04`) + live worker/download state.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Role, ScrollHandle, StatefulInteractiveElement, Styled, Window, canvas, div, px,
};
use seiri_core::ExecutionProvider;
use seiri_db::LibraryDb;
use seiri_tagger::catalog::{
    ModelCatalogEntry, PreprocessKind, ThresholdPreset, build_custom_hf_entry, delete_model_files,
    install_local_custom_model, is_model_installed, merged_catalog,
};
use seiri_tagger::danbooru::{DanbooruEndpoints, sync_danbooru_graph};
use seiri_tagger::download::{DownloadProgress, download_model};
use seiri_tagger::models_directory;
use seiri_tagger::queue::{
    BatchTagConfig, QueuePhase, QueueProgress, TagPriority, TagQueueHandle, TagWorkItem,
    resolve_installed_taggers, run_clip_embedding_batch, run_tagging_batch,
};
use seiri_tagger::supervisor::resolve_worker_exe_path;
use seiri_ui::input::{Input, InputState};
use seiri_ui::scrollbar::{Scrollbar, ScrollbarMode};
use seiri_ui::tokens::{BORDER, icon, radius, space, typography};
use seiri_ui::{FluentBuilder as _, Icon, IconName, Palette, h_flex, v_flex};

use crate::settings_view::fluent_switch;
use crate::shell::SeiriShell;
use crate::win_dialogs::pick_file;
use seiri_app::library::{
    collect_missing_clip_work_items, collect_untagged_work_items, collect_work_items_by_ids,
    load_danbooru_counts,
};
use seiri_app::state::{format_bytes, format_count};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActiveTaggerJob {
    Tagging,
    ClipEmbedding,
}

#[derive(Debug, Clone)]
pub(crate) struct ActiveModelDownload {
    pub file_name: String,
    pub received: u64,
    pub total: Option<u64>,
    pub cancel: Arc<AtomicBool>,
}

pub(crate) struct TaggerUiState {
    pub running_job: Option<ActiveTaggerJob>,
    pub queue_handle: Option<TagQueueHandle>,
    pub progress: Option<QueueProgress>,
    pub logs: Vec<String>,
    pub logs_open: bool,
    pub downloads: HashMap<String, ActiveModelDownload>,
    pub danbooru_syncing: bool,
    pub danbooru_counts: (usize, usize),
    pub custom_repo_input: Entity<InputState>,
    pub custom_preprocess: PreprocessKind,
    pub scroll: ScrollHandle,
}

impl TaggerUiState {
    pub fn new(window: &mut Window, cx: &mut Context<SeiriShell>) -> Self {
        let custom_repo_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("owner/repo or HuggingFace URL…"));
        Self {
            running_job: None,
            queue_handle: None,
            progress: None,
            logs: Vec::new(),
            logs_open: false,
            downloads: HashMap::new(),
            danbooru_syncing: false,
            danbooru_counts: (0, 0),
            custom_repo_input,
            custom_preprocess: PreprocessKind::WdV3,
            scroll: ScrollHandle::new(),
        }
    }

    pub fn push_log(&mut self, line: impl Into<String>) {
        self.logs.insert(0, line.into());
        if self.logs.len() > 150 {
            self.logs.truncate(150);
        }
    }
}

fn input_ctx_menu(
    _: &Entity<InputState>,
    _: gpui::Point<gpui::Pixels>,
    _: &mut Window,
    _: &mut gpui::App,
) {
}

impl SeiriShell {
    pub(crate) fn refresh_danbooru_counts(&mut self, cx: &mut Context<Self>) {
        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { load_danbooru_counts(&db_path) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                if let Ok(counts) = res {
                    shell.tagger_ui.danbooru_counts = counts;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn sync_danbooru_graph_now(&mut self, cx: &mut Context<Self>) {
        if self.tagger_ui.danbooru_syncing {
            return;
        }
        self.tagger_ui.danbooru_syncing = true;
        self.tagger_ui
            .push_log("Syncing Danbooru active aliases & implications…");
        cx.notify();

        let db_path = self.db_path.clone();
        let data_dir = seiri_app::data_directory();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let db = LibraryDb::open(&db_path).map_err(|e| e.to_string())?;
                    sync_danbooru_graph(&db, &data_dir, &DanbooruEndpoints::default())
                        .map_err(|e| e.to_string())
                })
                .await;

            let _ = this.update(cx, |shell, cx| {
                shell.tagger_ui.danbooru_syncing = false;
                match res {
                    Ok(report) => {
                        shell.tagger_ui.danbooru_counts =
                            (report.aliases_upserted, report.implications_upserted);
                        let src = if report.used_fallback_csv {
                            "tagcomplete CSV fallback"
                        } else {
                            "Danbooru API"
                        };
                        shell.tagger_ui.push_log(format!(
                            "Synced {} aliases & {} implications via {src}",
                            report.aliases_upserted, report.implications_upserted
                        ));
                        shell.reload_active_tab(cx);
                    }
                    Err(err) => {
                        shell
                            .tagger_ui
                            .push_log(format!("Danbooru graph sync failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn start_model_download(
        &mut self,
        entry: ModelCatalogEntry,
        cx: &mut Context<Self>,
    ) {
        if self.tagger_ui.downloads.contains_key(&entry.id) {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let model_id = entry.id.clone();
        let model_name = entry.display_name.clone();
        self.tagger_ui.downloads.insert(
            model_id.clone(),
            ActiveModelDownload {
                file_name: "Connecting…".to_string(),
                received: 0,
                total: (entry.size_bytes > 0).then_some(entry.size_bytes),
                cancel: Arc::clone(&cancel),
            },
        );
        self.tagger_ui
            .push_log(format!("Downloading {model_name} from HuggingFace…"));
        cx.notify();

        let (tx, rx) = mpsc::channel::<DownloadProgress>();
        let data_dir = seiri_app::data_directory();
        let cancel_bg = Arc::clone(&cancel);

        let dl_task = cx.background_spawn(async move {
            let models_dir = models_directory(&data_dir);
            download_model(&entry, &models_dir, &cancel_bg, &mut |p| {
                let _ = tx.send(p);
            })
            .map_err(|e| e.to_string())
        });

        cx.spawn(async move |this, cx| {
            // Poll progress while download runs.
            let mut task = Some(dl_task);
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let mut latest = None;
                while let Ok(p) = rx.try_recv() {
                    latest = Some(p);
                }
                let mut done_res: Option<Result<(), String>> = None;
                if let Some(t) = task.as_mut()
                    && futures_poll_ready(t, &mut done_res)
                {
                    task = None;
                }
                let mid = model_id.clone();
                let mname = model_name.clone();
                let _ = this.update(cx, |shell, cx| {
                    if let Some(p) = latest
                        && let Some(st) = shell.tagger_ui.downloads.get_mut(&mid)
                    {
                        st.file_name = p.file_name;
                        st.received = p.bytes_received;
                        if p.total_bytes.is_some() {
                            st.total = p.total_bytes;
                        }
                    }
                    if let Some(res) = done_res.take() {
                        shell.tagger_ui.downloads.remove(&mid);
                        match res {
                            Ok(()) => {
                                shell.tagger_ui.push_log(format!("Installed {mname}"));
                                if mid != "clip-vit-b32-openai" {
                                    let models_dir_chk =
                                        models_directory(&seiri_app::data_directory());
                                    let catalog_chk =
                                        merged_catalog(&shell.settings.tagger.custom_models);
                                    shell.settings.tagger.enabled_model_ids.retain(|id| {
                                        catalog_chk.iter().any(|m| {
                                            m.is_tagger()
                                                && m.id.eq_ignore_ascii_case(id)
                                                && is_model_installed(&models_dir_chk, m)
                                        })
                                    });
                                    if !shell
                                        .settings
                                        .tagger
                                        .enabled_model_ids
                                        .iter()
                                        .any(|id| id.eq_ignore_ascii_case(&mid))
                                    {
                                        shell.settings.tagger.enabled_model_ids.push(mid);
                                    }
                                    shell.persist_settings();
                                }
                            }
                            Err(err) => {
                                shell
                                    .tagger_ui
                                    .push_log(format!("Download error ({mname}): {err}"));
                            }
                        }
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

    pub(crate) fn delete_installed_model(
        &mut self,
        entry: &ModelCatalogEntry,
        cx: &mut Context<Self>,
    ) {
        if self.tagger_ui.downloads.contains_key(&entry.id) {
            return;
        }
        let models_dir = models_directory(&seiri_app::data_directory());
        match delete_model_files(&models_dir, &entry.id) {
            Ok(()) => {
                self.settings
                    .tagger
                    .enabled_model_ids
                    .retain(|id| !id.eq_ignore_ascii_case(&entry.id));
                if entry.is_custom() {
                    self.settings
                        .tagger
                        .custom_models
                        .retain(|c| !c.id.eq_ignore_ascii_case(&entry.id));
                }
                self.persist_settings();
                self.tagger_ui
                    .push_log(format!("Deleted model {}", entry.display_name));
            }
            Err(err) => {
                self.tagger_ui
                    .push_log(format!("Failed deleting {}: {err}", entry.display_name));
            }
        }
        cx.notify();
    }

    pub(crate) fn register_custom_hf_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self
            .tagger_ui
            .custom_repo_input
            .read(cx)
            .value()
            .to_string();
        let preprocess = self.tagger_ui.custom_preprocess;
        let use_cfg = preprocess == PreprocessKind::PixaiV10;
        match build_custom_hf_entry(&raw, None, preprocess, use_cfg) {
            Ok(entry) => {
                let setting = entry.to_custom_setting();
                self.settings
                    .tagger
                    .custom_models
                    .retain(|c| !c.id.eq_ignore_ascii_case(&setting.id));
                self.settings.tagger.custom_models.push(setting);
                self.persist_settings();
                self.tagger_ui
                    .custom_repo_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.tagger_ui
                    .push_log(format!("Registered custom HF model {}", entry.display_name));
                cx.notify();
            }
            Err(err) => {
                self.tagger_ui
                    .push_log(format!("Invalid custom repo: {err}"));
                cx.notify();
            }
        }
    }

    pub(crate) fn import_local_custom_model(&mut self, cx: &mut Context<Self>) {
        let preprocess = self.tagger_ui.custom_preprocess;
        let data_dir = seiri_app::data_directory();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let Some(onnx) = pick_file(&[("ONNX Model", "*.onnx")]) else {
                        return Ok(None);
                    };
                    let labels = if preprocess.is_tagger() {
                        pick_file(&[("Tag Labels (CSV / JSON)", "*.csv;*.json")])
                    } else {
                        None
                    };
                    let models_dir = models_directory(&data_dir);
                    install_local_custom_model(
                        &models_dir,
                        "",
                        preprocess,
                        &onnx,
                        labels.as_deref(),
                    )
                    .map(Some)
                    .map_err(|e| e.to_string())
                })
                .await;

            let _ = this.update(cx, |shell, cx| match res {
                Ok(Some(entry)) => {
                    let setting = entry.to_custom_setting();
                    shell
                        .settings
                        .tagger
                        .custom_models
                        .retain(|c| !c.id.eq_ignore_ascii_case(&setting.id));
                    shell.settings.tagger.custom_models.push(setting);
                    if entry.is_tagger()
                        && !shell
                            .settings
                            .tagger
                            .enabled_model_ids
                            .iter()
                            .any(|id| id.eq_ignore_ascii_case(&entry.id))
                    {
                        shell
                            .settings
                            .tagger
                            .enabled_model_ids
                            .push(entry.id.clone());
                    }
                    shell.persist_settings();
                    shell
                        .tagger_ui
                        .push_log(format!("Imported local model {}", entry.display_name));
                    cx.notify();
                }
                Ok(None) => {}
                Err(err) => {
                    shell
                        .tagger_ui
                        .push_log(format!("Import local ONNX failed: {err}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn start_tag_untagged(&mut self, cx: &mut Context<Self>) {
        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let items = cx
                .background_spawn(async move { collect_untagged_work_items(&db_path) })
                .await;
            let _ = this.update(cx, |shell, cx| match items {
                Ok(list) if list.is_empty() => {
                    shell
                        .tagger_ui
                        .push_log("No untagged items in the library.");
                    shell.status_notice = Some("No untagged items found".to_string());
                    cx.notify();
                }
                Ok(list) => shell.launch_tag_batch(ActiveTaggerJob::Tagging, list, cx),
                Err(err) => {
                    shell
                        .tagger_ui
                        .push_log(format!("Failed preparing queue: {err}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn start_tag_selection(&mut self, ids: Vec<i64>, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let db_path = self.db_path.clone();
        let priority = if self.tagger_ui.running_job == Some(ActiveTaggerJob::Tagging) {
            TagPriority::High
        } else {
            TagPriority::Normal
        };
        cx.spawn(async move |this, cx| {
            let items = cx
                .background_spawn(
                    async move { collect_work_items_by_ids(&db_path, &ids, priority) },
                )
                .await;
            let _ = this.update(cx, |shell, cx| match items {
                Ok(list) if !list.is_empty() => {
                    if shell.tagger_ui.running_job == Some(ActiveTaggerJob::Tagging)
                        && let Some(ref handle) = shell.tagger_ui.queue_handle
                    {
                        let n = list.len();
                        handle.push_priority(list);
                        shell
                            .tagger_ui
                            .push_log(format!("Queued {n} selected item(s) with high priority"));
                        cx.notify();
                    } else {
                        shell.launch_tag_batch(ActiveTaggerJob::Tagging, list, cx);
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    shell
                        .tagger_ui
                        .push_log(format!("Failed preparing selection: {err}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn start_clip_embeddings(&mut self, cx: &mut Context<Self>) {
        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let items = cx
                .background_spawn(async move {
                    collect_missing_clip_work_items(&db_path, "clip-vit-b32-openai")
                })
                .await;
            let _ = this.update(cx, |shell, cx| match items {
                Ok(list) if list.is_empty() => {
                    shell
                        .tagger_ui
                        .push_log("All library items already have CLIP embeddings.");
                    shell.status_notice = Some("CLIP index already up to date".to_string());
                    cx.notify();
                }
                Ok(list) => shell.launch_tag_batch(ActiveTaggerJob::ClipEmbedding, list, cx),
                Err(err) => {
                    shell
                        .tagger_ui
                        .push_log(format!("Failed preparing CLIP queue: {err}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn launch_tag_batch(
        &mut self,
        kind: ActiveTaggerJob,
        items: Vec<TagWorkItem>,
        cx: &mut Context<Self>,
    ) {
        if self.tagger_ui.running_job.is_some() {
            let msg = "A tagging or CLIP job is already running.";
            self.tagger_ui.push_log(msg);
            self.status_notice = Some(msg.to_string());
            cx.notify();
            return;
        }
        let worker_exe = match resolve_worker_exe_path(None) {
            Ok(p) => p,
            Err(err) => {
                let msg = err.to_string();
                self.tagger_ui.push_log(&msg);
                self.status_notice = Some(msg);
                cx.notify();
                return;
            }
        };
        let data_dir = seiri_app::data_directory();
        let models_dir = models_directory(&data_dir);
        let catalog = merged_catalog(&self.settings.tagger.custom_models);
        if kind == ActiveTaggerJob::ClipEmbedding {
            let Some(clip_entry) = catalog.iter().find(|m| m.id == "clip-vit-b32-openai") else {
                return;
            };
            if !is_model_installed(&models_dir, clip_entry) {
                let msg = "Install CLIP ViT-B/32 first before computing embeddings.";
                self.tagger_ui.push_log(msg);
                self.status_notice = Some(msg.to_string());
                cx.notify();
                return;
            }
        } else {
            let selection = resolve_installed_taggers(&self.settings, &models_dir);
            if selection.active.is_empty() {
                let msg = "Download a tagger model in Tagging Queue before tagging.";
                self.tagger_ui.push_log(msg);
                self.status_notice = Some(msg.to_string());
                cx.notify();
                return;
            }
            if !selection.skipped_missing_ids.is_empty()
                || !selection.fallback_activated_ids.is_empty()
            {
                self.settings.tagger.enabled_model_ids =
                    selection.active.iter().map(|m| m.id.clone()).collect();
                self.persist_settings();
                if !selection.skipped_missing_ids.is_empty() {
                    self.tagger_ui.push_log(format!(
                        "Skipped undownloaded model(s): {}",
                        selection.skipped_missing_ids.join(", ")
                    ));
                }
                if !selection.fallback_activated_ids.is_empty() {
                    self.tagger_ui.push_log(format!(
                        "Auto-enabled installed model: {}",
                        selection.fallback_activated_ids.join(", ")
                    ));
                }
            }
        }

        let handle = TagQueueHandle::new();
        self.tagger_ui.running_job = Some(kind);
        self.tagger_ui.queue_handle = Some(handle.clone());
        self.tagger_ui.progress = Some(QueueProgress {
            phase: QueuePhase::Loading,
            done: 0,
            total: items.len(),
            tagged: 0,
            failed: 0,
            skipped: 0,
            restarts: 0,
            items_per_sec: 0.0,
            current_file: "Starting worker…".to_string(),
            ready_models: Vec::new(),
            log_line: None,
            updated_media_id: None,
        });
        cx.notify();

        let cfg = BatchTagConfig::new(
            self.db_path.clone(),
            data_dir,
            worker_exe,
            self.settings.clone(),
        );
        let (tx, rx) = mpsc::channel::<QueueProgress>();
        let bg_task = cx.background_spawn(async move {
            match kind {
                ActiveTaggerJob::Tagging => run_tagging_batch(&cfg, items, &handle, &mut |p| {
                    let _ = tx.send(p);
                }),
                ActiveTaggerJob::ClipEmbedding => run_clip_embedding_batch(
                    &cfg,
                    "clip-vit-b32-openai",
                    items,
                    &handle,
                    &mut |p| {
                        let _ = tx.send(p);
                    },
                ),
            }
            .map_err(|e| e.to_string())
        });

        cx.spawn(async move |this, cx| {
            let mut task = Some(bg_task);
            let mut ticks_since_reload = 0usize;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let mut events = Vec::new();
                while let Ok(p) = rx.try_recv() {
                    events.push(p);
                }
                let mut finished_res = None;
                if let Some(t) = task.as_mut()
                    && futures_poll_ready(t, &mut finished_res)
                {
                    task = None;
                }
                let has_events = !events.is_empty();
                let should_reload = ticks_since_reload >= 8 && has_events;
                if should_reload {
                    ticks_since_reload = 0;
                } else if has_events {
                    ticks_since_reload += 1;
                }
                let _ = this.update(cx, |shell, cx| {
                    let selected_id = shell.primary_selected_item().map(|i| i.id);
                    let mut touched_selected = false;
                    let mut any_updated = false;
                    for ev in events {
                        if let Some(ref line) = ev.log_line {
                            shell.tagger_ui.push_log(line.clone());
                        }
                        if let Some(id) = ev.updated_media_id {
                            any_updated = true;
                            if selected_id == Some(id) {
                                touched_selected = true;
                            }
                        }
                        shell.tagger_ui.progress = Some(ev);
                    }
                    if let Some(res) = finished_res.take() {
                        shell.tagger_ui.running_job = None;
                        shell.tagger_ui.queue_handle = None;
                        match res {
                            Ok(summary) => {
                                shell.status_notice = Some(if summary.cancelled {
                                    format!("AI job cancelled ({} completed)", summary.tagged)
                                } else {
                                    format!(
                                        "AI job finished: {} completed, {} failed",
                                        summary.tagged, summary.failed
                                    )
                                });
                            }
                            Err(err) => {
                                shell.tagger_ui.push_log(format!("Job error: {err}"));
                                shell.status_notice = Some(format!("AI job failed: {err}"));
                            }
                        }
                        shell.reload_active_tab(cx);
                        shell.refresh_preview_sidecar(cx);
                    } else {
                        if any_updated && should_reload {
                            shell.reload_active_tab(cx);
                        }
                        if touched_selected {
                            shell.refresh_preview_sidecar(cx);
                        }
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
}

/// Poll an unpinned GPUI `Task` cleanly without blocking the UI thread.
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

pub(crate) fn render_tagging_view(
    shell: &SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let models_dir = models_directory(&seiri_app::data_directory());
    let catalog = merged_catalog(&shell.settings.tagger.custom_models);
    let st = &shell.tagger_ui;
    let is_busy = st.running_job.is_some();
    let selected_ids: Vec<i64> = shell.current_tab().selected_ids.iter().copied().collect();
    let provider = shell.settings.tagger.execution_provider;

    let mut content = v_flex()
        .id("tagging-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&st.scroll)
        .p(px(20.))
        .gap(space::LG)
        .child(
            h_flex()
                .max_w(px(920.))
                .justify_between()
                .flex_wrap()
                .gap(space::MD)
                .child(
                    v_flex()
                        .gap(px(2.))
                        .child(
                            typography::TITLE
                                .apply(div())
                                .text_color(p.text)
                                .child("Tagging Queue"),
                        )
                        .child(div().text_xs().text_color(p.text_secondary).child(format!(
                            "{} untagged · {} aliases · {} implications",
                            format_count(shell.snapshot.counts.untagged),
                            format_count(st.danbooru_counts.0),
                            format_count(st.danbooru_counts.1)
                        ))),
                )
                .child(
                    h_flex()
                        .gap(px(8.))
                        .flex_wrap()
                        .child(tag_action_btn(
                            "tg-tag-untagged",
                            &format!(
                                "Tag Untagged ({})",
                                format_count(shell.snapshot.counts.untagged)
                            ),
                            IconName::Sparkles,
                            true,
                            is_busy,
                            p,
                            cx.listener(|this, _, _, cx| this.start_tag_untagged(cx)),
                        ))
                        .when(!selected_ids.is_empty(), |d| {
                            let ids = selected_ids.clone();
                            let label = if st.running_job == Some(ActiveTaggerJob::Tagging) {
                                format!("Prioritize Selection ({})", ids.len())
                            } else {
                                format!("Tag Selection ({})", ids.len())
                            };
                            d.child(tag_action_btn(
                                "tg-tag-selection",
                                &label,
                                IconName::Tag,
                                false,
                                st.running_job == Some(ActiveTaggerJob::ClipEmbedding),
                                p,
                                cx.listener(move |this, _, _, cx| {
                                    this.start_tag_selection(ids.clone(), cx);
                                }),
                            ))
                        })
                        .child(tag_action_btn(
                            "tg-compute-clip",
                            "Compute CLIP",
                            IconName::Images,
                            false,
                            is_busy,
                            p,
                            cx.listener(|this, _, _, cx| this.start_clip_embeddings(cx)),
                        ))
                        .child(tag_action_btn(
                            "tg-sync-danbooru",
                            if st.danbooru_syncing {
                                "Syncing…"
                            } else {
                                "Sync Graph"
                            },
                            IconName::RefreshCw,
                            false,
                            st.danbooru_syncing,
                            p,
                            cx.listener(|this, _, _, cx| this.sync_danbooru_graph_now(cx)),
                        )),
                ),
        );

    // 1. Live Queue Progress Card
    if let Some(ref prog) = st.progress {
        let pct = if prog.total > 0 {
            ((prog.done as f32 / prog.total as f32) * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };
        let phase_label = match prog.phase {
            QueuePhase::Loading => "Loading",
            QueuePhase::Tagging => "Tagging",
            QueuePhase::Embedding => "CLIP Indexing",
            QueuePhase::Paused => "Paused",
            QueuePhase::Done => "Completed",
            QueuePhase::Cancelled => "Cancelled",
            QueuePhase::Error => "Error",
        };
        let paused = st
            .queue_handle
            .as_ref()
            .is_some_and(TagQueueHandle::is_paused);

        content = content.child(
            v_flex()
                .max_w(px(920.))
                .p(px(14.))
                .gap(px(8.))
                .rounded(radius::MEDIUM)
                .bg(p.card_bg)
                .border(BORDER)
                .border_color(p.border)
                .child(
                    h_flex()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .child(div().text_sm().text_color(p.text).child(format!(
                                    "{phase_label} · {} / {}",
                                    prog.done, prog.total
                                )))
                                .child(div().text_xs().text_color(p.text_secondary).child(
                                    format!(
                                        "{:.1} items/s · {} ok · {} failed · {} restarts",
                                        prog.items_per_sec, prog.tagged, prog.failed, prog.restarts
                                    ),
                                )),
                        )
                        .when(is_busy, |d| {
                            d.child(
                                h_flex()
                                    .gap(px(6.))
                                    .child(tag_action_btn(
                                        "tg-pause-resume",
                                        if paused { "Resume" } else { "Pause" },
                                        if paused {
                                            IconName::Play
                                        } else {
                                            IconName::Pause
                                        },
                                        false,
                                        false,
                                        p,
                                        cx.listener(|this, _, _, cx| {
                                            if let Some(ref h) = this.tagger_ui.queue_handle {
                                                if h.is_paused() {
                                                    h.resume();
                                                } else {
                                                    h.pause();
                                                }
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                    .child(tag_action_btn(
                                        "tg-cancel-job",
                                        "Cancel",
                                        IconName::X,
                                        false,
                                        false,
                                        p,
                                        cx.listener(|this, _, _, cx| {
                                            if let Some(ref h) = this.tagger_ui.queue_handle {
                                                h.cancel();
                                            }
                                            cx.notify();
                                        }),
                                    )),
                            )
                        }),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(6.))
                        .rounded_full()
                        .bg(p.hover)
                        .overflow_hidden()
                        .child(div().h_full().w(gpui::relative(pct / 100.0)).bg(p.accent)),
                )
                .child(
                    h_flex()
                        .justify_between()
                        .gap(px(12.))
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .truncate()
                                .child(prog.current_file.clone()),
                        )
                        .when(!prog.ready_models.is_empty(), |d| {
                            let labels: Vec<String> = prog
                                .ready_models
                                .iter()
                                .map(|m| format!("{}: {}", m.id, m.provider))
                                .collect();
                            d.child(
                                div()
                                    .text_xs()
                                    .text_color(p.accent)
                                    .child(labels.join(" · ")),
                            )
                        }),
                ),
        );
    }

    // 2. Execution & Thresholds Card
    let ts = &shell.settings.tagger;
    let thresholds_card = v_flex()
        .max_w(px(920.))
        .p(px(14.))
        .gap(px(10.))
        .rounded(radius::MEDIUM)
        .bg(p.card_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            h_flex()
                .justify_between()
                .flex_wrap()
                .gap(px(8.))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child("Thresholds & Options"),
                )
                .child(
                    h_flex()
                        .gap(px(6.))
                        .flex_wrap()
                        .child(provider_pill(
                            "ep-auto",
                            "Auto",
                            ExecutionProvider::Auto,
                            provider,
                            p,
                            cx,
                        ))
                        .child(provider_pill(
                            "ep-dml",
                            "DirectML",
                            ExecutionProvider::DirectMl,
                            provider,
                            p,
                            cx,
                        ))
                        .child(provider_pill(
                            "ep-cpu",
                            "CPU",
                            ExecutionProvider::Cpu,
                            provider,
                            p,
                            cx,
                        )),
                ),
        )
        .child(
            h_flex()
                .gap(px(14.))
                .flex_wrap()
                .items_center()
                .child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .child("Overwrite AI tags"),
                        )
                        .child(fluent_switch(
                            "tg-opt-overwrite",
                            ts.overwrite_existing,
                            p,
                            cx.listener(|this, _, _, cx| {
                                this.settings.tagger.overwrite_existing =
                                    !this.settings.tagger.overwrite_existing;
                                this.persist_settings();
                                cx.notify();
                            }),
                        )),
                )
                .child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .child("Export .txt sidecars"),
                        )
                        .child(fluent_switch(
                            "tg-opt-sidecar",
                            ts.write_sidecar,
                            p,
                            cx.listener(|this, _, _, cx| {
                                this.settings.tagger.write_sidecar =
                                    !this.settings.tagger.write_sidecar;
                                this.persist_settings();
                                cx.notify();
                            }),
                        )),
                )
                .child(toggle_pill(
                    "tg-opt-kf",
                    &format!("Keyframes: {}", ts.video_keyframes),
                    true,
                    p,
                    cx.listener(|this, _, _, cx| {
                        this.settings.tagger.video_keyframes =
                            match this.settings.tagger.video_keyframes {
                                1 => 3,
                                3 => 5,
                                _ => 1,
                            };
                        this.persist_settings();
                        cx.notify();
                    }),
                ))
                .child(div().flex_1())
                .child(preset_btn(
                    "tg-preset-bal",
                    "Balanced",
                    ThresholdPreset::Balanced,
                    p,
                    cx,
                ))
                .child(preset_btn(
                    "tg-preset-pre",
                    "Precise",
                    ThresholdPreset::Precise,
                    p,
                    cx,
                ))
                .child(preset_btn(
                    "tg-preset-rec",
                    "Recall",
                    ThresholdPreset::Recall,
                    p,
                    cx,
                )),
        )
        .child(
            v_flex()
                .gap(px(6.))
                .child(threshold_row(
                    "General",
                    "th-gen",
                    ts.general_threshold,
                    p,
                    |s, v| s.settings.tagger.general_threshold = v,
                    cx,
                ))
                .child(threshold_row(
                    "Character",
                    "th-chr",
                    ts.character_threshold,
                    p,
                    |s, v| s.settings.tagger.character_threshold = v,
                    cx,
                ))
                .child(threshold_row(
                    "Copyright",
                    "th-cop",
                    ts.copyright_threshold,
                    p,
                    |s, v| s.settings.tagger.copyright_threshold = v,
                    cx,
                ))
                .child(threshold_row(
                    "Artist",
                    "th-art",
                    ts.artist_threshold,
                    p,
                    |s, v| s.settings.tagger.artist_threshold = v,
                    cx,
                ))
                .child(threshold_row(
                    "Meta",
                    "th-met",
                    ts.meta_threshold,
                    p,
                    |s, v| s.settings.tagger.meta_threshold = v,
                    cx,
                )),
        );
    content = content.child(thresholds_card);

    // 3. Models Catalog & Custom ONNX Registration
    let mut models_section = v_flex().max_w(px(920.)).gap(px(8.)).child(
        div()
            .text_sm()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(p.text)
            .child("Models"),
    );

    for entry in catalog {
        let installed = is_model_installed(&models_dir, &entry);
        let dl_state = st.downloads.get(&entry.id);
        let enabled = shell
            .settings
            .tagger
            .enabled_model_ids
            .iter()
            .any(|id| id.eq_ignore_ascii_case(&entry.id));

        let entry_dl = entry.clone();
        let entry_del = entry.clone();
        let id_enable = entry.id.clone();
        let is_tagger = entry.is_tagger();

        let status_label = if let Some(dl) = dl_state {
            let bytes = format_bytes(i64::try_from(dl.received).unwrap_or(i64::MAX));
            match dl.total {
                Some(t) if t > 0 => {
                    let pct = ((dl.received as f64 / t as f64) * 100.0).clamp(0.0, 100.0);
                    format!("Downloading {}: {bytes} ({pct:.0}%)", dl.file_name)
                }
                _ => format!("Downloading {}: {bytes}", dl.file_name),
            }
        } else if installed {
            format!(
                "Installed · {} · {}",
                if entry.size_bytes > 0 {
                    format_bytes(i64::try_from(entry.size_bytes).unwrap_or(i64::MAX))
                } else {
                    "Ready".to_string()
                },
                entry.license
            )
        } else {
            format!(
                "Not downloaded · {} · {}",
                if entry.size_bytes > 0 {
                    format_bytes(i64::try_from(entry.size_bytes).unwrap_or(i64::MAX))
                } else {
                    "Custom".to_string()
                },
                entry.license
            )
        };

        let card = v_flex()
            .p(px(12.))
            .gap(px(4.))
            .rounded(radius::MEDIUM)
            .bg(p.card_bg)
            .border(BORDER)
            .border_color(if enabled && installed {
                p.accent
            } else {
                p.border
            })
            .child(
                h_flex()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .items_baseline()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child(entry.display_name.clone()),
                            )
                            .when(entry.is_custom(), |d| {
                                d.child(
                                    div()
                                        .px(px(6.))
                                        .py(px(1.))
                                        .rounded(radius::SMALL)
                                        .bg(p.hover)
                                        .text_xs()
                                        .text_color(p.text_secondary)
                                        .child(entry.preprocess.as_str()),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .when(is_tagger && installed, |d| {
                                let id_en = id_enable.clone();
                                d.child(toggle_pill(
                                    ("mdl-en", seahash(&entry.id)),
                                    if enabled { "Enabled" } else { "Enable" },
                                    enabled,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        let list = &mut this.settings.tagger.enabled_model_ids;
                                        if let Some(pos) =
                                            list.iter().position(|x| x.eq_ignore_ascii_case(&id_en))
                                        {
                                            list.remove(pos);
                                        } else {
                                            list.push(id_en.clone());
                                        }
                                        this.persist_settings();
                                        cx.notify();
                                    }),
                                ))
                            })
                            .when(dl_state.is_some(), |d| {
                                let id_c = entry.id.clone();
                                d.child(tag_action_btn(
                                    ("mdl-cancel", seahash(&entry.id)),
                                    "Cancel",
                                    IconName::X,
                                    false,
                                    false,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        if let Some(dl) = this.tagger_ui.downloads.get(&id_c) {
                                            dl.cancel.store(true, Ordering::SeqCst);
                                        }
                                        cx.notify();
                                    }),
                                ))
                            })
                            .when(
                                dl_state.is_none() && !installed && !entry.repo.is_empty(),
                                |d| {
                                    d.child(tag_action_btn(
                                        ("mdl-dl", seahash(&entry.id)),
                                        "Download",
                                        IconName::Download,
                                        true,
                                        false,
                                        p,
                                        cx.listener(move |this, _, _, cx| {
                                            this.start_model_download(entry_dl.clone(), cx);
                                        }),
                                    ))
                                },
                            )
                            .when(installed, |d| {
                                d.child(tag_action_btn(
                                    ("mdl-del", seahash(&entry.id)),
                                    "Delete",
                                    IconName::Trash,
                                    false,
                                    is_busy,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        this.delete_installed_model(&entry_del, cx);
                                    }),
                                ))
                            }),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.text_secondary)
                    .child(entry.description.clone()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.text_tertiary)
                    .child(status_label),
            );
        models_section = models_section.child(card);
    }

    // Custom ONNX registration row
    let custom_pp = st.custom_preprocess;
    let custom_card = v_flex()
        .p(px(12.))
        .gap(px(8.))
        .rounded(radius::MEDIUM)
        .bg(p.card_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(p.text)
                .child("Register Custom ONNX Model"),
        )
        .child(
            h_flex()
                .gap(px(6.))
                .flex_wrap()
                .child(
                    div()
                        .w(px(300.))
                        .child(Input::new(&st.custom_repo_input, input_ctx_menu)),
                )
                .child(toggle_pill(
                    "cust-pp-cycle",
                    &format!("Preprocess: {}", custom_pp.as_str()),
                    true,
                    p,
                    cx.listener(|this, _, _, cx| {
                        this.tagger_ui.custom_preprocess = match this.tagger_ui.custom_preprocess {
                            PreprocessKind::WdV3 => PreprocessKind::PixaiV09,
                            PreprocessKind::PixaiV09 => PreprocessKind::PixaiV10,
                            PreprocessKind::PixaiV10 => PreprocessKind::Clip224,
                            PreprocessKind::Clip224 => PreprocessKind::WdV3,
                        };
                        cx.notify();
                    }),
                ))
                .child(tag_action_btn(
                    "cust-add-hf",
                    "Add HF Repo",
                    IconName::Plus,
                    false,
                    false,
                    p,
                    cx.listener(|this, _, window, cx| this.register_custom_hf_model(window, cx)),
                ))
                .child(tag_action_btn(
                    "cust-import-local",
                    "Import Local .onnx…",
                    IconName::FolderOpen,
                    false,
                    false,
                    p,
                    cx.listener(|this, _, _, cx| this.import_local_custom_model(cx)),
                )),
        );
    models_section = models_section.child(custom_card);
    content = content.child(models_section);

    // 4. Activity Log (collapsible when idle)
    let logs_expanded = st.logs_open || is_busy;
    let mut log_card = v_flex()
        .max_w(px(920.))
        .p(px(12.))
        .gap(px(6.))
        .rounded(radius::MEDIUM)
        .bg(p.card_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .child(
                    h_flex()
                        .id("tg-toggle-logs")
                        .gap(px(6.))
                        .items_center()
                        .cursor_pointer()
                        .child(
                            Icon::new(if logs_expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(icon::XS)
                            .text_color(p.text_tertiary),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text_secondary)
                                .child(format!("Worker Log ({})", st.logs.len())),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.tagger_ui.logs_open = !this.tagger_ui.logs_open;
                            cx.notify();
                        })),
                )
                .when(!st.logs.is_empty(), |d| {
                    d.child(
                        div()
                            .id("tg-clear-logs")
                            .text_xs()
                            .text_color(p.text_tertiary)
                            .cursor_pointer()
                            .hover(|s| s.text_color(p.text))
                            .child("Clear")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.tagger_ui.logs.clear();
                                cx.notify();
                            })),
                    )
                }),
        );
    if logs_expanded {
        log_card = log_card.child(if st.logs.is_empty() {
            div()
                .text_xs()
                .text_color(p.text_tertiary)
                .child("No tagging activity yet.")
                .into_any_element()
        } else {
            v_flex()
                .gap(px(2.))
                .children(st.logs.iter().take(40).map(|line| {
                    div()
                        .text_xs()
                        .text_color(p.text_secondary)
                        .child(line.clone())
                }))
                .into_any_element()
        });
    }
    content = content.child(log_card);

    div()
        .relative()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(content)
        .child(Scrollbar::vertical(
            "tagging-bar",
            &st.scroll,
            ScrollbarMode::Hover,
        ))
        .into_any_element()
}

fn tag_action_btn(
    id: impl Into<gpui::ElementId>,
    label: &str,
    icon_name: IconName,
    primary: bool,
    disabled: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .role(Role::Button)
        .h(px(30.))
        .px(px(12.))
        .gap(px(6.))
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
            gpui::white()
        } else {
            p.text
        })
        .when(!disabled, |d| d.cursor_pointer().on_click(on_click))
        .child(Icon::new(icon_name).size(icon::XS))
        .child(label.to_string())
}

fn toggle_pill(
    id: impl Into<gpui::ElementId>,
    label: &str,
    active: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .role(Role::Button)
        .h(px(26.))
        .px(px(10.))
        .rounded(radius::SMALL)
        .bg(if active { p.selection } else { p.tile_bg })
        .border(BORDER)
        .border_color(if active { p.accent } else { p.border })
        .text_xs()
        .text_color(if active { p.text } else { p.text_secondary })
        .cursor_pointer()
        .on_click(on_click)
        .child(label.to_string())
}

fn provider_pill(
    id: &'static str,
    label: &'static str,
    target: ExecutionProvider,
    current: ExecutionProvider,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> impl IntoElement {
    toggle_pill(
        id,
        label,
        current == target,
        p,
        cx.listener(move |this, _, _, cx| {
            this.settings.tagger.execution_provider = target;
            this.persist_settings();
            cx.notify();
        }),
    )
}

fn preset_btn(
    id: &'static str,
    label: &'static str,
    preset: ThresholdPreset,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .h(px(26.))
        .px(px(10.))
        .rounded(radius::SMALL)
        .bg(p.hover)
        .border(BORDER)
        .border_color(p.border)
        .text_xs()
        .text_color(p.text)
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            let cat = merged_catalog(&this.settings.tagger.custom_models);
            let first = this
                .settings
                .tagger
                .enabled_model_ids
                .first()
                .and_then(|id| cat.iter().find(|m| m.id.eq_ignore_ascii_case(id)))
                .unwrap_or(&cat[1]);
            let (general_th, character_th) = first.thresholds_for_preset(preset);
            this.settings.tagger.general_threshold = general_th;
            this.settings.tagger.character_threshold = character_th;
            this.settings.tagger.copyright_threshold = general_th;
            this.settings.tagger.artist_threshold = general_th;
            this.settings.tagger.meta_threshold = general_th;
            this.persist_settings();
            cx.notify();
        }))
        .child(format!("Preset: {label}"))
}

fn threshold_row(
    label: &'static str,
    id_prefix: &'static str,
    value: f32,
    p: &Palette,
    set_fn: fn(&mut SeiriShell, f32),
    cx: &mut Context<SeiriShell>,
) -> impl IntoElement {
    let clamped = value.clamp(0.05, 0.95);
    let frac = ((clamped - 0.05) / 0.90).clamp(0.0, 1.0);
    let track_bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
    let track_paint = track_bounds.clone();
    h_flex()
        .gap(px(10.))
        .items_center()
        .child(
            div()
                .w(px(90.))
                .text_xs()
                .text_color(p.text_secondary)
                .child(label),
        )
        .child(
            div()
                .id((id_prefix, 1u64))
                .px(px(7.))
                .py(px(2.))
                .rounded(radius::SMALL)
                .bg(p.hover)
                .text_xs()
                .text_color(p.text)
                .cursor_pointer()
                .child("−")
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next = ((clamped - 0.05) * 100.0).round() / 100.0;
                    set_fn(this, next.clamp(0.05, 0.95));
                    this.persist_settings();
                    cx.notify();
                })),
        )
        .child(
            div()
                .id((id_prefix, 3u64))
                .relative()
                .w(px(220.))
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
                            let raw = 0.05 + t * 0.90;
                            let next = ((raw * 20.0).round() / 20.0).clamp(0.05, 0.95);
                            set_fn(this, next);
                            this.persist_settings();
                            cx.notify();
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
                        .child(div().h_full().w(gpui::relative(frac)).bg(p.accent)),
                )
                .child(
                    canvas(move |b, _, _| track_paint.set(b), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                ),
        )
        .child(
            div()
                .id((id_prefix, 2u64))
                .px(px(7.))
                .py(px(2.))
                .rounded(radius::SMALL)
                .bg(p.hover)
                .text_xs()
                .text_color(p.text)
                .cursor_pointer()
                .child("+")
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next = ((clamped + 0.05) * 100.0).round() / 100.0;
                    set_fn(this, next.clamp(0.05, 0.95));
                    this.persist_settings();
                    cx.notify();
                })),
        )
        .child(
            div()
                .w(px(44.))
                .text_xs()
                .text_color(p.text)
                .child(format!("{clamped:.2}")),
        )
}

fn seahash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}
