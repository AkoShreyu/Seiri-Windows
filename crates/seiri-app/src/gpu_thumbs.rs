//! Windows GPUI GPU thumbnail cache wired to `ThumbPool` (`M4-T01`).
//!
//! Enforces a bounded LRU byte cap from `[cache].memory_limit_mb` and calls
//! `cx.drop_image(...)` on every evicted `Arc<RenderImage>` so the D3D11 sprite
//! atlas never leaks VRAM (`RSK-005`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext as _, Context, ImageFrame, RenderImage};
use seiri_core::MediaItem;
use seiri_db::LibraryDb;
use seiri_media::{
    FileThumbnailSource, ThumbDisk, ThumbDone, ThumbOutcome, ThumbPool, ThumbRequest,
    decode_cached_thumb, record_thumb,
};

use seiri_app::thumb_cache::{
    BoundedImageLru, CacheSlot, LruStats, ThumbCacheKey, ViewportQueue, budget_bytes_from_mb,
    quantize_edge_px, rgba_to_bgra,
};

const MAX_IN_FLIGHT: usize = 12;

pub struct GpuThumbCache {
    pool: ThumbPool,
    db_path: PathBuf,
    lru: BoundedImageLru<Arc<RenderImage>>,
    queue: ViewportQueue,
    in_flight_meta: HashMap<i64, ThumbCacheKey>,
    generation: u64,
    pump_active: bool,
}

impl GpuThumbCache {
    pub fn new(
        db_path: PathBuf,
        cache_dir: PathBuf,
        memory_limit_mb: u64,
        disk_limit_mb: u64,
    ) -> Result<Self, String> {
        let disk_bytes = disk_limit_mb.clamp(64, 16384).saturating_mul(1024 * 1024);
        let disk = ThumbDisk::new(cache_dir, disk_bytes);
        let pool = ThumbPool::with_source(disk, 3, Arc::new(FileThumbnailSource))
            .map_err(|err| err.to_string())?;
        let cache = Self {
            pool,
            db_path,
            lru: BoundedImageLru::new(budget_bytes_from_mb(memory_limit_mb)),
            queue: ViewportQueue::new(160),
            in_flight_meta: HashMap::new(),
            generation: 1,
            pump_active: false,
        };
        cache.pool.set_generation(cache.generation);
        Ok(cache)
    }

    pub fn start_pump(&mut self, cx: &mut Context<Self>) {
        self.ensure_pump(cx);
    }

    pub fn get_or_request(
        &mut self,
        item: &MediaItem,
        abs_path: Option<&Path>,
        target_edge_px: u32,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        let edge_px = quantize_edge_px(target_edge_px);
        let byte_size = u64::try_from(item.byte_size.max(0)).unwrap_or(0);
        let key = ThumbCacheKey::new(item.id, byte_size, edge_px);
        if let Some(img) = self.lru.get_ready(&key) {
            return Some(Arc::clone(img));
        }
        if matches!(
            self.lru.slot(&key),
            Some(CacheSlot::Pending | CacheSlot::Failed)
        ) {
            return None;
        }
        let path = abs_path?;
        if self.lru.mark_pending(key) {
            let dropped = self.queue.push_visible(ThumbRequest {
                media_id: item.id,
                path: path.to_path_buf(),
                byte_size,
                mtime_utc: item.mtime_utc.clone(),
                generation: self.generation,
                edge_px,
            });
            for old_key in dropped {
                self.lru.remove_pending(&old_key);
            }
            self.ensure_pump(cx);
        }
        None
    }

    pub fn bump_generation(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.pool.set_generation(self.generation);
        self.queue.clear();
        self.in_flight_meta.clear();
        self.lru.clear_pending_and_failed();
        cx.notify();
    }

    pub fn set_memory_limit_mb(&mut self, memory_limit_mb: u64, cx: &mut Context<Self>) {
        let evicted = self
            .lru
            .set_budget_bytes(budget_bytes_from_mb(memory_limit_mb));
        release_evicted(evicted, cx);
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.bump_generation(cx);
        let evicted = self.lru.clear();
        release_evicted(evicted, cx);
        cx.notify();
    }

    pub fn clear_disk_and_gpu(&mut self, cx: &mut Context<Self>) -> usize {
        self.clear(cx);
        self.pool.disk().clear().unwrap_or(0)
    }

    #[must_use]
    pub fn stats(&self) -> LruStats {
        self.lru.stats()
    }

