//! Media, tag, alias, implication, and embedding writes.

use std::collections::HashSet;

use rusqlite::{OptionalExtension, params};

use seiri_core::{MediaItem, MediaKind, MediaUpsert, TagCategory, TagSource, normalize_tag_name};

use crate::schema::schema_version;
use crate::{DbError, LibraryDb};

/// A tag to attach to one media row.
#[derive(Debug, Clone, PartialEq)]
pub struct ScoredTag {
    pub name: String,
    pub category: TagCategory,
    pub confidence: Option<f32>,
    pub model_id: Option<String>,
}

/// A library root stored in `folders` alongside its present item count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderRecord {
    pub id: i64,
    pub root_path: String,
    pub label: Option<String>,
    pub item_count: usize,
}

/// Aggregated statistics for a single library root folder.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderStats {
    pub folder_id: i64,
    pub image_count: usize,
    pub video_count: usize,
    pub tagged_count: usize,
    pub total_bytes: u64,
    pub last_rescanned_at: Option<String>,
}

/// Summary counts for the sidebar and status bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LibraryCounts {
    pub total: usize,
    pub favorites: usize,
    pub videos: usize,
    pub untagged: usize,
    pub tag_count: usize,
}

/// Filesystem identity of one media row, used by incremental scans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaStamp {
    pub id: i64,
    pub rel_path: String,
    pub byte_size: i64,
    pub mtime_utc: String,
    pub content_hash: Option<String>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub duration_ms: Option<i64>,
    pub is_missing: bool,
    pub sidecar_rel: Option<String>,
    pub sidecar_mtime: Option<String>,
    pub has_sidecar_tags: bool,
    pub seiri_mtime: Option<String>,
    pub is_animated: Option<bool>,
}

/// Kind of generated or manual text metadata stored in `media_captions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CaptionKind {
    Caption,
    Transcript,
}

impl CaptionKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Caption => "caption",
            Self::Transcript => "transcript",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "caption" => Some(Self::Caption),
            "transcript" => Some(Self::Transcript),
            _ => None,
        }
    }
}

/// One caption or transcript row stored in `media_captions` (cached from `<stem>.seiri.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaCaptionRecord {
    pub media_id: i64,
    pub model_id: String,
    pub kind: CaptionKind,
    pub text: String,
    pub lang: Option<String>,
    pub updated_at: String,
}

/// A tag currently linked to a media row.
#[derive(Debug, Clone, PartialEq)]
pub struct TagLink {
    pub name: String,
    pub category: TagCategory,
    pub source: TagSource,
    pub model_id: Option<String>,
    pub confidence: Option<f32>,
}

const fn tag_source_rank(source: TagSource) -> u8 {
    match source {
        TagSource::Manual => 3,
        TagSource::Model => 2,
        TagSource::Sidecar => 1,
    }
}

/// Collapse duplicate tag rows that share the same canonical name across multiple
/// `media_tags.source` entries (e.g. `'model'` + `'sidecar'` or `'manual'` + `'sidecar'`).
///
/// Precedence keeps `Manual > Model > Sidecar` so manual intent and model confidence
/// metadata are preserved. Output is sorted alphabetically by `name`.
#[must_use]
pub fn dedup_tag_links(links: Vec<TagLink>) -> Vec<TagLink> {
    let mut best: std::collections::BTreeMap<String, TagLink> = std::collections::BTreeMap::new();
    for link in links {
        match best.get_mut(&link.name) {
            Some(existing) => {
                let incoming_rank = tag_source_rank(link.source);
                let existing_rank = tag_source_rank(existing.source);
                let replace = if incoming_rank != existing_rank {
                    incoming_rank > existing_rank
                } else {
                    link.confidence.unwrap_or(-1.0) > existing.confidence.unwrap_or(-1.0)
                };
                if replace {
                    *existing = link;
                }
            }
            None => {
                best.insert(link.name.clone(), link);
            }
        }
    }
    best.into_values().collect()
}

const MEDIA_COLUMNS: &str = "id, folder_id, rel_path, file_name, ext, kind, byte_size, width, height, \
duration_ms, content_hash, mtime_utc, taken_at, added_at, is_favorite, is_missing, sidecar_rel, \
sidecar_mtime, tag_count, tagged_at, thumb_rel, rating, tag_error, color_bucket";

impl LibraryDb {
    pub fn schema_version(&self) -> Result<i64, DbError> {
        schema_version(&self.conn)
    }

    pub fn upsert_folder(&self, root_path: &str, label: Option<&str>) -> Result<i64, DbError> {
        self.conn
            .query_row(
                "INSERT INTO folders (root_path, label) VALUES (?1, ?2)
             ON CONFLICT(root_path) DO UPDATE SET label = COALESCE(excluded.label, folders.label)
             RETURNING id",
                params![root_path, label],
                |row| row.get(0),
            )
            .map_err(DbError::from)
    }

    pub fn upsert_media(&self, item: &MediaUpsert) -> Result<i64, DbError> {
        self.conn
            .query_row(
                "INSERT INTO media (
                    folder_id, rel_path, file_name, ext, kind, byte_size, width, height, duration_ms,
                    content_hash, mtime_utc, taken_at, added_at, sidecar_rel, sidecar_mtime, thumb_rel,
                    is_animated
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
                 ON CONFLICT(rel_path) DO UPDATE SET
                    folder_id = COALESCE(excluded.folder_id, media.folder_id),
                    file_name = excluded.file_name,
                    ext = excluded.ext,
                    kind = excluded.kind,
                    byte_size = excluded.byte_size,
                    width = COALESCE(excluded.width, media.width),
                    height = COALESCE(excluded.height, media.height),
                    duration_ms = COALESCE(excluded.duration_ms, media.duration_ms),
                    content_hash = COALESCE(excluded.content_hash, media.content_hash),
                    mtime_utc = excluded.mtime_utc,
                    taken_at = COALESCE(excluded.taken_at, media.taken_at),
                    added_at = media.added_at,
                    sidecar_rel = excluded.sidecar_rel,
                    sidecar_mtime = excluded.sidecar_mtime,
                    thumb_rel = COALESCE(excluded.thumb_rel, media.thumb_rel),
                    is_animated = COALESCE(excluded.is_animated, media.is_animated),
                    is_missing = 0
                 RETURNING id",
                params![
                    item.folder_id,
                    item.rel_path,
                    item.file_name,
                    item.ext,
                    item.kind.as_str(),
                    item.byte_size,
                    item.width,
                    item.height,
                    item.duration_ms,
                    item.content_hash,
                    item.mtime_utc,
                    item.taken_at,
                    item.added_at,
                    item.sidecar_rel,
                    item.sidecar_mtime,
                    item.thumb_rel,
                    item.is_animated.map(i64::from),
                ],
                |row| row.get(0),
            )
            .map_err(DbError::from)
    }

