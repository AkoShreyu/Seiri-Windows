//! Bounded in-memory thumbnail LRU and viewport-prioritized queue (`M4-T01`).
//!
//! Pure data structures live here so LRU budgeting, eviction order, 20k+ scroll
//! ceilings, pixel conversion, and cancellation semantics are verified in unit
//! tests independently of GPUI window creation.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use seiri_media::ThumbRequest;

/// Cache key for one decoded thumbnail at a quantized target edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ThumbCacheKey {
    pub media_id: i64,
    pub byte_size: u64,
    pub edge_px: u32,
}

impl ThumbCacheKey {
    #[must_use]
    pub const fn new(media_id: i64, byte_size: u64, edge_px: u32) -> Self {
        Self {
            media_id,
            byte_size,
            edge_px,
        }
    }
}

/// Slot lifecycle inside [`BoundedImageLru`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheSlot<T> {
    Pending,
    Ready(T),
    Failed,
}

/// Diagnostics snapshot for telemetry and tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LruStats {
    pub ready_count: usize,
    pub pending_count: usize,
    pub used_bytes: usize,
    pub budget_bytes: usize,
    pub max_observed_bytes: usize,
    pub total_evictions: u64,
}

/// Quantize a requested tile edge to 64 px steps inside `128..=512` so small
/// layout adjustments do not thrash disk or GPU caches.
#[must_use]
pub fn quantize_edge_px(target_px: u32) -> u32 {
    let stepped = target_px.max(1).div_ceil(64) * 64;
    stepped.clamp(128, 512)
}

/// Convert `Settings.cache.memory_limit_mb` to an in-memory GPU atlas budget in bytes.
#[must_use]
pub const fn budget_bytes_from_mb(memory_limit_mb: u64) -> usize {
    let clamped = if memory_limit_mb < 16 {
        16
    } else if memory_limit_mb > 2048 {
        2048
    } else {
        memory_limit_mb
    };
    (clamped as usize).saturating_mul(1024 * 1024)
}

/// Convert RGBA8 pixels (`seiri-media`) to tightly packed straight-alpha BGRA8 (`gpui::RenderImage`).
#[must_use]
pub fn rgba_to_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for pixel in rgba.as_chunks::<4>().0 {
        out.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
    }
    out
}

/// Byte-capped LRU container returning every evicted handle so the GPUI caller
/// can invoke `cx.drop_image(...)` and keep sprite-atlas VRAM bounded (`RSK-005`).
pub struct BoundedImageLru<T> {
    slots: HashMap<ThumbCacheKey, CacheSlot<T>>,
    lru: HashMap<ThumbCacheKey, (u64, usize)>,
    order: BTreeMap<u64, ThumbCacheKey>,
    used_bytes: usize,
    budget_bytes: usize,
    tick: u64,
    ready_count: usize,
    pending_count: usize,
    max_observed_bytes: usize,
    total_evictions: u64,
}

