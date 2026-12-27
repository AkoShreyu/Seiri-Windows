//! `MediaQuery` SQL, tag prefix autocomplete, and CLIP cosine similarity.

use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, params, params_from_iter, types::Value};

use seiri_core::{QueryExpr, TagCategory, normalize_tag_name};

use crate::crud::{bytes_to_f32s, read_media};
use crate::{DbError, LibraryDb};

/// One autocomplete row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagHit {
    pub name: String,
    pub category: TagCategory,
    pub use_count: i64,
}

/// Rich autocomplete suggestion including optional alias provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagSuggestion {
    pub name: String,
    pub category: TagCategory,
    pub use_count: i64,
    pub alias_match: Option<String>,
}

/// One row in the Tags Explorer directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagExplorerRow {
    pub name: String,
    pub category: TagCategory,
    pub use_count: i64,
    pub alias_count: i64,
    pub implication_count: i64,
}

/// One nearest-neighbour hit. `score` is cosine similarity in `-1..=1`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimilarHit {
    pub media_id: i64,
    pub score: f32,
}

impl LibraryDb {
    /// Compile `expr` to a SQL boolean expression over the `media` row alias.
    pub fn compile_query(&self, expr: &QueryExpr) -> Result<(String, Vec<Value>), DbError> {
        let mut sql = String::new();
        let mut params = Vec::new();
        write_expr(&self.conn, expr, &mut sql, &mut params)?;
        Ok((sql, params))
    }

    pub fn search(
        &self,
        expr: &QueryExpr,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<seiri_core::MediaItem>, DbError> {
        let (filter, mut params) = self.compile_query(expr)?;
        let sql = format!(
            "SELECT {MEDIA_SELECT} FROM media WHERE is_missing = 0 AND ({filter})
             ORDER BY taken_at DESC, id DESC LIMIT ? OFFSET ?"
        );
        params.push(Value::Integer(limit.max(0)));
        params.push(Value::Integer(offset.max(0)));
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(params_from_iter(params.iter()))?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            items.push(read_media(row)?);
        }
        Ok(items)
    }

    /// Count present media rows matching `expr`.
    ///
    /// # Errors
    ///
    /// Returns a SQLite error if compiling or running the query fails.
    pub fn count_query(&self, expr: &QueryExpr) -> Result<usize, DbError> {
        let (filter, params) = self.compile_query(expr)?;
        let sql = format!("SELECT COUNT(*) FROM media WHERE is_missing = 0 AND ({filter})");
        let count: i64 = self
            .conn
            .query_row(&sql, params_from_iter(params.iter()), |row| row.get(0))?;
        Ok(usize::try_from(count.max(0)).unwrap_or(0))
    }

