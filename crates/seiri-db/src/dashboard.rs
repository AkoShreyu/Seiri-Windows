//! Tagging Dashboard SQLite queries: per-folder coverage, failure tracking,
//! older-model detection, top tags by category, and unified item status list.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, params_from_iter, types::Value};
use seiri_core::{MediaKind, TagCategory};

use crate::{DbError, LibraryDb, TagHit};

/// Per-folder tagging progress row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderCoverage {
    pub folder_id: i64,
    pub root_path: String,
    pub label: Option<String>,
    pub total: usize,
    pub tagged: usize,
    pub untagged: usize,
    pub ignored: usize,
}

/// Library-wide rating breakdown across non-missing media.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RatingDistribution {
    pub general: usize,
    pub sensitive: usize,
    pub questionable: usize,
    pub explicit: usize,
    pub unrated: usize,
}

impl RatingDistribution {
    #[must_use]
    pub const fn total(&self) -> usize {
        self.general + self.sensitive + self.questionable + self.explicit + self.unrated
    }
}

/// Persisted tagging failure record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagFailureRecord {
    pub media_id: i64,
    pub folder_id: Option<i64>,
    pub file_name: String,
    pub rel_path: String,
    pub reason: String,
    pub failed_at: String,
}

/// Media item whose existing AI tags were produced by a model not in `enabled_model_ids`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OlderModelItem {
    pub media_id: i64,
    pub file_name: String,
    pub rel_path: String,
    pub model_ids: Vec<String>,
}

/// Filter options for the unified Tagging Dashboard item list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TaggingListFilter {
    #[default]
    All,
    Queued,
    Tagged,
    Failed,
    Ignored,
    Untagged,
    NeedsAttention,
    OlderModel,
}

impl TaggingListFilter {
    pub const ALL: &[Self] = &[
        Self::All,
        Self::Untagged,
        Self::NeedsAttention,
        Self::OlderModel,
    ];

    pub const SEGMENTED: &[Self] = &[
        Self::All,
        Self::Queued,
        Self::Tagged,
        Self::Failed,
        Self::Ignored,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Queued | Self::Untagged => "Queued",
            Self::Tagged => "Tagged",
            Self::Failed | Self::NeedsAttention => "Failed",
            Self::Ignored => "Ignored",
            Self::OlderModel => "Older model",
        }
    }
}

/// Row classification in the unified Tagging Dashboard list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaggingItemStatus {
    Tagged,
    Untagged,
    Failed,
    Ignored,
    OlderModel,
}

/// One item in the unified Tagging Dashboard list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggingDashboardItem {
    pub media_id: i64,
    pub folder_id: Option<i64>,
    pub folder_name: Option<String>,
    pub file_name: String,
    pub rel_path: String,
    pub ext: String,
    pub kind: MediaKind,
    pub byte_size: i64,
    pub tag_count: i32,
    pub model_id: Option<String>,
    pub tag_ignored: bool,
    pub status: TaggingItemStatus,
    pub detail: Option<String>,
}