    pub fn media_by_id(&self, id: i64) -> Result<Option<MediaItem>, DbError> {
        self.one_media(
            &format!("SELECT {MEDIA_COLUMNS} FROM media WHERE id = ?1"),
            [id],
        )
    }

    pub fn media_by_path(&self, rel_path: &str) -> Result<Option<MediaItem>, DbError> {
        self.one_media(
            &format!("SELECT {MEDIA_COLUMNS} FROM media WHERE rel_path = ?1"),
            [rel_path],
        )
    }

    fn one_media<P: rusqlite::Params>(
        &self,
        sql: &str,
        params: P,
    ) -> Result<Option<MediaItem>, DbError> {
        let mut stmt = self.conn.prepare(sql)?;
        let mut rows = stmt.query(params)?;
        match rows.next()? {
            Some(row) => Ok(Some(read_media(row)?)),
            None => Ok(None),
        }
    }

    pub fn set_favorite(&self, id: i64, favorite: bool) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE media SET is_favorite = ?1 WHERE id = ?2",
            params![i64::from(favorite), id],
        )?;
        Ok(())
    }

    pub fn set_rating(&self, id: i64, rating: Option<&str>) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE media SET rating = ?1 WHERE id = ?2",
            params![rating, id],
        )?;
        Ok(())
    }

    pub fn set_color_bucket(&self, id: i64, color: Option<&str>) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE media SET color_bucket = ?1 WHERE id = ?2",
            params![color, id],
        )?;
        Ok(())
    }

    pub fn set_missing(&self, id: i64, missing: bool) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE media SET is_missing = ?1 WHERE id = ?2",
            params![i64::from(missing), id],
        )?;
        Ok(())
    }

    pub fn set_sidecar_meta(
        &self,
        id: i64,
        sidecar_rel: Option<&str>,
        sidecar_mtime: Option<&str>,
    ) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE media SET sidecar_rel = ?1, sidecar_mtime = ?2 WHERE id = ?3",
            params![sidecar_rel, sidecar_mtime, id],
        )?;
        Ok(())
    }

    pub fn set_seiri_mtime(&self, id: i64, seiri_mtime: Option<&str>) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE media SET seiri_mtime = ?1 WHERE id = ?2",
            params![seiri_mtime, id],
        )?;
        Ok(())
    }

    /// List all captions and transcripts cached for `media_id` ordered deterministically.
    pub fn list_media_captions(&self, media_id: i64) -> Result<Vec<MediaCaptionRecord>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT media_id, model_id, kind, text, lang, updated_at
             FROM media_captions
             WHERE media_id = ?1
             ORDER BY CASE kind WHEN 'caption' THEN 0 ELSE 1 END, updated_at DESC, model_id ASC",
        )?;
        let rows = stmt.query_map([media_id], |row| {
            let kind_str: String = row.get(2)?;
            Ok(MediaCaptionRecord {
                media_id: row.get(0)?,
                model_id: row.get(1)?,
                kind: CaptionKind::parse(&kind_str).unwrap_or(CaptionKind::Caption),
                text: row.get(3)?,
                lang: row.get(4)?,
                updated_at: row.get(5)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Insert or update a single caption/transcript entry for `(media_id, model_id, kind)`.
    pub fn upsert_media_caption(&self, rec: &MediaCaptionRecord) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO media_captions (media_id, model_id, kind, text, lang, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(media_id, model_id, kind) DO UPDATE SET
                text = excluded.text,
                lang = excluded.lang,
                updated_at = excluded.updated_at",
            params![
                rec.media_id,
                rec.model_id,
                rec.kind.as_str(),
                rec.text,
                rec.lang,
                rec.updated_at,
            ],
        )?;
        Ok(())
    }

    /// Delete one caption/transcript entry for `(media_id, model_id, kind)`.
    pub fn delete_media_caption(
        &self,
        media_id: i64,
        model_id: &str,
        kind: CaptionKind,
    ) -> Result<bool, DbError> {
        let deleted = self.conn.execute(
            "DELETE FROM media_captions WHERE media_id = ?1 AND model_id = ?2 AND kind = ?3",
            params![media_id, model_id, kind.as_str()],
        )?;
        Ok(deleted > 0)
    }

    /// Replace all cached captions and transcripts for `media_id` from `.seiri.json`.
    pub fn replace_media_captions(
        &self,
        media_id: i64,
        records: &[MediaCaptionRecord],
    ) -> Result<(), DbError> {
        if self.conn.is_autocommit() {
            return self.in_transaction(|db| replace_captions_conn(&db.conn, media_id, records));
        }
        let sp = SavepointTx::begin(&self.conn)?;
        replace_captions_conn(&self.conn, media_id, records)?;
        sp.commit()
    }

    pub fn media_has_sidecar_tags(&self, media_id: i64) -> Result<bool, DbError> {
        let has: i64 = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM media_tags WHERE media_id = ?1 AND source = 'sidecar')",
            [media_id],
            |r| r.get(0),
        )?;
        Ok(has != 0)
    }

    pub fn set_thumb_rel(&self, id: i64, thumb_rel: Option<&str>) -> Result<(), DbError> {
        let changed = self.conn.execute(
            "UPDATE media SET thumb_rel = ?1 WHERE id = ?2",
            params![thumb_rel, id],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound(id));
        }
        Ok(())
    }

    /// Rows in one library folder, ordered by `rel_path`.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn media_stamps(&self, folder_id: i64) -> Result<Vec<MediaStamp>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.rel_path, m.byte_size, m.mtime_utc, m.content_hash, m.width, m.height,
                    m.duration_ms, m.is_missing, m.sidecar_rel, m.sidecar_mtime,
                    EXISTS (
                        SELECT 1 FROM media_tags mt
                        WHERE mt.media_id = m.id AND mt.source = 'sidecar'
                    ) AS has_sidecar_tags,
                    m.seiri_mtime, m.is_animated
             FROM media m WHERE m.folder_id = ?1 ORDER BY m.rel_path",
        )?;
        let rows = stmt.query_map([folder_id], read_stamp)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Rows in `folder_id` whose BLAKE3 `content_hash` matches, lowest id first.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn media_with_hash(&self, folder_id: i64, hash: &str) -> Result<Vec<MediaStamp>, DbError> {
        if hash.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.rel_path, m.byte_size, m.mtime_utc, m.content_hash, m.width, m.height,
                    m.duration_ms, m.is_missing, m.sidecar_rel, m.sidecar_mtime,
                    EXISTS (
                        SELECT 1 FROM media_tags mt
                        WHERE mt.media_id = m.id AND mt.source = 'sidecar'
                    ) AS has_sidecar_tags,
                    m.seiri_mtime, m.is_animated
             FROM media m WHERE m.folder_id = ?1 AND m.content_hash = ?2 ORDER BY m.id",
        )?;
        let rows = stmt.query_map(params![folder_id, hash], read_stamp)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Candidate rows in `folder_id` associated with a `.txt` sidecar path or stem prefixes.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn media_stamps_for_sidecar(
        &self,
        folder_id: i64,
        sidecar_rel: &str,
        stem_prefixes: &[String],
    ) -> Result<Vec<MediaStamp>, DbError> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut range_stmt = self.conn.prepare(
            "SELECT m.id, m.rel_path, m.byte_size, m.mtime_utc, m.content_hash, m.width, m.height,
                    m.duration_ms, m.is_missing, m.sidecar_rel, m.sidecar_mtime,
                    EXISTS (
                        SELECT 1 FROM media_tags mt
                        WHERE mt.media_id = m.id AND mt.source = 'sidecar'
                    ) AS has_sidecar_tags,
                    m.seiri_mtime, m.is_animated
             FROM media m
             WHERE m.folder_id = ?1 AND m.rel_path >= ?2 AND m.rel_path < ?3
             ORDER BY m.id",
        )?;
        for stem in stem_prefixes {
            let lo = format!("{stem}.");
            let hi = format!("{stem}/");
            let rows = range_stmt.query_map(params![folder_id, lo, hi], read_stamp)?;
            for stamp in rows {
                let stamp = stamp?;
                if seen.insert(stamp.id) {
                    out.push(stamp);
                }
            }
        }
        drop(range_stmt);

        let mut sidecar_stmt = self.conn.prepare(
            "SELECT m.id, m.rel_path, m.byte_size, m.mtime_utc, m.content_hash, m.width, m.height,
                    m.duration_ms, m.is_missing, m.sidecar_rel, m.sidecar_mtime,
                    EXISTS (
                        SELECT 1 FROM media_tags mt
                        WHERE mt.media_id = m.id AND mt.source = 'sidecar'
                    ) AS has_sidecar_tags,
                    m.seiri_mtime, m.is_animated
             FROM media m
             WHERE m.folder_id = ?1 AND m.sidecar_rel = ?2
             ORDER BY m.id",
        )?;
        let rows = sidecar_stmt.query_map(params![folder_id, sidecar_rel], read_stamp)?;
        for stamp in rows {
            let stamp = stamp?;
            if seen.insert(stamp.id) {
                out.push(stamp);
            }
        }
        Ok(out)
    }

    /// Point an existing row at a new path. Tags, favorites, and `added_at` stay on the same id.
    ///
    /// # Errors
    ///
    /// Returns [`DbError::NotFound`] when `id` is missing, or a SQLite error on constraint failure.
    pub fn rebind_media(&self, id: i64, item: &MediaUpsert) -> Result<(), DbError> {
        let changed = self.conn.execute(
            "UPDATE media SET
                folder_id = COALESCE(?1, folder_id),
                rel_path = ?2,
                file_name = ?3,
                ext = ?4,
                kind = ?5,
                byte_size = ?6,
                width = COALESCE(?7, width),
                height = COALESCE(?8, height),
                duration_ms = COALESCE(?9, duration_ms),
                content_hash = COALESCE(?10, content_hash),
                mtime_utc = ?11,
                taken_at = COALESCE(?12, taken_at),
                sidecar_rel = ?13,
                sidecar_mtime = ?14,
                thumb_rel = COALESCE(?15, thumb_rel),
                is_animated = COALESCE(?16, is_animated),
                is_missing = 0
             WHERE id = ?17",
            params![
                item.folder_id,
                item.rel_path,
                item.file_name,
                item.ext,
                item.kind.as_str(),
                item.byte_size,
                item.width,
                item.height,
                item.duration_ms,
                item.content_hash,
                item.mtime_utc,
                item.taken_at,
                item.sidecar_rel,
                item.sidecar_mtime,
                item.thumb_rel,
                item.is_animated.map(i64::from),
                id,
            ],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound(id));
        }
        Ok(())
    }

    /// Mark folder rows missing when their `rel_path` was not seen, and clear the flag when it was.
    ///
    /// Returns how many rows were newly marked missing.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the temporary table or the updates fail.
    pub fn reconcile_present(&self, folder_id: i64, present: &[String]) -> Result<usize, DbError> {
        self.conn.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS seiri_seen (rel TEXT PRIMARY KEY);
             DELETE FROM seiri_seen;",
        )?;
        let mut insert = self
            .conn
            .prepare("INSERT OR IGNORE INTO seiri_seen (rel) VALUES (?1)")?;
        for rel in present {
            insert.execute([rel])?;
        }
        drop(insert);
        let missing = self.conn.execute(
            "UPDATE media SET is_missing = 1
             WHERE folder_id = ?1 AND is_missing = 0
               AND rel_path NOT IN (SELECT rel FROM seiri_seen)",
            [folder_id],
        )?;
        self.conn.execute(
            "UPDATE media SET is_missing = 0
             WHERE folder_id = ?1 AND is_missing = 1
               AND rel_path IN (SELECT rel FROM seiri_seen)",
            [folder_id],
        )?;
        Ok(missing)
    }

    /// Replace every tag of `source` on this media. Model rows are limited to `model_id`
    /// when it is `Some`. Manual and sidecar rows are never deleted by a model replace.
    pub fn replace_tags(
        &self,
        media_id: i64,
        source: TagSource,
        model_id: Option<&str>,
        tags: &[ScoredTag],
    ) -> Result<(), DbError> {
        if self.conn.is_autocommit() {
            return self.in_transaction(|db| {
                replace_tags_conn(&db.conn, media_id, source, model_id, tags)
            });
        }
        let sp = SavepointTx::begin(&self.conn)?;
        replace_tags_conn(&self.conn, media_id, source, model_id, tags)?;
        sp.commit()
    }

    /// Attach or update one `source = 'manual'` tag on `media_id` without removing any other tags.
    pub fn add_manual_tag(
        &self,
        media_id: i64,
        name: &str,
        category: TagCategory,
    ) -> Result<(), DbError> {
        self.batch_add_manual_tag(&[media_id], name, category)
    }

    /// Attach one `source = 'manual'` tag across all `media_ids`.
    pub fn batch_add_manual_tag(
        &self,
        media_ids: &[i64],
        name: &str,
        category: TagCategory,
    ) -> Result<(), DbError> {
        let canonical = normalize_tag_name(name);
        if canonical.is_empty() {
            return Err(DbError::EmptyTag);
        }
        if media_ids.is_empty() {
            return Ok(());
        }
        self.in_transaction(|db| {
            let tag_id = ensure_tag(&db.conn, &canonical, category)?;
            let mut has_stmt = db.conn.prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM media_tags WHERE media_id = ?1 AND tag_id = ?2)",
            )?;
            let mut ins_stmt = db.conn.prepare_cached(
                "INSERT INTO media_tags (media_id, tag_id, source, model_id, confidence)
                 VALUES (?1, ?2, 'manual', NULL, NULL)
                 ON CONFLICT(media_id, tag_id, source) DO NOTHING",
            )?;
            let mut delta_added = 0_i64;
            for &media_id in media_ids {
                let had_tag: bool = has_stmt.query_row(params![media_id, tag_id], |r| r.get(0))?;
                let inserted = ins_stmt.execute(params![media_id, tag_id])?;
                if inserted > 0 {
                    if !had_tag {
                        delta_added += 1;
                    }
                    refresh_tag_count(&db.conn, media_id)?;
                }
            }
            if delta_added > 0 {
                adjust_tag_use_count(&db.conn, tag_id, delta_added)?;
            }
            Ok(())
        })
    }

    /// Remove a tag link from `media_id` (all sources when `source` is `None`, or a single source).
    pub fn remove_media_tag(
        &self,
        media_id: i64,
        name: &str,
        source: Option<TagSource>,
    ) -> Result<bool, DbError> {
        let canonical = normalize_tag_name(name);
        if canonical.is_empty() {
            return Ok(false);
        }
        self.in_transaction(|db| {
            let tag_id: Option<i64> = db
                .conn
                .query_row("SELECT id FROM tags WHERE name = ?1", [&canonical], |r| {
                    r.get(0)
                })
                .optional()?;
            let Some(tag_id) = tag_id else {
                return Ok(false);
            };
            let deleted = match source {
                Some(src) => db.conn.execute(
                    "DELETE FROM media_tags WHERE media_id = ?1 AND tag_id = ?2 AND source = ?3",
                    params![media_id, tag_id, src.as_str()],
                )?,
                None => db.conn.execute(
                    "DELETE FROM media_tags WHERE media_id = ?1 AND tag_id = ?2",
                    params![media_id, tag_id],
                )?,
            };
            if deleted > 0 {
                let still_has: bool = db.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM media_tags WHERE media_id = ?1 AND tag_id = ?2)",
                    params![media_id, tag_id],
                    |r| r.get(0),
                )?;
                if !still_has {
                    adjust_tag_use_count(&db.conn, tag_id, -1)?;
                }
                refresh_tag_count(&db.conn, media_id)?;
            }
            Ok(deleted > 0)
        })
    }

    /// Remove `name` across all `media_ids` (`source = 'manual'`).
    pub fn batch_remove_manual_tag(&self, media_ids: &[i64], name: &str) -> Result<usize, DbError> {
        let canonical = normalize_tag_name(name);
        if canonical.is_empty() || media_ids.is_empty() {
            return Ok(0);
        }
        self.in_transaction(|db| {
            let tag_id: Option<i64> = db
                .conn
                .query_row("SELECT id FROM tags WHERE name = ?1", [&canonical], |r| {
                    r.get(0)
                })
                .optional()?;
            let Some(tag_id) = tag_id else {
                return Ok(0);
            };
            let mut del_stmt = db.conn.prepare_cached(
                "DELETE FROM media_tags WHERE media_id = ?1 AND tag_id = ?2 AND source = 'manual'",
            )?;
            let mut has_stmt = db.conn.prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM media_tags WHERE media_id = ?1 AND tag_id = ?2)",
            )?;
            let mut removed = 0usize;
            let mut delta_removed = 0_i64;
            for &media_id in media_ids {
                let n = del_stmt.execute(params![media_id, tag_id])?;
                if n > 0 {
                    removed += n;
                    let still_has: bool =
                        has_stmt.query_row(params![media_id, tag_id], |r| r.get(0))?;
                    if !still_has {
                        delta_removed += 1;
                    }
                    refresh_tag_count(&db.conn, media_id)?;
                }
            }
            if delta_removed > 0 {
                adjust_tag_use_count(&db.conn, tag_id, -delta_removed)?;
            }
            Ok(removed)
        })
    }

    /// Remove `name` across all `media_ids` regardless of tag source (`manual`, `sidecar`, `model`).
    pub fn batch_remove_tag(&self, media_ids: &[i64], name: &str) -> Result<usize, DbError> {
        let canonical = normalize_tag_name(name);
        if canonical.is_empty() || media_ids.is_empty() {
            return Ok(0);
        }
        self.in_transaction(|db| {
            let tag_id: Option<i64> = db
                .conn
                .query_row("SELECT id FROM tags WHERE name = ?1", [&canonical], |r| {
                    r.get(0)
                })
                .optional()?;
            let Some(tag_id) = tag_id else {
                return Ok(0);
            };
            let mut del_stmt = db
                .conn
                .prepare_cached("DELETE FROM media_tags WHERE media_id = ?1 AND tag_id = ?2")?;
            let mut removed = 0usize;
            let mut delta_removed = 0_i64;
            for &media_id in media_ids {
                let n = del_stmt.execute(params![media_id, tag_id])?;
                if n > 0 {
                    removed += n;
                    delta_removed += 1;
                    refresh_tag_count(&db.conn, media_id)?;
                }
            }
            if delta_removed > 0 {
                adjust_tag_use_count(&db.conn, tag_id, -delta_removed)?;
            }
            Ok(removed)
        })
    }

    /// Set rating across multiple media items in one transaction.
    pub fn batch_set_rating(&self, media_ids: &[i64], rating: Option<&str>) -> Result<(), DbError> {
        if media_ids.is_empty() {
            return Ok(());
        }
        self.in_transaction(|db| {
            for &media_id in media_ids {
                db.conn.execute(
                    "UPDATE media SET rating = ?1 WHERE id = ?2",
                    params![rating, media_id],
                )?;
            }
            Ok(())
        })
    }

    pub fn tags_for(&self, media_id: i64) -> Result<Vec<TagLink>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT t.name, t.category, mt.source, mt.model_id, mt.confidence
             FROM media_tags mt
             JOIN tags t ON t.id = mt.tag_id
             WHERE mt.media_id = ?1
             ORDER BY t.name, mt.source",
        )?;
        let rows = stmt.query_map([media_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<f64>>(4)?,
            ))
        })?;
        let mut links = Vec::new();
        for row in rows {
            let (name, category, source, model_id, confidence) = row?;
            links.push(TagLink {
                name,
                category: TagCategory::parse(&category)
                    .ok_or_else(|| DbError::UnknownCategory(category))?,
                source: TagSource::parse(&source).ok_or_else(|| DbError::UnknownSource(source))?,
                model_id,
                confidence: confidence.map(|value| value as f32),
            });
        }
        Ok(links)
    }

    /// Return tags shared across every media ID in `media_ids`, ordered by name.
    pub fn common_tags_for(&self, media_ids: &[i64]) -> Result<Vec<TagLink>, DbError> {
        let mut unique_ids = media_ids.to_vec();
        unique_ids.sort_unstable();
        unique_ids.dedup();
        if unique_ids.is_empty() {
            return Ok(Vec::new());
        }
        let target_count = i64::try_from(unique_ids.len()).unwrap_or(i64::MAX);
        // Chunk-safe limit under SQLite's variable cap (~999): for huge selections
        // we intersect tags from the first 500 items or verify against chunks.
        let sample: &[i64] = if unique_ids.len() > 500 {
            &unique_ids[..500]
        } else {
            &unique_ids
        };
        let sample_count = i64::try_from(sample.len()).unwrap_or(i64::MAX);
        let placeholders = vec!["?"; sample.len()].join(", ");
        let sql = format!(
            "SELECT t.name, t.category, MAX(mt.source)
             FROM media_tags mt
             JOIN tags t ON t.id = mt.tag_id
             WHERE mt.media_id IN ({placeholders})
             GROUP BY t.id
             HAVING COUNT(DISTINCT mt.media_id) = ?
             ORDER BY t.name"
        );
        let mut params: Vec<rusqlite::types::Value> = sample
            .iter()
            .copied()
            .map(rusqlite::types::Value::Integer)
            .collect();
        params.push(rusqlite::types::Value::Integer(sample_count));
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut links = Vec::new();
        for row in rows {
            let (name, category, source) = row?;
            let link = TagLink {
                name,
                category: TagCategory::parse(&category)
                    .ok_or_else(|| DbError::UnknownCategory(category))?,
                source: TagSource::parse(&source).ok_or_else(|| DbError::UnknownSource(source))?,
                model_id: None,
                confidence: None,
            };
            links.push(link);
        }
        if unique_ids.len() > 500 && !links.is_empty() {
            let _ = target_count;
            // Verify candidates against remaining chunks cleanly.
            for chunk in unique_ids[500..].chunks(500) {
                if links.is_empty() {
                    break;
                }
                let ch_count = i64::try_from(chunk.len()).unwrap_or(i64::MAX);
                let ch_ph = vec!["?"; chunk.len()].join(", ");
                let check_sql = format!(
                    "SELECT t.name FROM media_tags mt
                     JOIN tags t ON t.id = mt.tag_id
                     WHERE mt.media_id IN ({ch_ph})
                     GROUP BY t.id
                     HAVING COUNT(DISTINCT mt.media_id) = ?"
                );
                let mut ch_params: Vec<rusqlite::types::Value> = chunk
                    .iter()
                    .copied()
                    .map(rusqlite::types::Value::Integer)
                    .collect();
                ch_params.push(rusqlite::types::Value::Integer(ch_count));
                let mut ch_stmt = self.conn.prepare(&check_sql)?;
                let present: std::collections::HashSet<String> = ch_stmt
                    .query_map(rusqlite::params_from_iter(ch_params.iter()), |r| {
                        r.get::<_, String>(0)
                    })?
                    .collect::<Result<_, _>>()?;
                links.retain(|l| present.contains(&l.name));
            }
        }
        Ok(links)
    }

    pub fn upsert_alias(&self, alias: &str, canonical: &str) -> Result<(), DbError> {
        let alias = normalize_tag_name(alias);
        let canonical = normalize_tag_name(canonical);
        if alias.is_empty() || canonical.is_empty() {
            return Err(DbError::EmptyTag);
        }
        self.conn.execute(
            "INSERT INTO tag_aliases (alias_name, canonical_name) VALUES (?1, ?2)
             ON CONFLICT(alias_name) DO UPDATE SET canonical_name = excluded.canonical_name",
            params![alias, canonical],
        )?;
        Ok(())
    }

    pub fn upsert_implication(&self, antecedent: &str, consequent: &str) -> Result<(), DbError> {
        let antecedent = normalize_tag_name(antecedent);
        let consequent = normalize_tag_name(consequent);
        if antecedent.is_empty() || consequent.is_empty() {
            return Err(DbError::EmptyTag);
        }
        self.conn.execute(
            "INSERT OR IGNORE INTO tag_implications (antecedent, consequent) VALUES (?1, ?2)",
            params![antecedent, consequent],
        )?;
        Ok(())
    }

    /// Batch-upsert Danbooru `tag_aliases` and `tag_implications` in one immediate transaction (`M6-T01`).
    pub fn upsert_danbooru_graph(
        &self,
        aliases: &[(String, String)],
        implications: &[(String, String)],
    ) -> Result<(usize, usize), DbError> {
        self.in_transaction(|db| {
            let mut alias_stmt = db.conn.prepare(
                "INSERT INTO tag_aliases (alias_name, canonical_name) VALUES (?1, ?2)
                 ON CONFLICT(alias_name) DO UPDATE SET canonical_name = excluded.canonical_name",
            )?;
            let mut alias_count = 0usize;
            for (alias, canonical) in aliases {
                let a = normalize_tag_name(alias);
                let c = normalize_tag_name(canonical);
                if a.is_empty() || c.is_empty() || a == c {
                    continue;
                }
                alias_stmt.execute(params![a, c])?;
                alias_count += 1;
            }
            drop(alias_stmt);

            let mut impl_stmt = db.conn.prepare(
                "INSERT OR IGNORE INTO tag_implications (antecedent, consequent) VALUES (?1, ?2)",
            )?;
            let mut impl_count = 0usize;
            for (ant, cons) in implications {
                let a = normalize_tag_name(ant);
                let c = normalize_tag_name(cons);
                if a.is_empty() || c.is_empty() || a == c {
                    continue;
                }
                impl_stmt.execute(params![a, c])?;
                impl_count += 1;
            }
            Ok((alias_count, impl_count))
        })
    }

    /// Aggregate count of stored `tag_aliases` and `tag_implications` rows.
    pub fn danbooru_graph_counts(&self) -> Result<(usize, usize), DbError> {
        let aliases: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM tag_aliases", [], |r| r.get(0))?;
        let impls: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM tag_implications", [], |r| r.get(0))?;
        Ok((
            usize::try_from(aliases.max(0)).unwrap_or(0),
            usize::try_from(impls.max(0)).unwrap_or(0),
        ))
    }

    /// Record or clear `tag_error` and `tag_failures` on a media item after a worker attempt (`M6-T03`).
    pub fn set_tag_error(&self, media_id: i64, error: Option<&str>) -> Result<(), DbError> {
        let work = |conn: &rusqlite::Connection| -> Result<(), DbError> {
            conn.execute(
                "UPDATE media SET tag_error = ?1, tag_ignored = 0 WHERE id = ?2",
                params![error, media_id],
            )?;
            if let Some(reason) = error {
                conn.execute(
                    "INSERT INTO tag_failures (media_id, reason, failed_at)
                     VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
                     ON CONFLICT(media_id) DO UPDATE SET
                        reason = excluded.reason,
                        failed_at = excluded.failed_at",
                    params![media_id, reason],
                )?;
            } else {
                conn.execute("DELETE FROM tag_failures WHERE media_id = ?1", [media_id])?;
            }
            Ok(())
        };
        if self.conn.is_autocommit() {
            self.in_transaction(|db| work(&db.conn))
        } else {
            let sp = SavepointTx::begin(&self.conn)?;
            work(&self.conn)?;
            sp.commit()
        }
    }

    /// Dismiss a failed item from Needs Attention and exclude it from automatic untagged queueing.
    pub fn dismiss_tag_failure(&self, media_id: i64) -> Result<(), DbError> {
        self.in_transaction(|db| {
            db.conn.execute(
                "UPDATE media SET tag_ignored = 1, tag_error = NULL WHERE id = ?1",
                [media_id],
            )?;
            db.conn
                .execute("DELETE FROM tag_failures WHERE media_id = ?1", [media_id])?;
            Ok(())
        })
    }

    /// Dismiss all active failed items and exclude them from automatic untagged queueing.
    pub fn dismiss_all_tag_failures(&self) -> Result<usize, DbError> {
        self.in_transaction(|db| {
            let affected = db.conn.execute(
                "UPDATE media SET tag_ignored = 1, tag_error = NULL
                 WHERE id IN (SELECT media_id FROM tag_failures)",
                [],
            )?;
            db.conn.execute("DELETE FROM tag_failures", [])?;
            Ok(affected)
        })
    }

    /// Re-enable a previously dismissed item for tagging so "Tag untagged" can pick it up again.
    pub fn undismiss_tag_item(&self, media_id: i64) -> Result<(), DbError> {
        self.conn
            .execute("UPDATE media SET tag_ignored = 0 WHERE id = ?1", [media_id])?;
        Ok(())
    }

    pub fn upsert_embedding(
        &self,
        media_id: i64,
        model_id: &str,
        vector: &[f32],
    ) -> Result<(), DbError> {
        let bytes = f32s_to_bytes(vector);
        self.conn.execute(
            "INSERT INTO embeddings (media_id, model_id, dim, vector) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(media_id, model_id) DO UPDATE SET
                dim = excluded.dim,
                vector = excluded.vector",
            params![media_id, model_id, vector.len() as i64, bytes],
        )?;
        Ok(())
    }

    pub fn embedding(&self, media_id: i64, model_id: &str) -> Result<Option<Vec<f32>>, DbError> {
        let row: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT vector FROM embeddings WHERE media_id = ?1 AND model_id = ?2",
                params![media_id, model_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(row.map(|bytes| bytes_to_f32s(&bytes)))
    }

    /// Aggregated image/video/tagged/size counts + last scan time per root folder.
    pub fn folder_stats_all(&self) -> Result<Vec<FolderStats>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT f.id,
                    COALESCE(SUM(CASE WHEN m.id IS NOT NULL AND m.kind != 'video' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN m.id IS NOT NULL AND m.kind = 'video' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN m.id IS NOT NULL AND m.tag_count > 0 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN m.id IS NOT NULL THEN MAX(m.byte_size, 0) ELSE 0 END), 0),
                    f.last_rescanned_at
             FROM folders f
             LEFT JOIN media m ON m.folder_id = f.id AND m.is_missing = 0
             GROUP BY f.id
             ORDER BY f.root_path",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(FolderStats {
                folder_id: row.get(0)?,
                image_count: usize::try_from(row.get::<_, i64>(1)?.max(0)).unwrap_or(0),
                video_count: usize::try_from(row.get::<_, i64>(2)?.max(0)).unwrap_or(0),
                tagged_count: usize::try_from(row.get::<_, i64>(3)?.max(0)).unwrap_or(0),
                total_bytes: u64::try_from(row.get::<_, i64>(4)?.max(0)).unwrap_or(0),
                last_rescanned_at: row.get(5)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Record the UTC completion timestamp for a root folder rescan.
    pub fn set_folder_rescanned_at(
        &self,
        folder_id: i64,
        timestamp_utc: &str,
    ) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE folders SET last_rescanned_at = ?1 WHERE id = ?2",
            params![timestamp_utc, folder_id],
        )?;
        Ok(())
    }

    /// All configured library roots ordered by path, with non-missing item counts.
    pub fn list_folders(&self) -> Result<Vec<FolderRecord>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT f.id, f.root_path, f.label,
                    (SELECT COUNT(*) FROM media m WHERE m.folder_id = f.id AND m.is_missing = 0)
             FROM folders f
             ORDER BY f.root_path",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(FolderRecord {
                id: row.get(0)?,
                root_path: row.get(1)?,
                label: row.get(2)?,
                item_count: usize::try_from(row.get::<_, i64>(3)?.max(0)).unwrap_or(0),
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(DbError::from)
    }

    /// Remove a library folder and all media rows owned by it.
    pub fn remove_folder(&self, root_path: &str) -> Result<bool, DbError> {
        self.in_transaction(|db| {
            let folder_id: Option<i64> = db
                .conn
                .query_row(
                    "SELECT id FROM folders WHERE root_path = ?1",
                    [root_path],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(folder_id) = folder_id else {
                return Ok(false);
            };
            db.conn
                .execute("DELETE FROM media WHERE folder_id = ?1", [folder_id])?;
            db.conn
                .execute("DELETE FROM folders WHERE id = ?1", [folder_id])?;
            recompute_all_use_counts_conn(&db.conn)?;
            Ok(true)
        })
    }

    /// Remove a single media row after its file was deleted or recycled.
    pub fn delete_media(&self, id: i64) -> Result<(), DbError> {
        let work = |conn: &rusqlite::Connection| -> Result<(), DbError> {
            let tags = distinct_tag_ids_for_media(conn, id)?;
            conn.execute("DELETE FROM media WHERE id = ?1", [id])?;
            for tag_id in tags {
                adjust_tag_use_count(conn, tag_id, -1)?;
            }
            Ok(())
        };
        if self.conn.is_autocommit() {
            self.in_transaction(|db| work(&db.conn))
        } else {
            let sp = SavepointTx::begin(&self.conn)?;
            work(&self.conn)?;
            sp.commit()
        }
    }

    /// Single-pass full recomputation of `tags.use_count` via `GROUP BY tag_id`.
    /// Intended for maintenance or repairing drift from interrupted runs.
    pub fn recompute_all_use_counts(&self) -> Result<(), DbError> {
        if self.conn.is_autocommit() {
            self.in_transaction(|db| recompute_all_use_counts_conn(&db.conn))
        } else {
            let sp = SavepointTx::begin(&self.conn)?;
            recompute_all_use_counts_conn(&self.conn)?;
            sp.commit()
        }
    }

    /// Aggregate item and tag counts for the shell sidebar and status bar.
    pub fn library_counts(&self) -> Result<LibraryCounts, DbError> {
        let (total, favorites, videos, untagged) = self.conn.query_row(
            "SELECT
                COUNT(*),
                COALESCE(SUM(CASE WHEN is_favorite != 0 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN kind = 'video' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN tag_count = 0 THEN 1 ELSE 0 END), 0)
             FROM media WHERE is_missing = 0",
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            },
        )?;
        let tag_count: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM tags WHERE use_count > 0", [], |row| {
                    row.get(0)
                })?;
        let as_usize = |n: i64| usize::try_from(n.max(0)).unwrap_or(0);
        Ok(LibraryCounts {
            total: as_usize(total),
            favorites: as_usize(favorites),
            videos: as_usize(videos),
            untagged: as_usize(untagged),
            tag_count: as_usize(tag_count),
        })
    }
}