    pub fn suggest_tags(&self, prefix: &str, limit: i64) -> Result<Vec<TagHit>, DbError> {
        let needle = normalize_prefix(prefix);
        let pattern = format!("{}%", escape_like(&needle));
        let mut stmt = self.conn.prepare(
            "SELECT name, category, use_count FROM tags
             WHERE name LIKE ?1 ESCAPE '\\'
             ORDER BY CASE WHEN name = ?2 THEN 0 ELSE 1 END, use_count DESC, name ASC
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![pattern, needle, limit.max(0)], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut hits = Vec::new();
        for row in rows {
            let (name, category, use_count) = row?;
            let Some(category) = TagCategory::parse(&category) else {
                continue;
            };
            hits.push(TagHit {
                name,
                category,
                use_count,
            });
        }
        Ok(hits)
    }

    /// Prefix autocomplete checking both canonical tags and `tag_aliases`, optionally restricted by category.
    pub fn suggest_tags_rich(
        &self,
        prefix: &str,
        category_filter: Option<TagCategory>,
        limit: i64,
    ) -> Result<Vec<TagSuggestion>, DbError> {
        let needle = normalize_prefix(prefix);
        if needle.is_empty() || limit <= 0 {
            return Ok(Vec::new());
        }
        let pattern = format!("{}%", escape_like(&needle));
        let cat_str = category_filter.map(|c| c.as_str().to_string());

        let mut direct_stmt = self.conn.prepare(
            "SELECT name, category, use_count FROM tags
             WHERE name LIKE ?1 ESCAPE '\\'
               AND (?2 IS NULL OR category = ?2)
             ORDER BY CASE WHEN name = ?3 THEN 0 ELSE 1 END, use_count DESC, name ASC
             LIMIT ?4",
        )?;
        let direct_rows =
            direct_stmt.query_map(params![pattern, cat_str, needle, limit], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?;

        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        for row in direct_rows {
            let (name, category, use_count) = row?;
            let Some(category) = TagCategory::parse(&category) else {
                continue;
            };
            if seen.insert(name.clone()) {
                out.push(TagSuggestion {
                    name,
                    category,
                    use_count,
                    alias_match: None,
                });
            }
        }

        if (out.len() as i64) < limit {
            let remaining = limit - out.len() as i64;
            let mut alias_stmt = self.conn.prepare(
                "SELECT a.alias_name, t.name, t.category, t.use_count
                 FROM tag_aliases a
                 JOIN tags t ON t.name = a.canonical_name
                 WHERE a.alias_name LIKE ?1 ESCAPE '\\'
                   AND (?2 IS NULL OR t.category = ?2)
                 ORDER BY CASE WHEN a.alias_name = ?3 THEN 0 ELSE 1 END, t.use_count DESC, t.name ASC
                 LIMIT ?4",
            )?;
            let alias_rows =
                alias_stmt.query_map(params![pattern, cat_str, needle, remaining * 2], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                })?;
            for row in alias_rows {
                let (alias_name, name, category, use_count) = row?;
                let Some(category) = TagCategory::parse(&category) else {
                    continue;
                };
                if seen.insert(name.clone()) {
                    out.push(TagSuggestion {
                        name,
                        category,
                        use_count,
                        alias_match: Some(alias_name),
                    });
                    if out.len() as i64 >= limit {
                        break;
                    }
                }
            }
        }

        Ok(out)
    }

    /// List tags for the Tags Explorer directory with alias & implication badge counts.
    pub fn browse_tags(
        &self,
        filter: &str,
        category_filter: Option<TagCategory>,
        limit: i64,
    ) -> Result<Vec<TagExplorerRow>, DbError> {
        let needle = normalize_prefix(filter);
        let cat_str = category_filter.map(|c| c.as_str().to_string());
        let like_pattern = if needle.is_empty() {
            None
        } else {
            Some(format!("%{}%", escape_like(needle.trim())))
        };

        let mut alias_counts: std::collections::HashMap<String, i64> =
            std::collections::HashMap::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT canonical_name, COUNT(*) FROM tag_aliases GROUP BY canonical_name",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            for row in rows {
                let (name, count) = row?;
                alias_counts.insert(name, count);
            }
        }

        let mut impl_counts: std::collections::HashMap<String, i64> =
            std::collections::HashMap::new();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT antecedent, COUNT(*) FROM tag_implications GROUP BY antecedent")?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            for row in rows {
                let (name, count) = row?;
                *impl_counts.entry(name).or_insert(0) += count;
            }
        }
        {
            let mut stmt = self
                .conn
                .prepare("SELECT consequent, COUNT(*) FROM tag_implications GROUP BY consequent")?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            for row in rows {
                let (name, count) = row?;
                *impl_counts.entry(name).or_insert(0) += count;
            }
        }

        let mut stmt = self.conn.prepare(
            "SELECT name, category, use_count FROM tags
             WHERE (?1 IS NULL OR name LIKE ?1 ESCAPE '\\')
               AND (?2 IS NULL OR category = ?2)
             ORDER BY use_count DESC, name ASC
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![like_pattern, cat_str, limit.max(0)], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (name, cat, use_count) = row?;
            let Some(category) = TagCategory::parse(&cat) else {
                continue;
            };
            let alias_count = alias_counts.get(&name).copied().unwrap_or(0);
            let implication_count = impl_counts.get(&name).copied().unwrap_or(0);
            out.push(TagExplorerRow {
                name,
                category,
                use_count,
                alias_count,
                implication_count,
            });
        }
        Ok(out)
    }

    /// Return the first stored embedding vector for `media_id`, if any.
    pub fn first_embedding_for_media(
        &self,
        media_id: i64,
    ) -> Result<Option<(String, Vec<f32>)>, DbError> {
        let row: Option<(String, Vec<u8>)> = self
            .conn
            .query_row(
                "SELECT model_id, vector FROM embeddings WHERE media_id = ?1 LIMIT 1",
                [media_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row.map(|(model, bytes)| (model, bytes_to_f32s(&bytes))))
    }

    pub fn similar(
        &self,
        model_id: &str,
        query: &[f32],
        limit: usize,
        exclude_media_id: Option<i64>,
    ) -> Result<Vec<SimilarHit>, DbError> {
        if query.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare("SELECT media_id, vector FROM embeddings WHERE model_id = ?1")?;
        let rows = stmt.query_map(params![model_id], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
        })?;
        let mut hits = Vec::new();
        for row in rows {
            let (media_id, bytes) = row?;
            if exclude_media_id == Some(media_id) {
                continue;
            }
            let vector = bytes_to_f32s(&bytes);
            if vector.len() != query.len() {
                continue;
            }
            hits.push(SimilarHit {
                media_id,
                score: cosine(query, &vector),
            });
        }
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.media_id.cmp(&b.media_id))
        });
        hits.truncate(limit);
        Ok(hits)
    }
}

