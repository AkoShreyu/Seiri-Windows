//! CLIP visual embedding coverage and fast exact cosine clustering for `Organize -> Similar`.

use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::OptionalExtension;

use crate::crud::bytes_to_f32s;
use crate::duplicates::{
    DUPLICATE_ITEM_SELECT, DuplicateItem, canonical_pair, read_duplicate_item, sort_best_pick,
};
use crate::{DbError, LibraryDb};

/// Embedding index coverage for a visual similarity model (e.g. `clip-vit-b32-openai`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddingCoverage {
    pub model_id: String,
    pub indexed: usize,
    pub total_images: usize,
}

/// Group of visually similar images clustered by CLIP cosine similarity.
#[derive(Debug, Clone, PartialEq)]
pub struct SimilarImageGroup {
    pub group_key: String,
    pub model_id: String,
    pub best_media_id: i64,
    pub max_similarity: f32,
    pub min_similarity: f32,
    pub items: Vec<DuplicateItem>,
    /// Cosine similarity of each item in `items` against `best_media_id` (`1.0` for best itself).
    pub similarity_vs_best: Vec<f32>,
    pub reclaimable_bytes: u64,
}

/// One normalized embedding vector attached to a `DuplicateItem`.
pub struct EmbeddingEntry {
    pub item: DuplicateItem,
    pub vector: Vec<f32>,
}

impl LibraryDb {
    /// Count `(indexed, total_images)` for non-missing images against `model_id`.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn count_embedding_coverage(&self, model_id: &str) -> Result<EmbeddingCoverage, DbError> {
        let total: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM media WHERE is_missing = 0 AND kind = 'image'",
            [],
            |row| row.get(0),
        )?;
        let indexed: i64 = self.conn.query_row(
            "SELECT COUNT(DISTINCT m.id)
             FROM embeddings e
             JOIN media m ON m.id = e.media_id
             WHERE m.is_missing = 0
               AND m.kind = 'image'
               AND e.model_id = ?1",
            [model_id],
            |row| row.get(0),
        )?;
        Ok(EmbeddingCoverage {
            model_id: model_id.to_string(),
            indexed: usize::try_from(indexed.max(0)).unwrap_or(0),
            total_images: usize::try_from(total.max(0)).unwrap_or(0),
        })
    }

    /// Resolve which embedding `model_id` to cluster when no explicit override is supplied.
    /// Prefers `preferred_model_id` when rows exist, otherwise the model with the most image embeddings.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn active_embedding_model_id(
        &self,
        preferred_model_id: &str,
    ) -> Result<Option<String>, DbError> {
        let has_preferred: i64 = self.conn.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM embeddings e
                JOIN media m ON m.id = e.media_id
                WHERE m.is_missing = 0 AND m.kind = 'image' AND e.model_id = ?1
            )",
            [preferred_model_id],
            |row| row.get(0),
        )?;
        if has_preferred != 0 {
            return Ok(Some(preferred_model_id.to_string()));
        }
        let fallback: Option<String> = self
            .conn
            .query_row(
                "SELECT e.model_id
                 FROM embeddings e
                 JOIN media m ON m.id = e.media_id
                 WHERE m.is_missing = 0 AND m.kind = 'image'
                 GROUP BY e.model_id
                 ORDER BY COUNT(*) DESC, e.model_id ASC
                 LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(fallback)
    }

    /// Cluster non-missing images with stored CLIP embeddings whose pairwise cosine similarity
    /// is at least `min_similarity` (clamped to `0.50..=0.995`), excluding exact duplicates and
    /// previously ignored pairs.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if querying SQLite fails.
    pub fn similar_image_groups(
        &self,
        model_id: &str,
        min_similarity: f32,
    ) -> Result<Vec<SimilarImageGroup>, DbError> {
        let ignored = self.ignored_duplicate_pairs()?;
        let sql = format!(
            "{DUPLICATE_ITEM_SELECT}
             JOIN embeddings e ON e.media_id = m.id
             WHERE m.is_missing = 0
               AND m.kind = 'image'
               AND e.model_id = ?1
             ORDER BY m.id ASC"
        );
        // Fetch item columns (0..16) + embedding blob (16).
        let sql_with_vec = sql.replace(
            "m.mtime_utc\n     FROM media m",
            "m.mtime_utc, e.vector\n     FROM media m",
        );
        let mut stmt = self.conn.prepare(&sql_with_vec)?;
        let mut rows = stmt.query([model_id])?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next()? {
            let item = read_duplicate_item(row)?;
            let bytes: Vec<u8> = row.get(16)?;
            let vector = bytes_to_f32s(&bytes);
            if !vector.is_empty() {
                entries.push(EmbeddingEntry { item, vector });
            }
        }
        Ok(cluster_similar_embeddings(
            model_id,
            entries,
            min_similarity,
            &ignored,
        ))
    }
}