impl LibraryDb {
    /// Return per-root total, tagged, and untagged counts for all configured folders.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn folder_coverage(&self) -> Result<Vec<FolderCoverage>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT f.id, f.root_path, f.label,
                    COUNT(m.id) AS total_count,
                    COALESCE(SUM(CASE WHEN m.tag_count > 0 THEN 1 ELSE 0 END), 0) AS tagged_count,
                    COALESCE(SUM(CASE WHEN m.tag_count = 0 AND m.tag_ignored != 0 THEN 1 ELSE 0 END), 0) AS ignored_count
             FROM folders f
             LEFT JOIN media m ON m.folder_id = f.id AND m.is_missing = 0
             GROUP BY f.id
             ORDER BY f.root_path",
        )?;
        let rows = stmt.query_map([], |row| {
            let total = usize::try_from(row.get::<_, i64>(3)?.max(0)).unwrap_or(0);
            let tagged = usize::try_from(row.get::<_, i64>(4)?.max(0)).unwrap_or(0);
            let ignored = usize::try_from(row.get::<_, i64>(5)?.max(0)).unwrap_or(0);
            Ok(FolderCoverage {
                folder_id: row.get(0)?,
                root_path: row.get(1)?,
                label: row.get(2)?,
                total,
                tagged,
                untagged: total.saturating_sub(tagged).saturating_sub(ignored),
                ignored,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Count non-missing media items grouped by Danbooru rating.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn rating_distribution(&self) -> Result<RatingDistribution, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT LOWER(COALESCE(rating, '')), COUNT(*)
             FROM media
             WHERE is_missing = 0
             GROUP BY LOWER(COALESCE(rating, ''))",
        )?;
        let mut dist = RatingDistribution::default();
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (rating, count) = row?;
            let n = usize::try_from(count.max(0)).unwrap_or(0);
            match rating.as_str() {
                "general" | "g" => dist.general += n,
                "sensitive" | "s" => dist.sensitive += n,
                "questionable" | "q" => dist.questionable += n,
                "explicit" | "e" => dist.explicit += n,
                _ => dist.unrated += n,
            }
        }
        Ok(dist)
    }

    /// Count present media items with a recorded tagging failure (excluding dismissed items).
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn count_tag_failures(&self) -> Result<usize, DbError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*)
             FROM tag_failures tf
             JOIN media m ON m.id = tf.media_id
             WHERE m.is_missing = 0 AND m.tag_ignored = 0",
            [],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count.max(0)).unwrap_or(0))
    }

    /// List present media items with a recorded tagging failure, newest failure first.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn list_tag_failures(&self, limit: usize) -> Result<Vec<TagFailureRecord>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT tf.media_id, m.folder_id, m.file_name, m.rel_path, tf.reason, tf.failed_at
             FROM tag_failures tf
             JOIN media m ON m.id = tf.media_id
             WHERE m.is_missing = 0 AND m.tag_ignored = 0
             ORDER BY tf.failed_at DESC, tf.media_id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |row| {
            Ok(TagFailureRecord {
                media_id: row.get(0)?,
                folder_id: row.get(1)?,
                file_name: row.get(2)?,
                rel_path: row.get(3)?,
                reason: row.get(4)?,
                failed_at: row.get(5)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Count non-missing media items whose AI tags (`source = 'model'`) were produced by
    /// a model not present in `enabled_model_ids`.
    ///
    /// Returns `0` when `enabled_model_ids` is empty.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn count_older_model_media(&self, enabled_model_ids: &[String]) -> Result<usize, DbError> {
        let active = normalized_model_ids(enabled_model_ids);
        if active.is_empty() {
            return Ok(0);
        }
        let placeholders = vec!["?"; active.len()].join(", ");
        let sql = format!(
            "SELECT COUNT(DISTINCT mt.media_id)
             FROM media_tags mt
             JOIN media m ON m.id = mt.media_id
             WHERE m.is_missing = 0
               AND mt.source = 'model'
               AND COALESCE(LOWER(mt.model_id), '') NOT IN ({placeholders})"
        );
        let params: Vec<Value> = active.into_iter().map(Value::Text).collect();
        let count: i64 = self
            .conn
            .query_row(&sql, params_from_iter(params.iter()), |row| row.get(0))?;
        Ok(usize::try_from(count.max(0)).unwrap_or(0))
    }

    /// List media items whose AI tags (`source = 'model'`) were produced by a model not
    /// in `enabled_model_ids`.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn list_older_model_media(
        &self,
        enabled_model_ids: &[String],
        limit: usize,
    ) -> Result<Vec<OlderModelItem>, DbError> {
        let active = normalized_model_ids(enabled_model_ids);
        if active.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; active.len()].join(", ");
        let sql = format!(
            "SELECT m.id, m.file_name, m.rel_path,
                    GROUP_CONCAT(DISTINCT COALESCE(mt.model_id, 'unknown'))
             FROM media_tags mt
             JOIN media m ON m.id = mt.media_id
             WHERE m.is_missing = 0
               AND mt.source = 'model'
               AND COALESCE(LOWER(mt.model_id), '') NOT IN ({placeholders})
             GROUP BY m.id
             ORDER BY m.id DESC
             LIMIT ?"
        );
        let mut params: Vec<Value> = active.into_iter().map(Value::Text).collect();
        params.push(Value::Integer(limit as i64));
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params.iter()), |row| {
            let raw_models: String = row.get(3)?;
            let model_ids = raw_models
                .split(',')
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect();
            Ok(OlderModelItem {
                media_id: row.get(0)?,
                file_name: row.get(1)?,
                rel_path: row.get(2)?,
                model_ids,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Return IDs of media items tagged by a model not in `enabled_model_ids`.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn older_model_media_ids(
        &self,
        enabled_model_ids: &[String],
        limit: usize,
    ) -> Result<Vec<i64>, DbError> {
        let active = normalized_model_ids(enabled_model_ids);
        if active.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; active.len()].join(", ");
        let sql = format!(
            "SELECT DISTINCT mt.media_id
             FROM media_tags mt
             JOIN media m ON m.id = mt.media_id
             WHERE m.is_missing = 0
               AND mt.source = 'model'
               AND COALESCE(LOWER(mt.model_id), '') NOT IN ({placeholders})
             ORDER BY mt.media_id DESC
             LIMIT ?"
        );
        let mut params: Vec<Value> = active.into_iter().map(Value::Text).collect();
        params.push(Value::Integer(limit as i64));
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params.iter()), |row| row.get::<_, i64>(0))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Return IDs of untagged (`tag_count = 0`) present media items, optionally scoped to `folder_id`.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn untagged_media_ids(
        &self,
        folder_id: Option<i64>,
        limit: usize,
    ) -> Result<Vec<i64>, DbError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT id FROM media
             WHERE is_missing = 0
               AND tag_count = 0
               AND tag_ignored = 0
               AND (?1 IS NULL OR folder_id = ?1)
             ORDER BY id ASC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![folder_id, limit as i64], |row| row.get::<_, i64>(0))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Top `limit` tags in `category` ordered by descending `use_count`.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn top_tags_by_category(
        &self,
        category: TagCategory,
        limit: usize,
    ) -> Result<Vec<TagHit>, DbError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT name, use_count
             FROM tags
             WHERE category = ?1 AND use_count > 0
             ORDER BY use_count DESC, name ASC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![category.as_str(), limit as i64], |row| {
            Ok(TagHit {
                name: row.get(0)?,
                category,
                use_count: row.get(1)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Load items for the unified Tagging Dashboard list according to `filter`.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn list_tagging_items(
        &self,
        filter: TaggingListFilter,
        enabled_model_ids: &[String],
        limit: usize,
    ) -> Result<Vec<TaggingDashboardItem>, DbError> {
        self.list_tagging_items_filtered(filter, enabled_model_ids, None, None, limit)
    }

    /// Filter the unified Tagging Dashboard item list by status, optional folder, and search query.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn list_tagging_items_filtered(
        &self,
        filter: TaggingListFilter,
        enabled_model_ids: &[String],
        folder_id: Option<i64>,
        search: Option<&str>,
        limit: usize,
    ) -> Result<Vec<TaggingDashboardItem>, DbError> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        let mut clauses = vec!["m.is_missing = 0".to_string()];
        let mut params: Vec<Value> = Vec::new();

        if let Some(fid) = folder_id {
            clauses.push("m.folder_id = ?".to_string());
            params.push(Value::Integer(fid));
        }

        if let Some(q) = search.map(str::trim).filter(|s| !s.is_empty()) {
            let escaped = q
                .to_ascii_lowercase()
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            let pat = format!("%{escaped}%");
            clauses.push(
                "(LOWER(m.file_name) LIKE ? ESCAPE '\\' OR LOWER(m.rel_path) LIKE ? ESCAPE '\\')"
                    .to_string(),
            );
            params.push(Value::Text(pat.clone()));
            params.push(Value::Text(pat));
        }

        match filter {
            TaggingListFilter::All => {}
            TaggingListFilter::Queued => {
                clauses.push("m.tag_count = 0".to_string());
                clauses.push("m.tag_ignored = 0".to_string());
                clauses.push("tf.media_id IS NULL".to_string());
            }
            TaggingListFilter::Untagged => {
                clauses.push("m.tag_count = 0".to_string());
                clauses.push("m.tag_ignored = 0".to_string());
            }
            TaggingListFilter::Tagged => {
                clauses.push("m.tag_count > 0".to_string());
                clauses.push("tf.media_id IS NULL".to_string());
            }
            TaggingListFilter::Failed | TaggingListFilter::NeedsAttention => {
                clauses.push("tf.media_id IS NOT NULL".to_string());
                clauses.push("m.tag_ignored = 0".to_string());
            }
            TaggingListFilter::Ignored => {
                clauses.push("m.tag_ignored != 0".to_string());
            }
            TaggingListFilter::OlderModel => {
                let active = normalized_model_ids(enabled_model_ids);
                if active.is_empty() {
                    return Ok(Vec::new());
                }
                let ph = vec!["?"; active.len()].join(", ");
                clauses.push(format!(
                    "EXISTS (
                        SELECT 1 FROM media_tags mt
                        WHERE mt.media_id = m.id
                          AND mt.source = 'model'
                          AND COALESCE(LOWER(mt.model_id), '') NOT IN ({ph})
                    )"
                ));
                for m in active {
                    params.push(Value::Text(m));
                }
            }
        }

        let order_clause = match filter {
            TaggingListFilter::All => {
                "CASE WHEN tf.media_id IS NOT NULL AND m.tag_ignored = 0 THEN 0
                      WHEN m.tag_ignored != 0 THEN 3
                      WHEN m.tag_count = 0 THEN 1
                      ELSE 2 END,
                 m.id DESC"
            }
            TaggingListFilter::Failed | TaggingListFilter::NeedsAttention => {
                "tf.failed_at DESC, m.id DESC"
            }
            _ => "m.id DESC",
        };

        let sql = format!(
            "SELECT m.id, m.folder_id, f.label, f.root_path, m.file_name, m.rel_path,
                    m.ext, m.kind, m.byte_size, m.tag_count, m.tag_ignored, tf.reason
             FROM media m
             LEFT JOIN folders f ON f.id = m.folder_id
             LEFT JOIN tag_failures tf ON tf.media_id = m.id
             WHERE {}
             ORDER BY {order_clause}
             LIMIT ?",
            clauses.join(" AND ")
        );
        params.push(Value::Integer(limit as i64));

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params.iter()), |row| {
            let kind_str: String = row.get(7)?;
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                kind_str,
                row.get::<_, i64>(8)?,
                row.get::<_, i32>(9)?,
                row.get::<_, i64>(10)? != 0,
                row.get::<_, Option<String>>(11)?,
            ))
        })?;
        let mut raw = Vec::new();
        for row in rows {
            raw.push(row?);
        }

        let ids: Vec<i64> = raw.iter().map(|r| r.0).collect();
        let older_map = self.older_models_for_ids(&ids, enabled_model_ids)?;
        let model_map = self.primary_models_for_ids(&ids)?;

        raw.into_iter()
            .map(
                |(
                    media_id,
                    folder_id,
                    folder_label,
                    folder_root,
                    file_name,
                    rel_path,
                    ext,
                    kind_str,
                    byte_size,
                    tag_count,
                    tag_ignored,
                    reason,
                )| {
                    let kind = MediaKind::parse(&kind_str).unwrap_or(MediaKind::Image);
                    let folder_name = folder_label.filter(|l| !l.trim().is_empty()).or_else(|| {
                        folder_root.and_then(|rp| {
                            std::path::Path::new(&rp)
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                        })
                    });
                    let model_id = model_map.get(&media_id).cloned();
                    let (status, detail) = if tag_ignored {
                        (TaggingItemStatus::Ignored, reason)
                    } else if let Some(err) = reason {
                        (TaggingItemStatus::Failed, Some(err))
                    } else if let Some(models) = older_map.get(&media_id) {
                        (TaggingItemStatus::OlderModel, Some(models.join(", ")))
                    } else if tag_count == 0 {
                        (TaggingItemStatus::Untagged, None)
                    } else {
                        (TaggingItemStatus::Tagged, None)
                    };
                    Ok(TaggingDashboardItem {
                        media_id,
                        folder_id,
                        folder_name,
                        file_name,
                        rel_path,
                        ext,
                        kind,
                        byte_size,
                        tag_count,
                        model_id,
                        tag_ignored,
                        status,
                        detail,
                    })
                },
            )
            .collect()
    }

    fn primary_models_for_ids(&self, media_ids: &[i64]) -> Result<HashMap<i64, String>, DbError> {
        if media_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut out: HashMap<i64, String> = HashMap::new();
        for chunk in media_ids.chunks(500) {
            let id_ph = vec!["?"; chunk.len()].join(", ");
            let sql = format!(
                "SELECT mt.media_id, GROUP_CONCAT(DISTINCT mt.model_id)
                 FROM media_tags mt
                 WHERE mt.media_id IN ({id_ph})
                   AND mt.source = 'model'
                   AND mt.model_id IS NOT NULL
                   AND length(trim(mt.model_id)) > 0
                 GROUP BY mt.media_id"
            );
            let params: Vec<Value> = chunk.iter().copied().map(Value::Integer).collect();
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(params.iter()), |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id, raw) = row?;
                if !raw.is_empty() {
                    out.insert(id, raw);
                }
            }
        }
        Ok(out)
    }

    fn older_models_for_ids(
        &self,
        media_ids: &[i64],
        enabled_model_ids: &[String],
    ) -> Result<HashMap<i64, Vec<String>>, DbError> {
        let active = normalized_model_ids(enabled_model_ids);
        if active.is_empty() || media_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut out: HashMap<i64, Vec<String>> = HashMap::new();
        let model_ph = vec!["?"; active.len()].join(", ");
        for chunk in media_ids.chunks(500) {
            let id_ph = vec!["?"; chunk.len()].join(", ");
            let sql = format!(
                "SELECT mt.media_id, GROUP_CONCAT(DISTINCT COALESCE(mt.model_id, 'unknown'))
                 FROM media_tags mt
                 WHERE mt.media_id IN ({id_ph})
                   AND mt.source = 'model'
                   AND COALESCE(LOWER(mt.model_id), '') NOT IN ({model_ph})
                 GROUP BY mt.media_id"
            );
            let mut params: Vec<Value> = chunk.iter().copied().map(Value::Integer).collect();
            for m in &active {
                params.push(Value::Text(m.clone()));
            }
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(params.iter()), |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id, raw) = row?;
                let models = raw
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .collect();
                out.insert(id, models);
            }
        }
        Ok(out)
    }
}

fn normalized_model_ids(enabled_model_ids: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(enabled_model_ids.len());
    for id in enabled_model_ids {
        let lower = id.trim().to_ascii_lowercase();
        if !lower.is_empty() && seen.insert(lower.clone()) {
            out.push(lower);
        }
    }
    out
}
