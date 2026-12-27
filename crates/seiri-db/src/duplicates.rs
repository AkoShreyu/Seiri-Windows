//! Exact and near-duplicate queries, deterministic best-pick ranking,
//! perceptual hash persistence, and ignored-pair dismissals.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};

use rusqlite::params;
use seiri_core::MediaKind;

use crate::{DbError, LibraryDb};

/// Media item metadata needed for duplicate clustering and best-pick ranking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateItem {
    pub media_id: i64,
    pub folder_id: Option<i64>,
    pub rel_path: String,
    pub file_name: String,
    pub ext: String,
    pub kind: MediaKind,
    pub byte_size: i64,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub content_hash: Option<String>,
    pub perceptual_hash: Option<i64>,
    pub tag_count: i32,
    pub manual_tag_count: i32,
    pub is_favorite: bool,
    pub rating: Option<String>,
    pub mtime_utc: String,
}

impl DuplicateItem {
    #[must_use]
    pub fn pixel_count(&self) -> u64 {
        let w = u64::from(self.width.unwrap_or(0).max(0) as u32);
        let h = u64::from(self.height.unwrap_or(0).max(0) as u32);
        w.saturating_mul(h)
    }
}

/// Group of non-missing items sharing an identical BLAKE3 `content_hash`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExactDuplicateGroup {
    pub content_hash: String,
    pub best_media_id: i64,
    pub items: Vec<DuplicateItem>,
    pub reclaimable_bytes: u64,
}

/// Group of visually similar images clustered by 64-bit perceptual hash Hamming distance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NearDuplicateGroup {
    pub group_key: String,
    pub best_media_id: i64,
    pub max_distance: u32,
    pub items: Vec<DuplicateItem>,
    pub reclaimable_bytes: u64,
}

/// Candidate image needing a perceptual hash computation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPhashItem {
    pub media_id: i64,
    pub folder_id: Option<i64>,
    pub rel_path: String,
    pub thumb_rel: Option<String>,
}

/// Format tier for tie-breaking when resolution and byte size match:
/// lossless formats (`png`, `webp`, `bmp`, `tiff`) beat lossy (`jpg`, `jpeg`).
fn format_quality_rank(ext: &str) -> u8 {
    match ext
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => 3,
        "webp" | "bmp" | "tiff" | "tif" | "qoi" => 2,
        "gif" => 1,
        _ => 0,
    }
}

/// Deterministic comparator ordering the Best-Pick candidate first (`Ordering::Less`):
/// 1. Highest resolution (`width * height`)
/// 2. Largest file size (preferring lossless PNG/WebP over JPEG on tie)
/// 3. Already tagged (more manual tags, then higher total tag count)
/// 4. Shortest/cleanest path, then `media_id`
#[must_use]
pub fn compare_best_pick(a: &DuplicateItem, b: &DuplicateItem) -> Ordering {
    b.pixel_count()
        .cmp(&a.pixel_count())
        .then_with(|| b.byte_size.cmp(&a.byte_size))
        .then_with(|| format_quality_rank(&b.ext).cmp(&format_quality_rank(&a.ext)))
        .then_with(|| b.manual_tag_count.cmp(&a.manual_tag_count))
        .then_with(|| b.tag_count.cmp(&a.tag_count))
        .then_with(|| a.rel_path.len().cmp(&b.rel_path.len()))
        .then_with(|| a.rel_path.cmp(&b.rel_path))
        .then_with(|| a.media_id.cmp(&b.media_id))
}

/// Sort `items` best-first using [`compare_best_pick`].
pub fn sort_best_pick(items: &mut [DuplicateItem]) {
    items.sort_by(compare_best_pick);
}

/// Hamming distance between two 64-bit perceptual hashes stored as signed SQLite `INTEGER`.
#[must_use]
pub const fn phash_distance(a: i64, b: i64) -> u32 {
    ((a as u64) ^ (b as u64)).count_ones()
}

/// Convert Hamming distance (0..=64) to an intuitive similarity percentage (0..=100).
#[must_use]
pub fn similarity_percent(distance: u32) -> u32 {
    let clamped = distance.min(64);
    (((64 - clamped) as f32 / 64.0) * 100.0).round() as u32
}

pub(crate) const DUPLICATE_ITEM_SELECT: &str =
    "SELECT m.id, m.folder_id, m.rel_path, m.file_name, m.ext, m.kind,
            m.byte_size, m.width, m.height, m.content_hash, m.perceptual_hash,
            m.tag_count,
            (SELECT COUNT(*) FROM media_tags mt WHERE mt.media_id = m.id AND mt.source = 'manual'),
            m.is_favorite, m.rating, m.mtime_utc
     FROM media m";