fn replace_tags_conn(
    conn: &rusqlite::Connection,
    media_id: i64,
    source: TagSource,
    model_id: Option<&str>,
    tags: &[ScoredTag],
) -> Result<(), DbError> {
    let before = distinct_tag_ids_for_media(conn, media_id)?;
    delete_source(conn, media_id, source, model_id)?;
    if !tags.is_empty() {
        let mut ins = conn.prepare_cached(
            "INSERT INTO media_tags (media_id, tag_id, source, model_id, confidence)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(media_id, tag_id, source) DO UPDATE SET
                model_id = excluded.model_id,
                confidence = excluded.confidence",
        )?;
        for tag in tags {
            let name = normalize_tag_name(&tag.name);
            if name.is_empty() {
                return Err(DbError::EmptyTag);
            }
            let tag_id = ensure_tag(conn, &name, tag.category)?;
            ins.execute(params![
                media_id,
                tag_id,
                source.as_str(),
                tag.model_id.as_deref().or(model_id),
                tag.confidence,
            ])?;
        }
    }
    let after = distinct_tag_ids_for_media(conn, media_id)?;
    for &tag_id in after.difference(&before) {
        adjust_tag_use_count(conn, tag_id, 1)?;
    }
    for &tag_id in before.difference(&after) {
        adjust_tag_use_count(conn, tag_id, -1)?;
    }
    set_media_tag_count(conn, media_id, after.len())?;
    if source == TagSource::Model {
        conn.execute(
            "UPDATE media SET tag_error = NULL, tag_ignored = 0 WHERE id = ?1",
            [media_id],
        )?;
        conn.execute("DELETE FROM tag_failures WHERE media_id = ?1", [media_id])?;
    }
    Ok(())
}

