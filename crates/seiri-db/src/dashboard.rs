//! Tagging Dashboard SQLite queries: per-folder coverage, failure tracking,
//! older-model detection, top tags by category, and unified item status list.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, params_from_iter, types::Value};
use seiri_core::TagCategory;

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
}

/// Persisted tagging failure record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagFailureRecord {
    pub media_id: i64,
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

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All items",
            Self::Untagged => "Untagged",
            Self::NeedsAttention => "Needs attention",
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
    OlderModel,
}

/// One item in the unified Tagging Dashboard list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggingDashboardItem {
    pub media_id: i64,
    pub file_name: String,
    pub rel_path: String,
    pub tag_count: i32,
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
                    COALESCE(SUM(CASE WHEN m.tag_count > 0 THEN 1 ELSE 0 END), 0) AS tagged_count
             FROM folders f
             LEFT JOIN media m ON m.folder_id = f.id AND m.is_missing = 0
             GROUP BY f.id
             ORDER BY f.root_path",
        )?;
        let rows = stmt.query_map([], |row| {
            let total = usize::try_from(row.get::<_, i64>(3)?.max(0)).unwrap_or(0);
            let tagged = usize::try_from(row.get::<_, i64>(4)?.max(0)).unwrap_or(0);
            Ok(FolderCoverage {
                folder_id: row.get(0)?,
                root_path: row.get(1)?,
                label: row.get(2)?,
                total,
                tagged,
                untagged: total.saturating_sub(tagged),
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Count present media items with a recorded tagging failure.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn count_tag_failures(&self) -> Result<usize, DbError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*)
             FROM tag_failures tf
             JOIN media m ON m.id = tf.media_id
             WHERE m.is_missing = 0",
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
            "SELECT tf.media_id, m.file_name, m.rel_path, tf.reason, tf.failed_at
             FROM tag_failures tf
             JOIN media m ON m.id = tf.media_id
             WHERE m.is_missing = 0
             ORDER BY tf.failed_at DESC, tf.media_id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |row| {
            Ok(TagFailureRecord {
                media_id: row.get(0)?,
                file_name: row.get(1)?,
                rel_path: row.get(2)?,
                reason: row.get(3)?,
                failed_at: row.get(4)?,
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
        if limit == 0 {
            return Ok(Vec::new());
        }
        match filter {
            TaggingListFilter::NeedsAttention => {
                let items = self.list_tag_failures(limit)?;
                Ok(items
                    .into_iter()
                    .map(|f| TaggingDashboardItem {
                        media_id: f.media_id,
                        file_name: f.file_name,
                        rel_path: f.rel_path,
                        tag_count: 0,
                        status: TaggingItemStatus::Failed,
                        detail: Some(f.reason),
                    })
                    .collect())
            }
            TaggingListFilter::OlderModel => {
                let items = self.list_older_model_media(enabled_model_ids, limit)?;
                Ok(items
                    .into_iter()
                    .map(|o| TaggingDashboardItem {
                        media_id: o.media_id,
                        file_name: o.file_name,
                        rel_path: o.rel_path,
                        tag_count: 0,
                        status: TaggingItemStatus::OlderModel,
                        detail: Some(o.model_ids.join(", ")),
                    })
                    .collect())
            }
            TaggingListFilter::Untagged => {
                let mut stmt = self.conn.prepare(
                    "SELECT m.id, m.file_name, m.rel_path, m.tag_count, tf.reason
                     FROM media m
                     LEFT JOIN tag_failures tf ON tf.media_id = m.id
                     WHERE m.is_missing = 0 AND m.tag_count = 0
                     ORDER BY m.id DESC
                     LIMIT ?1",
                )?;
                let rows = stmt.query_map([limit as i64], |row| {
                    let reason: Option<String> = row.get(4)?;
                    let status = if reason.is_some() {
                        TaggingItemStatus::Failed
                    } else {
                        TaggingItemStatus::Untagged
                    };
                    Ok(TaggingDashboardItem {
                        media_id: row.get(0)?,
                        file_name: row.get(1)?,
                        rel_path: row.get(2)?,
                        tag_count: row.get(3)?,
                        status,
                        detail: reason,
                    })
                })?;
                rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
            }
            TaggingListFilter::All => {
                let mut stmt = self.conn.prepare(
                    "SELECT m.id, m.file_name, m.rel_path, m.tag_count, tf.reason
                     FROM media m
                     LEFT JOIN tag_failures tf ON tf.media_id = m.id
                     WHERE m.is_missing = 0
                     ORDER BY
                         CASE WHEN tf.media_id IS NOT NULL THEN 0
                              WHEN m.tag_count = 0 THEN 1
                              ELSE 2 END,
                         m.id DESC
                     LIMIT ?1",
                )?;
                let rows = stmt.query_map([limit as i64], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i32>(3)?,
                        row.get::<_, Option<String>>(4)?,
                    ))
                })?;
                let mut raw = Vec::new();
                for row in rows {
                    raw.push(row?);
                }

                let older_map = self.older_models_for_ids(
                    &raw.iter().map(|r| r.0).collect::<Vec<_>>(),
                    enabled_model_ids,
                )?;

                Ok(raw
                    .into_iter()
                    .map(|(media_id, file_name, rel_path, tag_count, reason)| {
                        let (status, detail) = if let Some(err) = reason {
                            (TaggingItemStatus::Failed, Some(err))
                        } else if let Some(models) = older_map.get(&media_id) {
                            (TaggingItemStatus::OlderModel, Some(models.join(", ")))
                        } else if tag_count == 0 {
                            (TaggingItemStatus::Untagged, None)
                        } else {
                            (TaggingItemStatus::Tagged, None)
                        };
                        TaggingDashboardItem {
                            media_id,
                            file_name,
                            rel_path,
                            tag_count,
                            status,
                            detail,
                        }
                    })
                    .collect())
            }
        }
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