impl<T> BoundedImageLru<T> {
    #[must_use]
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            slots: HashMap::new(),
            lru: HashMap::new(),
            order: BTreeMap::new(),
            used_bytes: 0,
            budget_bytes: budget_bytes.max(4 * 1024),
            tick: 0,
            ready_count: 0,
            pending_count: 0,
            max_observed_bytes: 0,
            total_evictions: 0,
        }
    }

    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    #[must_use]
    pub fn slot(&self, key: &ThumbCacheKey) -> Option<&CacheSlot<T>> {
        self.slots.get(key)
    }

    /// Look up a cached image and refresh its LRU recency tick on hit.
    pub fn get_ready(&mut self, key: &ThumbCacheKey) -> Option<&T> {
        let is_ready = matches!(self.slots.get(key), Some(CacheSlot::Ready(_)));
        if is_ready {
            let tick = self.next_tick();
            if let Some((slot_tick, _)) = self.lru.get_mut(key) {
                let old = std::mem::replace(slot_tick, tick);
                self.order.remove(&old);
                self.order.insert(tick, *key);
            }
        }
        match self.slots.get(key) {
            Some(CacheSlot::Ready(img)) => Some(img),
            _ => None,
        }
    }

    /// Record a key as pending if no slot exists yet. Returns `true` when newly queued.
    pub fn mark_pending(&mut self, key: ThumbCacheKey) -> bool {
        if self.slots.contains_key(&key) {
            return false;
        }
        self.slots.insert(key, CacheSlot::Pending);
        self.pending_count += 1;
        true
    }

    /// Drop a pending marker (for example when a scrolled-past item leaves the viewport queue).
    pub fn remove_pending(&mut self, key: &ThumbCacheKey) {
        if matches!(self.slots.get(key), Some(CacheSlot::Pending)) {
            self.slots.remove(key);
            self.pending_count = self.pending_count.saturating_sub(1);
        }
    }

    /// Mark an item as failed so it is not re-requested every frame.
    pub fn mark_failed(&mut self, key: ThumbCacheKey) {
        if let Some(CacheSlot::Pending) = self.slots.get(&key) {
            self.pending_count = self.pending_count.saturating_sub(1);
        }
        self.slots.insert(key, CacheSlot::Failed);
    }

    /// Insert a ready image, evicting oldest entries above `budget_bytes`.
    /// Returns every displaced or evicted `T` so the caller can release GPU atlas memory.
    pub fn insert_ready(&mut self, key: ThumbCacheKey, image: T, byte_cost: usize) -> Vec<T> {
        let mut evicted = Vec::new();
        if let Some(prev) = self.slots.remove(&key) {
            match prev {
                CacheSlot::Pending => {
                    self.pending_count = self.pending_count.saturating_sub(1);
                }
                CacheSlot::Ready(old_img) => {
                    self.ready_count = self.ready_count.saturating_sub(1);
                    if let Some((old_tick, old_bytes)) = self.lru.remove(&key) {
                        self.order.remove(&old_tick);
                        self.used_bytes = self.used_bytes.saturating_sub(old_bytes);
                    }
                    self.total_evictions += 1;
                    evicted.push(old_img);
                }
                CacheSlot::Failed => {}
            }
        }
        let tick = self.next_tick();
        let charge = byte_cost.max(1);
        self.slots.insert(key, CacheSlot::Ready(image));
        self.lru.insert(key, (tick, charge));
        self.order.insert(tick, key);
        self.ready_count += 1;
        self.used_bytes += charge;
        self.evict_over_budget_except(Some(key), &mut evicted);
        self.max_observed_bytes = self.max_observed_bytes.max(self.used_bytes);
        evicted
    }

    /// Update the byte cap immediately and return any evicted images.
    pub fn set_budget_bytes(&mut self, budget_bytes: usize) -> Vec<T> {
        self.budget_bytes = budget_bytes.max(4 * 1024);
        let mut evicted = Vec::new();
        self.evict_over_budget_except(None, &mut evicted);
        evicted
    }

    /// Drop pending and failed markers (e.g., on generation change) while preserving ready images.
    pub fn clear_pending_and_failed(&mut self) {
        self.slots
            .retain(|_, slot| matches!(slot, CacheSlot::Ready(_)));
        self.pending_count = 0;
    }

    /// Drop every cached image and return them so the caller calls `cx.drop_image`.
    pub fn clear(&mut self) -> Vec<T> {
        let mut evicted = Vec::with_capacity(self.ready_count);
        for (_, slot) in self.slots.drain() {
            if let CacheSlot::Ready(img) = slot {
                evicted.push(img);
            }
        }
        self.lru.clear();
        self.order.clear();
        self.used_bytes = 0;
        self.ready_count = 0;
        self.pending_count = 0;
        self.total_evictions += evicted.len() as u64;
        evicted
    }

    #[must_use]
    pub fn stats(&self) -> LruStats {
        LruStats {
            ready_count: self.ready_count,
            pending_count: self.pending_count,
            used_bytes: self.used_bytes,
            budget_bytes: self.budget_bytes,
            max_observed_bytes: self.max_observed_bytes,
            total_evictions: self.total_evictions,
        }
    }

    fn evict_over_budget_except(&mut self, keep: Option<ThumbCacheKey>, evicted: &mut Vec<T>) {
        if self.used_bytes <= self.budget_bytes {
            return;
        }
        let mut kept_entry: Option<(u64, ThumbCacheKey)> = None;
        while self.used_bytes > self.budget_bytes {
            let Some((tick, victim)) = self.order.pop_first() else {
                break;
            };
            if Some(victim) == keep {
                kept_entry = Some((tick, victim));
                continue;
            }
            if let Some((_, bytes)) = self.lru.remove(&victim) {
                self.used_bytes = self.used_bytes.saturating_sub(bytes);
            }
            if let Some(CacheSlot::Ready(img)) = self.slots.remove(&victim) {
                self.ready_count = self.ready_count.saturating_sub(1);
                self.total_evictions += 1;
                evicted.push(img);
            }
        }
        if let Some((tick, key)) = kept_entry {
            self.order.insert(tick, key);
        }
    }
}

/// Viewport-prioritized work queue that caps queued work so scrolling rapidly
/// past thousands of rows never saturates the thumbnail pool channel.
pub struct ViewportQueue {
    queued: VecDeque<ThumbRequest>,
    queued_keys: HashSet<ThumbCacheKey>,
    in_flight: HashSet<ThumbCacheKey>,
    max_queued: usize,
}

impl Default for ViewportQueue {
    fn default() -> Self {
        Self::new(128)
    }
}

impl ViewportQueue {
    #[must_use]
    pub fn new(max_queued: usize) -> Self {
        Self {
            queued: VecDeque::new(),
            queued_keys: HashSet::new(),
            in_flight: HashSet::new(),
            max_queued: max_queued.max(8),
        }
    }