const MEDIA_SELECT: &str = "id, folder_id, rel_path, file_name, ext, kind, byte_size, width, height, \
duration_ms, content_hash, mtime_utc, taken_at, added_at, is_favorite, is_missing, sidecar_rel, \
sidecar_mtime, tag_count, tagged_at, thumb_rel, rating, tag_error, color_bucket";

fn write_expr(
    conn: &rusqlite::Connection,
    expr: &QueryExpr,
    sql: &mut String,
    params: &mut Vec<Value>,
) -> Result<(), DbError> {
    match expr {
        QueryExpr::And(parts) => write_join(conn, parts, " AND ", "1", sql, params),
        QueryExpr::Or(parts) => write_join(conn, parts, " OR ", "0", sql, params),
        QueryExpr::Not(inner) => {
            sql.push_str("NOT (");
            write_expr(conn, inner, sql, params)?;
            sql.push(')');
            Ok(())
        }
        QueryExpr::Tag {
            name,
            category,
            min_confidence,
            expand_implications,
        } => write_names(
            conn,
            &NameFilter {
                raw_name: name,
                category: category.as_ref(),
                min_confidence: *min_confidence,
                expand: *expand_implications,
                wildcard: false,
            },
            sql,
            params,
        ),
        QueryExpr::TagWildcard {
            pattern,
            category,
            min_confidence,
        } => write_names(
            conn,
            &NameFilter {
                raw_name: pattern,
                category: category.as_ref(),
                min_confidence: *min_confidence,
                expand: false,
                wildcard: true,
            },
            sql,
            params,
        ),
        QueryExpr::Rating(rating) => {
            sql.push_str(
                "(LOWER(IFNULL(media.rating, '')) = ? OR EXISTS (
                    SELECT 1 FROM media_tags mt
                    JOIN tags t ON t.id = mt.tag_id
                    WHERE mt.media_id = media.id AND t.category = 'rating' AND t.name = ?
                ))",
            );
            let name = rating.as_str().to_string();
            params.push(Value::Text(name.clone()));
            params.push(Value::Text(name));
            Ok(())
        }
        QueryExpr::Kind(kind) => {
            sql.push_str("media.kind = ?");
            params.push(Value::Text(kind.as_str().to_string()));
            Ok(())
        }
        QueryExpr::Animated => {
            sql.push_str("(media.kind = 'image' AND LOWER(media.ext) IN ('gif', 'webp'))");
            Ok(())
        }
        QueryExpr::Favorite(favorite) => {
            sql.push_str("media.is_favorite = ?");
            params.push(Value::Integer(i64::from(*favorite)));
            Ok(())
        }
        QueryExpr::Untagged => {
            sql.push_str("media.tag_count = 0");
            Ok(())
        }
        QueryExpr::FolderPrefix(prefix) => {
            sql.push_str(
                "(media.rel_path = ? OR media.rel_path LIKE ? ESCAPE '\\' OR media.rel_path LIKE ? ESCAPE '\\')",
            );
            params.push(Value::Text(prefix.clone()));
            params.push(Value::Text(format!("{}/%", escape_like(prefix))));
            params.push(Value::Text(format!("{}\\%", escape_like(prefix))));
            Ok(())
        }
        QueryExpr::ColorBucket(bucket) => {
            sql.push_str("LOWER(IFNULL(media.color_bucket, '')) = ?");
            params.push(Value::Text(bucket.to_ascii_lowercase()));
            Ok(())
        }
        QueryExpr::TextFilename(text) => {
            sql.push_str("INSTR(LOWER(media.file_name), LOWER(?)) > 0");
            params.push(Value::Text(text.clone()));
            Ok(())
        }
    }
}

fn write_join(
    conn: &rusqlite::Connection,
    parts: &[QueryExpr],
    sep: &str,
    empty: &str,
    sql: &mut String,
    params: &mut Vec<Value>,
) -> Result<(), DbError> {
    if parts.is_empty() {
        sql.push_str(empty);
        return Ok(());
    }
    sql.push('(');
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            sql.push_str(sep);
        }
        write_expr(conn, part, sql, params)?;
    }
    sql.push(')');
    Ok(())
}