    fn ensure_pump(&mut self, cx: &mut Context<Self>) {
        if self.pump_active {
            return;
        }
        self.pump_active = true;
        cx.spawn(async move |this, cx| {
            loop {
                let batch = match this.update(cx, |cache, _| {
                    let reqs = cache.queue.pop_dispatch_batch(MAX_IN_FLIGHT);
                    for req in &reqs {
                        let key = ThumbCacheKey::new(req.media_id, req.byte_size, req.edge_px);
                        cache.in_flight_meta.insert(req.media_id, key);
                        let _ = cache.pool.enqueue(req.clone());
                    }
                    let mut ready_done = Vec::new();
                    let mut failed_ids = Vec::new();
                    while let Some(outcome) = cache.pool.try_recv() {
                        match outcome {
                            ThumbOutcome::Ready(done) => {
                                if done.generation == cache.generation {
                                    ready_done.push(done);
                                }
                            }
                            ThumbOutcome::Failed {
                                media_id,
                                generation,
                                ..
                            } => {
                                if generation == cache.generation {
                                    failed_ids.push(media_id);
                                }
                            }
                        }
                    }
                    let db_path = cache.db_path.clone();
                    let epoch = cache.generation;
                    let idle = cache.queue.is_idle()
                        && cache.in_flight_meta.is_empty()
                        && ready_done.is_empty()
                        && failed_ids.is_empty();
                    (db_path, epoch, ready_done, failed_ids, idle)
                }) {
                    Ok(v) => v,
                    Err(_) => break,
                };

                let (db_path, expected_gen, ready_done, failed_ids, idle) = batch;
                if idle {
                    let _ = this.update(cx, |cache, _| {
                        cache.pump_active = false;
                    });
                    break;
                }

                if !ready_done.is_empty() {
                    let decoded = cx
                        .background_spawn(async move { load_and_record(&db_path, ready_done) })
                        .await;
                    let _ = this.update(cx, |cache, cx| {
                        if cache.generation != expected_gen {
                            return;
                        }
                        let mut changed = false;
                        for entry in decoded {
                            if let Some(key) = cache.in_flight_meta.remove(&entry.done.media_id) {
                                cache.queue.complete(key);
                                match entry.pixels {
                                    Ok((width, height, bgra)) => {
                                        if let Ok(frame) = ImageFrame::from_bgra(
                                            width,
                                            height,
                                            bgra,
                                            Duration::ZERO,
                                        ) {
                                            let byte_cost = (width as usize * height as usize)
                                                .saturating_mul(4);
                                            let img = Arc::new(RenderImage::from_frames([frame]));
                                            let evicted =
                                                cache.lru.insert_ready(key, img, byte_cost);
                                            release_evicted(evicted, cx);
                                            changed = true;
                                        } else {
                                            cache.lru.mark_failed(key);
                                        }
                                    }
                                    Err(_) => {
                                        cache.lru.mark_failed(key);
                                    }
                                }
                            }
                        }
                        for media_id in failed_ids {
                            if let Some(key) = cache.in_flight_meta.remove(&media_id) {
                                cache.queue.complete(key);
                                cache.lru.mark_failed(key);
                            }
                        }
                        if changed {
                            cx.notify();
                        }
                    });
                } else if !failed_ids.is_empty() {
                    let _ = this.update(cx, |cache, _| {
                        for media_id in failed_ids {
                            if let Some(key) = cache.in_flight_meta.remove(&media_id) {
                                cache.queue.complete(key);
                                cache.lru.mark_failed(key);
                            }
                        }
                    });
                }

                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
            }
        })
        .detach();
    }
}

struct DecodedThumb {
    done: ThumbDone,
    pixels: Result<(u32, u32, Vec<u8>), String>,
}

fn load_and_record(db_path: &Path, ready: Vec<ThumbDone>) -> Vec<DecodedThumb> {
    let db = LibraryDb::open(db_path).ok();
    ready
        .into_iter()
        .map(|done| {
            if let Some(ref db) = db {
                let _ = record_thumb(db, &done);
            }
            let pixels = if let Some(ref thumb) = done.inline_thumb {
                Ok((thumb.width, thumb.height, rgba_to_bgra(&thumb.pixels)))
            } else {
                decode_cached_thumb(&done.cache_file)
                    .map(|thumb| (thumb.width, thumb.height, rgba_to_bgra(&thumb.pixels)))
                    .map_err(|err| err.to_string())
            };
            DecodedThumb { done, pixels }
        })
        .collect()
}

fn release_evicted(evicted: Vec<Arc<RenderImage>>, cx: &mut Context<GpuThumbCache>) {
    if evicted.is_empty() {
        return;
    }
    cx.defer(move |cx| {
        for img in evicted {
            cx.drop_image(img, None);
        }
    });
}