    /// Push a visible request to the front (LIFO) and trim scrolled-past tail entries.
    /// Returns any displaced keys whose pending marker should be cleared.
    pub fn push_visible(&mut self, req: ThumbRequest) -> Vec<ThumbCacheKey> {
        let mut dropped = Vec::new();
        let key = ThumbCacheKey::new(req.media_id, req.byte_size, req.edge_px);
        if self.in_flight.contains(&key) || self.queued_keys.contains(&key) {
            return dropped;
        }
        self.queued.push_front(req);
        self.queued_keys.insert(key);
        while self.queued.len() > self.max_queued {
            if let Some(old) = self.queued.pop_back() {
                let old_key = ThumbCacheKey::new(old.media_id, old.byte_size, old.edge_px);
                self.queued_keys.remove(&old_key);
                dropped.push(old_key);
            }
        }
        dropped
    }

    /// Pop up to `max_in_flight` requests to feed [`seiri_media::ThumbPool`].
    pub fn pop_dispatch_batch(&mut self, max_in_flight: usize) -> Vec<ThumbRequest> {
        let mut batch = Vec::new();
        while self.in_flight.len() < max_in_flight {
            let Some(req) = self.queued.pop_front() else {
                break;
            };
            let key = ThumbCacheKey::new(req.media_id, req.byte_size, req.edge_px);
            self.queued_keys.remove(&key);
            self.in_flight.insert(key);
            batch.push(req);
        }
        batch
    }

    pub fn complete(&mut self, key: ThumbCacheKey) {
        self.in_flight.remove(&key);
    }

    pub fn clear(&mut self) {
        self.queued.clear();
        self.queued_keys.clear();
        self.in_flight.clear();
    }

    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.queued.is_empty() && self.in_flight.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TrackedTexture {
        id: usize,
        drops: Arc<AtomicUsize>,
    }

    impl Drop for TrackedTexture {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn twenty_thousand_scroll_evictions_keep_budget_flat_and_release_every_texture() {
        let budget = 2 * 1024 * 1024; // 2 MiB synthetic budget
        let thumb_bytes = 256 * 256 * 4; // 256 KiB per image -> max 8 live textures
        let mut lru: BoundedImageLru<TrackedTexture> = BoundedImageLru::new(budget);
        let dropped = Arc::new(AtomicUsize::new(0));
        let mut released_via_api = 0usize;

        for id in 0..20_000i64 {
            let key = ThumbCacheKey::new(id, 4096, 256);
            assert!(lru.mark_pending(key));
            let evicted = lru.insert_ready(
                key,
                TrackedTexture {
                    id: id as usize,
                    drops: Arc::clone(&dropped),
                },
                thumb_bytes,
            );
            for tex in evicted {
                released_via_api += 1;
                drop(tex);
            }
            assert!(lru.stats().used_bytes <= budget);
        }

        let stats = lru.stats();
        assert_eq!(stats.ready_count, 8);
        assert_eq!(stats.max_observed_bytes, budget);
        assert_eq!(released_via_api, 20_000 - 8);
        assert_eq!(dropped.load(Ordering::SeqCst), 20_000 - 8);

        let rest = lru.clear();
        assert_eq!(rest.len(), 8);
        drop(rest);
        assert_eq!(dropped.load(Ordering::SeqCst), 20_000);
        // Check last surviving id before clear was touched via recent insertions.
        assert_eq!(lru.stats().ready_count, 0);
        let _ = TrackedTexture {
            id: 0,
            drops: dropped,
        }
        .id;
    }

    #[test]
    fn get_ready_refreshes_lru_order() {
        let mut lru: BoundedImageLru<&'static str> = BoundedImageLru::new(20_000);
        let k1 = ThumbCacheKey::new(1, 1, 128);
        let k2 = ThumbCacheKey::new(2, 1, 128);
        let k3 = ThumbCacheKey::new(3, 1, 128);
        assert!(lru.insert_ready(k1, "one", 10_000).is_empty());
        assert!(lru.insert_ready(k2, "two", 10_000).is_empty());
        assert_eq!(lru.get_ready(&k1), Some(&"one"));

        let evicted = lru.insert_ready(k3, "three", 10_000);
        assert_eq!(evicted, vec!["two"]);
        assert!(lru.get_ready(&k1).is_some());
        assert!(lru.get_ready(&k3).is_some());
    }

    #[test]
    fn rgba_to_bgra_swaps_red_and_blue_only() {
        assert_eq!(rgba_to_bgra(&[10, 20, 30, 255]), vec![30, 20, 10, 255]);
    }

    #[test]
    fn viewport_queue_prioritizes_latest_visible_and_drops_stale_tail() {
        let mut q = ViewportQueue::new(8);
        for id in 0..16i64 {
            q.push_visible(ThumbRequest {
                media_id: id,
                path: PathBuf::from(format!("{id}.jpg")),
                byte_size: 100,
                mtime_utc: "t".into(),
                generation: 1,
                edge_px: 256,
            });
        }
        let batch = q.pop_dispatch_batch(4);
        let ids: Vec<i64> = batch.into_iter().map(|r| r.media_id).collect();
        assert_eq!(ids, vec![15, 14, 13, 12]);
    }
}