struct NameFilter<'a> {
    raw_name: &'a str,
    category: Option<&'a TagCategory>,
    min_confidence: Option<f32>,
    expand: bool,
    wildcard: bool,
}

fn write_names(
    conn: &rusqlite::Connection,
    filter: &NameFilter<'_>,
    sql: &mut String,
    params: &mut Vec<Value>,
) -> Result<(), DbError> {
    let name = normalize_tag_name(filter.raw_name);
    if name.is_empty() {
        sql.push('0');
        return Ok(());
    }
    sql.push_str(
        "EXISTS (SELECT 1 FROM media_tags mt JOIN tags t ON t.id = mt.tag_id WHERE mt.media_id = media.id AND ",
    );
    if filter.wildcard {
        sql.push_str("t.name LIKE ? ESCAPE '\\'");
        params.push(Value::Text(wildcard_to_like(&name)));
    } else {
        let names = resolve_names(conn, &name, filter.expand)?;
        if names.is_empty() {
            sql.push_str("0)");
            return Ok(());
        }
        sql.push_str("t.name IN (");
        for (index, resolved) in names.iter().enumerate() {
            if index > 0 {
                sql.push_str(", ");
            }
            sql.push('?');
            params.push(Value::Text(resolved.clone()));
        }
        sql.push(')');
    }
    if let Some(category) = filter.category {
        sql.push_str(" AND t.category = ?");
        params.push(Value::Text(category.as_str().to_string()));
    }
    if let Some(confidence) = filter.min_confidence {
        sql.push_str(" AND (mt.confidence IS NULL OR mt.confidence >= ?)");
        params.push(Value::Real(f64::from(confidence)));
    }
    sql.push(')');
    Ok(())
}

fn resolve_names(
    conn: &rusqlite::Connection,
    name: &str,
    expand: bool,
) -> Result<Vec<String>, DbError> {
    let canonical = lookup_alias(conn, name)?.unwrap_or_else(|| name.to_string());
    let mut names = BTreeSet::new();
    names.insert(name.to_string());
    names.insert(canonical.clone());
    if expand {
        let mut frontier = vec![canonical];
        let mut steps = 0usize;
        while let Some(current) = frontier.pop() {
            steps += 1;
            if steps > 4096 {
                break;
            }
            for antecedent in lookup_antecedents(conn, &current)? {
                if names.insert(antecedent.clone()) {
                    frontier.push(antecedent);
                }
            }
        }
    }
    Ok(names.into_iter().collect())
}

fn lookup_alias(conn: &rusqlite::Connection, alias: &str) -> Result<Option<String>, DbError> {
    conn.query_row(
        "SELECT canonical_name FROM tag_aliases WHERE alias_name = ?1",
        [alias],
        |row| row.get(0),
    )
    .optional()
    .map_err(DbError::from)
}

fn lookup_antecedents(
    conn: &rusqlite::Connection,
    consequent: &str,
) -> Result<Vec<String>, DbError> {
    let mut stmt = conn.prepare("SELECT antecedent FROM tag_implications WHERE consequent = ?1")?;
    let rows = stmt.query_map([consequent], |row| row.get(0))?;
    let mut names = Vec::new();
    for name in rows {
        names.push(name?);
    }
    Ok(names)
}

fn normalize_prefix(prefix: &str) -> String {
    let replaced = prefix.trim_start().replace('_', " ");
    let mut out = String::with_capacity(replaced.len());
    let mut pending_space = false;
    for ch in replaced.chars() {
        if ch.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        for lower in ch.to_lowercase() {
            out.push(lower);
        }
    }
    if replaced.ends_with(char::is_whitespace) && !out.is_empty() {
        out.push(' ');
    }
    out
}

fn escape_like(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn wildcard_to_like(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    for ch in pattern.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            '*' => out.push('%'),
            '?' => out.push('_'),
            other => out.push(other),
        }
    }
    out
}

fn cosine(left: &[f32], right: &[f32]) -> f32 {
    let mut dot = 0.0f32;
    let mut left_norm = 0.0f32;
    let mut right_norm = 0.0f32;
    for (a, b) in left.iter().zip(right.iter()) {
        dot += a * b;
        left_norm += a * a;
        right_norm += b * b;
    }
    if left_norm == 0.0 || right_norm == 0.0 {
        0.0
    } else {
        dot / (left_norm.sqrt() * right_norm.sqrt())
    }
}