struct SavepointTx<'conn> {
    conn: &'conn rusqlite::Connection,
    committed: bool,
}

impl<'conn> SavepointTx<'conn> {
    fn begin(conn: &'conn rusqlite::Connection) -> Result<Self, DbError> {
        conn.execute_batch("SAVEPOINT seiri_replace_tags")?;
        Ok(Self {
            conn,
            committed: false,
        })
    }

    fn commit(mut self) -> Result<(), DbError> {
        self.conn
            .execute_batch("RELEASE SAVEPOINT seiri_replace_tags")?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for SavepointTx<'_> {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.conn.execute_batch(
                "ROLLBACK TO SAVEPOINT seiri_replace_tags; RELEASE SAVEPOINT seiri_replace_tags",
            );
        }
    }
}

fn distinct_tag_ids_for_media(
    conn: &rusqlite::Connection,
    media_id: i64,
) -> Result<HashSet<i64>, DbError> {
    let mut stmt =
        conn.prepare_cached("SELECT DISTINCT tag_id FROM media_tags WHERE media_id = ?1")?;
    let rows = stmt.query_map([media_id], |row| row.get::<_, i64>(0))?;
    let mut ids = HashSet::new();
    for id in rows {
        ids.insert(id?);
    }
    Ok(ids)
}