pub(crate) fn read_duplicate_item(row: &rusqlite::Row<'_>) -> Result<DuplicateItem, DbError> {
    let kind_str: String = row.get(5)?;
    Ok(DuplicateItem {
        media_id: row.get(0)?,
        folder_id: row.get(1)?,
        rel_path: row.get(2)?,
        file_name: row.get(3)?,
        ext: row.get(4)?,
        kind: MediaKind::parse(&kind_str).ok_or_else(|| DbError::UnknownKind(kind_str))?,
        byte_size: row.get(6)?,
        width: row.get(7)?,
        height: row.get(8)?,
        content_hash: row.get(9)?,
        perceptual_hash: row.get(10)?,
        tag_count: row.get(11)?,
        manual_tag_count: row.get(12)?,
        is_favorite: row.get::<_, i64>(13)? != 0,
        rating: row.get(14)?,
        mtime_utc: row.get(15)?,
    })
}

pub(crate) fn canonical_pair(a: i64, b: i64) -> Option<(i64, i64)> {
    if a == b {
        None
    } else if a < b {
        Some((a, b))
    } else {
        Some((b, a))
    }
}

impl LibraryDb {
    /// Group all non-missing items sharing an identical BLAKE3 `content_hash` (`COUNT(*) > 1`).
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn exact_duplicate_groups(&self) -> Result<Vec<ExactDuplicateGroup>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.folder_id, m.rel_path, m.file_name, m.ext, m.kind,
                    m.byte_size, m.width, m.height, m.content_hash, m.perceptual_hash,
                    m.tag_count,
                    (SELECT COUNT(*) FROM media_tags mt WHERE mt.media_id = m.id AND mt.source = 'manual'),
                    m.is_favorite, m.rating, m.mtime_utc
             FROM media m
             WHERE m.is_missing = 0
               AND m.content_hash IN (
                   SELECT content_hash
                   FROM media
                   WHERE is_missing = 0
                     AND content_hash IS NOT NULL
                     AND length(content_hash) > 0
                   GROUP BY content_hash
                   HAVING COUNT(*) > 1
               )
             ORDER BY m.content_hash, m.id",
        )?;
        let mut rows = stmt.query([])?;
        let mut by_hash: BTreeMap<String, Vec<DuplicateItem>> = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let item = read_duplicate_item(row)?;
            if let Some(hash) = item.content_hash.clone().filter(|h| !h.is_empty()) {
                by_hash.entry(hash).or_default().push(item);
            }
        }

        let mut groups = Vec::with_capacity(by_hash.len());
        for (content_hash, mut items) in by_hash {
            if items.len() < 2 {
                continue;
            }
            sort_best_pick(&mut items);
            let best_media_id = items[0].media_id;
            let reclaimable_bytes = items[1..]
                .iter()
                .map(|it| u64::try_from(it.byte_size.max(0)).unwrap_or(0))
                .sum();
            groups.push(ExactDuplicateGroup {
                content_hash,
                best_media_id,
                items,
                reclaimable_bytes,
            });
        }
        groups.sort_by(|a, b| {
            b.reclaimable_bytes
                .cmp(&a.reclaimable_bytes)
                .then_with(|| a.content_hash.cmp(&b.content_hash))
        });
        Ok(groups)
    }

    /// Return `(hashed_images, total_images)` for non-missing image items.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn count_phash_coverage(&self) -> Result<(usize, usize), DbError> {
        let (hashed, total): (i64, i64) = self.conn.query_row(
            "SELECT
                COALESCE(SUM(CASE WHEN perceptual_hash IS NOT NULL THEN 1 ELSE 0 END), 0),
                COUNT(*)
             FROM media
             WHERE is_missing = 0 AND kind = 'image'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok((
            usize::try_from(hashed.max(0)).unwrap_or(0),
            usize::try_from(total.max(0)).unwrap_or(0),
        ))
    }

    /// List up to `limit` non-missing images that still lack a `perceptual_hash`.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn media_needing_phash(&self, limit: usize) -> Result<Vec<PendingPhashItem>, DbError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT id, folder_id, rel_path, thumb_rel
             FROM media
             WHERE is_missing = 0
               AND kind = 'image'
               AND perceptual_hash IS NULL
             ORDER BY id ASC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |row| {
            Ok(PendingPhashItem {
                media_id: row.get(0)?,
                folder_id: row.get(1)?,
                rel_path: row.get(2)?,
                thumb_rel: row.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Persist a batch of computed `(media_id, perceptual_hash)` pairs in one transaction.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the transaction fails.
    pub fn set_perceptual_hashes(&self, updates: &[(i64, i64)]) -> Result<(), DbError> {
        if updates.is_empty() {
            return Ok(());
        }
        self.in_transaction(|db| {
            let mut stmt = db
                .conn
                .prepare_cached("UPDATE media SET perceptual_hash = ?1 WHERE id = ?2")?;
            for &(media_id, hash) in updates {
                stmt.execute(params![hash, media_id])?;
            }
            Ok(())
        })
    }

    /// Record all pairs inside `media_ids` as ignored ("Not duplicates") so they are excluded
    /// from future near-duplicate clustering.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if inserting fails.
    pub fn ignore_duplicate_group(&self, media_ids: &[i64]) -> Result<(), DbError> {
        if media_ids.len() < 2 {
            return Ok(());
        }
        self.in_transaction(|db| {
            let mut stmt = db.conn.prepare_cached(
                "INSERT INTO ignored_duplicate_pairs (media_id_a, media_id_b, ignored_at)
                 VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
                 ON CONFLICT(media_id_a, media_id_b) DO NOTHING",
            )?;
            for i in 0..media_ids.len() {
                for j in (i + 1)..media_ids.len() {
                    if let Some((a, b)) = canonical_pair(media_ids[i], media_ids[j]) {
                        stmt.execute(params![a, b])?;
                    }
                }
            }
            Ok(())
        })
    }

    /// Load all ignored `(media_id_a, media_id_b)` pairs (`media_id_a < media_id_b`).
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn ignored_duplicate_pairs(&self) -> Result<HashSet<(i64, i64)>, DbError> {
        let mut stmt = self
            .conn
            .prepare("SELECT media_id_a, media_id_b FROM ignored_duplicate_pairs")?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?;
        let mut set = HashSet::new();
        for row in rows {
            set.insert(row?);
        }
        Ok(set)
    }

    /// Fetch metadata for all present (`is_missing = 0`) media items for Organize cleanup scans.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn list_present_duplicate_items(&self) -> Result<Vec<DuplicateItem>, DbError> {
        let sql = format!("{DUPLICATE_ITEM_SELECT} WHERE m.is_missing = 0 ORDER BY m.id ASC");
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            items.push(read_duplicate_item(row)?);
        }
        Ok(items)
    }

    /// Cluster non-missing images with `perceptual_hash` within `max_distance` bits (clamped to `0..=12`),
    /// excluding exact duplicates and previously ignored pairs.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if querying SQLite fails.
    pub fn near_duplicate_groups(
        &self,
        max_distance: u32,
    ) -> Result<Vec<NearDuplicateGroup>, DbError> {
        let threshold = max_distance.min(12);
        let ignored = self.ignored_duplicate_pairs()?;
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.folder_id, m.rel_path, m.file_name, m.ext, m.kind,
                    m.byte_size, m.width, m.height, m.content_hash, m.perceptual_hash,
                    m.tag_count,
                    (SELECT COUNT(*) FROM media_tags mt WHERE mt.media_id = m.id AND mt.source = 'manual'),
                    m.is_favorite, m.rating, m.mtime_utc
             FROM media m
             WHERE m.is_missing = 0
               AND m.kind = 'image'
               AND m.perceptual_hash IS NOT NULL
             ORDER BY m.id ASC",
        )?;
        let mut rows = stmt.query([])?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            items.push(read_duplicate_item(row)?);
        }
        Ok(cluster_near_duplicates(items, threshold, &ignored))
    }
}

