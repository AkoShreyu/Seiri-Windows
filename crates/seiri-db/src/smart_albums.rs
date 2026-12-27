//! Smart Albums persistence, JSON query model, live item counts, and preview lookup.

use rusqlite::params;
use seiri_core::{MediaItem, MediaKind, QueryExpr, Rating, TagCategory, normalize_tag_name};
use serde::{Deserialize, Serialize};

use crate::{DbError, LibraryDb};

/// Boolean polarity for a tag chip inside a Smart Album query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmartAlbumChipMode {
    Include,
    AnyOf,
    Exclude,
}

/// Optional media-type filter stored in a Smart Album query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmartAlbumMediaType {
    Images,
    Videos,
    Animated,
}

/// One Danbooru tag chip inside a [`SmartAlbumQuery`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartAlbumChip {
    pub name: String,
    #[serde(default)]
    pub category: Option<TagCategory>,
    pub mode: SmartAlbumChipMode,
}

/// Structured query persisted as JSON in `smart_albums.query_json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartAlbumQuery {
    #[serde(default)]
    pub chips: Vec<SmartAlbumChip>,
    #[serde(default)]
    pub rating: Option<Rating>,
    #[serde(default)]
    pub media_type: Option<SmartAlbumMediaType>,
    #[serde(default)]
    pub favorites_only: bool,
}

impl SmartAlbumQuery {
    /// Compile this Smart Album definition into a [`QueryExpr`] evaluated by SQLite.
    #[must_use]
    pub fn to_query_expr(&self) -> QueryExpr {
        let mut clauses = Vec::new();
        if self.favorites_only {
            clauses.push(QueryExpr::Favorite(true));
        }
        match self.media_type {
            None => {}
            Some(SmartAlbumMediaType::Images) => clauses.push(QueryExpr::Kind(MediaKind::Image)),
            Some(SmartAlbumMediaType::Videos) => clauses.push(QueryExpr::Kind(MediaKind::Video)),
            Some(SmartAlbumMediaType::Animated) => clauses.push(QueryExpr::Animated),
        }
        if let Some(rating) = self.rating {
            clauses.push(QueryExpr::Rating(rating));
        }

        let mut any_of = Vec::new();
        for chip in &self.chips {
            let clean = normalize_tag_name(&chip.name);
            if clean.is_empty() {
                continue;
            }
            let tag_expr = QueryExpr::Tag {
                name: clean,
                category: None,
                min_confidence: None,
                expand_implications: true,
            };
            match chip.mode {
                SmartAlbumChipMode::Include => clauses.push(tag_expr),
                SmartAlbumChipMode::Exclude => clauses.push(QueryExpr::Not(Box::new(tag_expr))),
                SmartAlbumChipMode::AnyOf => any_of.push(tag_expr),
            }
        }
        match any_of.len() {
            0 => {}
            1 => clauses.push(any_of.remove(0)),
            _ => clauses.push(QueryExpr::Or(any_of)),
        }

        match clauses.len() {
            0 => QueryExpr::And(Vec::new()),
            1 => clauses
                .into_iter()
                .next()
                .unwrap_or(QueryExpr::And(Vec::new())),
            _ => QueryExpr::And(clauses),
        }
    }

    #[must_use]
    pub fn has_any_rule(&self) -> bool {
        !self.chips.is_empty()
            || self.rating.is_some()
            || self.media_type.is_some()
            || self.favorites_only
    }
}

/// Persisted row from `smart_albums`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmartAlbumRecord {
    pub id: i64,
    pub name: String,
    pub query: SmartAlbumQuery,
    pub created_at: String,
}

/// Saved Smart Album enriched with its live matching item count and one preview item.
#[derive(Debug, Clone, PartialEq)]
pub struct SmartAlbumSummary {
    pub album: SmartAlbumRecord,
    pub item_count: usize,
    pub preview: Option<MediaItem>,
}