fn delete_source(
    conn: &rusqlite::Connection,
    media_id: i64,
    source: TagSource,
    model_id: Option<&str>,
) -> Result<(), DbError> {
    match (source, model_id) {
        (TagSource::Model, Some(model)) => {
            let mut stmt = conn.prepare_cached(
                "DELETE FROM media_tags WHERE media_id = ?1 AND source = 'model' AND model_id = ?2",
            )?;
            stmt.execute(params![media_id, model])?;
        }
        _ => {
            let mut stmt =
                conn.prepare_cached("DELETE FROM media_tags WHERE media_id = ?1 AND source = ?2")?;
            stmt.execute(params![media_id, source.as_str()])?;
        }
    }
    Ok(())
}

fn ensure_tag(
    conn: &rusqlite::Connection,
    name: &str,
    category: TagCategory,
) -> Result<i64, DbError> {
    let mut stmt = conn.prepare_cached(
        "INSERT INTO tags (name, category, use_count) VALUES (?1, ?2, 0)
         ON CONFLICT(name) DO UPDATE SET
            category = CASE
                WHEN tags.category = 'general' AND excluded.category != 'general' THEN excluded.category
                ELSE tags.category
            END
         RETURNING id",
    )?;
    stmt.query_row(params![name, category.as_str()], |row| row.get(0))
        .map_err(DbError::from)
}