/// Pure clustering routine using 7×9-bit Multi-Index Hashing (exact pigeonhole bound for `d <= 12`)
/// and Union-Find, separating out pure exact-duplicate groups and ignored pairs.
pub fn cluster_near_duplicates(
    items: Vec<DuplicateItem>,
    max_distance: u32,
    ignored: &HashSet<(i64, i64)>,
) -> Vec<NearDuplicateGroup> {
    let n = items.len();
    if n < 2 {
        return Vec::new();
    }
    let threshold = max_distance.min(12);

    // 7 chunks of 9 bits cover bits 0..63. For Hamming distance <= 12, floor(12 / 7) == 1,
    // so at least one 9-bit chunk has <= 1 bit difference; for <= 6, at least one is exact (0 diff).
    const CHUNKS: usize = 7;
    const BUCKETS: usize = 512;
    let mut tables: Vec<Vec<Vec<usize>>> = vec![vec![Vec::new(); BUCKETS]; CHUNKS];
    let hashes: Vec<u64> = items
        .iter()
        .map(|it| it.perceptual_hash.unwrap_or(0) as u64)
        .collect();

    for (idx, &h) in hashes.iter().enumerate() {
        for (c, table) in tables.iter_mut().enumerate() {
            let chunk = ((h >> (c * 9)) & 0x1FF) as usize;
            table[chunk].push(idx);
        }
    }

    let mut dsu = DisjointSet::new(n);
    let mut max_dist_by_root: Vec<u32> = vec![0; n];
    let mut seen_stamp: Vec<u32> = vec![0; n];
    let mut stamp: u32 = 0;

    let allow_one_flip = threshold >= 7;

    for i in 0..n {
        stamp = stamp.wrapping_add(1);
        if stamp == 0 {
            seen_stamp.fill(0);
            stamp = 1;
        }
        let h_i = hashes[i];
        let id_i = items[i].media_id;
        let ch_i = items[i].content_hash.as_deref().filter(|s| !s.is_empty());

        for (c, table) in tables.iter().enumerate() {
            let base = ((h_i >> (c * 9)) & 0x1FF) as usize;
            let flips = if allow_one_flip { 10usize } else { 1usize };
            for f in 0..flips {
                let key = if f == 0 { base } else { base ^ (1 << (f - 1)) };
                for &j in &table[key] {
                    if j <= i || seen_stamp[j] == stamp {
                        continue;
                    }
                    seen_stamp[j] = stamp;

                    let dist = (h_i ^ hashes[j]).count_ones();
                    if dist > threshold {
                        continue;
                    }
                    let ch_j = items[j].content_hash.as_deref().filter(|s| !s.is_empty());
                    if ch_i.is_some() && ch_i == ch_j {
                        continue;
                    }
                    if let Some(pair) = canonical_pair(id_i, items[j].media_id)
                        && ignored.contains(&pair)
                    {
                        continue;
                    }
                    let root = dsu.union(i, j, &mut max_dist_by_root);
                    max_dist_by_root[root] = max_dist_by_root[root].max(dist);
                }
            }
        }
    }

    let mut clusters: BTreeMap<usize, Vec<DuplicateItem>> = BTreeMap::new();
    for (idx, item) in items.into_iter().enumerate() {
        let root = dsu.find(idx);
        clusters.entry(root).or_default().push(item);
    }

    let mut groups = Vec::new();
    for (root, mut members) in clusters {
        if members.len() < 2 {
            continue;
        }
        // Skip if all members share the exact same content_hash (already an exact duplicate group).
        let first_hash = members[0].content_hash.as_deref().filter(|s| !s.is_empty());
        if let Some(fh) = first_hash
            && members
                .iter()
                .all(|m| m.content_hash.as_deref() == Some(fh))
        {
            continue;
        }

        sort_best_pick(&mut members);
        let best_media_id = members[0].media_id;
        let reclaimable_bytes = members[1..]
            .iter()
            .map(|it| u64::try_from(it.byte_size.max(0)).unwrap_or(0))
            .sum();
        let mut sorted_ids: Vec<i64> = members.iter().map(|m| m.media_id).collect();
        sorted_ids.sort_unstable();
        let group_key = sorted_ids
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join("-");
        groups.push(NearDuplicateGroup {
            group_key,
            best_media_id,
            max_distance: max_dist_by_root[root],
            items: members,
            reclaimable_bytes,
        });
    }

    groups.sort_by(|a, b| {
        a.max_distance
            .cmp(&b.max_distance)
            .then_with(|| b.reclaimable_bytes.cmp(&a.reclaimable_bytes))
            .then_with(|| a.group_key.cmp(&b.group_key))
    });
    groups
}

struct DisjointSet {
    parent: Vec<usize>,
    rank: Vec<u8>,
}

impl DisjointSet {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
            rank: vec![0; n],
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            let p = self.parent[x];
            self.parent[x] = self.parent[p];
            x = p;
        }
        x
    }

    fn union(&mut self, a: usize, b: usize, max_dist: &mut [u32]) -> usize {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra == rb {
            return ra;
        }
        let (winner, loser) = if self.rank[ra] < self.rank[rb] {
            (rb, ra)
        } else {
            if self.rank[ra] == self.rank[rb] {
                self.rank[ra] += 1;
            }
            (ra, rb)
        };
        self.parent[loser] = winner;
        max_dist[winner] = max_dist[winner].max(max_dist[loser]);
        winner
    }
}