/// Exact cosine clustering over L2-normalized vectors using a variance-selected 32-dim
/// Cauchy-Schwarz upper-bound prefilter and parallel candidate evaluation.
#[must_use]
pub fn cluster_similar_embeddings(
    model_id: &str,
    entries: Vec<EmbeddingEntry>,
    min_similarity: f32,
    ignored: &HashSet<(i64, i64)>,
) -> Vec<SimilarImageGroup> {
    let threshold = min_similarity.clamp(0.50, 0.995);
    if entries.len() < 2 {
        return Vec::new();
    }
    let dim = entries[0].vector.len();
    if dim == 0 {
        return Vec::new();
    }

    let mut items = Vec::with_capacity(entries.len());
    let mut unit_vecs = Vec::with_capacity(entries.len());
    for entry in entries {
        if entry.vector.len() != dim {
            continue;
        }
        if let Some(unit) = normalize_unit(&entry.vector) {
            items.push(entry.item);
            unit_vecs.push(unit);
        }
    }

    let n = items.len();
    if n < 2 {
        return Vec::new();
    }

    let prefix_k = dim.min(32);
    let order = select_high_variance_dims(&unit_vecs, dim);
    let rest_len = dim - prefix_k;

    let mut prefixes = vec![0.0_f32; n * prefix_k];
    let mut rests = vec![0.0_f32; n * rest_len];
    let mut rem_norms = vec![0.0_f32; n];

    for (idx, u) in unit_vecs.iter().enumerate() {
        let mut prefix_sq = 0.0_f32;
        let p_dst = &mut prefixes[idx * prefix_k..(idx + 1) * prefix_k];
        for (p, &src_dim) in order[..prefix_k].iter().enumerate() {
            let val = u[src_dim];
            p_dst[p] = val;
            prefix_sq += val * val;
        }
        let r_dst = &mut rests[idx * rest_len..(idx + 1) * rest_len];
        for (r, &src_dim) in order[prefix_k..].iter().enumerate() {
            r_dst[r] = u[src_dim];
        }
        rem_norms[idx] = (1.0_f32 - prefix_sq).max(0.0_f32).sqrt();
    }

    let worker_count = if n >= 256 {
        std::thread::available_parallelism()
            .map_or(4, std::num::NonZeroUsize::get)
            .clamp(2, 8)
    } else {
        1
    };

    let bound_slack = threshold - 1e-5;
    let next_i = std::sync::atomic::AtomicUsize::new(0);

    let edges: Vec<(usize, usize, f32)> = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let next_ref = &next_i;
            let items_ref = &items;
            let prefixes_ref = &prefixes;
            let rests_ref = &rests;
            let rem_ref = &rem_norms;
            handles.push(scope.spawn(move || {
                let mut local_edges = Vec::new();
                loop {
                    let i = next_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i + 1 >= n {
                        break;
                    }
                    let id_i = items_ref[i].media_id;
                    let ch_i = items_ref[i]
                        .content_hash
                        .as_deref()
                        .filter(|s| !s.is_empty());
                    let p_i = &prefixes_ref[i * prefix_k..(i + 1) * prefix_k];
                    let r_i = &rests_ref[i * rest_len..(i + 1) * rest_len];
                    let rem_i = rem_ref[i];

                    for j in (i + 1)..n {
                        let p_j = &prefixes_ref[j * prefix_k..(j + 1) * prefix_k];
                        let p_dot = dot_slice(p_i, p_j);
                        if p_dot + rem_i * rem_ref[j] < bound_slack {
                            continue;
                        }
                        let ch_j = items_ref[j]
                            .content_hash
                            .as_deref()
                            .filter(|s| !s.is_empty());
                        if ch_i.is_some() && ch_i == ch_j {
                            continue;
                        }
                        if let Some(pair) = canonical_pair(id_i, items_ref[j].media_id)
                            && ignored.contains(&pair)
                        {
                            continue;
                        }
                        let r_j = &rests_ref[j * rest_len..(j + 1) * rest_len];
                        let sim = (p_dot + dot_slice(r_i, r_j)).clamp(-1.0, 1.0);
                        if sim >= threshold {
                            local_edges.push((i, j, sim));
                        }
                    }
                }
                local_edges
            }));
        }
        let mut all = Vec::new();
        for h in handles {
            if let Ok(part) = h.join() {
                all.extend(part);
            }
        }
        all
    });

    if edges.is_empty() {
        return Vec::new();
    }

    let mut edges = edges;
    edges.sort_by(|a, b| {
        b.2.partial_cmp(&a.2)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.cmp(&b.1))
    });

    // Cap cluster growth at 24 members so loose thresholds don't merge broad topics into one mega-card.
    const MAX_CLUSTER_SIZE: usize = 24;
    let mut dsu = SimDsu::new(n);
    for (a, b, sim) in edges {
        dsu.union(a, b, sim, MAX_CLUSTER_SIZE);
    }

    let mut clusters: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for idx in 0..n {
        let root = dsu.find(idx);
        clusters.entry(root).or_default().push(idx);
    }

    let vec_by_id: HashMap<i64, Vec<f32>> =
        items.iter().map(|it| it.media_id).zip(unit_vecs).collect();

    let mut groups = Vec::new();
    for (root, member_indices) in clusters {
        if member_indices.len() < 2 {
            continue;
        }
        let mut members: Vec<DuplicateItem> = member_indices
            .into_iter()
            .map(|i| items[i].clone())
            .collect();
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
        let best_vec = vec_by_id.get(&best_media_id);
        let similarity_vs_best: Vec<f32> = members
            .iter()
            .map(|m| {
                if m.media_id == best_media_id {
                    1.0
                } else if let (Some(bv), Some(mv)) = (best_vec, vec_by_id.get(&m.media_id)) {
                    dot_slice(bv, mv).clamp(0.0, 1.0)
                } else {
                    dsu.min_sim[root]
                }
            })
            .collect();

        let reclaimable_bytes = members[1..]
            .iter()
            .map(|it| u64::try_from(it.byte_size.max(0)).unwrap_or(0))
            .sum();
        let mut sorted_ids: Vec<i64> = members.iter().map(|m| m.media_id).collect();
        sorted_ids.sort_unstable();
        let group_key = format!(
            "sim-{}",
            sorted_ids
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join("-")
        );
        groups.push(SimilarImageGroup {
            group_key,
            model_id: model_id.to_string(),
            best_media_id,
            max_similarity: dsu.max_sim[root],
            min_similarity: dsu.min_sim[root],
            items: members,
            similarity_vs_best,
            reclaimable_bytes,
        });
    }

    groups.sort_by(|a, b| {
        b.max_similarity
            .partial_cmp(&a.max_similarity)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.reclaimable_bytes.cmp(&a.reclaimable_bytes))
            .then_with(|| a.group_key.cmp(&b.group_key))
    });
    groups
}