fn adjust_tag_use_count(
    conn: &rusqlite::Connection,
    tag_id: i64,
    delta: i64,
) -> Result<(), DbError> {
    if delta == 0 {
        return Ok(());
    }
    if delta > 0 {
        let mut stmt =
            conn.prepare_cached("UPDATE tags SET use_count = use_count + ?1 WHERE id = ?2")?;
        stmt.execute(params![delta, tag_id])?;
    } else {
        let mut stmt = conn
            .prepare_cached("UPDATE tags SET use_count = MAX(0, use_count - ?1) WHERE id = ?2")?;
        stmt.execute(params![-delta, tag_id])?;
    }
    Ok(())
}

fn recompute_all_use_counts_conn(conn: &rusqlite::Connection) -> Result<(), DbError> {
    conn.execute("UPDATE tags SET use_count = 0 WHERE use_count != 0", [])?;
    let mut counts = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT tag_id, COUNT(DISTINCT media_id) FROM media_tags GROUP BY tag_id")?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?;
        for row in rows {
            counts.push(row?);
        }
    }
    let mut upd = conn.prepare_cached("UPDATE tags SET use_count = ?1 WHERE id = ?2")?;
    for (tag_id, cnt) in counts {
        upd.execute(params![cnt, tag_id])?;
    }
    Ok(())
}

