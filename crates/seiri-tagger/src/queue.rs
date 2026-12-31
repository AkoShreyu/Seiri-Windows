//! Batch queue manager (pause, resume, cancel, priority, crash recovery,
//! Union-Max model persistence preserving `source = 'manual'`, `M6-T03`).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use seiri_core::{Settings, TagSource};
use seiri_db::{LibraryDb, ScoredTag};
use seiri_media::{
    apply_model_tags_to_seiri, read_seiri_sidecar_or_default, seiri_sidecar_path_for,
};

use crate::catalog::{
    MediaTargets, ModelCatalogEntry, TagMediaKind, is_model_installed, merged_catalog,
};
use crate::labels::{TagThresholdConfig, scores_to_tag_result};
use crate::protocol::{HelloModelSpec, ReadyModelInfo, WorkerRequest};
use crate::supervisor::{
    DEFAULT_ITEM_TIMEOUT, DEFAULT_READY_TIMEOUT, MAX_RESTARTS_PER_JOB, WorkerCallError,
    WorkerSupervisor, WorkerTagOutput,
};
use crate::{TaggerError, models_directory};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TagPriority {
    Normal = 0,
    High = 1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagWorkItem {
    pub media_id: i64,
    pub path: PathBuf,
    pub display_name: String,
    pub priority: TagPriority,
    pub media_kind: TagMediaKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueuePhase {
    Loading,
    Tagging,
    Embedding,
    Paused,
    Done,
    Cancelled,
    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QueueProgress {
    pub phase: QueuePhase,
    pub done: usize,
    pub total: usize,
    pub tagged: usize,
    pub failed: usize,
    pub skipped: usize,
    pub restarts: usize,
    pub items_per_sec: f32,
    pub current_file: String,
    pub ready_models: Vec<ReadyModelInfo>,
    pub log_line: Option<String>,
    pub updated_media_id: Option<i64>,
}

/// Thread-safe handle allowing UI to pause, resume, cancel, or prepend priority items mid-batch.
#[derive(Debug, Clone)]
pub struct TagQueueHandle {
    inner: Arc<QueueControl>,
}

#[derive(Debug)]
struct QueueControl {
    paused: Mutex<bool>,
    cv: Condvar,
    cancel: Arc<AtomicBool>,
    pending: Mutex<VecDeque<TagWorkItem>>,
}

impl Default for TagQueueHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl TagQueueHandle {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(QueueControl {
                paused: Mutex::new(false),
                cv: Condvar::new(),
                cancel: Arc::new(AtomicBool::new(false)),
                pending: Mutex::new(VecDeque::new()),
            }),
        }
    }

    pub fn pause(&self) {
        if let Ok(mut g) = self.inner.paused.lock() {
            *g = true;
            self.inner.cv.notify_all();
        }
    }

    pub fn resume(&self) {
        if let Ok(mut g) = self.inner.paused.lock() {
            *g = false;
            self.inner.cv.notify_all();
        }
    }

    #[must_use]
    pub fn is_paused(&self) -> bool {
        self.inner.paused.lock().map(|g| *g).unwrap_or(false)
    }

    pub fn cancel(&self) {
        self.inner.cancel.store(true, Ordering::SeqCst);
        self.resume();
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.inner.cancel.load(Ordering::Relaxed)
    }

    /// Push urgent items to the front of the active batch queue.
    pub fn push_priority(&self, items: Vec<TagWorkItem>) {
        if let Ok(mut q) = self.inner.pending.lock() {
            for item in items.into_iter().rev() {
                q.push_front(TagWorkItem {
                    priority: TagPriority::High,
                    ..item
                });
            }
        }
    }

    fn wait_while_paused(&self, on_paused: &mut dyn FnMut()) -> bool {
        let Ok(mut paused) = self.inner.paused.lock() else {
            return !self.is_cancelled();
        };
        if *paused && !self.is_cancelled() {
            on_paused();
        }
        while *paused && !self.is_cancelled() {
            if let Ok(next) = self
                .inner
                .cv
                .wait_timeout(paused, Duration::from_millis(100))
            {
                paused = next.0;
            } else {
                break;
            }
        }
        !self.is_cancelled()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchRunSummary {
    pub tagged: usize,
    pub failed: usize,
    pub skipped: usize,
    pub restarts: usize,
    pub cancelled: bool,
}

#[derive(Debug, Clone)]
pub struct BatchTagConfig {
    pub db_path: PathBuf,
    pub data_dir: PathBuf,
    pub worker_exe: PathBuf,
    pub settings: Settings,
    pub ready_timeout: Duration,
    pub item_timeout: Duration,
}

impl BatchTagConfig {
    #[must_use]
    pub fn new(
        db_path: PathBuf,
        data_dir: PathBuf,
        worker_exe: PathBuf,
        settings: Settings,
    ) -> Self {
        Self {
            db_path,
            data_dir,
            worker_exe,
            settings,
            ready_timeout: DEFAULT_READY_TIMEOUT,
            item_timeout: DEFAULT_ITEM_TIMEOUT,
        }
    }
}

/// Resolve enabled tagger models from settings against the merged catalog,
/// computing strict effective [`MediaTargets`] from image and video toggles.
#[must_use]
pub fn resolve_routed_taggers(settings: &Settings) -> Vec<(ModelCatalogEntry, MediaTargets)> {
    let catalog = merged_catalog(&settings.tagger.custom_models);
    catalog
        .into_iter()
        .filter(|m| m.is_tagger())
        .filter_map(|m| {
            let in_image = m.targets.image
                && settings
                    .tagger
                    .enabled_model_ids
                    .iter()
                    .any(|id| id.eq_ignore_ascii_case(&m.id));
            let in_video = m.targets.video
                && settings
                    .tagger
                    .enabled_video_model_ids
                    .iter()
                    .any(|id| id.eq_ignore_ascii_case(&m.id));
            if !in_image && !in_video {
                return None;
            }
            Some((
                m,
                MediaTargets {
                    image: in_image,
                    video: in_video,
                    audio: false,
                },
            ))
        })
        .collect()
}

/// Resolve enabled tagger models from settings against the merged catalog.
#[must_use]
pub fn resolve_enabled_taggers(settings: &Settings) -> Vec<ModelCatalogEntry> {
    resolve_routed_taggers(settings)
        .into_iter()
        .map(|(m, _)| m)
        .collect()
}

/// Outcome of resolving runnable tagger models against `models_dir`.
#[derive(Debug, Clone, PartialEq)]
pub struct TaggerSelectionOutcome {
    pub active: Vec<ModelCatalogEntry>,
    pub skipped_missing_ids: Vec<String>,
    pub fallback_activated_ids: Vec<String>,
}

/// Resolve enabled tagger models that are actually installed in `models_dir`.
///
/// Undownloaded IDs in `settings.tagger.enabled_model_ids` or
/// `settings.tagger.enabled_video_model_ids` are recorded in `skipped_missing_ids`
/// rather than blocking installed models. If no enabled tagger is installed, falls
/// back to the first installed tagger on disk so one-click Retag works out of the
/// box when any tagger model is present.
#[must_use]
pub fn resolve_installed_taggers(settings: &Settings, models_dir: &Path) -> TaggerSelectionOutcome {
    let catalog = merged_catalog(&settings.tagger.custom_models);
    let mut active = Vec::new();
    let mut skipped_missing_ids = Vec::new();

    for entry in &catalog {
        if !entry.is_tagger() {
            continue;
        }
        let is_enabled = (entry.targets.image
            && settings
                .tagger
                .enabled_model_ids
                .iter()
                .any(|id| id.eq_ignore_ascii_case(&entry.id)))
            || (entry.targets.video
                && settings
                    .tagger
                    .enabled_video_model_ids
                    .iter()
                    .any(|id| id.eq_ignore_ascii_case(&entry.id)));
        if !is_enabled {
            continue;
        }
        if is_model_installed(models_dir, entry) {
            active.push(entry.clone());
        } else {
            skipped_missing_ids.push(entry.id.clone());
        }
    }

    let mut fallback_activated_ids = Vec::new();
    if active.is_empty()
        && let Some(installed) = catalog
            .into_iter()
            .find(|m| m.is_tagger() && is_model_installed(models_dir, m))
    {
        fallback_activated_ids.push(installed.id.clone());
        active.push(installed);
    }

    TaggerSelectionOutcome {
        active,
        skipped_missing_ids,
        fallback_activated_ids,
    }
}

/// Run an AI tagging batch across `items`, persisting `source = 'model'` tags cleanly
/// without ever removing `source = 'manual'` tags, restarting crashed workers automatically.
///
/// Enforces strict media-type routing: items without a matching enabled tagger are skipped cleanly.
///
/// # Errors
///
/// Returns [`TaggerError`] if no tagger model is enabled/installed, worker fails startup, or restarts exceed cap.
pub fn run_tagging_batch(
    cfg: &BatchTagConfig,
    items: Vec<TagWorkItem>,
    handle: &TagQueueHandle,
    on_progress: &mut dyn FnMut(QueueProgress),
) -> Result<BatchRunSummary, TaggerError> {
    let routed = resolve_routed_taggers(&cfg.settings);
    if routed.is_empty() {
        return Err(TaggerError::InvalidModel(
            "enable at least one tagger model before starting AI tagging".to_string(),
        ));
    }

    let has_any_supported = items
        .iter()
        .any(|it| routed.iter().any(|(_, tgt)| tgt.supports(it.media_kind)));
    if !has_any_supported {
        let skipped = items.len();
        on_progress(QueueProgress {
            phase: QueuePhase::Done,
            done: skipped,
            total: skipped,
            tagged: 0,
            failed: 0,
            skipped,
            restarts: 0,
            items_per_sec: 0.0,
            current_file: String::new(),
            ready_models: Vec::new(),
            log_line: Some(format!(
                "Skipped {skipped} item(s) — no enabled tagger supports those media types"
            )),
            updated_media_id: None,
        });
        return Ok(BatchRunSummary {
            tagged: 0,
            failed: 0,
            skipped,
            restarts: 0,
            cancelled: false,
        });
    }

    let thresholds = TagThresholdConfig {
        general: cfg.settings.tagger.general_threshold,
        character: cfg.settings.tagger.character_threshold,
        franchise: cfg.settings.tagger.franchise_threshold,
        artist: cfg.settings.tagger.artist_threshold,
        meta: cfg.settings.tagger.meta_threshold,
        max_tags: cfg.settings.tagger.max_tags.clamp(1, 128) as usize,
    };

    let model_ids_used: Vec<String> = routed.iter().map(|(m, _)| m.id.clone()).collect();
    let models_dir = models_directory(&cfg.data_dir);
    let log_dir = cfg.data_dir.join("logs");
    let active_targets: Vec<MediaTargets> = routed.iter().map(|(_, tgt)| *tgt).collect();
    let hello_models: Vec<HelloModelSpec> = routed
        .iter()
        .map(|(m, tgt)| HelloModelSpec {
            id: m.id.clone(),
            preprocess: m.preprocess,
            thresholds,
            targets: *tgt,
        })
        .collect();
    let enabled_len = hello_models.len();
    let hello = WorkerRequest::Hello {
        models_dir,
        log_dir: Some(log_dir),
        provider: cfg.settings.tagger.execution_provider,
        max_tags: thresholds.max_tags,
        video_keyframes: cfg.settings.tagger.video_keyframes.clamp(1, 16),
        models: hello_models,
    };

    seed_pending_queue(handle, items);
    let mut initial_total = queue_len(handle);

    on_progress(QueueProgress {
        phase: QueuePhase::Loading,
        done: 0,
        total: initial_total,
        tagged: 0,
        failed: 0,
        skipped: 0,
        restarts: 0,
        items_per_sec: 0.0,
        current_file: "Starting ONNX tagger worker…".to_string(),
        ready_models: Vec::new(),
        log_line: Some(format!("Loading {enabled_len} model(s)…")),
        updated_media_id: None,
    });

    let mut supervisor = WorkerSupervisor::new(cfg.worker_exe.clone(), hello)
        .with_timeouts(cfg.ready_timeout, cfg.item_timeout);
    let ready_models = match supervisor.start(&handle.inner.cancel) {
        Ok(m) => m,
        Err(WorkerCallError::Cancelled) => {
            return Ok(BatchRunSummary {
                tagged: 0,
                failed: 0,
                skipped: 0,
                restarts: 0,
                cancelled: true,
            });
        }
        Err(err) => {
            return Err(TaggerError::InvalidModel(err.to_string()));
        }
    };

    let provider_summary: Vec<String> = ready_models
        .iter()
        .map(|m| format!("{}: {}", m.id, m.provider))
        .collect();
    let provider_notes: Vec<&str> = ready_models
        .iter()
        .filter_map(|m| m.note.as_deref())
        .collect();
    let log_line = if provider_notes.is_empty() {
        format!("Worker ready ({})", provider_summary.join(", "))
    } else {
        format!(
            "Worker ready ({}) — {}",
            provider_summary.join(", "),
            provider_notes[0]
        )
    };
    on_progress(QueueProgress {
        phase: QueuePhase::Tagging,
        done: 0,
        total: initial_total,
        tagged: 0,
        failed: 0,
        skipped: 0,
        restarts: 0,
        items_per_sec: 0.0,
        current_file: "Ready".to_string(),
        ready_models: ready_models.clone(),
        log_line: Some(log_line),
        updated_media_id: None,
    });

    let db = LibraryDb::open(&cfg.db_path)?;
    let started_at = Instant::now();
    let mut done = 0usize;
    let mut tagged = 0usize;
    let mut failed = 0usize;
    let mut skipped = 0usize;
    let mut restarts = 0usize;
    let mut current_ready = ready_models;

    loop {
        if !handle.wait_while_paused(&mut || {
            on_progress(QueueProgress {
                phase: QueuePhase::Paused,
                done,
                total: initial_total,
                tagged,
                failed,
                skipped,
                restarts,
                items_per_sec: rate(done, started_at),
                current_file: "Paused".to_string(),
                ready_models: current_ready.clone(),
                log_line: Some("Batch paused".to_string()),
                updated_media_id: None,
            });
        }) {
            supervisor.stop();
            on_progress(QueueProgress {
                phase: QueuePhase::Cancelled,
                done,
                total: initial_total,
                tagged,
                failed,
                skipped,
                restarts,
                items_per_sec: rate(done, started_at),
                current_file: String::new(),
                ready_models: current_ready,
                log_line: Some("Tagging cancelled".to_string()),
                updated_media_id: None,
            });
            return Ok(BatchRunSummary {
                tagged,
                failed,
                skipped,
                restarts,
                cancelled: true,
            });
        }

        let Some(item) = pop_next_item(handle) else {
            break;
        };
        initial_total = done + 1 + queue_len(handle);
        if !active_targets
            .iter()
            .any(|tgt| tgt.supports(item.media_kind))
        {
            skipped += 1;
            done += 1;
            on_progress(QueueProgress {
                phase: QueuePhase::Tagging,
                done,
                total: initial_total,
                tagged,
                failed,
                skipped,
                restarts,
                items_per_sec: rate(done, started_at),
                current_file: item.display_name.clone(),
                ready_models: current_ready.clone(),
                log_line: Some(format!(
                    "Skipped {} (no active tagger for {:?})",
                    item.display_name, item.media_kind
                )),
                updated_media_id: None,
            });
            continue;
        }
        let req_id = item.media_id.to_string();

        let mut retried = false;
        loop {
            match supervisor.tag_item_with_kind(
                &req_id,
                &item.path,
                item.media_kind,
                &handle.inner.cancel,
            ) {
                Ok(output) => {
                    persist_tag_output(
                        &db,
                        &item,
                        &output,
                        &model_ids_used,
                        cfg.settings.tagger.write_sidecar,
                        cfg.settings.tagger.save_tag_confidences,
                    )?;
                    tagged += 1;
                    done += 1;
                    on_progress(QueueProgress {
                        phase: QueuePhase::Tagging,
                        done,
                        total: initial_total,
                        tagged,
                        failed,
                        skipped,
                        restarts,
                        items_per_sec: rate(done, started_at),
                        current_file: item.display_name.clone(),
                        ready_models: current_ready.clone(),
                        log_line: None,
                        updated_media_id: Some(item.media_id),
                    });
                    break;
                }
                Err(WorkerCallError::Cancelled) => {
                    supervisor.stop();
                    return Ok(BatchRunSummary {
                        tagged,
                        failed,
                        skipped,
                        restarts,
                        cancelled: true,
                    });
                }
                Err(WorkerCallError::Failed {
                    message,
                    retryable: false,
                }) => {
                    let _ = db.set_tag_error(item.media_id, Some(&message));
                    failed += 1;
                    done += 1;
                    on_progress(QueueProgress {
                        phase: QueuePhase::Tagging,
                        done,
                        total: initial_total,
                        tagged,
                        failed,
                        skipped,
                        restarts,
                        items_per_sec: rate(done, started_at),
                        current_file: item.display_name.clone(),
                        ready_models: current_ready.clone(),
                        log_line: Some(format!("Failed {}: {message}", item.display_name)),
                        updated_media_id: Some(item.media_id),
                    });
                    break;
                }
                Err(err) => {
                    restarts += 1;
                    let msg = err.to_string();
                    if restarts > MAX_RESTARTS_PER_JOB {
                        let _ = db.set_tag_error(item.media_id, Some(&msg));
                        return Err(TaggerError::InvalidModel(format!(
                            "worker crashed repeatedly ({restarts} restarts): {msg}"
                        )));
                    }
                    on_progress(QueueProgress {
                        phase: QueuePhase::Loading,
                        done,
                        total: initial_total,
                        tagged,
                        failed,
                        skipped,
                        restarts,
                        items_per_sec: rate(done, started_at),
                        current_file: item.display_name.clone(),
                        ready_models: current_ready.clone(),
                        log_line: Some(format!(
                            "Worker restart {restarts}/{MAX_RESTARTS_PER_JOB}: {msg}"
                        )),
                        updated_media_id: None,
                    });
                    match supervisor.start(&handle.inner.cancel) {
                        Ok(models) => current_ready = models,
                        Err(WorkerCallError::Cancelled) => {
                            return Ok(BatchRunSummary {
                                tagged,
                                failed,
                                skipped,
                                restarts,
                                cancelled: true,
                            });
                        }
                        Err(start_err) => {
                            return Err(TaggerError::InvalidModel(start_err.to_string()));
                        }
                    }
                    if retried {
                        let _ = db.set_tag_error(item.media_id, Some(&msg));
                        failed += 1;
                        done += 1;
                        on_progress(QueueProgress {
                            phase: QueuePhase::Tagging,
                            done,
                            total: initial_total,
                            tagged,
                            failed,
                            skipped,
                            restarts,
                            items_per_sec: rate(done, started_at),
                            current_file: item.display_name.clone(),
                            ready_models: current_ready.clone(),
                            log_line: Some(format!(
                                "Failed {} after worker restart: {msg}",
                                item.display_name
                            )),
                            updated_media_id: Some(item.media_id),
                        });
                        break;
                    }
                    retried = true;
                }
            }
        }
    }

    supervisor.stop();
    on_progress(QueueProgress {
        phase: QueuePhase::Done,
        done,
        total: initial_total,
        tagged,
        failed,
        skipped,
        restarts,
        items_per_sec: rate(done, started_at),
        current_file: String::new(),
        ready_models: current_ready,
        log_line: Some(format!(
            "Finished: {tagged} tagged, {skipped} skipped, {failed} failed"
        )),
        updated_media_id: None,
    });
    Ok(BatchRunSummary {
        tagged,
        failed,
        skipped,
        restarts,
        cancelled: false,
    })
}

/// Compute CLIP ViT-B/32 embeddings across `items` and store them in `seiri-db`'s `embeddings` table (`M6-T04`/`M6-T05`).
///
/// # Errors
///
/// Returns [`TaggerError`] if the CLIP model is not installed or the worker fails startup.
pub fn run_clip_embedding_batch(
    cfg: &BatchTagConfig,
    clip_model_id: &str,
    items: Vec<TagWorkItem>,
    handle: &TagQueueHandle,
    on_progress: &mut dyn FnMut(QueueProgress),
) -> Result<BatchRunSummary, TaggerError> {
    let catalog = merged_catalog(&cfg.settings.tagger.custom_models);
    let entry = catalog
        .iter()
        .find(|m| m.id.eq_ignore_ascii_case(clip_model_id))
        .ok_or_else(|| {
            TaggerError::InvalidModel(format!("unknown CLIP model '{clip_model_id}'"))
        })?;
    let models_dir = models_directory(&cfg.data_dir);
    let hello = WorkerRequest::Hello {
        models_dir,
        log_dir: Some(cfg.data_dir.join("logs")),
        provider: seiri_core::ExecutionProvider::Cpu,
        max_tags: 1,
        video_keyframes: 1,
        models: vec![HelloModelSpec {
            id: entry.id.clone(),
            preprocess: entry.preprocess,
            thresholds: TagThresholdConfig::default(),
            targets: entry.targets,
        }],
    };

    seed_pending_queue(handle, items);
    let mut total = queue_len(handle);
    on_progress(QueueProgress {
        phase: QueuePhase::Loading,
        done: 0,
        total,
        tagged: 0,
        failed: 0,
        skipped: 0,
        restarts: 0,
        items_per_sec: 0.0,
        current_file: "Loading CLIP ViT-B/32…".to_string(),
        ready_models: Vec::new(),
        log_line: Some(format!("Loading {}…", entry.display_name)),
        updated_media_id: None,
    });

    let mut supervisor = WorkerSupervisor::new(cfg.worker_exe.clone(), hello)
        .with_timeouts(cfg.ready_timeout, cfg.item_timeout);
    let ready_models = supervisor
        .start(&handle.inner.cancel)
        .map_err(|e| TaggerError::InvalidModel(e.to_string()))?;

    let db = LibraryDb::open(&cfg.db_path)?;
    let started_at = Instant::now();
    let mut done = 0usize;
    let mut tagged = 0usize;
    let mut failed = 0usize;
    let mut restarts = 0usize;

    while let Some(item) = pop_next_item(handle) {
        if !handle.wait_while_paused(&mut || {}) {
            supervisor.stop();
            return Ok(BatchRunSummary {
                tagged,
                failed,
                skipped: 0,
                restarts,
                cancelled: true,
            });
        }
        total = done + 1 + queue_len(handle);
        let req_id = item.media_id.to_string();
        match supervisor.embed_item(&req_id, &item.path, &entry.id, &handle.inner.cancel) {
            Ok(vec) => {
                db.upsert_embedding(item.media_id, &entry.id, &vec)?;
                tagged += 1;
                done += 1;
                on_progress(QueueProgress {
                    phase: QueuePhase::Embedding,
                    done,
                    total,
                    tagged,
                    failed,
                    skipped: 0,
                    restarts,
                    items_per_sec: rate(done, started_at),
                    current_file: item.display_name.clone(),
                    ready_models: ready_models.clone(),
                    log_line: None,
                    updated_media_id: Some(item.media_id),
                });
            }
            Err(WorkerCallError::Cancelled) => {
                supervisor.stop();
                return Ok(BatchRunSummary {
                    tagged,
                    failed,
                    skipped: 0,
                    restarts,
                    cancelled: true,
                });
            }
            Err(err) => {
                if restarts < MAX_RESTARTS_PER_JOB {
                    restarts += 1;
                    let _ = supervisor.start(&handle.inner.cancel);
                }
                failed += 1;
                done += 1;
                on_progress(QueueProgress {
                    phase: QueuePhase::Embedding,
                    done,
                    total,
                    tagged,
                    failed,
                    skipped: 0,
                    restarts,
                    items_per_sec: rate(done, started_at),
                    current_file: item.display_name.clone(),
                    ready_models: ready_models.clone(),
                    log_line: Some(format!("Embed failed {}: {err}", item.display_name)),
                    updated_media_id: None,
                });
            }
        }
    }

    supervisor.stop();
    on_progress(QueueProgress {
        phase: QueuePhase::Done,
        done,
        total,
        tagged,
        failed,
        skipped: 0,
        restarts,
        items_per_sec: rate(done, started_at),
        current_file: String::new(),
        ready_models,
        log_line: Some(format!(
            "Embeddings finished: {tagged} saved, {failed} failed"
        )),
        updated_media_id: None,
    });
    Ok(BatchRunSummary {
        tagged,
        failed,
        skipped: 0,
        restarts,
        cancelled: false,
    })
}

/// Result returned by [`run_single_test_tag`] for the Settings Testing Lab (no DB or sidecar writes).
#[derive(Debug, Clone)]
pub struct LabTagOutput {
    pub rating: Option<crate::labels::RatingScore>,
    pub tags: Vec<crate::labels::ModelScoredTag>,
    pub model_ids: Vec<String>,
    pub provider: String,
    pub elapsed_ms: u64,
}

/// Run one isolated test inference pass on a single image with a low confidence floor (`0.05`)
/// and high cap (`500`) so Testing Lab sliders can filter included vs excluded tags instantaneously.
///
/// Never opens `library.db` and never writes `<stem>.seiri.json`.
///
/// # Errors
///
/// Returns [`TaggerError`] if no models are selected or worker startup/inference fails.
pub fn run_single_test_tag(
    data_dir: &Path,
    worker_exe: &Path,
    settings: &Settings,
    model_ids: &[String],
    image_path: &Path,
) -> Result<LabTagOutput, TaggerError> {
    let catalog = merged_catalog(&settings.tagger.custom_models);
    let models_dir = models_directory(data_dir);
    let mut selected = Vec::new();
    for id in model_ids {
        if let Some(entry) = catalog.iter().find(|m| m.id.eq_ignore_ascii_case(id))
            && entry.is_tagger()
            && is_model_installed(&models_dir, entry)
        {
            selected.push(entry.clone());
        }
    }
    if selected.is_empty() {
        return Err(TaggerError::InvalidModel(
            "Select at least one installed image tagger model to run a test.".to_string(),
        ));
    }

    let floor_thresholds = TagThresholdConfig {
        general: 0.05,
        character: 0.05,
        franchise: 0.05,
        artist: 0.05,
        meta: 0.05,
        max_tags: 500,
    };
    let hello_models: Vec<HelloModelSpec> = selected
        .iter()
        .map(|m| HelloModelSpec {
            id: m.id.clone(),
            preprocess: m.preprocess,
            thresholds: floor_thresholds,
            targets: m.targets,
        })
        .collect();
    let hello = WorkerRequest::Hello {
        models_dir,
        log_dir: Some(data_dir.join("logs")),
        provider: settings.tagger.execution_provider,
        max_tags: 500,
        video_keyframes: 1,
        models: hello_models,
    };
    let mut supervisor = WorkerSupervisor::new(worker_exe.to_path_buf(), hello);
    let cancel = AtomicBool::new(false);
    let started = Instant::now();
    let ready = supervisor.start(&cancel).map_err(|e| {
        TaggerError::InvalidModel(format!("Testing Lab worker failed to start: {e}"))
    })?;
    let provider = ready
        .first()
        .map(|r| r.provider.clone())
        .unwrap_or_else(|| "Unknown".to_string());
    let output = supervisor
        .tag_item_with_overrides(
            "lab-test",
            image_path,
            TagMediaKind::from_path(image_path),
            Some(0.05),
            Some(500),
            &cancel,
        )
        .map_err(|e| {
            supervisor.stop();
            TaggerError::InvalidModel(format!("Testing Lab inference failed: {e}"))
        })?;
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    supervisor.stop();

    Ok(LabTagOutput {
        rating: output.rating,
        tags: output.tags,
        model_ids: selected.into_iter().map(|m| m.id).collect(),
        provider,
        elapsed_ms,
    })
}

/// Apply scored tags (`source = 'model'`) while preserving all `source = 'manual'` tags
/// and updating `<stem>.seiri.json` (respecting `manual_tags` and `manual_tags.rating`).
pub(crate) fn persist_tag_output(
    db: &LibraryDb,
    item: &TagWorkItem,
    output: &WorkerTagOutput,
    models_used: &[String],
    export_sidecar: bool,
    save_confidences: bool,
) -> Result<(), TaggerError> {
    let scored: Vec<ScoredTag> = output.tags.iter().map(ScoredTag::from).collect();
    db.replace_tags(item.media_id, TagSource::Model, None, &scored)?;

    let existing_manual_rating = read_seiri_sidecar_or_default(&seiri_sidecar_path_for(&item.path))
        .ok()
        .and_then(|d| d.manual_tags.rating);
    if existing_manual_rating.is_none()
        && let Some(ref rating) = output.rating
    {
        db.set_rating(item.media_id, Some(&rating.name))?;
    }
    db.set_tag_error(item.media_id, None)?;

    if export_sidecar {
        let model_tags_for_json: Vec<(String, seiri_core::TagCategory, f32)> = output
            .tags
            .iter()
            .map(|t| (t.name.clone(), t.category, t.score))
            .collect();
        let rating_for_json = output.rating.as_ref().map(|r| (r.name.as_str(), r.score));
        let now_iso = crate::vlm_whisper::current_utc_iso_string();
        if let Ok(doc) = apply_model_tags_to_seiri(
            &item.path,
            rating_for_json,
            &model_tags_for_json,
            models_used,
            &now_iso,
            save_confidences,
        ) && let Ok(meta) = std::fs::metadata(seiri_sidecar_path_for(&item.path))
            && let Ok(mod_t) = meta.modified()
            && let Ok(dur) = mod_t.duration_since(std::time::UNIX_EPOCH)
        {
            let _ = db.set_seiri_mtime(
                item.media_id,
                Some(&crate::vlm_whisper::format_unix_utc(dur.as_secs())),
            );
            let _ = doc;
        }
    }
    Ok(())
}

/// Pure helper retained for callers merging pre-computed thresholded score slices across models.
#[must_use]
pub fn merge_thresholded_models(
    per_model: &[crate::labels::TagResult],
    max_tags: usize,
) -> crate::labels::TagResult {
    crate::labels::union_max_tag_results(per_model, max_tags)
}

/// Pure helper converting raw score vector with per-category thresholds.
#[must_use]
pub fn filter_model_scores(
    model_id: &str,
    scores: &[f32],
    vocab: &[crate::labels::ModelTag],
    thresholds: TagThresholdConfig,
) -> crate::labels::TagResult {
    scores_to_tag_result(model_id, scores, vocab, thresholds)
}

fn seed_pending_queue(handle: &TagQueueHandle, mut items: Vec<TagWorkItem>) {
    // High-priority items go before Normal items while keeping relative order.
    items.sort_by_key(|i| std::cmp::Reverse(i.priority));
    if let Ok(mut q) = handle.inner.pending.lock() {
        q.clear();
        q.extend(items);
    }
}

fn queue_len(handle: &TagQueueHandle) -> usize {
    handle.inner.pending.lock().map(|q| q.len()).unwrap_or(0)
}

fn pop_next_item(handle: &TagQueueHandle) -> Option<TagWorkItem> {
    handle
        .inner
        .pending
        .lock()
        .ok()
        .and_then(|mut q| q.pop_front())
}

fn rate(done: usize, started_at: Instant) -> f32 {
    let secs = started_at.elapsed().as_secs_f32();
    if secs < 0.05 { 0.0 } else { done as f32 / secs }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::built_in_catalog;

    fn touch_model(models_dir: &Path, entry: &ModelCatalogEntry) {
        let dir = models_dir.join(&entry.id);
        std::fs::create_dir_all(&dir).expect("mkdir");
        for f in &entry.files {
            std::fs::write(dir.join(&f.name), b"stub").expect("model file");
        }
    }

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("seiri-queue-{label}-{nanos}"));
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    #[test]
    fn installed_enabled_model_is_not_blocked_by_undownloaded_default() {
        let tmp = unique_temp_dir("installed-enabled");
        let pixai = built_in_catalog()
            .into_iter()
            .find(|m| m.id == "pixai-tagger-v1.0")
            .expect("pixai catalog entry");
        touch_model(&tmp, &pixai);

        let mut settings = Settings::default();
        settings.tagger.enabled_model_ids = vec![
            "wd-swinv2-tagger-v3".to_string(),
            "pixai-tagger-v1.0".to_string(),
        ];

        let outcome = resolve_installed_taggers(&settings, &tmp);
        let _ = std::fs::remove_dir_all(&tmp);
        assert_eq!(outcome.active.len(), 1);
        assert_eq!(outcome.active[0].id, "pixai-tagger-v1.0");
        assert_eq!(
            outcome.skipped_missing_ids,
            vec!["wd-swinv2-tagger-v3".to_string()]
        );
        assert!(outcome.fallback_activated_ids.is_empty());
    }

    #[test]
    fn falls_back_to_installed_tagger_when_no_enabled_model_is_installed() {
        let tmp = unique_temp_dir("fallback-installed");
        let pixai = built_in_catalog()
            .into_iter()
            .find(|m| m.id == "pixai-tagger-v1.0")
            .expect("pixai catalog entry");
        touch_model(&tmp, &pixai);

        let mut settings = Settings::default();
        settings.tagger.enabled_model_ids = vec!["wd-swinv2-tagger-v3".to_string()];

        let outcome = resolve_installed_taggers(&settings, &tmp);
        let _ = std::fs::remove_dir_all(&tmp);
        assert_eq!(outcome.active.len(), 1);
        assert_eq!(outcome.active[0].id, "pixai-tagger-v1.0");
        assert_eq!(
            outcome.fallback_activated_ids,
            vec!["pixai-tagger-v1.0".to_string()]
        );
    }

    #[test]
    fn strict_routing_enforces_image_vs_video_targets() {
        let mut settings = Settings::default();
        // PixAI v1.0 is image-only; JoyTag is enabled ONLY for video.
        settings.tagger.enabled_model_ids = vec!["pixai-tagger-v1.0".to_string()];
        settings.tagger.enabled_video_model_ids = vec!["joytag".to_string()];

        let routed = resolve_routed_taggers(&settings);
        let pixai_tgt = routed
            .iter()
            .find(|(m, _)| m.id == "pixai-tagger-v1.0")
            .expect("pixai")
            .1;
        let joy_tgt = routed
            .iter()
            .find(|(m, _)| m.id == "joytag")
            .expect("joytag")
            .1;

        assert!(pixai_tgt.supports(TagMediaKind::Image));
        assert!(pixai_tgt.supports(TagMediaKind::Gif));
        assert!(!pixai_tgt.supports(TagMediaKind::Video));

        assert!(!joy_tgt.supports(TagMediaKind::Image));
        assert!(!joy_tgt.supports(TagMediaKind::Gif));
        assert!(joy_tgt.supports(TagMediaKind::Video));

        // Image-only batch skips video gracefully without error or DB failure.
        let mut img_only = Settings::default();
        img_only.tagger.enabled_model_ids = vec!["pixai-tagger-v1.0".to_string()];
        let tmp = unique_temp_dir("route-skip");
        let cfg = BatchTagConfig::new(
            tmp.join("lib.db"),
            tmp.clone(),
            tmp.join("missing-worker.exe"),
            img_only,
        );
        let video_items = vec![TagWorkItem {
            media_id: 1,
            path: tmp.join("clip.mp4"),
            display_name: "clip.mp4".to_string(),
            priority: TagPriority::Normal,
            media_kind: TagMediaKind::Video,
        }];
        let handle = TagQueueHandle::new();
        let summary = run_tagging_batch(&cfg, video_items, &handle, &mut |_| {}).unwrap();
        assert_eq!(summary.tagged, 0);
        assert_eq!(summary.failed, 0);
        assert_eq!(summary.skipped, 1);
        let _ = std::fs::remove_dir_all(tmp);
    }
}
