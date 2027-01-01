//! Headless Bridge job processing engine, `ModelSignature`, GPU/rate throttling,
//! and `seiri-tagger` worker integration (`M7-T02`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use seiri_core::Settings;
use seiri_tagger::catalog::{ModelCatalogEntry, PreprocessKind, merged_catalog};
use seiri_tagger::labels::TagThresholdConfig;
use seiri_tagger::protocol::{HelloModelSpec, WorkerRequest};
use seiri_tagger::supervisor::{WorkerCallError, WorkerSupervisor, resolve_worker_exe_path};
use seiri_tagger::{model_directory, models_directory};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::backup::BackupStore;
use crate::error::BridgeError;
use crate::models::{
    CachedTagEntry, CreateJobOutcome, JobItemInput, JobOptionsSpec, JobResultsPage, JobSourceSpec,
    JobStatusInfo, QueuedWorkItem, UPLOAD_CHUNK_BYTES, job_states,
};
use crate::spool::SpoolManager;
use crate::store::JobStore;

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedModelInfo {
    pub id: String,
    pub sha256: String,
    pub preprocess: String,
    pub general_threshold: f32,
    pub character_threshold: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedTaggerConfig {
    pub models: Vec<ResolvedModelInfo>,
    pub model_sig: String,
    pub effective_provider: String,
    pub max_tags: i32,
}

impl ResolvedTaggerConfig {
    #[must_use]
    pub fn ready(&self) -> bool {
        !self.models.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct BridgeTagOutput {
    pub tags: Vec<CachedTagEntry>,
    pub rating: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BridgeTagFailure {
    pub error_code: String,
    pub message: String,
    pub retryable: bool,
}

/// Abstract tagger backend used by `JobEngine`.
/// Implemented by `WorkerTaggerBackend` (`seiri-tagger` subprocess) in production
/// and fake/mock backends in contract tests.
pub trait BridgeTaggerBackend: Send + Sync {
    fn resolve_current_config(&self) -> ResolvedTaggerConfig;
    fn waiting_for(&self) -> Option<String> {
        None
    }
    fn is_worker_running(&self) -> bool {
        false
    }
    fn tag_image(
        &self,
        job_id: &str,
        item_key: &str,
        path: &Path,
    ) -> Result<BridgeTagOutput, BridgeTagFailure>;
    fn clear_job(&self, _job_id: &str) {}
    fn stop_worker(&self) {}
}

/// Production backend backed by `seiri-tagger::WorkerSupervisor` and `seiri-tagger-worker`.
pub struct WorkerTaggerBackend {
    data_dir: PathBuf,
    settings_fn: Arc<dyn Fn() -> Settings + Send + Sync>,
    worker_exe: Option<PathBuf>,
    supervisor: Mutex<Option<(String, WorkerSupervisor)>>,
    app_busy: Arc<AtomicBool>,
    worker_busy: AtomicBool,
    sha_cache: Mutex<std::collections::HashMap<String, String>>,
}

impl WorkerTaggerBackend {
    #[must_use]
    pub fn new(
        data_dir: PathBuf,
        settings_fn: Arc<dyn Fn() -> Settings + Send + Sync>,
        worker_exe: Option<PathBuf>,
        app_busy: Arc<AtomicBool>,
    ) -> Self {
        Self {
            data_dir,
            settings_fn,
            worker_exe,
            supervisor: Mutex::new(None),
            app_busy,
            worker_busy: AtomicBool::new(false),
            sha_cache: Mutex::new(std::collections::HashMap::new()),
        }
    }

    fn installed_models_for(&self, settings: &Settings) -> Vec<ModelCatalogEntry> {
        let models_dir = models_directory(&self.data_dir);
        let enabled: HashSet<String> = settings
            .tagger
            .enabled_model_ids
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        merged_catalog(&settings.tagger.custom_models)
            .into_iter()
            .filter(|entry| {
                let dir = model_directory(&models_dir, &entry.id);
                entry.preprocess != PreprocessKind::Clip224
                    && enabled.contains(&entry.id.to_ascii_lowercase())
                    && !entry.files.is_empty()
                    && entry.files.iter().all(|f| dir.join(&f.name).is_file())
            })
            .collect()
    }

    fn model_sha256(&self, entry: &ModelCatalogEntry) -> String {
        if let Ok(g) = self.sha_cache.lock()
            && let Some(cached) = g.get(&entry.id)
        {
            return cached.clone();
        }
        let primary = entry
            .files
            .iter()
            .find(|f| f.name.ends_with(".onnx"))
            .or_else(|| entry.files.first());
        let sha = primary
            .map(|f| {
                if let Some(known) = f.sha256.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    known.to_ascii_lowercase()
                } else {
                    let path =
                        model_directory(&models_directory(&self.data_dir), &entry.id).join(&f.name);
                    crate::backup::sha256_file_hex(&path).unwrap_or_else(|_| "unknown0".into())
                }
            })
            .unwrap_or_else(|| "unknown0".to_string());
        if let Ok(mut g) = self.sha_cache.lock() {
            g.insert(entry.id.clone(), sha.clone());
        }
        sha
    }
}

impl BridgeTaggerBackend for WorkerTaggerBackend {
    fn resolve_current_config(&self) -> ResolvedTaggerConfig {
        let settings = (self.settings_fn)();
        let active = self.installed_models_for(&settings);
        let models: Vec<ResolvedModelInfo> = active
            .iter()
            .map(|entry| ResolvedModelInfo {
                id: entry.id.clone(),
                sha256: self.model_sha256(entry),
                preprocess: entry.preprocess.as_str().to_string(),
                general_threshold: settings.tagger.general_threshold,
                character_threshold: settings.tagger.character_threshold,
            })
            .collect();
        let max_tags = i32::try_from(settings.tagger.max_tags).unwrap_or(0).max(0);
        let model_sig = compute_model_sig(&models, max_tags, "UnionMax");
        let provider = match settings.tagger.execution_provider {
            seiri_core::ExecutionProvider::Auto => "Auto",
            seiri_core::ExecutionProvider::Cuda => "CUDA",
            seiri_core::ExecutionProvider::DirectMl => "DirectML",
            seiri_core::ExecutionProvider::Cpu => "CPU",
        }
        .to_string();
        ResolvedTaggerConfig {
            models,
            model_sig,
            effective_provider: provider,
            max_tags,
        }
    }

    fn waiting_for(&self) -> Option<String> {
        if self.app_busy.load(Ordering::Relaxed) {
            Some("app".to_string())
        } else {
            None
        }
    }

    fn is_worker_running(&self) -> bool {
        self.worker_busy.load(Ordering::Relaxed)
    }

    fn tag_image(
        &self,
        _job_id: &str,
        item_key: &str,
        path: &Path,
    ) -> Result<BridgeTagOutput, BridgeTagFailure> {
        if self.app_busy.load(Ordering::Relaxed) {
            return Err(BridgeTagFailure {
                error_code: "lease_busy".to_string(),
                message: "Desktop app is currently using the AI worker.".to_string(),
                retryable: true,
            });
        }
        let settings = (self.settings_fn)();
        let cfg = self.resolve_current_config();
        if cfg.models.is_empty() {
            return Err(BridgeTagFailure {
                error_code: "model_missing".to_string(),
                message: "No enabled ONNX tagger models are installed.".to_string(),
                retryable: false,
            });
        }
        let worker_exe = match &self.worker_exe {
            Some(p) => p.clone(),
            None => resolve_worker_exe_path(None).map_err(|e| BridgeTagFailure {
                error_code: "worker_missing".to_string(),
                message: e.to_string(),
                retryable: false,
            })?,
        };
        let active = self.installed_models_for(&settings);
        let max_tags = settings.tagger.max_tags as usize;
        let thresholds = TagThresholdConfig {
            general: settings.tagger.general_threshold,
            character: settings.tagger.character_threshold,
            franchise: settings.tagger.franchise_threshold,
            artist: settings.tagger.artist_threshold,
            meta: settings.tagger.meta_threshold,
            max_tags,
        };
        let hello = WorkerRequest::Hello {
            models_dir: models_directory(&self.data_dir),
            log_dir: Some(self.data_dir.join("logs")),
            provider: settings.tagger.execution_provider,
            max_tags,
            video_keyframes: settings.tagger.video_keyframes,
            models: active
                .iter()
                .map(|m| HelloModelSpec {
                    id: m.id.clone(),
                    preprocess: m.preprocess,
                    thresholds,
                    targets: m.targets,
                })
                .collect(),
        };

        let mut guard = self.supervisor.lock().map_err(|_| BridgeTagFailure {
            error_code: "internal_error".to_string(),
            message: "supervisor mutex poisoned".to_string(),
            retryable: true,
        })?;
        let cancel = AtomicBool::new(false);
        let needs_respawn = guard
            .as_ref()
            .is_none_or(|(sig, sup)| sig != &cfg.model_sig || sup.worker_pid().is_none());
        if needs_respawn {
            if let Some((_, mut old)) = guard.take() {
                old.stop();
            }
            let mut sup = WorkerSupervisor::new(worker_exe, hello);
            sup.start(&cancel).map_err(map_worker_err)?;
            *guard = Some((cfg.model_sig.clone(), sup));
        }

        self.worker_busy.store(true, Ordering::Relaxed);
        let sup = &mut guard.as_mut().expect("just initialized").1;
        let raw = sup.tag_item(item_key, path, &cancel);
        self.worker_busy.store(false, Ordering::Relaxed);

        let output = match raw {
            Ok(ok) => ok,
            Err(err) => {
                if matches!(
                    err,
                    WorkerCallError::Crashed(_) | WorkerCallError::TimedOut(_)
                ) && let Some((_, mut dead)) = guard.take()
                {
                    dead.stop();
                }
                return Err(map_worker_err(err));
            }
        };

        let tags_iter = output.tags.into_iter();
        let tags = if max_tags > 0 {
            tags_iter.take(max_tags).collect::<Vec<_>>()
        } else {
            tags_iter.collect::<Vec<_>>()
        };
        Ok(BridgeTagOutput {
            rating: output.rating.map(|r| r.name),
            tags: tags
                .into_iter()
                .map(|t| CachedTagEntry {
                    confidence: t.score,
                    name: t.name,
                    category: t.category.as_str().to_string(),
                })
                .collect(),
        })
    }

    fn stop_worker(&self) {
        if let Ok(mut guard) = self.supervisor.lock()
            && let Some((_, mut sup)) = guard.take()
        {
            sup.stop();
        }
        self.worker_busy.store(false, Ordering::Relaxed);
    }
}

fn map_worker_err(err: WorkerCallError) -> BridgeTagFailure {
    match err {
        WorkerCallError::Failed { message, retryable } => BridgeTagFailure {
            error_code: "decode_failed".to_string(),
            message,
            retryable,
        },
        WorkerCallError::Crashed(message) => BridgeTagFailure {
            error_code: "worker_crashed".to_string(),
            message,
            retryable: true,
        },
        WorkerCallError::TimedOut(message) => BridgeTagFailure {
            error_code: "worker_timeout".to_string(),
            message,
            retryable: true,
        },
        WorkerCallError::Cancelled => BridgeTagFailure {
            error_code: "cancelled".to_string(),
            message: "cancelled".to_string(),
            retryable: false,
        },
    }
}

/// Compute `modelSig` matching Legacy `ModelSignature.Compute`.
#[must_use]
pub fn compute_model_sig(
    models: &[ResolvedModelInfo],
    max_tags: i32,
    merge_strategy: &str,
) -> String {
    if models.is_empty() {
        return "none".to_string();
    }
    let formatted: Vec<String> = models
        .iter()
        .map(|m| {
            let short_hash: String = m.sha256.to_ascii_lowercase().chars().take(8).collect();
            format!(
                "{}@{}:g{}:c{}",
                m.id,
                short_hash,
                format_float_4(m.general_threshold),
                format_float_4(m.character_threshold)
            )
        })
        .collect();
    let clamped = max_tags.max(0);
    let strategy = if merge_strategy.trim().is_empty() {
        "UnionMax"
    } else {
        merge_strategy.trim()
    };
    format!("{}:max{clamped}:{strategy}", formatted.join("+"))
}

fn format_float_4(v: f32) -> String {
    let s = format!("{v:.4}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

// ---------------------------------------------------------------------------
// JobEngine (`JobEngine.cs`)
// ---------------------------------------------------------------------------

pub type SettingsSnapshotFn = Arc<dyn Fn() -> Settings + Send + Sync>;

pub struct JobEngine {
    store: Arc<JobStore>,
    spool: Arc<SpoolManager>,
    backup: Arc<BackupStore>,
    backend: Arc<dyn BridgeTaggerBackend>,
    settings_fn: SettingsSnapshotFn,
    notify: Arc<Notify>,
    stop: Arc<AtomicBool>,
    worker_task: Mutex<Option<JoinHandle<()>>>,
}

impl JobEngine {
    #[must_use]
    pub fn new(
        store: Arc<JobStore>,
        spool: Arc<SpoolManager>,
        backup: Arc<BackupStore>,
        backend: Arc<dyn BridgeTaggerBackend>,
        settings_fn: SettingsSnapshotFn,
    ) -> Self {
        Self {
            store,
            spool,
            backup,
            backend,
            settings_fn,
            notify: Arc::new(Notify::new()),
            stop: Arc::new(AtomicBool::new(false)),
            worker_task: Mutex::new(None),
        }
    }

    #[must_use]
    pub fn backend(&self) -> &Arc<dyn BridgeTaggerBackend> {
        &self.backend
    }

    #[must_use]
    pub fn store(&self) -> &Arc<JobStore> {
        &self.store
    }

    #[must_use]
    pub fn spool(&self) -> &Arc<SpoolManager> {
        &self.spool
    }

    #[must_use]
    pub fn backup(&self) -> &Arc<BackupStore> {
        &self.backup
    }

    /// Recover interrupted jobs, sweep orphan spool dirs, and start the background worker loop.
    pub fn start(self: &Arc<Self>, rt: &tokio::runtime::Handle) -> Result<(), BridgeError> {
        let settings = (self.settings_fn)();
        let active = self.store.recover_on_startup(
            settings.bridge.expire_jobs_after_days,
            settings.bridge.result_cache_days,
        )?;
        self.spool
            .sweep_orphans(&active, Duration::from_secs(24 * 3600));
        self.stop.store(false, Ordering::SeqCst);

        let engine = Arc::clone(self);
        let handle = rt.spawn(async move {
            engine.run_loop().await;
        });
        if let Ok(mut g) = self.worker_task.lock() {
            *g = Some(handle);
        }
        self.notify.notify_one();
        Ok(())
    }

    pub fn notify_work_available(&self) {
        self.notify.notify_one();
    }

    pub fn create_job(
        &self,
        device_id: &str,
        client_job_id: &str,
        source: &JobSourceSpec,
        options: &JobOptionsSpec,
        items: &[JobItemInput],
        require_approval: bool,
    ) -> Result<CreateJobOutcome, BridgeError> {
        let settings = (self.settings_fn)();
        let cfg = self.backend.resolve_current_config();
        let spool = &self.spool;
        let outcome = self.store.create_or_get_job(
            device_id,
            client_job_id,
            source,
            options,
            items,
            &cfg.model_sig,
            settings.bridge.result_cache_days,
            UPLOAD_CHUNK_BYTES,
            require_approval,
            |job_id, item_key, local_path| {
                let src = Path::new(local_path);
                if !src.is_file() {
                    return Ok(None);
                }
                let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("png");
                let dest = spool.get_proxy_path(job_id, item_key, ext)?;
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::copy(src, &dest)?;
                Ok(Some(dest.to_string_lossy().into_owned()))
            },
        )?;
        if outcome.items.iter().any(|i| i.state == "queued") {
            self.notify_work_available();
        }
        Ok(outcome)
    }

    pub fn mark_item_uploaded(
        &self,
        job_id: &str,
        item_key: &str,
        spool_path: &Path,
    ) -> Result<(), BridgeError> {
        self.store
            .mark_item_queued(job_id, item_key, &spool_path.to_string_lossy())?;
        self.notify_work_available();
        Ok(())
    }

    pub fn get_job_status(&self, job_id: &str) -> Result<Option<JobStatusInfo>, BridgeError> {
        let waiting_for = self.backend.waiting_for();
        self.store.get_job_status(job_id, waiting_for.as_deref())
    }

    pub fn get_results(
        &self,
        job_id: &str,
        after_seq: i32,
        limit: i32,
    ) -> Result<Option<JobResultsPage>, BridgeError> {
        self.store.get_results(job_id, after_seq, limit)
    }

    pub fn ack_results(&self, job_id: &str, up_to_seq: i32) -> Result<usize, BridgeError> {
        let acked = self.store.ack_results(job_id, up_to_seq)?;
        let settings = (self.settings_fn)();
        if settings.bridge.delete_spool_after_ack
            && let Some(status) = self.get_job_status(job_id)?
            && job_states::is_terminal(&status.state)
            && up_to_seq >= status.last_seq
        {
            self.spool.delete_job_folder(job_id);
        }
        Ok(acked)
    }

    pub fn approve_job(&self, job_id: &str) -> Result<(), BridgeError> {
        self.store.approve_job(job_id)?;
        self.notify_work_available();
        Ok(())
    }

    pub fn cancel_job(&self, job_id: &str) -> Result<(), BridgeError> {
        let (tagging_remains, released) = self.store.cancel_job(job_id)?;
        if tagging_remains {
            for p in released {
                self.spool.delete_spool_file(Path::new(&p));
            }
        } else {
            self.spool.delete_job_folder(job_id);
        }
        self.backend.clear_job(job_id);
        Ok(())
    }

    pub fn delete_job(&self, job_id: &str) -> Result<bool, BridgeError> {
        let deleted = self.store.delete_job(job_id)?;
        self.spool.delete_job_folder(job_id);
        if deleted {
            self.backend.clear_job(job_id);
        }
        Ok(deleted)
    }

    pub async fn wait_for_job(&self, job_id: &str) -> Result<JobStatusInfo, BridgeError> {
        loop {
            let status = self
                .get_job_status(job_id)?
                .ok_or_else(|| BridgeError::Other(format!("Job '{job_id}' not found")))?;
            if job_states::is_terminal(&status.state) {
                return Ok(status);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    pub async fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
        let handle = self.worker_task.lock().ok().and_then(|mut g| g.take());
        if let Some(h) = handle {
            let _ = h.await;
        }
        self.backend.stop_worker();
    }

    async fn run_loop(&self) {
        let mut last_device_id: Option<String> = None;
        let mut last_item_at: Option<Instant> = None;
        while !self.stop.load(Ordering::SeqCst) {
            if self.backend.waiting_for().is_some() {
                tokio::select! {
                    _ = self.notify.notified() => {},
                    _ = tokio::time::sleep(Duration::from_millis(150)) => {},
                }
                continue;
            }

            let max_per_min = (self.settings_fn)().bridge.max_images_per_minute;
            if max_per_min > 0
                && let Some(prev) = last_item_at
            {
                let interval = Duration::from_secs_f64(60.0 / f64::from(max_per_min));
                let elapsed = prev.elapsed();
                if elapsed < interval {
                    tokio::time::sleep(interval - elapsed).await;
                    continue;
                }
            }

            let picked = match self
                .store
                .try_dequeue_next_work_item(last_device_id.as_deref())
            {
                Ok(Some(item)) => item,
                Ok(None) => {
                    tokio::select! {
                        _ = self.notify.notified() => {},
                        _ = tokio::time::sleep(Duration::from_millis(250)) => {},
                    }
                    continue;
                }
                Err(err) => {
                    tracing::warn!(error = %err, "bridge dequeue failed");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                }
            };

            last_device_id = Some(picked.device_id.clone());
            last_item_at = Some(Instant::now());

            let item = picked.clone();
            let backend = Arc::clone(&self.backend);
            let cfg = backend.resolve_current_config();
            let tag_res = tokio::task::spawn_blocking(move || {
                backend.tag_image(&item.job_id, &item.item_key, Path::new(&item.spool_path))
            })
            .await;

            self.finish_work_item(&picked, &cfg, tag_res);
        }
    }

    fn finish_work_item(
        &self,
        work: &QueuedWorkItem,
        cfg: &ResolvedTaggerConfig,
        res: Result<Result<BridgeTagOutput, BridgeTagFailure>, tokio::task::JoinError>,
    ) {
        match res {
            Ok(Ok(ok)) => {
                if let Err(err) = self.store.complete_item_tagged(
                    work,
                    &ok.tags,
                    ok.rating.as_deref(),
                    &cfg.model_sig,
                ) {
                    tracing::warn!(error = %err, job = %work.job_id, "failed to store bridge tag result");
                } else {
                    let _ = self.backup.sync_sidecar_after_tagging(
                        &work.job_id,
                        &work.device_id,
                        &work.item_key,
                    );
                }
            }
            Ok(Err(fail)) => {
                let _ = self.store.complete_item_failed(
                    work,
                    &fail.error_code,
                    &fail.message,
                    fail.retryable,
                );
                if fail.error_code == "model_missing"
                    && let Ok(spools) = self.store.fail_remaining_work_items(
                        &work.job_id,
                        &fail.error_code,
                        &fail.message,
                        false,
                    )
                {
                    for s in spools {
                        self.spool.delete_spool_file(Path::new(&s));
                    }
                }
            }
            Err(join_err) => {
                let _ = self.store.complete_item_failed(
                    work,
                    "worker_crashed",
                    &join_err.to_string(),
                    true,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_signature_compute_matches_legacy_format() {
        assert_eq!(compute_model_sig(&[], 128, "UnionMax"), "none");
        let sig = compute_model_sig(
            &[ResolvedModelInfo {
                id: "wd-eva02-large-tagger-v3".into(),
                sha256: "9E768793A1B2C3D4".into(),
                preprocess: "WdV3".into(),
                general_threshold: 0.35,
                character_threshold: 0.85,
            }],
            128,
            "UnionMax",
        );
        assert_eq!(
            sig,
            "wd-eva02-large-tagger-v3@9e768793:g0.35:c0.85:max128:UnionMax"
        );
    }
}