fn normalize_unit(v: &[f32]) -> Option<Vec<f32>> {
    let norm_sq: f32 = v.iter().map(|x| x * x).sum();
    if !norm_sq.is_finite() || norm_sq <= 1e-12 {
        return None;
    }
    let inv = 1.0 / norm_sq.sqrt();
    Some(v.iter().map(|x| x * inv).collect())
}

fn select_high_variance_dims(vecs: &[Vec<f32>], dim: usize) -> Vec<usize> {
    let sample_step = (vecs.len() / 512).max(1);
    let mut count = 0usize;
    let mut mean = vec![0.0_f64; dim];
    let mut sq = vec![0.0_f64; dim];
    for v in vecs.iter().step_by(sample_step) {
        count += 1;
        for (d, &x) in v.iter().enumerate() {
            let xf = f64::from(x);
            mean[d] += xf;
            sq[d] += xf * xf;
        }
    }
    let mut dims: Vec<(usize, f64)> = (0..dim)
        .map(|d| {
            let c = count.max(1) as f64;
            let m = mean[d] / c;
            let var = (sq[d] / c) - m * m;
            (d, var)
        })
        .collect();
    dims.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    dims.into_iter().map(|(d, _)| d).collect()
}

#[inline]
fn dot_slice(a: &[f32], b: &[f32]) -> f32 {
    let mut s0 = 0.0_f32;
    let mut s1 = 0.0_f32;
    let mut s2 = 0.0_f32;
    let mut s3 = 0.0_f32;
    let mut i = 0;
    let len = a.len().min(b.len());
    while i + 4 <= len {
        s0 += a[i] * b[i];
        s1 += a[i + 1] * b[i + 1];
        s2 += a[i + 2] * b[i + 2];
        s3 += a[i + 3] * b[i + 3];
        i += 4;
    }
    let mut sum = (s0 + s1) + (s2 + s3);
    while i < len {
        sum += a[i] * b[i];
        i += 1;
    }
    sum
}

struct SimDsu {
    parent: Vec<usize>,
    size: Vec<usize>,
    max_sim: Vec<f32>,
    min_sim: Vec<f32>,
}

impl SimDsu {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
            size: vec![1; n],
            max_sim: vec![0.0; n],
            min_sim: vec![1.0; n],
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

    fn union(&mut self, a: usize, b: usize, sim: f32, max_size: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra == rb {
            self.max_sim[ra] = self.max_sim[ra].max(sim);
            self.min_sim[ra] = self.min_sim[ra].min(sim);
            return;
        }
        if self.size[ra] + self.size[rb] > max_size {
            return;
        }
        let (winner, loser) = if self.size[ra] < self.size[rb] {
            (rb, ra)
        } else {
            (ra, rb)
        };
        self.parent[loser] = winner;
        self.size[winner] += self.size[loser];
        self.max_sim[winner] = self.max_sim[winner].max(self.max_sim[loser]).max(sim);
        self.min_sim[winner] = self.min_sim[winner].min(self.min_sim[loser]).min(sim);
    }
}
