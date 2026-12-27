//! Two to four low-priority workers. A newer viewport generation drops queued
//! and in-flight requests before they are written to the disk cache.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::error::MediaError;
use crate::thumb::decode::{RgbaThumb, decode_thumbnail, decode_thumbnail_checked};
use crate::thumb::disk::{CachedThumb, ThumbDisk, ThumbKey};

/// One thumbnail request. `generation` is the viewport epoch that asked for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbRequest {
    pub media_id: i64,
    pub path: PathBuf,
    pub byte_size: u64,
    pub mtime_utc: String,
    pub generation: u64,
    pub edge_px: u32,
}

/// A thumbnail that was decoded (and stored on disk unless `is_placeholder`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbDone {
    pub media_id: i64,
    pub generation: u64,
    pub cache_file: PathBuf,
    pub file_name: String,
    pub width: u32,
    pub height: u32,
    pub is_placeholder: bool,
    pub inline_thumb: Option<RgbaThumb>,
}

/// Result of one worker job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThumbOutcome {
    Ready(ThumbDone),
    Failed {
        media_id: i64,
        generation: u64,
        message: String,
    },
}

/// Decodes a request into pixels. The pool checks `cancelled` around the call.
pub trait ThumbnailSource: Send + Sync {
    /// # Errors
    ///
    /// Returns [`MediaError::Cancelled`] when `cancelled` is true, or a decode error.
    fn render(
        &self,
        request: &ThumbRequest,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<RgbaThumb, MediaError>;

    /// Render a thumbnail and indicate whether the result is only a temporary placeholder.
    ///
    /// # Errors
    ///
    /// Propagates errors from [`Self::render`].
    fn render_with_status(
        &self,
        request: &ThumbRequest,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(RgbaThumb, bool), MediaError> {
        self.render(request, cancelled).map(|thumb| (thumb, false))
    }
}

/// Decodes from the filesystem with [`decode_thumbnail_checked`].
#[derive(Debug, Default, Clone, Copy)]
pub struct FileThumbnailSource;

impl ThumbnailSource for FileThumbnailSource {
    fn render(
        &self,
        request: &ThumbRequest,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<RgbaThumb, MediaError> {
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        decode_thumbnail(&request.path, request.edge_px)
    }

    fn render_with_status(
        &self,
        request: &ThumbRequest,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(RgbaThumb, bool), MediaError> {
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        let decoded = decode_thumbnail_checked(&request.path, request.edge_px)?;
        Ok((decoded.thumb, decoded.is_placeholder))
    }
}

struct Shared {
    generation: AtomicU64,
    shutdown: AtomicBool,
}

/// Worker pool over a [`ThumbDisk`].
pub struct ThumbPool {
    jobs: Option<Sender<ThumbRequest>>,
    outcomes: Receiver<ThumbOutcome>,
    workers: Vec<JoinHandle<()>>,
    shared: Arc<Shared>,
    worker_count: usize,
    disk: Arc<ThumbDisk>,
}

impl ThumbPool {
    /// Start 3 low-priority workers and a 512 MB cache in `cache_dir`.
    ///
    /// # Errors
    ///
    /// Returns an error when a worker thread cannot be started.
    pub fn start(cache_dir: impl Into<PathBuf>) -> Result<Self, MediaError> {
        Self::with_source(
            ThumbDisk::with_default_limit(cache_dir),
            3,
            Arc::new(FileThumbnailSource),
        )
    }

    /// Start `workers` threads clamped to 2..=4.
    ///
    /// # Errors
    ///
    /// Returns an error when a worker thread cannot be started.
    pub fn with_source(
        disk: ThumbDisk,
        workers: usize,
        source: Arc<dyn ThumbnailSource>,
    ) -> Result<Self, MediaError> {
        let worker_count = clamp_workers(workers);
        let (job_tx, job_rx) = mpsc::channel::<ThumbRequest>();
        let (out_tx, outcomes) = mpsc::channel::<ThumbOutcome>();
        let job_rx = Arc::new(std::sync::Mutex::new(job_rx));
        let shared = Arc::new(Shared {
            generation: AtomicU64::new(0),
            shutdown: AtomicBool::new(false),
        });
        // Workers call `store` together. Creating the directory here avoids the
        // Windows `create_dir_all` race (os error 5, "Access is denied").
        std::fs::create_dir_all(disk.root())?;
        let disk = Arc::new(disk);
        let mut handles = Vec::with_capacity(worker_count);
        for index in 0..worker_count {
            let rx = Arc::clone(&job_rx);
            let tx = out_tx.clone();
            let shared = Arc::clone(&shared);
            let source = Arc::clone(&source);
            let disk = Arc::clone(&disk);
            let handle = thread::Builder::new()
                .name(format!("seiri-thumb-{index}"))
                .spawn(move || worker_loop(rx, tx, shared, source, disk))
                .map_err(MediaError::from)?;
            handles.push(handle);
        }
        Ok(Self {
            jobs: Some(job_tx),
            outcomes,
            workers: handles,
            shared,
            worker_count,
            disk,
        })
    }

    #[must_use]
    pub fn worker_count(&self) -> usize {
        self.worker_count
    }

    #[must_use]
    pub fn disk(&self) -> &ThumbDisk {
        &self.disk
    }

    /// Bump the viewport epoch. Queued and in-flight jobs from older epochs are dropped.
    pub fn set_generation(&self, generation: u64) {
        self.shared.generation.store(generation, Ordering::SeqCst);
    }

    #[must_use]
    pub fn generation(&self) -> u64 {
        self.shared.generation.load(Ordering::SeqCst)
    }

    /// Queue `request`. The current generation is not changed.
    ///
    /// # Errors
    ///
    /// Returns an error when the pool has been shut down.
    pub fn enqueue(&self, request: ThumbRequest) -> Result<(), MediaError> {
        self.jobs
            .as_ref()
            .ok_or_else(|| MediaError::message("thumbnail pool is stopped"))?
            .send(request)
            .map_err(|_| MediaError::message("thumbnail pool is stopped"))
    }

    #[must_use]
    pub fn try_recv(&self) -> Option<ThumbOutcome> {
        self.outcomes.try_recv().ok()
    }

    #[must_use]
    pub fn recv_timeout(&self, timeout: Duration) -> Option<ThumbOutcome> {
        self.outcomes.recv_timeout(timeout).ok()
    }
}

impl Drop for ThumbPool {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::SeqCst);
        self.jobs.take();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

/// Clamp a requested worker count to the milestone range of 2..=4.
#[must_use]
pub fn clamp_workers(workers: usize) -> usize {
    workers.clamp(2, 4)
}

fn worker_loop(
    jobs: Arc<std::sync::Mutex<Receiver<ThumbRequest>>>,
    outcomes: Sender<ThumbOutcome>,
    shared: Arc<Shared>,
    source: Arc<dyn ThumbnailSource>,
    disk: Arc<ThumbDisk>,
) {
    lower_thread_priority();
    loop {
        let request = {
            let guard = jobs.lock().expect("thumbnail queue poisoned");
            guard.recv()
        };
        let Ok(request) = request else {
            break;
        };
        if shared.shutdown.load(Ordering::SeqCst) {
            break;
        }
        if request.generation != shared.generation.load(Ordering::SeqCst) {
            continue;
        }
        let cancelled = || {
            shared.shutdown.load(Ordering::SeqCst)
                || request.generation != shared.generation.load(Ordering::SeqCst)
        };
        if cancelled() {
            continue;
        }
        let key = ThumbKey {
            path: request.path.display().to_string(),
            byte_size: request.byte_size,
            mtime_utc: request.mtime_utc.clone(),
            edge_px: request.edge_px,
        };
        if let Ok(Some(hit)) = disk.load(&key) {
            if !cancelled() {
                let _ = outcomes.send(ThumbOutcome::Ready(done_from(&request, &hit)));
            }
            continue;
        }
        match source.render_with_status(&request, &cancelled) {
            Ok((thumb, true)) => {
                // Never persist synthetic placeholder posters to the disk cache so real
                // thumbnails appear automatically once ffmpeg or a codec is installed.
                if !cancelled() {
                    let _ = outcomes.send(ThumbOutcome::Ready(ThumbDone {
                        media_id: request.media_id,
                        generation: request.generation,
                        cache_file: PathBuf::new(),
                        file_name: String::new(),
                        width: thumb.width,
                        height: thumb.height,
                        is_placeholder: true,
                        inline_thumb: Some(thumb),
                    }));
                }
            }
            Ok((thumb, false)) => {
                if cancelled() {
                    continue;
                }
                match disk.store(&key, &thumb) {
                    Ok(stored) => {
                        if !cancelled() {
                            let _ =
                                outcomes.send(ThumbOutcome::Ready(done_from(&request, &stored)));
                        }
                    }
                    Err(err) => {
                        let _ = outcomes.send(failed(
                            &request,
                            format!("{}: {err}", request.path.display()),
                        ));
                    }
                }
            }
            Err(MediaError::Cancelled) => {}
            Err(err) => {
                if !cancelled() {
                    let _ = outcomes.send(failed(
                        &request,
                        format!("{}: {err}", request.path.display()),
                    ));
                }
            }
        }
    }
}

fn done_from(request: &ThumbRequest, stored: &CachedThumb) -> ThumbDone {
    ThumbDone {
        media_id: request.media_id,
        generation: request.generation,
        cache_file: stored.path.clone(),
        file_name: stored.file_name.clone(),
        width: stored.width,
        height: stored.height,
        is_placeholder: false,
        inline_thumb: None,
    }
}

fn failed(request: &ThumbRequest, message: String) -> ThumbOutcome {
    ThumbOutcome::Failed {
        media_id: request.media_id,
        generation: request.generation,
        message,
    }
}

fn lower_thread_priority() {
    #[cfg(unix)]
    {
        #[expect(
            unsafe_code,
            reason = "libc::nice lowers this thumbnail worker; failure only leaves it at normal priority"
        )]
        unsafe {
            libc::nice(10);
        }
    }
    #[cfg(windows)]
    crate::win::lower_thread_priority();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct GateSource {
        entered: Arc<AtomicUsize>,
    }

    impl ThumbnailSource for GateSource {
        fn render(
            &self,
            request: &ThumbRequest,
            cancelled: &dyn Fn() -> bool,
        ) -> Result<RgbaThumb, MediaError> {
            if request.path.ends_with("slow") {
                self.entered.fetch_add(1, Ordering::SeqCst);
                for _ in 0..40 {
                    if cancelled() {
                        return Err(MediaError::Cancelled);
                    }
                    thread::sleep(Duration::from_millis(5));
                }
            }
            if cancelled() {
                return Err(MediaError::Cancelled);
            }
            Ok(RgbaThumb {
                width: 1,
                height: 1,
                pixels: vec![1, 2, 3, 255],
            })
        }
    }

    #[test]
    fn worker_count_is_clamped_and_stale_generations_are_dropped() {
        assert_eq!(clamp_workers(1), 2);
        assert_eq!(clamp_workers(3), 3);
        assert_eq!(clamp_workers(9), 4);
        let dir = std::env::temp_dir().join(format!(
            "seiri-pool-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let entered = Arc::new(AtomicUsize::new(0));
        let pool = ThumbPool::with_source(
            ThumbDisk::new(&dir, 1024 * 1024),
            8,
            Arc::new(GateSource {
                entered: Arc::clone(&entered),
            }),
        )
        .unwrap();
        assert_eq!(pool.worker_count(), 4);
        pool.set_generation(1);
        for index in 0..4 {
            pool.enqueue(ThumbRequest {
                media_id: index,
                path: PathBuf::from(format!("{index}-slow")),
                byte_size: 1,
                mtime_utc: "t".to_string(),
                generation: 1,
                edge_px: 16,
            })
            .unwrap();
        }
        let start = std::time::Instant::now();
        while entered.load(Ordering::SeqCst) == 0 && start.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(5));
        }
        pool.set_generation(2);
        pool.enqueue(ThumbRequest {
            media_id: 99,
            path: PathBuf::from("fast"),
            byte_size: 1,
            mtime_utc: "t".to_string(),
            generation: 2,
            edge_px: 16,
        })
        .unwrap();
        let mut ready = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if let Some(ThumbOutcome::Ready(done)) = pool.recv_timeout(Duration::from_millis(50))
                && done.generation == 2
            {
                ready = Some(done);
                break;
            }
        }
        let done = ready.expect("generation 2 thumbnail");
        assert_eq!(done.media_id, 99);
        assert!(done.cache_file.is_file());
        thread::sleep(Duration::from_millis(100));
        while let Some(outcome) = pool.try_recv() {
            if let ThumbOutcome::Ready(done) = outcome {
                assert_ne!(done.generation, 1);
            }
        }
        drop(pool);
        let _ = std::fs::remove_dir_all(dir);
    }

    struct PlaceholderSource;
    impl ThumbnailSource for PlaceholderSource {
        fn render(
            &self,
            _request: &ThumbRequest,
            _cancelled: &dyn Fn() -> bool,
        ) -> Result<RgbaThumb, MediaError> {
            Ok(RgbaThumb {
                width: 16,
                height: 9,
                pixels: [32u8, 48, 64, 255].repeat(16 * 9),
            })
        }

        fn render_with_status(
            &self,
            request: &ThumbRequest,
            cancelled: &dyn Fn() -> bool,
        ) -> Result<(RgbaThumb, bool), MediaError> {
            Ok((self.render(request, cancelled)?, true))
        }
    }

    #[test]
    fn placeholder_thumbnails_never_persist_to_disk_cache() {
        let dir = std::env::temp_dir().join(format!(
            "seiri-pool-placeholder-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let disk = ThumbDisk::new(&dir, 1024 * 1024);
        let pool = ThumbPool::with_source(disk, 2, Arc::new(PlaceholderSource)).unwrap();
        pool.set_generation(1);
        pool.enqueue(ThumbRequest {
            media_id: 7,
            path: PathBuf::from("av1.mp4"),
            byte_size: 1234,
            mtime_utc: "t".to_string(),
            generation: 1,
            edge_px: 160,
        })
        .unwrap();
        let outcome = pool.recv_timeout(Duration::from_secs(2)).expect("outcome");
        let ThumbOutcome::Ready(done) = outcome else {
            panic!("expected ready placeholder");
        };
        assert!(done.is_placeholder);
        assert!(done.file_name.is_empty());
        assert!(done.inline_thumb.is_some());
        assert_eq!(pool.disk().stats().files, 0);
        drop(pool);
        let _ = std::fs::remove_dir_all(dir);
    }
}
