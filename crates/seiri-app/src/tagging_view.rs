//! Tagging Dashboard (`Phase A`) + worker/download supervisor state (`M6-T04`).

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, Bounds, Context, Entity, InteractiveElement, IntoElement,
    ObjectFit, ParentElement, Pixels, Role, ScrollHandle, StatefulInteractiveElement, Styled,
    StyledImage as _, Window, canvas, div, hsla, img, px,
};
use seiri_core::{MediaItem, MediaKind};
use seiri_db::{CaptionKind, LibraryDb, MediaCaptionRecord, TaggingItemStatus, TaggingListFilter};
use seiri_media::resolve_media_path;
use seiri_tagger::catalog::{
    ModelCatalogEntry, ModelRole, PreprocessKind, TagMediaKind, build_custom_hf_entry,
    delete_model_files, install_local_custom_model, is_model_installed, merged_catalog,
};
use seiri_tagger::cuda_runtime::{
    CudaInstallProgress, CudaRuntimeStatus, cuda_runtime_status, install_cuda_runtime,
    remove_cuda_runtime,
};
use seiri_tagger::danbooru::{DanbooruEndpoints, sync_danbooru_graph};
use seiri_tagger::download::{DownloadProgress, download_model};
use seiri_tagger::ffmpeg_runtime::{
    FfmpegInstallProgress, FfmpegInstallStatus, ffmpeg_install_status, install_ffmpeg_runtime,
    remove_ffmpeg_runtime,
};
use seiri_tagger::labels::TagThresholdConfig;
use seiri_tagger::llama_runtime::{
    LlamaInstallProgress, LlamaInstallStatus, install_llama_runtime, llama_runtime_status,
    remove_llama_runtime,
};
use seiri_tagger::models_directory;
use seiri_tagger::queue::{
    BatchTagConfig, LabTagOutput, QueuePhase, QueueProgress, TagPriority, TagQueueHandle,
    TagWorkItem, resolve_installed_taggers, run_clip_embedding_batch, run_single_test_tag,
    run_tagging_batch,
};
use seiri_tagger::supervisor::resolve_worker_exe_path;
use seiri_tagger::vlm_whisper::{
    TranscribeOutcome, caption_media_with_llama, transcribe_video_with_whisper,
};
use seiri_tagger::whisper_runtime::{
    WhisperInstallProgress, WhisperInstallStatus, install_whisper_runtime, remove_whisper_runtime,
    whisper_runtime_status,
};
use seiri_ui::input::{Input, InputState};
use seiri_ui::scrollbar::{Scrollbar, ScrollbarMode};
use seiri_ui::tokens::{BORDER, icon, radius, space, typography};
use seiri_ui::{FluentBuilder as _, Icon, IconName, Palette, h_flex, v_flex};

use crate::menu::{MenuItem, OpenMenu};
use crate::preview_pane::chip_tint;
use crate::settings_view::{SettingsSection, action_chip, fluent_switch, icon_action_btn};
use crate::shell::SeiriShell;
use crate::win_dialogs::pick_file;
use seiri_app::library::{
    TaggingDashboardSnapshot, collect_failed_work_items, collect_missing_clip_work_items,
    collect_older_model_work_items, collect_untagged_work_items,
    collect_untagged_work_items_for_folder, collect_work_items_by_ids, load_danbooru_counts,
    load_tagging_dashboard, save_item_caption_or_transcript,
};
use seiri_app::state::{RatingFilter, format_count};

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
    pub last_summary: Option<String>,
    pub last_active_provider: Option<String>,
    pub last_provider_note: Option<String>,
    pub logs: Vec<String>,
    pub logs_open: bool,
    pub downloads: HashMap<String, ActiveModelDownload>,
    pub cuda_status: CudaRuntimeStatus,
    pub cuda_installing: bool,
    pub cuda_progress: Option<CudaInstallProgress>,
    pub cuda_cancel: Option<Arc<AtomicBool>>,
    pub ffmpeg_status: FfmpegInstallStatus,
    pub ffmpeg_installing: bool,
    pub ffmpeg_progress: Option<FfmpegInstallProgress>,
    pub ffmpeg_cancel: Option<Arc<AtomicBool>>,
    pub ffmpeg_available: bool,
    pub llama_status: LlamaInstallStatus,
    pub llama_installing: bool,
    pub llama_progress: Option<LlamaInstallProgress>,
    pub llama_cancel: Option<Arc<AtomicBool>>,
    pub whisper_status: WhisperInstallStatus,
    pub whisper_installing: bool,
    pub whisper_progress: Option<WhisperInstallProgress>,
    pub whisper_cancel: Option<Arc<AtomicBool>>,
    pub active_vlm_whisper_label: Option<String>,
    pub danbooru_syncing: bool,
    pub danbooru_counts: (usize, usize),
    pub custom_repo_input: Entity<InputState>,
    pub custom_preprocess: PreprocessKind,
    pub preprocess_dropdown_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub dashboard: TaggingDashboardSnapshot,
    pub list_filter: TaggingListFilter,
    pub filter_folder_id: Option<i64>,
    pub filter_folder_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub queue_search_input: Entity<InputState>,
    pub queue_search_text: String,
    pub bridge_menu_open: bool,
    pub scroll: ScrollHandle,
    // Testing Lab (zero DB/sidecar writes)
    pub lab_target_path: Option<PathBuf>,
    pub lab_target_thumb: Option<Arc<gpui::RenderImage>>,
    pub lab_selected_model_ids: Vec<String>,
    pub lab_thresholds: TagThresholdConfig,
    pub lab_running: bool,
    pub lab_error: Option<String>,
    pub lab_result: Option<LabTagOutput>,
    pub lab_preset_name_input: Entity<InputState>,
    pub lab_show_excluded: bool,
}

impl TaggerUiState {
    pub fn new(window: &mut Window, cx: &mut Context<SeiriShell>) -> Self {
        let custom_repo_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("owner/repo or HuggingFace URL…"));
        let queue_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search filename or path…"));
        let lab_preset_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Preset name…"));
        let data_dir = seiri_app::data_directory();
        let ffmpeg_status = ffmpeg_install_status(&data_dir);
        let ffmpeg_available = ffmpeg_status.installed;
        let llama_status = llama_runtime_status(&data_dir);
        let whisper_status = whisper_runtime_status(&data_dir);
        Self {
            running_job: None,
            queue_handle: None,
            progress: None,
            last_summary: None,
            last_active_provider: None,
            last_provider_note: None,
            logs: Vec::new(),
            logs_open: false,
            downloads: HashMap::new(),
            cuda_status: cuda_runtime_status(&data_dir),
            cuda_installing: false,
            cuda_progress: None,
            cuda_cancel: None,
            ffmpeg_status,
            ffmpeg_installing: false,
            ffmpeg_progress: None,
            ffmpeg_cancel: None,
            ffmpeg_available,
            llama_status,
            llama_installing: false,
            llama_progress: None,
            llama_cancel: None,
            whisper_status,
            whisper_installing: false,
            whisper_progress: None,
            whisper_cancel: None,
            active_vlm_whisper_label: None,
            danbooru_syncing: false,
            danbooru_counts: (0, 0),
            custom_repo_input,
            custom_preprocess: PreprocessKind::WdV3,
            preprocess_dropdown_bounds: Rc::new(Cell::new(Bounds::default())),
            dashboard: TaggingDashboardSnapshot::default(),
            list_filter: TaggingListFilter::All,
            filter_folder_id: None,
            filter_folder_bounds: Rc::new(Cell::new(Bounds::default())),
            queue_search_input,
            queue_search_text: String::new(),
            bridge_menu_open: false,
            scroll: ScrollHandle::new(),
            lab_target_path: None,
            lab_target_thumb: None,
            lab_selected_model_ids: Vec::new(),
            lab_thresholds: TagThresholdConfig::default(),
            lab_running: false,
            lab_error: None,
            lab_result: None,
            lab_preset_name_input,
            lab_show_excluded: true,
        }
    }

    pub fn push_log(&mut self, line: impl Into<String>) {
        self.logs.insert(0, line.into());
        if self.logs.len() > 150 {
            self.logs.truncate(150);
        }
    }
}