impl LibraryDb {
    /// Create and persist a new Smart Album.
    ///
    /// # Errors
    ///
    /// Returns [`DbError::InvalidInput`] if `name` is empty or [`DbError::Sqlite`] if duplicate/DB error.
    pub fn create_smart_album(
        &self,
        name: &str,
        query: &SmartAlbumQuery,
    ) -> Result<SmartAlbumRecord, DbError> {
        let clean_name = name.trim();
        if clean_name.is_empty() {
            return Err(DbError::InvalidInput(
                "Smart Album name cannot be empty".to_string(),
            ));
        }
        let json = serde_json::to_string(query)
            .map_err(|err| DbError::InvalidInput(format!("serialize smart album: {err}")))?;
        self.conn
            .query_row(
                "INSERT INTO smart_albums (name, query_json, created_at)
                 VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
                 RETURNING id, name, query_json, created_at",
                params![clean_name, json],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )
            .map_err(DbError::from)
            .and_then(|(id, name, qjson, created_at)| {
                let query = serde_json::from_str(&qjson)
                    .map_err(|err| DbError::InvalidInput(format!("invalid query_json: {err}")))?;
                Ok(SmartAlbumRecord {
                    id,
                    name,
                    query,
                    created_at,
                })
            })
    }

    /// List all saved Smart Albums sorted alphabetically by name.
    ///
    /// # Errors
    ///
    /// Returns a SQLite or JSON parse error.
    pub fn list_smart_albums(&self) -> Result<Vec<SmartAlbumRecord>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, query_json, created_at
             FROM smart_albums
             ORDER BY lower(name) ASC, id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, name, qjson, created_at) = row?;
            let query: SmartAlbumQuery = serde_json::from_str(&qjson)
                .map_err(|err| DbError::InvalidInput(format!("invalid query_json: {err}")))?;
            out.push(SmartAlbumRecord {
                id,
                name,
                query,
                created_at,
            });
        }
        Ok(out)
    }

    /// List all saved Smart Albums with live matching item count and latest preview item.
    ///
    /// # Errors
    ///
    /// Returns a SQLite or JSON error if querying fails.
    pub fn list_smart_album_summaries(&self) -> Result<Vec<SmartAlbumSummary>, DbError> {
        let albums = self.list_smart_albums()?;
        let mut out = Vec::with_capacity(albums.len());
        for album in albums {
            let expr = album.query.to_query_expr();
            let item_count = self.count_query(&expr)?;
            let preview = if item_count > 0 {
                self.search(&expr, 1, 0)?.into_iter().next()
            } else {
                None
            };
            out.push(SmartAlbumSummary {
                album,
                item_count,
                preview,
            });
        }
        Ok(out)
    }

    /// Count present media items matching an unsaved or draft [`SmartAlbumQuery`].
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if the query fails.
    pub fn count_smart_album_matches(&self, query: &SmartAlbumQuery) -> Result<usize, DbError> {
        self.count_query(&query.to_query_expr())
    }

    /// Rename a saved Smart Album by ID.
    ///
    /// # Errors
    ///
    /// Returns [`DbError::InvalidInput`] if blank or [`DbError::NotFound`] if missing.
    pub fn rename_smart_album(&self, id: i64, new_name: &str) -> Result<(), DbError> {
        let clean = new_name.trim();
        if clean.is_empty() {
            return Err(DbError::InvalidInput(
                "Smart Album name cannot be empty".to_string(),
            ));
        }
        let changed = self.conn.execute(
            "UPDATE smart_albums SET name = ?1 WHERE id = ?2",
            params![clean, id],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound(id));
        }
        Ok(())
    }

    /// Update a saved Smart Album's name and query.
    ///
    /// # Errors
    ///
    /// Returns [`DbError`] if invalid input, missing ID, or SQLite error.
    pub fn update_smart_album(
        &self,
        id: i64,
        name: &str,
        query: &SmartAlbumQuery,
    ) -> Result<(), DbError> {
        let clean = name.trim();
        if clean.is_empty() {
            return Err(DbError::InvalidInput(
                "Smart Album name cannot be empty".to_string(),
            ));
        }
        let json = serde_json::to_string(query)
            .map_err(|err| DbError::InvalidInput(format!("serialize smart album: {err}")))?;
        let changed = self.conn.execute(
            "UPDATE smart_albums SET name = ?1, query_json = ?2 WHERE id = ?3",
            params![clean, json, id],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound(id));
        }
        Ok(())
    }

    /// Delete a saved Smart Album by ID.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if deletion fails.
    pub fn delete_smart_album(&self, id: i64) -> Result<(), DbError> {
        self.conn
            .execute("DELETE FROM smart_albums WHERE id = ?1", [id])?;
        Ok(())
    }
}