fn set_media_tag_count(
    conn: &rusqlite::Connection,
    media_id: i64,
    count: usize,
) -> Result<(), DbError> {
    let mut stmt = conn.prepare_cached(
        "UPDATE media SET
            tag_count = ?1,
            tagged_at = CASE
                WHEN ?1 > 0 THEN COALESCE(tagged_at, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
                ELSE NULL
            END
         WHERE id = ?2",
    )?;
    stmt.execute(params![count as i64, media_id])?;
    Ok(())
}

fn refresh_tag_count(conn: &rusqlite::Connection, media_id: i64) -> Result<(), DbError> {
    let count = distinct_tag_ids_for_media(conn, media_id)?.len();
    set_media_tag_count(conn, media_id, count)
}

fn replace_captions_conn(
    conn: &rusqlite::Connection,
    media_id: i64,
    records: &[MediaCaptionRecord],
) -> Result<(), DbError> {
    conn.execute("DELETE FROM media_captions WHERE media_id = ?1", [media_id])?;
    let mut stmt = conn.prepare_cached(
        "INSERT INTO media_captions (media_id, model_id, kind, text, lang, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(media_id, model_id, kind) DO UPDATE SET
            text = excluded.text,
            lang = excluded.lang,
            updated_at = excluded.updated_at",
    )?;
    for rec in records {
        stmt.execute(params![
            media_id,
            rec.model_id,
            rec.kind.as_str(),
            rec.text,
            rec.lang,
            rec.updated_at,
        ])?;
    }
    Ok(())
}

fn read_stamp(row: &rusqlite::Row<'_>) -> Result<MediaStamp, rusqlite::Error> {
    Ok(MediaStamp {
        id: row.get(0)?,
        rel_path: row.get(1)?,
        byte_size: row.get(2)?,
        mtime_utc: row.get(3)?,
        content_hash: row.get(4)?,
        width: row.get(5)?,
        height: row.get(6)?,
        duration_ms: row.get(7)?,
        is_missing: row.get::<_, i64>(8)? != 0,
        sidecar_rel: row.get(9)?,
        sidecar_mtime: row.get(10)?,
        has_sidecar_tags: row.get::<_, i64>(11)? != 0,
        seiri_mtime: row.get(12)?,
        is_animated: row.get::<_, Option<i64>>(13)?.map(|v| v != 0),
    })
}

pub(crate) fn read_media(row: &rusqlite::Row<'_>) -> Result<MediaItem, DbError> {
    let kind: String = row.get(5)?;
    Ok(MediaItem {
        id: row.get(0)?,
        folder_id: row.get(1)?,
        rel_path: row.get(2)?,
        file_name: row.get(3)?,
        ext: row.get(4)?,
        kind: MediaKind::parse(&kind).ok_or_else(|| DbError::UnknownKind(kind))?,
        byte_size: row.get(6)?,
        width: row.get(7)?,
        height: row.get(8)?,
        duration_ms: row.get(9)?,
        content_hash: row.get(10)?,
        mtime_utc: row.get(11)?,
        taken_at: row.get(12)?,
        added_at: row.get(13)?,
        is_favorite: row.get::<_, i64>(14)? != 0,
        is_missing: row.get::<_, i64>(15)? != 0,
        sidecar_rel: row.get(16)?,
        sidecar_mtime: row.get(17)?,
        tag_count: row.get(18)?,
        tagged_at: row.get(19)?,
        thumb_rel: row.get(20)?,
        rating: row.get(21)?,
        tag_error: row.get(22)?,
        color_bucket: row.get(23)?,
    })
}

pub(crate) fn f32s_to_bytes(values: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(values.len() * 4);
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

pub(crate) fn bytes_to_f32s(bytes: &[u8]) -> Vec<f32> {
    let mut out = Vec::with_capacity(bytes.len() / 4);
    let mut offset = 0;
    while offset + 4 <= bytes.len() {
        out.push(f32::from_le_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]));
        offset += 4;
    }
    out
}