impl SeiriShell {
    pub(crate) fn set_lab_target_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.tagger_ui.lab_target_path = Some(path.clone());
        self.tagger_ui.lab_error = None;
        self.tagger_ui.lab_result = None;
        if let Some(old) = self.tagger_ui.lab_target_thumb.take() {
            cx.defer(move |cx| cx.drop_image(old, None));
        }
        cx.spawn(async move |this, cx| {
            let decoded = cx
                .background_spawn(async move { seiri_media::decode_thumbnail(&path, 256) })
                .await;
            if let Ok(thumb) = decoded {
                let bgra = seiri_app::thumb_cache::rgba_to_bgra(&thumb.pixels);
                let frame = gpui::ImageFrame::from_bgra(
                    thumb.width,
                    thumb.height,
                    bgra,
                    Duration::from_millis(0),
                );
                let _ = this.update(cx, |shell, cx| {
                    if let Some(old) = shell.tagger_ui.lab_target_thumb.take() {
                        cx.defer(move |cx| cx.drop_image(old, None));
                    }
                    if let Ok(frame) = frame {
                        shell.tagger_ui.lab_target_thumb =
                            Some(Arc::new(gpui::RenderImage::from_frames(vec![frame])));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn use_selected_gallery_image_for_lab(&mut self, cx: &mut Context<Self>) {
        let path = self
            .primary_selected_item()
            .and_then(|item| seiri_app::library::abs_path_for(item, &self.snapshot.folder_roots));
        if let Some(p) = path {
            self.set_lab_target_path(p, cx);
        } else {
            self.tagger_ui.lab_error =
                Some("Select an image in the gallery first, or click Pick image…".to_string());
            cx.notify();
        }
    }

    pub(crate) fn pick_lab_image(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_spawn(async move {
                    pick_file(&[(
                        "Images & Videos",
                        "*.png;*.jpg;*.jpeg;*.webp;*.gif;*.bmp;*.avif;*.jxl;*.mp4;*.webm;*.mkv",
                    )])
                })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |shell, cx| {
                    shell.set_lab_target_path(path, cx);
                });
            }
        })
        .detach();
    }

    pub(crate) fn run_testing_lab_tag(&mut self, cx: &mut Context<Self>) {
        if self.tagger_ui.lab_running {
            return;
        }
        let Some(image_path) = self.tagger_ui.lab_target_path.clone() else {
            self.tagger_ui.lab_error =
                Some("Pick an image (or select one in the gallery) first.".to_string());
            cx.notify();
            return;
        };
        let model_ids = if self.tagger_ui.lab_selected_model_ids.is_empty() {
            self.settings.tagger.enabled_model_ids.clone()
        } else {
            self.tagger_ui.lab_selected_model_ids.clone()
        };
        if model_ids.is_empty() {
            self.tagger_ui.lab_error =
                Some("Enable or select at least one installed image tagger.".to_string());
            cx.notify();
            return;
        }
        let worker_exe = match resolve_worker_exe_path(None) {
            Ok(p) => p,
            Err(err) => {
                self.tagger_ui.lab_error = Some(err.to_string());
                cx.notify();
                return;
            }
        };
        let data_dir = seiri_app::data_directory();
        let settings = self.settings.clone();
        self.tagger_ui.lab_running = true;
        self.tagger_ui.lab_error = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    run_single_test_tag(&data_dir, &worker_exe, &settings, &model_ids, &image_path)
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                shell.tagger_ui.lab_running = false;
                match res {
                    Ok(out) => {
                        shell.tagger_ui.lab_result = Some(out);
                        shell.tagger_ui.lab_error = None;
                    }
                    Err(err) => {
                        shell.tagger_ui.lab_error = Some(err);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn refresh_tagging_dashboard(&mut self, cx: &mut Context<Self>) {
        let db_path = self.db_path.clone();
        let mut enabled_ids = self.settings.tagger.enabled_model_ids.clone();
        for vid in &self.settings.tagger.enabled_video_model_ids {
            if !enabled_ids.iter().any(|id| id.eq_ignore_ascii_case(vid)) {
                enabled_ids.push(vid.clone());
            }
        }
        let filter = self.tagger_ui.list_filter;
        let filter_folder = self.tagger_ui.filter_folder_id;
        let search_q = self.tagger_ui.queue_search_text.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    load_tagging_dashboard(&db_path, &enabled_ids, filter, filter_folder, &search_q)
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                if let Ok(snap) = res {
                    shell.tagger_ui.dashboard = snap;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn dismiss_tag_failure(&mut self, media_id: i64, cx: &mut Context<Self>) {
        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let db = LibraryDb::open(&db_path).map_err(|e| e.to_string())?;
                    db.dismiss_tag_failure(media_id).map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(()) => {
                        shell.status_notice =
                            Some("Dismissed item from untagged tagging queue".to_string());
                        shell.refresh_tagging_dashboard(cx);
                    }
                    Err(err) => {
                        shell.status_notice = Some(format!("Dismiss failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn dismiss_all_tag_failures(&mut self, cx: &mut Context<Self>) {
        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let db = LibraryDb::open(&db_path).map_err(|e| e.to_string())?;
                    db.dismiss_all_tag_failures().map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(n) => {
                        shell.status_notice = Some(format!(
                            "Dismissed {} item{} from untagged queue",
                            format_count(n),
                            if n == 1 { "" } else { "s" }
                        ));
                        shell.refresh_tagging_dashboard(cx);
                    }
                    Err(err) => {
                        shell.status_notice = Some(format!("Dismiss all failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn undismiss_tag_item(&mut self, media_id: i64, cx: &mut Context<Self>) {
        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let db = LibraryDb::open(&db_path).map_err(|e| e.to_string())?;
                    db.undismiss_tag_item(media_id).map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(()) => {
                        shell.status_notice = Some("Restored item to tagging queue".to_string());
                        shell.refresh_tagging_dashboard(cx);
                    }
                    Err(err) => {
                        shell.status_notice = Some(format!("Restore failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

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

    pub(crate) fn start_cuda_runtime_install(&mut self, cx: &mut Context<Self>) {
        if self.tagger_ui.cuda_installing {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.tagger_ui.cuda_installing = true;
        self.tagger_ui.cuda_cancel = Some(Arc::clone(&cancel));
        self.tagger_ui.cuda_progress = None;
        self.tagger_ui
            .push_log("Installing CUDA 13 + cuDNN 9 runtime DLLs from PyPI…");
        cx.notify();

        let (tx, rx) = mpsc::channel::<CudaInstallProgress>();
        let data_dir = seiri_app::data_directory();
        let cancel_bg = Arc::clone(&cancel);

        let task_bg = cx.background_spawn(async move {
            install_cuda_runtime(&data_dir, &cancel_bg, &mut |p| {
                let _ = tx.send(p);
            })
            .map_err(|e| e.to_string())
        });

        cx.spawn(async move |this, cx| {
            let mut task = Some(task_bg);
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let mut latest = None;
                while let Ok(p) = rx.try_recv() {
                    latest = Some(p);
                }
                let mut done_res: Option<Result<CudaRuntimeStatus, String>> = None;
                if let Some(t) = task.as_mut()
                    && futures_poll_ready(t, &mut done_res)
                {
                    task = None;
                }
                let _ = this.update(cx, |shell, cx| {
                    if let Some(prog) = latest {
                        shell.tagger_ui.cuda_progress = Some(prog);
                    }
                    if let Some(res) = done_res.take() {
                        shell.tagger_ui.cuda_installing = false;
                        shell.tagger_ui.cuda_cancel = None;
                        shell.tagger_ui.cuda_progress = None;
                        match res {
                            Ok(status) => {
                                shell.tagger_ui.cuda_status = status;
                                shell.tagger_ui.last_provider_note = None;
                                shell.tagger_ui.last_active_provider = None;
                                shell.tagger_ui.push_log("CUDA Runtime installed cleanly.");
                                shell.status_notice = Some(
                                    "CUDA Runtime installed — next tagging job will use CUDA"
                                        .to_string(),
                                );
                            }
                            Err(err) => {
                                shell.tagger_ui.cuda_status =
                                    cuda_runtime_status(&seiri_app::data_directory());
                                shell
                                    .tagger_ui
                                    .push_log(format!("CUDA Runtime install error: {err}"));
                                shell.status_notice = Some(format!("CUDA Runtime install: {err}"));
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

    pub(crate) fn cancel_cuda_runtime_install(&mut self, cx: &mut Context<Self>) {
        if let Some(ref c) = self.tagger_ui.cuda_cancel {
            c.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        cx.notify();
    }

    pub(crate) fn remove_cuda_runtime_files(&mut self, cx: &mut Context<Self>) {
        if self.tagger_ui.cuda_installing || self.tagger_ui.running_job.is_some() {
            return;
        }
        let data_dir = seiri_app::data_directory();
        match remove_cuda_runtime(&data_dir) {
            Ok(()) => {
                self.tagger_ui.cuda_status = cuda_runtime_status(&data_dir);
                self.tagger_ui.last_active_provider = None;
                self.tagger_ui.last_provider_note = None;
                self.tagger_ui.push_log("Removed CUDA Runtime DLLs.");
                self.status_notice = Some("Removed CUDA Runtime DLLs".to_string());
            }
            Err(err) => {
                self.status_notice = Some(format!("Failed removing CUDA Runtime: {err}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn start_ffmpeg_install(&mut self, cx: &mut Context<Self>) {
        if self.tagger_ui.ffmpeg_installing {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.tagger_ui.ffmpeg_installing = true;
        self.tagger_ui.ffmpeg_cancel = Some(Arc::clone(&cancel));
        self.tagger_ui.ffmpeg_progress = None;
        self.tagger_ui
            .push_log("Downloading static ffmpeg for universal video thumbnails & keyframes…");
        cx.notify();

        let (tx, rx) = mpsc::channel::<FfmpegInstallProgress>();
        let data_dir = seiri_app::data_directory();
        let cancel_bg = Arc::clone(&cancel);

        let task_bg = cx.background_spawn(async move {
            install_ffmpeg_runtime(&data_dir, &cancel_bg, &mut |p| {
                let _ = tx.send(p);
            })
            .map_err(|e| e.to_string())
        });

        cx.spawn(async move |this, cx| {
            let mut task = Some(task_bg);
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let mut latest = None;
                while let Ok(p) = rx.try_recv() {
                    latest = Some(p);
                }
                let mut done_res: Option<Result<FfmpegInstallStatus, String>> = None;
                if let Some(t) = task.as_mut()
                    && futures_poll_ready(t, &mut done_res)
                {
                    task = None;
                }
                let _ = this.update(cx, |shell, cx| {
                    if let Some(prog) = latest {
                        shell.tagger_ui.ffmpeg_progress = Some(prog);
                    }
                    if let Some(res) = done_res.take() {
                        shell.tagger_ui.ffmpeg_installing = false;
                        shell.tagger_ui.ffmpeg_cancel = None;
                        shell.tagger_ui.ffmpeg_progress = None;
                        match res {
                            Ok(status) => {
                                shell.tagger_ui.ffmpeg_available = status.installed;
                                shell.tagger_ui.ffmpeg_status = status;
                                shell
                                    .tagger_ui
                                    .push_log("ffmpeg installed cleanly — refreshing video cache.");
                                if let Some(ref cache) = shell.thumb_cache {
                                    cache.update(cx, |c, cx| {
                                        let _ = c.clear_disk_and_gpu(cx);
                                    });
                                }
                                shell.status_notice = Some(
                                    "ffmpeg installed — video thumbnails & scene-change keyframes active"
                                        .to_string(),
                                );
                            }
                            Err(err) => {
                                let status = ffmpeg_install_status(&seiri_app::data_directory());
                                shell.tagger_ui.ffmpeg_available = status.installed;
                                shell.tagger_ui.ffmpeg_status = status;
                                shell
                                    .tagger_ui
                                    .push_log(format!("ffmpeg install error: {err}"));
                                shell.status_notice = Some(format!("ffmpeg install: {err}"));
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

    pub(crate) fn cancel_ffmpeg_install(&mut self, cx: &mut Context<Self>) {
        if let Some(ref c) = self.tagger_ui.ffmpeg_cancel {
            c.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        cx.notify();
    }

    pub(crate) fn remove_ffmpeg_files(&mut self, cx: &mut Context<Self>) {
        if self.tagger_ui.ffmpeg_installing || self.tagger_ui.running_job.is_some() {
            return;
        }
        let data_dir = seiri_app::data_directory();
        match remove_ffmpeg_runtime(&data_dir) {
            Ok(()) => {
                let status = ffmpeg_install_status(&data_dir);
                self.tagger_ui.ffmpeg_available = status.installed;
                self.tagger_ui.ffmpeg_status = status;
                self.tagger_ui.push_log("Removed installed ffmpeg binary.");
                self.status_notice = Some("Removed ffmpeg binary".to_string());
            }
            Err(err) => {
                self.tagger_ui
                    .push_log(format!("Failed removing ffmpeg: {err}"));
                self.status_notice = Some(format!("Failed removing ffmpeg: {err}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn start_llama_runtime_install(&mut self, cx: &mut Context<Self>) {
        if self.tagger_ui.llama_installing {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.tagger_ui.llama_installing = true;
        self.tagger_ui.llama_cancel = Some(Arc::clone(&cancel));
        self.tagger_ui.llama_progress = None;
        self.tagger_ui
            .push_log("Installing llama.cpp (llama-mtmd-cli) for local VLM captioning…");
        cx.notify();

        let (tx, rx) = mpsc::channel::<LlamaInstallProgress>();
        let data_dir = seiri_app::data_directory();
        let cancel_bg = Arc::clone(&cancel);

        let task_bg = cx.background_spawn(async move {
            install_llama_runtime(&data_dir, &cancel_bg, &mut |p| {
                let _ = tx.send(p);
            })
            .map_err(|e| e.to_string())
        });

        cx.spawn(async move |this, cx| {
            let mut task = Some(task_bg);
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let mut latest = None;
                while let Ok(p) = rx.try_recv() {
                    latest = Some(p);
                }
                let mut done_res: Option<Result<LlamaInstallStatus, String>> = None;
                if let Some(t) = task.as_mut()
                    && futures_poll_ready(t, &mut done_res)
                {
                    task = None;
                }
                let _ = this.update(cx, |shell, cx| {
                    if let Some(prog) = latest {
                        shell.tagger_ui.llama_progress = Some(prog);
                    }
                    if let Some(res) = done_res.take() {
                        shell.tagger_ui.llama_installing = false;
                        shell.tagger_ui.llama_cancel = None;
                        shell.tagger_ui.llama_progress = None;
                        match res {
                            Ok(status) => {
                                let backend = status
                                    .backend
                                    .clone()
                                    .unwrap_or_else(|| "ready".to_string());
                                shell.tagger_ui.llama_status = status;
                                shell.tagger_ui.push_log(format!(
                                    "llama.cpp installed ({backend}) — ready for captioning."
                                ));
                                shell.status_notice =
                                    Some(format!("llama.cpp ({backend}) installed"));
                            }
                            Err(err) => {
                                shell.tagger_ui.llama_status =
                                    llama_runtime_status(&seiri_app::data_directory());
                                shell
                                    .tagger_ui
                                    .push_log(format!("llama.cpp install error: {err}"));
                                shell.status_notice = Some(format!("llama.cpp install: {err}"));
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

    pub(crate) fn cancel_llama_runtime_install(&mut self, cx: &mut Context<Self>) {
        if let Some(ref c) = self.tagger_ui.llama_cancel {
            c.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        cx.notify();
    }

    pub(crate) fn remove_llama_runtime_files(&mut self, cx: &mut Context<Self>) {
        if self.tagger_ui.llama_installing || self.tagger_ui.active_vlm_whisper_label.is_some() {
            return;
        }
        let data_dir = seiri_app::data_directory();
        match remove_llama_runtime(&data_dir) {
            Ok(()) => {
                self.tagger_ui.llama_status = llama_runtime_status(&data_dir);
                self.tagger_ui.push_log("Removed llama.cpp runtime.");
                self.status_notice = Some("Removed llama.cpp runtime".to_string());
            }
            Err(err) => {
                self.status_notice = Some(format!("Failed removing llama.cpp: {err}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn start_whisper_runtime_install(&mut self, cx: &mut Context<Self>) {
        if self.tagger_ui.whisper_installing {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.tagger_ui.whisper_installing = true;
        self.tagger_ui.whisper_cancel = Some(Arc::clone(&cancel));
        self.tagger_ui.whisper_progress = None;
        self.tagger_ui
            .push_log("Installing whisper.cpp (whisper-cli) for video audio transcription…");
        cx.notify();

        let (tx, rx) = mpsc::channel::<WhisperInstallProgress>();
        let data_dir = seiri_app::data_directory();
        let cancel_bg = Arc::clone(&cancel);

        let task_bg = cx.background_spawn(async move {
            install_whisper_runtime(&data_dir, &cancel_bg, &mut |p| {
                let _ = tx.send(p);
            })
            .map_err(|e| e.to_string())
        });

        cx.spawn(async move |this, cx| {
            let mut task = Some(task_bg);
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let mut latest = None;
                while let Ok(p) = rx.try_recv() {
                    latest = Some(p);
                }
                let mut done_res: Option<Result<WhisperInstallStatus, String>> = None;
                if let Some(t) = task.as_mut()
                    && futures_poll_ready(t, &mut done_res)
                {
                    task = None;
                }
                let _ = this.update(cx, |shell, cx| {
                    if let Some(prog) = latest {
                        shell.tagger_ui.whisper_progress = Some(prog);
                    }
                    if let Some(res) = done_res.take() {
                        shell.tagger_ui.whisper_installing = false;
                        shell.tagger_ui.whisper_cancel = None;
                        shell.tagger_ui.whisper_progress = None;
                        match res {
                            Ok(status) => {
                                let backend = status
                                    .backend
                                    .clone()
                                    .unwrap_or_else(|| "ready".to_string());
                                shell.tagger_ui.whisper_status = status;
                                shell.tagger_ui.push_log(format!(
                                    "whisper.cpp installed ({backend}) — ready for transcription."
                                ));
                                shell.status_notice =
                                    Some(format!("whisper.cpp ({backend}) installed"));
                            }
                            Err(err) => {
                                shell.tagger_ui.whisper_status =
                                    whisper_runtime_status(&seiri_app::data_directory());
                                shell
                                    .tagger_ui
                                    .push_log(format!("whisper.cpp install error: {err}"));
                                shell.status_notice = Some(format!("whisper.cpp install: {err}"));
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

    pub(crate) fn cancel_whisper_runtime_install(&mut self, cx: &mut Context<Self>) {
        if let Some(ref c) = self.tagger_ui.whisper_cancel {
            c.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        cx.notify();
    }

    pub(crate) fn remove_whisper_runtime_files(&mut self, cx: &mut Context<Self>) {
        if self.tagger_ui.whisper_installing || self.tagger_ui.active_vlm_whisper_label.is_some() {
            return;
        }
        let data_dir = seiri_app::data_directory();
        match remove_whisper_runtime(&data_dir) {
            Ok(()) => {
                self.tagger_ui.whisper_status = whisper_runtime_status(&data_dir);
                self.tagger_ui.push_log("Removed whisper.cpp runtime.");
                self.status_notice = Some("Removed whisper.cpp runtime".to_string());
            }
            Err(err) => {
                self.status_notice = Some(format!("Failed removing whisper.cpp: {err}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn run_captioner_on_item(
        &mut self,
        media_id: i64,
        media_path: std::path::PathBuf,
        media_kind: TagMediaKind,
        entry: ModelCatalogEntry,
        cx: &mut Context<Self>,
    ) {
        if self.tagger_ui.active_vlm_whisper_label.is_some() {
            self.status_notice = Some("Caption/transcription already running".to_string());
            cx.notify();
            return;
        }
        let label = format!("Captioning with {}…", entry.display_name);
        self.tagger_ui.active_vlm_whisper_label = Some(label.clone());
        self.tagger_ui.push_log(label);
        cx.notify();

        let data_dir = seiri_app::data_directory();
        let db_path = self.db_path.clone();
        let keyframes = self.settings.tagger.video_keyframes;
        let model_name = entry.display_name.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let out = caption_media_with_llama(
                        &data_dir,
                        &entry,
                        &media_path,
                        media_kind,
                        keyframes,
                    )
                    .map_err(|e| e.to_string())?;
                    save_item_caption_or_transcript(
                        &db_path,
                        &media_path,
                        &MediaCaptionRecord {
                            media_id,
                            model_id: out.model_id,
                            kind: CaptionKind::Caption,
                            text: out.text,
                            lang: None,
                            updated_at: out.updated_at,
                        },
                    )
                })
                .await;

            let _ = this.update(cx, |shell, cx| {
                shell.tagger_ui.active_vlm_whisper_label = None;
                match res {
                    Ok(caps) => {
                        if let Some((cur_id, insp)) = shell.preview_inspector.as_mut()
                            && *cur_id == media_id
                        {
                            insp.captions = caps;
                        }
                        shell
                            .tagger_ui
                            .push_log(format!("Saved {model_name} caption."));
                        shell.status_notice = Some(format!("Saved {model_name} caption"));
                    }
                    Err(err) => {
                        shell.tagger_ui.push_log(format!("Caption failed: {err}"));
                        shell.status_notice = Some(format!("Caption failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn run_transcriber_on_item(
        &mut self,
        media_id: i64,
        media_path: std::path::PathBuf,
        entry: ModelCatalogEntry,
        cx: &mut Context<Self>,
    ) {
        if self.tagger_ui.active_vlm_whisper_label.is_some() {
            self.status_notice = Some("Caption/transcription already running".to_string());
            cx.notify();
            return;
        }
        let label = format!("Transcribing with {}…", entry.display_name);
        self.tagger_ui.active_vlm_whisper_label = Some(label.clone());
        self.tagger_ui.push_log(label);
        cx.notify();

        let data_dir = seiri_app::data_directory();
        let db_path = self.db_path.clone();
        let model_name = entry.display_name.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    match transcribe_video_with_whisper(&data_dir, &entry, &media_path)
                        .map_err(|e| e.to_string())?
                    {
                        TranscribeOutcome::NoAudioStream => Ok::<_, String>(None),
                        TranscribeOutcome::Transcribed {
                            model_id,
                            text,
                            lang,
                            updated_at,
                        } => {
                            if text.trim().is_empty() {
                                Ok(Some((Vec::new(), true)))
                            } else {
                                let caps = save_item_caption_or_transcript(
                                    &db_path,
                                    &media_path,
                                    &MediaCaptionRecord {
                                        media_id,
                                        model_id,
                                        kind: CaptionKind::Transcript,
                                        text,
                                        lang,
                                        updated_at,
                                    },
                                )?;
                                Ok(Some((caps, false)))
                            }
                        }
                    }
                })
                .await;

            let _ = this.update(cx, |shell, cx| {
                shell.tagger_ui.active_vlm_whisper_label = None;
                match res {
                    Ok(None) => {
                        shell
                            .tagger_ui
                            .push_log("Video has no audio stream — skipped transcription.");
                        shell.status_notice =
                            Some("No audio track found — skipped transcription".to_string());
                    }
                    Ok(Some((_, true))) => {
                        shell.tagger_ui.push_log("No speech detected in audio.");
                        shell.status_notice = Some("No speech detected in video audio".to_string());
                    }
                    Ok(Some((caps, false))) => {
                        if let Some((cur_id, insp)) = shell.preview_inspector.as_mut()
                            && *cur_id == media_id
                        {
                            insp.captions = caps;
                        }
                        shell
                            .tagger_ui
                            .push_log(format!("Saved {model_name} transcript."));
                        shell.status_notice = Some(format!("Saved {model_name} transcript"));
                    }
                    Err(err) => {
                        shell
                            .tagger_ui
                            .push_log(format!("Transcription failed: {err}"));
                        shell.status_notice = Some(format!("Transcription failed: {err}"));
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
        if entry.is_captioner() && !self.tagger_ui.llama_status.installed {
            self.settings_runtime_notice_sections.insert("caption");
        } else if entry.is_transcriber() && !self.tagger_ui.whisper_status.installed {
            self.settings_runtime_notice_sections.insert("transcribe");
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

        let dl_entry = entry.clone();
        let dl_task = cx.background_spawn(async move {
            let models_dir = models_directory(&data_dir);
            download_model(&dl_entry, &models_dir, &cancel_bg, &mut |p| {
                let _ = tx.send(p);
            })
            .map_err(|e| e.to_string())
        });

        cx.spawn(async move |this, cx| {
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
                        let dl_role = entry.role;
                        match res {
                            Ok(()) => {
                                shell.tagger_ui.push_log(format!("Installed {mname}"));
                                let models_dir_chk = models_directory(&seiri_app::data_directory());
                                let catalog_chk =
                                    merged_catalog(&shell.settings.tagger.custom_models);
                                match dl_role {
                                    ModelRole::ImageTagger => {
                                        shell.settings.tagger.enabled_model_ids.retain(|id| {
                                            catalog_chk.iter().any(|m| {
                                                m.is_tagger()
                                                    && m.targets.image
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
                                    ModelRole::VideoTagger => {
                                        if !shell
                                            .settings
                                            .tagger
                                            .enabled_video_model_ids
                                            .iter()
                                            .any(|id| id.eq_ignore_ascii_case(&mid))
                                        {
                                            shell.settings.tagger.enabled_video_model_ids.push(mid);
                                        }
                                        shell.persist_settings();
                                    }
                                    ModelRole::Captioner
                                    | ModelRole::Transcriber
                                    | ModelRole::Embedding => {
                                        // Optional experimental/embedding models remain off by default on download.
                                    }
                                }
                                shell.refresh_tagging_dashboard(cx);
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
                self.settings
                    .tagger
                    .enabled_video_model_ids
                    .retain(|id| !id.eq_ignore_ascii_case(&entry.id));
                self.settings
                    .tagger
                    .enabled_captioner_ids
                    .retain(|id| !id.eq_ignore_ascii_case(&entry.id));
                self.settings
                    .tagger
                    .enabled_transcriber_ids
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
                self.refresh_tagging_dashboard(cx);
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
                    let labels = if preprocess.requires_label_file() {
                        pick_file(&[("Tag Labels (CSV / JSON / TXT)", "*.csv;*.json;*.txt")])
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
                    shell.refresh_tagging_dashboard(cx);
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

    pub(crate) fn start_tag_untagged_for_folder(&mut self, folder_id: i64, cx: &mut Context<Self>) {
        let db_path = self.db_path.clone();
        cx.spawn(async move |this, cx| {
            let items = cx
                .background_spawn(async move {
                    collect_untagged_work_items_for_folder(&db_path, folder_id)
                })
                .await;
            let _ = this.update(cx, |shell, cx| match items {
                Ok(list) if list.is_empty() => {
                    shell.status_notice = Some("No untagged items in this folder".to_string());
                    cx.notify();
                }
                Ok(list) => shell.launch_tag_batch(ActiveTaggerJob::Tagging, list, cx),
                Err(err) => {
                    shell
                        .tagger_ui
                        .push_log(format!("Failed preparing folder queue: {err}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn start_tag_older_model(&mut self, cx: &mut Context<Self>) {
        let db_path = self.db_path.clone();
        let mut enabled_ids = self.settings.tagger.enabled_model_ids.clone();
        for vid in &self.settings.tagger.enabled_video_model_ids {
            if !enabled_ids.iter().any(|id| id.eq_ignore_ascii_case(vid)) {
                enabled_ids.push(vid.clone());
            }
        }
        cx.spawn(async move |this, cx| {
            let items = cx
                .background_spawn(
                    async move { collect_older_model_work_items(&db_path, &enabled_ids) },
                )
                .await;
            let _ = this.update(cx, |shell, cx| match items {
                Ok(list) if list.is_empty() => {
                    shell.status_notice = Some("No older-model items to re-tag".to_string());
                    cx.notify();
                }
                Ok(list) => shell.launch_tag_batch(ActiveTaggerJob::Tagging, list, cx),
                Err(err) => {
                    shell
                        .tagger_ui
                        .push_log(format!("Failed preparing re-tag queue: {err}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn retry_failed_items(&mut self, ids: Vec<i64>, cx: &mut Context<Self>) {
        let db_path = self.db_path.clone();
        let already_tagging = self.tagger_ui.running_job == Some(ActiveTaggerJob::Tagging);
        cx.spawn(async move |this, cx| {
            let items = cx
                .background_spawn(async move {
                    if ids.is_empty() {
                        collect_failed_work_items(&db_path)
                    } else {
                        collect_work_items_by_ids(&db_path, &ids, TagPriority::High)
                    }
                })
                .await;
            let _ = this.update(cx, |shell, cx| match items {
                Ok(list) if list.is_empty() => {
                    shell.status_notice = Some("No failed items to retry".to_string());
                    cx.notify();
                }
                Ok(list) => {
                    if already_tagging && let Some(ref handle) = shell.tagger_ui.queue_handle {
                        let n = list.len();
                        handle.push_priority(list);
                        shell
                            .tagger_ui
                            .push_log(format!("Retrying {n} failed item(s) with high priority"));
                        cx.notify();
                    } else {
                        shell.launch_tag_batch(ActiveTaggerJob::Tagging, list, cx);
                    }
                }
                Err(err) => {
                    shell
                        .tagger_ui
                        .push_log(format!("Failed preparing retry queue: {err}"));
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
                let msg = "Install CLIP ViT-B/32 in Settings → Tagging & Models first.";
                self.tagger_ui.push_log(msg);
                self.status_notice = Some(msg.to_string());
                cx.notify();
                return;
            }
        } else {
            let selection = resolve_installed_taggers(&self.settings, &models_dir);
            if selection.active.is_empty() {
                let msg = "Download a tagger model in Settings → Tagging & Models before tagging.";
                self.tagger_ui.push_log(msg);
                self.status_notice = Some(msg.to_string());
                cx.notify();
                return;
            }
            if !selection.skipped_missing_ids.is_empty()
                || !selection.fallback_activated_ids.is_empty()
            {
                let skipped_set: std::collections::HashSet<String> = selection
                    .skipped_missing_ids
                    .iter()
                    .map(|s| s.to_ascii_lowercase())
                    .collect();
                self.settings
                    .tagger
                    .enabled_model_ids
                    .retain(|id| !skipped_set.contains(&id.to_ascii_lowercase()));
                self.settings
                    .tagger
                    .enabled_video_model_ids
                    .retain(|id| !skipped_set.contains(&id.to_ascii_lowercase()));
                for fid in &selection.fallback_activated_ids {
                    if let Some(m) = catalog.iter().find(|c| c.id.eq_ignore_ascii_case(fid)) {
                        if m.targets.image
                            && !self
                                .settings
                                .tagger
                                .enabled_model_ids
                                .iter()
                                .any(|id| id.eq_ignore_ascii_case(fid))
                        {
                            self.settings.tagger.enabled_model_ids.push(fid.clone());
                        }
                        if m.targets.video
                            && !self
                                .settings
                                .tagger
                                .enabled_video_model_ids
                                .iter()
                                .any(|id| id.eq_ignore_ascii_case(fid))
                        {
                            self.settings
                                .tagger
                                .enabled_video_model_ids
                                .push(fid.clone());
                        }
                    }
                }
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
        self.tagger_ui.last_summary = None;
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
                        if !ev.ready_models.is_empty() {
                            let providers: Vec<&str> = ev
                                .ready_models
                                .iter()
                                .map(|m| m.provider.as_str())
                                .collect();
                            let unique = if providers.iter().all(|&p| p == providers[0]) {
                                providers[0].to_string()
                            } else {
                                providers.join(" / ")
                            };
                            shell.tagger_ui.last_active_provider = Some(unique);
                            shell.tagger_ui.last_provider_note =
                                ev.ready_models.iter().find_map(|m| m.note.clone());
                        }
                        shell.tagger_ui.progress = Some(ev);
                    }
                    if let Some(res) = finished_res.take() {
                        shell.tagger_ui.running_job = None;
                        shell.tagger_ui.queue_handle = None;
                        match res {
                            Ok(summary) => {
                                let msg = if summary.cancelled {
                                    format!("Cancelled ({} completed)", summary.tagged)
                                } else {
                                    format!(
                                        "Completed: {} tagged, {} failed",
                                        summary.tagged, summary.failed
                                    )
                                };
                                shell.tagger_ui.last_summary = Some(msg.clone());
                                shell.status_notice = Some(msg);
                            }
                            Err(err) => {
                                shell.tagger_ui.push_log(format!("Job error: {err}"));
                                shell.tagger_ui.last_summary = Some(format!("Failed: {err}"));
                                shell.status_notice = Some(format!("AI job failed: {err}"));
                            }
                        }
                        shell.reload_active_tab(cx);
                        shell.refresh_tagging_dashboard(cx);
                        if kind == ActiveTaggerJob::ClipEmbedding
                            || matches!(
                                shell.current_tab().section,
                                seiri_app::state::NavSection::Organize
                            )
                        {
                            shell.refresh_organize_snapshot(cx);
                        }
                        shell.refresh_preview_sidecar(cx);
                    } else {
                        if any_updated && should_reload {
                            shell.reload_active_tab(cx);
                            shell.refresh_tagging_dashboard(cx);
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

pub(crate) fn futures_poll_ready<T: Unpin + 'static>(
    task: &mut gpui::Task<T>,
    out: &mut Option<T>,
) -> bool {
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

fn format_eta(remaining: usize, items_per_sec: f32, paused: bool) -> String {
    if paused {
        return "Paused".to_string();
    }
    if remaining == 0 {
        return "0s".to_string();
    }
    if items_per_sec < 0.05 {
        return "Estimating…".to_string();
    }
    let secs = (remaining as f64 / f64::from(items_per_sec)).ceil() as u64;
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h {:02}m", secs / 3600, (secs % 3600) / 60)
    }
}

fn format_short_timestamp(iso: &str) -> String {
    if iso.len() >= 16 {
        let date = &iso[..10];
        let time = &iso[11..16];
        format!("{date} {time}")
    } else {
        iso.to_string()
    }
}

fn folder_label(root_path: &str, label: Option<&str>) -> String {
    if let Some(l) = label
        && !l.trim().is_empty()
    {
        return l.to_string();
    }
    Path::new(root_path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| seiri_core::strip_verbatim_str(root_path))
}

pub(crate) fn render_tagging_view(
    shell: &SeiriShell,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> AnyElement {
    let models_dir = models_directory(&seiri_app::data_directory());
    let catalog = merged_catalog(&shell.settings.tagger.custom_models);
    let st = &shell.tagger_ui;
    let dash = &st.dashboard;
    let is_busy = st.running_job.is_some();
    let selected_ids: Vec<i64> = shell.current_tab().selected_ids.iter().copied().collect();

    let clip_installed = catalog
        .iter()
        .find(|m| m.id == "clip-vit-b32-openai")
        .is_some_and(|e| is_model_installed(&models_dir, e));

    let active_taggers: Vec<&ModelCatalogEntry> = catalog
        .iter()
        .filter(|m| {
            m.is_tagger()
                && is_model_installed(&models_dir, m)
                && (shell
                    .settings
                    .tagger
                    .enabled_model_ids
                    .iter()
                    .any(|id| id.eq_ignore_ascii_case(&m.id))
                    || shell
                        .settings
                        .tagger
                        .enabled_video_model_ids
                        .iter()
                        .any(|id| id.eq_ignore_ascii_case(&m.id)))
        })
        .collect();
    let active_model_names = if active_taggers.is_empty() {
        "No active tagger".to_string()
    } else {
        active_taggers
            .iter()
            .map(|m| m.display_name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };

    let mut content = v_flex().w_full().max_w(px(1140.)).gap(space::LG).child(
        h_flex()
            .w_full()
            .justify_between()
            .items_center()
            .flex_wrap()
            .gap(space::MD)
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(
                        typography::TITLE
                            .apply(div())
                            .text_color(p.text)
                            .child("Tagging"),
                    )
                    .child(div().text_xs().text_color(p.text_secondary).child(format!(
                        "{} of {} tagged • Active: {}{}",
                        format_count(dash.tagged_items),
                        format_count(dash.total_items),
                        active_model_names,
                        if dash.ignored_items > 0 {
                            format!(" • {} ignored", format_count(dash.ignored_items))
                        } else {
                            String::new()
                        }
                    ))),
            )
            .child(action_chip(
                "tg-open-settings",
                "Models & Settings",
                IconName::SlidersHorizontal,
                false,
                p,
                cx.listener(|this, _, window, cx| {
                    this.open_settings_section(SettingsSection::Tagging, window, cx);
                }),
            )),
    );

    // 1. Top Summary Grid: compact Current Job + Per-Folder Coverage side-by-side
    let job_card = if is_busy && let Some(ref prog) = st.progress {
        let pct = if prog.total > 0 {
            ((prog.done as f32 / prog.total as f32) * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };
        let paused = st
            .queue_handle
            .as_ref()
            .is_some_and(TagQueueHandle::is_paused);
        let phase_label = match prog.phase {
            QueuePhase::Loading => "Loading model",
            QueuePhase::Tagging => "Tagging",
            QueuePhase::Embedding => "Computing CLIP",
            QueuePhase::Paused => "Paused",
            QueuePhase::Done => "Completed",
            QueuePhase::Cancelled => "Cancelled",
            QueuePhase::Error => "Error",
        };
        let remaining = prog.total.saturating_sub(prog.done);
        let eta = format_eta(remaining, prog.items_per_sec, paused);

        v_flex()
            .flex_1()
            .min_w(px(340.))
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
                    .gap(px(8.))
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child(format!(
                                        "{phase_label} • {} / {}",
                                        format_count(prog.done),
                                        format_count(prog.total)
                                    )),
                            )
                            .child(div().text_xs().text_color(p.text_secondary).child(format!(
                                "{:.1} items/s • ETA {eta}{}",
                                prog.items_per_sec,
                                if prog.failed > 0 {
                                    format!(" • {} failed", format_count(prog.failed))
                                } else {
                                    String::new()
                                }
                            ))),
                    )
                    .child(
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
                    ),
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
                            .w(gpui::relative(pct / 100.0))
                            .bg(p.accent),
                    ),
            )
            .child(
                h_flex()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(p.text_secondary)
                            .truncate()
                            .child(prog.current_file.clone()),
                    )
                    .when(!prog.ready_models.is_empty(), |d| {
                        let labels: Vec<String> = prog
                            .ready_models
                            .iter()
                            .map(|m| format!("{} ({})", m.id, m.provider))
                            .collect();
                        d.child(
                            div()
                                .text_xs()
                                .text_color(p.accent)
                                .truncate()
                                .child(labels.join(" • ")),
                        )
                    }),
            )
    } else {
        let untagged = dash.untagged_items;
        let sel_count = selected_ids.len();
        let sel_ids = selected_ids.clone();
        v_flex()
            .flex_1()
            .min_w(px(340.))
            .p(px(14.))
            .gap(px(10.))
            .justify_between()
            .rounded(radius::MEDIUM)
            .bg(p.card_bg)
            .border(BORDER)
            .border_color(p.border)
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("Current job"),
                    )
                    .when_some(st.last_active_provider.as_ref(), |d, prov| {
                        d.child(
                            div()
                                .px(px(7.))
                                .py(px(2.))
                                .rounded(px(8.))
                                .bg(p.selection)
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(p.accent)
                                .child(format!("Active: {prov}")),
                        )
                    }),
            )
            .child(
                div().text_xs().text_color(p.text_secondary).child(
                    st.last_summary
                        .clone()
                        .unwrap_or_else(|| "Idle • Ready to tag new or selected media".to_string()),
                ),
            )
            .child(
                h_flex()
                    .gap(px(6.))
                    .flex_wrap()
                    .child(tag_action_btn(
                        "tg-tag-untagged",
                        &if untagged > 0 {
                            format!("Tag untagged ({})", format_count(untagged))
                        } else {
                            "Tag untagged".to_string()
                        },
                        IconName::Sparkles,
                        true,
                        untagged == 0,
                        p,
                        cx.listener(|this, _, _, cx| this.start_tag_untagged(cx)),
                    ))
                    .child(tag_action_btn(
                        "tg-tag-selection",
                        &if sel_count > 0 {
                            format!("Selection ({})", format_count(sel_count))
                        } else {
                            "Selection".to_string()
                        },
                        IconName::Tag,
                        false,
                        sel_count == 0,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            this.start_tag_selection(sel_ids.clone(), cx);
                        }),
                    ))
                    .when(clip_installed, |d| {
                        d.child(tag_action_btn(
                            "tg-compute-clip",
                            "CLIP",
                            IconName::Images,
                            false,
                            false,
                            p,
                            cx.listener(|this, _, _, cx| this.start_clip_embeddings(cx)),
                        ))
                    }),
            )
    };

    let overall_pct = if dash.total_items > 0 {
        ((dash.tagged_items as f32 / dash.total_items as f32) * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let mut coverage_card = v_flex()
        .flex_1()
        .min_w(px(340.))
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
                .gap(px(8.))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child("Coverage"),
                )
                .child(div().text_xs().text_color(p.text_secondary).child(format!(
                    "{} / {} tagged ({overall_pct:.0}%)",
                    format_count(dash.tagged_items),
                    format_count(dash.total_items),
                ))),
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
                        .w(gpui::relative(overall_pct / 100.0))
                        .bg(p.accent),
                ),
        );

    if dash.folder_coverage.is_empty() {
        coverage_card = coverage_card.child(
            div()
                .text_xs()
                .text_color(p.text_tertiary)
                .child("No library folders configured."),
        );
    } else {
        let mut folders_col = v_flex().gap(px(6.));
        for (ix, folder) in dash.folder_coverage.iter().enumerate() {
            let f_pct = if folder.total > 0 {
                ((folder.tagged as f32 / folder.total as f32) * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            };
            let name = folder_label(&folder.root_path, folder.label.as_deref());
            let fid = folder.folder_id;
            folders_col = folders_col.child(
                v_flex()
                    .px(px(8.))
                    .py(px(6.))
                    .gap(px(4.))
                    .rounded(radius::SMALL)
                    .bg(p.tile_bg)
                    .border(BORDER)
                    .border_color(p.border)
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .items_center()
                                    .min_w_0()
                                    .child(
                                        Icon::new(IconName::Folder)
                                            .size(icon::XS)
                                            .text_color(p.accent),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(p.text)
                                            .truncate()
                                            .child(name),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .items_center()
                                    .child(div().text_xs().text_color(p.text_secondary).child(
                                        format!(
                                            "{}/{}",
                                            format_count(folder.tagged),
                                            format_count(folder.total),
                                        ),
                                    ))
                                    .when(folder.untagged > 0, |d| {
                                        d.child(
                                            h_flex()
                                                .id(("tg-cov-folder", ix))
                                                .role(Role::Button)
                                                .h(px(20.))
                                                .px(px(7.))
                                                .gap(px(4.))
                                                .items_center()
                                                .rounded(px(10.))
                                                .bg(p.selection)
                                                .border(BORDER)
                                                .border_color(p.selection_border)
                                                .text_xs()
                                                .text_color(p.accent)
                                                .when(!is_busy, |b| {
                                                    b.cursor_pointer()
                                                        .hover(|s| s.bg(p.hover))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.start_tag_untagged_for_folder(
                                                                    fid, cx,
                                                                );
                                                            },
                                                        ))
                                                })
                                                .child(format!(
                                                    "Tag {}",
                                                    format_count(folder.untagged)
                                                )),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(4.))
                            .rounded_full()
                            .bg(p.hover)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .w(gpui::relative(f_pct / 100.0))
                                    .bg(p.accent),
                            ),
                    ),
            );
        }
        coverage_card = coverage_card.child(folders_col);
    }

    content = content.child(
        h_flex()
            .w_full()
            .gap(space::MD)
            .flex_wrap()
            .items_stretch()
            .child(job_card)
            .child(coverage_card),
    );

    // 2. Older Model Banner (hidden when count is 0 or no active tagger)
    if dash.older_model_count > 0 && !active_taggers.is_empty() {
        let count = dash.older_model_count;
        let noun = if count == 1 { "item" } else { "items" };
        content = content.child(
            h_flex()
                .w_full()
                .p(px(12.))
                .justify_between()
                .items_center()
                .flex_wrap()
                .gap(px(10.))
                .rounded(radius::MEDIUM)
                .bg(p.card_bg)
                .border(BORDER)
                .border_color(p.selection_border)
                .child(
                    h_flex()
                        .gap(px(10.))
                        .items_center()
                        .child(
                            Icon::new(IconName::RefreshCw)
                                .size(icon::SM)
                                .text_color(p.accent),
                        )
                        .child(
                            v_flex()
                                .gap(px(1.))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(format!(
                                            "{} {noun} tagged with an older model",
                                            format_count(count)
                                        )),
                                )
                                .child(div().text_xs().text_color(p.text_secondary).child(
                                    format!("Re-tag with active model(s): {active_model_names}"),
                                )),
                        ),
                )
                .child(tag_action_btn(
                    "tg-retag-older",
                    "Re-tag all",
                    IconName::Sparkles,
                    true,
                    is_busy,
                    p,
                    cx.listener(|this, _, _, cx| this.start_tag_older_model(cx)),
                )),
        );
    }

    // 3. Needs Attention Card (Open, Reveal, Retry, Dismiss + header Retry all / Dismiss all)
    let needs_attention_card = if dash.failure_count == 0 {
        h_flex()
            .w_full()
            .px(px(14.))
            .py(px(10.))
            .justify_between()
            .items_center()
            .rounded(radius::MEDIUM)
            .bg(p.card_bg)
            .border(BORDER)
            .border_color(p.border)
            .child(
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .child(
                        Icon::new(IconName::Check)
                            .size(icon::XS)
                            .text_color(p.accent),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(p.text_secondary)
                            .child(if dash.ignored_items > 0 {
                                format!(
                                    "Needs attention • No failed items ({} dismissed in Ignored)",
                                    format_count(dash.ignored_items)
                                )
                            } else {
                                "Needs attention • No failed items".to_string()
                            }),
                    ),
            )
            .into_any_element()
    } else {
        let mut card = v_flex()
            .w_full()
            .p(px(14.))
            .gap(px(8.))
            .rounded(radius::MEDIUM)
            .bg(p.card_bg)
            .border(BORDER)
            .border_color(p.danger.opacity(0.45))
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .items_center()
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .size(icon::SM)
                                    .text_color(p.danger),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child(format!(
                                        "Needs attention ({})",
                                        format_count(dash.failure_count)
                                    )),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .child(tag_action_btn(
                                "tg-retry-all",
                                "Retry all",
                                IconName::RefreshCw,
                                false,
                                is_busy,
                                p,
                                cx.listener(|this, _, _, cx| {
                                    this.retry_failed_items(Vec::new(), cx);
                                }),
                            ))
                            .child(tag_action_btn(
                                "tg-dismiss-all",
                                "Dismiss all",
                                IconName::EyeOff,
                                false,
                                false,
                                p,
                                cx.listener(|this, _, _, cx| this.dismiss_all_tag_failures(cx)),
                            )),
                    ),
            );

        for (ix, fail) in dash.failures.iter().take(25).enumerate() {
            let mid = fail.media_id;
            let abs = resolve_dashboard_path(fail.folder_id, &fail.rel_path, &dash.folder_roots);
            let abs_open = abs.clone();
            let abs_reveal = abs.clone();
            card = card.child(
                h_flex()
                    .px(px(10.))
                    .py(px(7.))
                    .gap(px(10.))
                    .justify_between()
                    .items_center()
                    .rounded(radius::SMALL)
                    .bg(p.tile_bg)
                    .border(BORDER)
                    .border_color(p.border)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(p.text)
                                    .truncate()
                                    .child(fail.file_name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.text_tertiary)
                                    .truncate()
                                    .child(format!(
                                        "{} • {}",
                                        fail.reason,
                                        format_short_timestamp(&fail.failed_at)
                                    )),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .items_center()
                            .when_some(abs_open, |d, path| {
                                d.child(icon_action_btn(
                                    ("tg-fail-open", ix),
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
                            .when_some(abs_reveal, |d, path| {
                                d.child(icon_action_btn(
                                    ("tg-fail-reveal", ix),
                                    IconName::FolderOpen,
                                    "Reveal in Explorer",
                                    false,
                                    false,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        this.run_reveal_path(path.clone(), cx);
                                    }),
                                ))
                            })
                            .child(icon_action_btn(
                                ("tg-retry-one", ix),
                                IconName::RefreshCw,
                                "Retry tagging",
                                false,
                                false,
                                p,
                                cx.listener(move |this, _, _, cx| {
                                    if !is_busy {
                                        this.retry_failed_items(vec![mid], cx);
                                    }
                                }),
                            ))
                            .child(icon_action_btn(
                                ("tg-dismiss-one", ix),
                                IconName::EyeOff,
                                "Dismiss & exclude from untagged queue",
                                false,
                                false,
                                p,
                                cx.listener(move |this, _, _, cx| {
                                    this.dismiss_tag_failure(mid, cx);
                                }),
                            )),
                    ),
            );
        }
        card.into_any_element()
    };
    content = content.child(needs_attention_card);

    // 4. Compact Phone Bridge Header & Expandable Menu
    let active_bridge_jobs: Vec<_> = shell
        .bridge_ui
        .jobs
        .iter()
        .filter(|j| !seiri_bridge::job_states::is_terminal(&j.state))
        .collect();
    let recent_bridge_jobs: Vec<_> = shell.bridge_ui.jobs.iter().take(5).collect();
    let active_devices: Vec<_> = shell
        .bridge_ui
        .devices
        .iter()
        .filter(|d| d.revoked_at.is_none())
        .collect();
    let bridge_running = shell.bridge_ui.running;
    let bridge_enabled = shell.settings.bridge.enabled;
    let has_awaiting = active_bridge_jobs
        .iter()
        .any(|j| j.state == seiri_bridge::job_states::AWAITING_APPROVAL);
    let menu_expanded = st.bridge_menu_open || has_awaiting;
    let bridge_status_text = if bridge_running {
        let port = if shell.bridge_ui.actual_port > 0 {
            shell.bridge_ui.actual_port
        } else {
            shell.settings.bridge.port
        };
        let ip = shell.bridge_ui.lan_ip.as_deref().unwrap_or("127.0.0.1");
        format!(
            "Active • https://{ip}:{port} • {} device{}",
            active_devices.len(),
            if active_devices.len() == 1 { "" } else { "s" }
        )
    } else if bridge_enabled {
        "Starting…".to_string()
    } else {
        format!(
            "Stopped • {} paired device{}",
            active_devices.len(),
            if active_devices.len() == 1 { "" } else { "s" }
        )
    };

    let mut bridge_card = v_flex()
        .w_full()
        .px(px(14.))
        .py(px(10.))
        .gap(px(10.))
        .rounded(radius::MEDIUM)
        .bg(p.card_bg)
        .border(BORDER)
        .border_color(if has_awaiting {
            p.selection_border
        } else {
            p.border
        })
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .flex_wrap()
                .gap(px(8.))
                .child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .child(Icon::new(IconName::Wifi).size(icon::SM).text_color(
                            if bridge_running {
                                p.accent
                            } else {
                                p.text_tertiary
                            },
                        ))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child("Phone Bridge"),
                        )
                        .child(
                            div()
                                .px(px(8.))
                                .py(px(2.))
                                .rounded(px(10.))
                                .bg(if bridge_running { p.selection } else { p.hover })
                                .text_xs()
                                .text_color(if bridge_running {
                                    p.accent
                                } else {
                                    p.text_secondary
                                })
                                .child(bridge_status_text),
                        )
                        .when(!active_bridge_jobs.is_empty(), |d| {
                            d.child(
                                div()
                                    .px(px(8.))
                                    .py(px(2.))
                                    .rounded(px(10.))
                                    .bg(p.selection)
                                    .text_xs()
                                    .text_color(p.accent)
                                    .child(format!(
                                        "{} active job{}",
                                        active_bridge_jobs.len(),
                                        if active_bridge_jobs.len() == 1 {
                                            ""
                                        } else {
                                            "s"
                                        }
                                    )),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .child(tag_action_btn(
                            "tg-bridge-menu-toggle",
                            if menu_expanded {
                                "Hide Bridge"
                            } else {
                                "Bridge Menu"
                            },
                            if menu_expanded {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            },
                            false,
                            false,
                            p,
                            cx.listener(|this, _, _, cx| {
                                this.tagger_ui.bridge_menu_open = !this.tagger_ui.bridge_menu_open;
                                cx.notify();
                            }),
                        ))
                        .child(icon_action_btn(
                            "tg-open-bridge-settings",
                            IconName::SlidersHorizontal,
                            "Companion Bridge settings",
                            false,
                            false,
                            p,
                            cx.listener(|this, _, window, cx| {
                                this.open_settings_section(SettingsSection::Bridge, window, cx);
                            }),
                        )),
                ),
        );

    if menu_expanded {
        let mut menu_body = v_flex()
            .pt(px(8.))
            .gap(px(10.))
            .border_t(BORDER)
            .border_color(p.border)
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .flex_wrap()
                    .gap(px(10.))
                    .child(
                        h_flex()
                            .gap(px(10.))
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(p.text_secondary)
                                    .child("Bridge Server"),
                            )
                            .child(fluent_switch(
                                "tg-br-toggle",
                                bridge_enabled,
                                p,
                                cx.listener(|this, _, _, cx| this.toggle_bridge_enabled(cx)),
                            )),
                    )
                    .child(tag_action_btn(
                        "tg-br-pair",
                        "Pair / Manage Devices",
                        IconName::ExternalLink,
                        false,
                        false,
                        p,
                        cx.listener(|this, _, window, cx| {
                            this.open_settings_section(SettingsSection::Bridge, window, cx);
                        }),
                    )),
            );

        if !active_devices.is_empty() {
            let mut devs = h_flex().gap(px(6.)).flex_wrap().items_center();
            for dev in active_devices {
                let conn = bridge_running && dev.last_seen_at.is_some();
                devs = devs.child(
                    h_flex()
                        .px(px(8.))
                        .py(px(3.))
                        .gap(px(6.))
                        .items_center()
                        .rounded(px(10.))
                        .bg(p.tile_bg)
                        .border(BORDER)
                        .border_color(if conn { p.selection_border } else { p.border })
                        .child(div().size(px(6.)).rounded_full().bg(if conn {
                            p.accent
                        } else {
                            p.text_tertiary
                        }))
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text)
                                .child(format!("{} ({})", dev.name, dev.platform)),
                        ),
                );
            }
            menu_body = menu_body.child(devs);
        }

        if recent_bridge_jobs.is_empty() {
            menu_body = menu_body.child(
                div()
                    .text_xs()
                    .text_color(p.text_tertiary)
                    .child("No phone tagging jobs recorded yet."),
            );
        } else {
            for (ix, job) in recent_bridge_jobs.iter().enumerate() {
                let is_terminal = seiri_bridge::job_states::is_terminal(&job.state);
                let is_await = job.state == seiri_bridge::job_states::AWAITING_APPROVAL;
                let pct = if job.total > 0 {
                    ((job.tagged as f32 / job.total as f32) * 100.0).clamp(0.0, 100.0)
                } else {
                    0.0
                };
                let jid_app = job.job_id.clone();
                let jid_can = job.job_id.clone();
                menu_body = menu_body.child(
                    v_flex()
                        .p(px(8.))
                        .gap(px(6.))
                        .rounded(radius::SMALL)
                        .bg(p.tile_bg)
                        .border(BORDER)
                        .border_color(p.border)
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .gap(px(8.))
                                .child(div().text_xs().text_color(p.text).child(format!(
                                    "{} • {} • {} ({}/{})",
                                    job.device_name,
                                    if job.album_name.is_empty() {
                                        "Batch"
                                    } else {
                                        &job.album_name
                                    },
                                    job.state,
                                    job.tagged,
                                    job.total
                                )))
                                .when(!is_terminal, |d| {
                                    d.child(
                                        h_flex()
                                            .gap(px(6.))
                                            .when(is_await, |d2| {
                                                d2.child(tag_action_btn(
                                                    ("tg-br-app", ix),
                                                    "Approve",
                                                    IconName::Check,
                                                    true,
                                                    false,
                                                    p,
                                                    cx.listener(move |this, _, _, cx| {
                                                        this.approve_bridge_job(
                                                            jid_app.clone(),
                                                            cx,
                                                        );
                                                    }),
                                                ))
                                            })
                                            .child(tag_action_btn(
                                                ("tg-br-can", ix),
                                                "Cancel",
                                                IconName::X,
                                                false,
                                                false,
                                                p,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.cancel_bridge_job(jid_can.clone(), cx);
                                                }),
                                            )),
                                    )
                                }),
                        )
                        .when(!is_terminal, |d| {
                            d.child(
                                div()
                                    .w_full()
                                    .h(px(4.))
                                    .rounded_full()
                                    .bg(p.hover)
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .rounded_full()
                                            .w(gpui::relative(pct / 100.0))
                                            .bg(p.accent),
                                    ),
                            )
                        }),
                );
            }
        }
        bridge_card = bridge_card.child(menu_body);
    }
    content = content.child(bridge_card);

    // 5. Tag Stats Visualization (Rating Distribution Bar + Top Tags & Top Characters Bar Charts)
    let mut tag_stats_card = v_flex()
        .w_full()
        .p(px(16.))
        .gap(px(14.))
        .rounded(radius::MEDIUM)
        .bg(p.card_bg)
        .border(BORDER)
        .border_color(p.border)
        .child(
            div()
                .text_sm()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(p.text)
                .child("Tag stats"),
        );

    let rdist = &dash.rating_distribution;
    if rdist.total() > 0 {
        tag_stats_card = tag_stats_card.child(render_rating_distribution(rdist, p, cx));
    }

    if dash.top_general_tags.is_empty() && dash.top_character_tags.is_empty() {
        tag_stats_card = tag_stats_card.child(
            div()
                .text_xs()
                .text_color(p.text_tertiary)
                .child("No tags indexed yet."),
        );
    } else {
        let mut charts_row = h_flex().gap(space::LG).flex_wrap().items_start();
        if !dash.top_general_tags.is_empty() {
            charts_row = charts_row.child(render_top_tag_chart(
                "Top Tags",
                "tg-top-gen",
                &dash.top_general_tags,
                &shell.settings.gallery,
                p,
                cx,
            ));
        }
        if !dash.top_character_tags.is_empty() {
            charts_row = charts_row.child(render_top_tag_chart(
                "Top Characters",
                "tg-top-chr",
                &dash.top_character_tags,
                &shell.settings.gallery,
                p,
                cx,
            ));
        }
        tag_stats_card = tag_stats_card.child(charts_row);
    }
    content = content.child(tag_stats_card);

    // 6. Intuitive Queue & Status Card (Segmented Filter + Folder Filter + Search + Thumbnail Rows)
    let folder_bounds = st.filter_folder_bounds.clone();
    let folder_paint = folder_bounds.clone();
    let current_filter = st.list_filter;
    let active_folder_id = st.filter_folder_id;
    let active_folder_label = active_folder_id
        .and_then(|fid| dash.folder_coverage.iter().find(|f| f.folder_id == fid))
        .map(|f| folder_label(&f.root_path, f.label.as_deref()))
        .unwrap_or_else(|| "All folders".to_string());
    let folder_choices: Vec<(Option<i64>, String)> = std::iter::once((None, "All folders".into()))
        .chain(dash.folder_coverage.iter().map(|f| {
            (
                Some(f.folder_id),
                folder_label(&f.root_path, f.label.as_deref()),
            )
        }))
        .collect();
    let thumb_edge = shell.settings.gallery.thumbnail_px;

    let mut list_card = v_flex()
        .w_full()
        .p(px(16.))
        .gap(px(12.))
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
                        .items_center()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child("Queue & status"),
                        )
                        .child(
                            div()
                                .px(px(7.))
                                .py(px(1.))
                                .rounded(px(8.))
                                .bg(p.hover)
                                .text_xs()
                                .text_color(p.text_secondary)
                                .child(format!("{} shown", format_count(dash.list_items.len()))),
                        ),
                )
                .child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .flex_wrap()
                        .child(
                            h_flex()
                                .id("tg-folder-filter-btn")
                                .role(Role::Button)
                                .relative()
                                .h(px(28.))
                                .px(px(10.))
                                .gap(px(6.))
                                .items_center()
                                .rounded(radius::SMALL)
                                .bg(p.tile_bg)
                                .border(BORDER)
                                .border_color(if active_folder_id.is_some() {
                                    p.selection_border
                                } else {
                                    p.border
                                })
                                .text_xs()
                                .text_color(p.text)
                                .cursor_pointer()
                                .hover(|s| s.bg(p.hover))
                                .child(
                                    Icon::new(IconName::Folder)
                                        .size(icon::XS)
                                        .text_color(p.accent),
                                )
                                .child(active_folder_label)
                                .child(
                                    Icon::new(IconName::ChevronDown)
                                        .size(icon::XS)
                                        .text_color(p.text_secondary),
                                )
                                .child(
                                    canvas(move |b, _, _| folder_paint.set(b), |_, _, _, _| {})
                                        .absolute()
                                        .inset_0(),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let b = folder_bounds.get();
                                    let pos = gpui::point(b.left(), b.bottom() + px(4.));
                                    let entity = cx.entity().downgrade();
                                    let cur = this.tagger_ui.filter_folder_id;
                                    let items = folder_choices
                                        .iter()
                                        .map(|(fid, label)| {
                                            let ent = entity.clone();
                                            let f_val = *fid;
                                            let mut item = MenuItem::action(
                                                label.clone(),
                                                None,
                                                move |_, cx| {
                                                    let _ = ent.update(cx, |shell, cx| {
                                                        shell.tagger_ui.filter_folder_id = f_val;
                                                        shell.refresh_tagging_dashboard(cx);
                                                        cx.notify();
                                                    });
                                                },
                                            );
                                            if let MenuItem::Action { checked, .. } = &mut item {
                                                *checked = f_val == cur;
                                            }
                                            item
                                        })
                                        .collect();
                                    this.open_popover = None;
                                    this.open_menu =
                                        Some(OpenMenu::new(pos, items).with_width(px(190.)));
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .w(px(210.))
                                .child(Input::new(&st.queue_search_input, queue_input_menu)),
                        ),
                ),
        )
        .child(
            h_flex()
                .p(px(3.))
                .gap(px(2.))
                .rounded(radius::SMALL)
                .bg(p.tile_bg)
                .border(BORDER)
                .border_color(p.border)
                .children(
                    TaggingListFilter::SEGMENTED
                        .iter()
                        .copied()
                        .enumerate()
                        .map(|(ix, filt)| {
                            let active = current_filter == filt
                                || (current_filter == TaggingListFilter::Untagged
                                    && filt == TaggingListFilter::Queued)
                                || (current_filter == TaggingListFilter::NeedsAttention
                                    && filt == TaggingListFilter::Failed);
                            let label_aria: gpui::SharedString = filt.label().into();
                            h_flex()
                                .id(("tg-seg-filter", ix))
                                .role(Role::Button)
                                .aria_label(label_aria)
                                .flex_1()
                                .h(px(26.))
                                .px(px(8.))
                                .justify_center()
                                .items_center()
                                .rounded(px(4.))
                                .bg(if active {
                                    p.selection
                                } else {
                                    gpui::transparent_black()
                                })
                                .border(BORDER)
                                .border_color(if active {
                                    p.selection_border
                                } else {
                                    gpui::transparent_black()
                                })
                                .text_xs()
                                .font_weight(if active {
                                    gpui::FontWeight::SEMIBOLD
                                } else {
                                    gpui::FontWeight::MEDIUM
                                })
                                .text_color(if active { p.accent } else { p.text_secondary })
                                .cursor_pointer()
                                .when(!active, |d| d.hover(|s| s.bg(p.hover).text_color(p.text)))
                                .child(filt.label())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.tagger_ui.list_filter = filt;
                                    this.refresh_tagging_dashboard(cx);
                                    cx.notify();
                                }))
                        }),
                ),
        );

    if dash.list_items.is_empty() {
        list_card = list_card.child(
            div()
                .py(px(12.))
                .text_xs()
                .text_color(p.text_tertiary)
                .child(match current_filter {
                    TaggingListFilter::All => "No items match the current filter.",
                    TaggingListFilter::Queued | TaggingListFilter::Untagged => {
                        "No queued/untagged items."
                    }
                    TaggingListFilter::Tagged => "No tagged items yet.",
                    TaggingListFilter::Failed | TaggingListFilter::NeedsAttention => {
                        "No failed items."
                    }
                    TaggingListFilter::Ignored => "No ignored/dismissed items.",
                    TaggingListFilter::OlderModel => "No items tagged with an older model.",
                }),
        );
    } else {
        for (ix, item) in dash.list_items.iter().take(80).enumerate() {
            let (badge_label, badge_fg, badge_bg) = match item.status {
                TaggingItemStatus::Tagged => (
                    format!("{} tags", item.tag_count),
                    p.text_secondary,
                    p.hover,
                ),
                TaggingItemStatus::Untagged => ("Queued".to_string(), p.accent, p.selection),
                TaggingItemStatus::Failed => {
                    ("Failed".to_string(), p.danger, p.danger.opacity(0.14))
                }
                TaggingItemStatus::Ignored => ("Ignored".to_string(), p.text_tertiary, p.hover),
                TaggingItemStatus::OlderModel => ("Older model".to_string(), p.accent, p.selection),
            };
            let mid = item.media_id;
            let abs = resolve_dashboard_path(item.folder_id, &item.rel_path, &dash.folder_roots);
            let media_stub = dashboard_item_media_stub(item);
            let thumb = shell.thumb_cache.as_ref().and_then(|cache| {
                cache.update(cx, |c, cx| {
                    c.get_or_request(&media_stub, abs.as_deref(), thumb_edge, cx)
                })
            });
            let is_failed = matches!(item.status, TaggingItemStatus::Failed);
            let is_ignored = matches!(item.status, TaggingItemStatus::Ignored);
            let can_dismiss = matches!(
                item.status,
                TaggingItemStatus::Failed | TaggingItemStatus::Untagged
            );
            let model_display = item
                .model_id
                .as_deref()
                .map(|raw| format_model_display(raw, &catalog));
            let is_video = item.kind == MediaKind::Video;
            let abs_open = abs.clone();

            list_card = list_card.child(
                h_flex()
                    .px(px(10.))
                    .py(px(7.))
                    .gap(px(10.))
                    .items_center()
                    .rounded(radius::SMALL)
                    .bg(p.tile_bg)
                    .border(BORDER)
                    .border_color(p.border)
                    .child(
                        div()
                            .size(px(36.))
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
                                None => Icon::new(if is_video {
                                    IconName::Video
                                } else {
                                    IconName::FileImage
                                })
                                .size(icon::SM)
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
                                    .when_some(item.folder_name.as_ref(), |d, fname| {
                                        d.child(
                                            div()
                                                .px(px(6.))
                                                .py(px(1.))
                                                .rounded(px(6.))
                                                .bg(p.hover)
                                                .text_xs()
                                                .text_color(p.text_secondary)
                                                .child(fname.clone()),
                                        )
                                    }),
                            )
                            .when_some(item.detail.clone(), |d, detail| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(if is_failed {
                                            p.danger
                                        } else {
                                            p.text_tertiary
                                        })
                                        .truncate()
                                        .child(detail),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .items_center()
                            .when_some(model_display, |d, mname| {
                                d.child(
                                    div()
                                        .px(px(7.))
                                        .py(px(2.))
                                        .rounded(px(8.))
                                        .bg(p.hover)
                                        .text_xs()
                                        .text_color(p.text_secondary)
                                        .child(mname),
                                )
                            })
                            .child(
                                div()
                                    .px(px(8.))
                                    .py(px(2.))
                                    .rounded(px(10.))
                                    .bg(badge_bg)
                                    .text_xs()
                                    .text_color(badge_fg)
                                    .child(badge_label),
                            )
                            .when_some(abs_open, |d, path| {
                                d.child(icon_action_btn(
                                    ("tg-list-open", ix),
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
                            .child(icon_action_btn(
                                ("tg-list-retag", ix),
                                if is_failed {
                                    IconName::RefreshCw
                                } else {
                                    IconName::Sparkles
                                },
                                if is_failed { "Retry" } else { "Retag" },
                                false,
                                false,
                                p,
                                cx.listener(move |this, _, _, cx| {
                                    if !is_busy {
                                        if is_failed {
                                            this.retry_failed_items(vec![mid], cx);
                                        } else {
                                            this.start_tag_selection(vec![mid], cx);
                                        }
                                    }
                                }),
                            ))
                            .when(can_dismiss, |d| {
                                d.child(icon_action_btn(
                                    ("tg-list-dismiss", ix),
                                    IconName::EyeOff,
                                    "Dismiss from tagging queue",
                                    false,
                                    false,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        this.dismiss_tag_failure(mid, cx);
                                    }),
                                ))
                            })
                            .when(is_ignored, |d| {
                                d.child(icon_action_btn(
                                    ("tg-list-restore", ix),
                                    IconName::RotateCcw,
                                    "Restore to tagging queue",
                                    false,
                                    false,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        this.undismiss_tag_item(mid, cx);
                                    }),
                                ))
                            }),
                    ),
            );
        }
    }
    content = content.child(list_card);

    // Optional Worker Log (collapsed by default and only shown when non-empty or busy)
    if !st.logs.is_empty() || is_busy {
        let logs_expanded = st.logs_open || is_busy;
        let mut log_card = v_flex()
            .w_full()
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
                    .child("Starting worker…")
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
    }

    let scroll_view = v_flex()
        .id("tagging-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&st.scroll)
        .p(px(22.))
        .items_center()
        .child(content);

    div()
        .relative()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(scroll_view)
        .child(Scrollbar::vertical(
            "tagging-bar",
            &st.scroll,
            ScrollbarMode::Hover,
        ))
        .into_any_element()
}

fn queue_input_menu(
    _: &Entity<InputState>,
    _: gpui::Point<Pixels>,
    _: &mut Window,
    _: &mut gpui::App,
) {
}

fn resolve_dashboard_path(
    folder_id: Option<i64>,
    rel_path: &str,
    roots: &HashMap<i64, PathBuf>,
) -> Option<PathBuf> {
    let fid = folder_id?;
    let root = roots.get(&fid)?;
    Some(resolve_media_path(root, rel_path))
}

fn dashboard_item_media_stub(item: &seiri_db::TaggingDashboardItem) -> MediaItem {
    MediaItem {
        id: item.media_id,
        folder_id: item.folder_id,
        rel_path: item.rel_path.clone(),
        file_name: item.file_name.clone(),
        ext: item.ext.clone(),
        kind: item.kind,
        byte_size: item.byte_size,
        width: None,
        height: None,
        duration_ms: None,
        content_hash: None,
        mtime_utc: String::new(),
        taken_at: None,
        added_at: String::new(),
        is_favorite: false,
        is_missing: false,
        sidecar_rel: None,
        sidecar_mtime: None,
        tag_count: item.tag_count,
        tagged_at: None,
        thumb_rel: None,
        rating: None,
        tag_error: None,
        color_bucket: None,
    }
}

fn format_model_display(raw: &str, catalog: &[ModelCatalogEntry]) -> String {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|id| {
            catalog
                .iter()
                .find(|m| m.id.eq_ignore_ascii_case(id))
                .map(|m| m.display_name.as_str())
                .unwrap_or(id)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn render_rating_distribution(
    dist: &seiri_db::RatingDistribution,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> impl IntoElement {
    let total = dist.total().max(1);
    let buckets = [
        (
            "General",
            dist.general,
            hsla(0.38, 0.62, 0.45, 1.0),
            Some(RatingFilter::General),
        ),
        (
            "Sensitive",
            dist.sensitive,
            hsla(0.58, 0.72, 0.54, 1.0),
            Some(RatingFilter::Sensitive),
        ),
        (
            "Questionable",
            dist.questionable,
            hsla(0.12, 0.78, 0.52, 1.0),
            Some(RatingFilter::Questionable),
        ),
        (
            "Explicit",
            dist.explicit,
            hsla(0.0, 0.72, 0.54, 1.0),
            Some(RatingFilter::Explicit),
        ),
        ("Unrated", dist.unrated, p.text_tertiary.opacity(0.45), None),
    ];

    let mut bar = h_flex()
        .w_full()
        .h(px(12.))
        .rounded_full()
        .overflow_hidden()
        .bg(p.hover);
    for &(_, count, color, _) in &buckets {
        if count > 0 {
            let ratio = (count as f32 / total as f32).clamp(0.0, 1.0);
            bar = bar.child(div().h_full().w(gpui::relative(ratio)).bg(color));
        }
    }

    let mut legend = h_flex().gap(px(10.)).flex_wrap().items_center();
    for (ix, &(label, count, color, rf)) in buckets.iter().enumerate() {
        if count == 0 && rf.is_none() {
            continue;
        }
        let pct = (count as f32 / total as f32) * 100.0;
        let text = format!("{label} {} ({pct:.0}%)", format_count(count));
        legend = legend.child(
            h_flex()
                .id(("tg-rating-leg", ix))
                .gap(px(6.))
                .px(px(7.))
                .py(px(3.))
                .items_center()
                .rounded(radius::SMALL)
                .when_some(rf, |d, filter_val| {
                    d.role(Role::Button)
                        .cursor_pointer()
                        .hover(|s| s.bg(p.hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_rating_in_gallery(filter_val, window, cx);
                        }))
                })
                .child(div().size(px(8.)).rounded_full().bg(color))
                .child(div().text_xs().text_color(p.text_secondary).child(text)),
        );
    }

    v_flex()
        .gap(px(6.))
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(p.text_secondary)
                        .child("Rating distribution"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_tertiary)
                        .child(format!("{} items", format_count(dist.total()))),
                ),
        )
        .child(bar)
        .child(legend)
}

fn render_top_tag_chart(
    heading: &'static str,
    id_prefix: &'static str,
    tags: &[seiri_db::TagHit],
    gallery: &seiri_core::GallerySettings,
    p: &Palette,
    cx: &mut Context<SeiriShell>,
) -> impl IntoElement {
    let max_count = tags.first().map(|t| t.use_count.max(1)).unwrap_or(1) as f32;
    let mut bars = v_flex().gap(px(4.));
    for (ix, hit) in tags.iter().take(12).enumerate() {
        let (tint_bg, tint_border, tint_fg) = chip_tint(hit.category, gallery, p);
        let name = hit.name.clone();
        let cat = hit.category;
        let count = hit.use_count.max(0);
        let ratio = (count as f32 / max_count).clamp(0.04, 1.0);
        let count_str = format_count(count as usize);

        bars = bars.child(
            h_flex()
                .id((id_prefix, ix as u64))
                .role(Role::Button)
                .relative()
                .h(px(26.))
                .px(px(10.))
                .justify_between()
                .items_center()
                .rounded(radius::SMALL)
                .overflow_hidden()
                .bg(p.tile_bg)
                .border(BORDER)
                .border_color(p.border)
                .cursor_pointer()
                .hover(|s| s.border_color(tint_border))
                .tooltip(|_, cx| seiri_ui::tooltip::label("Open tag in Gallery", cx))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .w(gpui::relative(ratio))
                        .bg(tint_bg),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(tint_fg)
                        .child(hit.name.clone()),
                )
                .child(
                    div()
                        .relative()
                        .pl(px(8.))
                        .text_xs()
                        .text_color(p.text_secondary)
                        .child(count_str),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_tag_in_gallery(name.clone(), cat, window, cx);
                })),
        );
    }

    v_flex()
        .flex_1()
        .min_w(px(300.))
        .gap(px(6.))
        .child(
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(p.text_secondary)
                .child(heading),
        )
        .child(bars)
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
