//! v6 DDL and the non-destructive Legacy v5 → v6 migration.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension};

use crate::{DbError, backup_file};

/// What [`prepare`] did to the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationKind {
    Created,
    AlreadyLatest,
    MigratedFromV7,
    MigratedFromV6,
    MigratedFromV5,
}

const SCHEMA_V7: &str = r#"
CREATE TABLE IF NOT EXISTS library_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS folders (
    id                INTEGER PRIMARY KEY,
    root_path         TEXT NOT NULL UNIQUE,
    label             TEXT,
    last_rescanned_at TEXT
);
CREATE TABLE IF NOT EXISTS media (
    id            INTEGER PRIMARY KEY,
    folder_id     INTEGER REFERENCES folders(id),
    rel_path      TEXT NOT NULL UNIQUE,
    file_name     TEXT NOT NULL,
    ext           TEXT NOT NULL,
    kind          TEXT NOT NULL,
    byte_size     INTEGER NOT NULL,
    width         INTEGER,
    height        INTEGER,
    duration_ms   INTEGER,
    content_hash  TEXT,
    mtime_utc     TEXT NOT NULL,
    taken_at      TEXT,
    added_at      TEXT NOT NULL,
    is_favorite   INTEGER NOT NULL DEFAULT 0,
    is_missing    INTEGER NOT NULL DEFAULT 0,
    sidecar_rel   TEXT,
    sidecar_mtime TEXT,
    tag_count     INTEGER NOT NULL DEFAULT 0,
    tagged_at     TEXT,
    thumb_rel     TEXT,
    rating        TEXT,
    tag_error     TEXT,
    color_bucket  TEXT,
    perceptual_hash INTEGER,
    seiri_mtime   TEXT,
    tag_ignored   INTEGER NOT NULL DEFAULT 0,
    is_animated   INTEGER
);
CREATE TABLE IF NOT EXISTS tags (
    id        INTEGER PRIMARY KEY,
    name      TEXT NOT NULL UNIQUE,
    category  TEXT NOT NULL DEFAULT 'general',
    use_count INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS media_tags (
    media_id   INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
    tag_id     INTEGER NOT NULL REFERENCES tags(id),
    source     TEXT NOT NULL CHECK (source IN ('manual', 'sidecar', 'model')),
    model_id   TEXT,
    confidence REAL,
    PRIMARY KEY (media_id, tag_id, source)
);
CREATE TABLE IF NOT EXISTS tag_aliases (
    alias_name     TEXT PRIMARY KEY,
    canonical_name TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS tag_implications (
    antecedent TEXT NOT NULL,
    consequent TEXT NOT NULL,
    PRIMARY KEY (antecedent, consequent)
);
CREATE TABLE IF NOT EXISTS embeddings (
    media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
    model_id TEXT NOT NULL,
    dim      INTEGER NOT NULL,
    vector   BLOB NOT NULL,
    PRIMARY KEY (media_id, model_id)
);
CREATE TABLE IF NOT EXISTS tag_failures (
    media_id  INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
    reason    TEXT NOT NULL,
    failed_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS ignored_duplicate_pairs (
    media_id_a INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
    media_id_b INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
    ignored_at TEXT NOT NULL,
    PRIMARY KEY (media_id_a, media_id_b),
    CHECK (media_id_a < media_id_b)
);
CREATE TABLE IF NOT EXISTS smart_albums (
    id         INTEGER PRIMARY KEY,
    name       TEXT NOT NULL UNIQUE,
    query_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS media_captions (
    media_id   INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
    model_id   TEXT NOT NULL,
    kind       TEXT NOT NULL CHECK (kind IN ('caption', 'transcript')),
    text       TEXT NOT NULL,
    lang       TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (media_id, model_id, kind)
);
CREATE INDEX IF NOT EXISTS ix_media_taken ON media(taken_at);
CREATE INDEX IF NOT EXISTS ix_media_kind ON media(kind);
CREATE INDEX IF NOT EXISTS ix_media_rel ON media(rel_path);
CREATE INDEX IF NOT EXISTS ix_media_hash ON media(content_hash);
CREATE INDEX IF NOT EXISTS ix_media_phash ON media(perceptual_hash);
CREATE INDEX IF NOT EXISTS ix_media_folder ON media(folder_id);
CREATE INDEX IF NOT EXISTS ix_media_missing ON media(is_missing);
CREATE INDEX IF NOT EXISTS ix_media_folder_missing_tags ON media(folder_id, is_missing, tag_count);
CREATE INDEX IF NOT EXISTS ix_media_folder_missing_ignored_tags ON media(folder_id, is_missing, tag_ignored, tag_count);
CREATE INDEX IF NOT EXISTS ix_media_folder_missing_rel ON media(folder_id, is_missing, rel_path);
CREATE INDEX IF NOT EXISTS ix_mt_tag ON media_tags(tag_id);
CREATE INDEX IF NOT EXISTS ix_mt_media ON media_tags(media_id);
CREATE INDEX IF NOT EXISTS ix_mt_source_model_media ON media_tags(source, model_id, media_id);
CREATE INDEX IF NOT EXISTS ix_tags_cat_use ON tags(category, use_count DESC, name ASC);
CREATE INDEX IF NOT EXISTS ix_alias_canonical ON tag_aliases(canonical_name);
CREATE INDEX IF NOT EXISTS ix_impl_consequent ON tag_implications(consequent);
CREATE INDEX IF NOT EXISTS ix_impl_antecedent ON tag_implications(antecedent);
CREATE INDEX IF NOT EXISTS ix_tag_failures_at ON tag_failures(failed_at DESC);
CREATE INDEX IF NOT EXISTS ix_media_captions_media ON media_captions(media_id);
"#;

pub(crate) fn prepare(conn: &Connection, path: Option<&Path>) -> Result<MigrationKind, DbError> {
    let version = schema_version(conn)?;
    if version >= 8 {
        ensure_folder_columns(conn)?;
        ensure_media_columns(conn)?;
        conn.execute_batch(SCHEMA_V7)?;
        return Ok(MigrationKind::AlreadyLatest);
    }
    if version == 7 {
        ensure_folder_columns(conn)?;
        ensure_media_columns(conn)?;
        conn.execute_batch(SCHEMA_V7)?;
        set_version(conn, 8)?;
        return Ok(MigrationKind::MigratedFromV7);
    }
    if version == 6 {
        let had_failures_table = table_exists(conn, "tag_failures")?;
        ensure_folder_columns(conn)?;
        ensure_media_columns(conn)?;
        conn.execute_batch(SCHEMA_V7)?;
        if !had_failures_table {
            backfill_tag_failures(conn)?;
        }
        set_version(conn, 8)?;
        return Ok(MigrationKind::MigratedFromV6);
    }
    if version == 0 && !table_exists(conn, "media")? {
        conn.execute_batch(SCHEMA_V7)?;
        set_version(conn, 8)?;
        return Ok(MigrationKind::Created);
    }
    if let Some(path) = path {
        let _backup = backup_file(conn, path)?;
    }
    migrate_v5_to_v6(conn)?;
    ensure_folder_columns(conn)?;
    ensure_media_columns(conn)?;
    conn.execute_batch(SCHEMA_V7)?;
    set_version(conn, 8)?;
    Ok(MigrationKind::MigratedFromV5)
}

pub(crate) fn schema_version(conn: &Connection) -> Result<i64, DbError> {
    if !table_exists(conn, "library_meta")? {
        return Ok(if table_exists(conn, "media")? { 5 } else { 0 });
    }
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM library_meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value.and_then(|text| text.parse().ok()).unwrap_or(0))
}

fn set_version(conn: &Connection, version: i64) -> Result<(), DbError> {
    conn.execute(
        "INSERT INTO library_meta (key, value) VALUES ('schema_version', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [version.to_string()],
    )?;
    Ok(())
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool, DbError> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [name],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

fn column_names(conn: &Connection, table: &str) -> Result<Vec<String>, DbError> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
    let mut names = Vec::new();
    for name in rows {
        names.push(name?);
    }
    Ok(names)
}

fn migrate_v5_to_v6(conn: &Connection) -> Result<(), DbError> {
    conn.pragma_update(None, "foreign_keys", "OFF")?;
    let tx = conn.unchecked_transaction()?;
    ensure_media_columns(&tx)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS folders (
            id INTEGER PRIMARY KEY,
            root_path TEXT NOT NULL UNIQUE,
            label TEXT
        );
        CREATE TABLE IF NOT EXISTS tag_aliases (
            alias_name TEXT PRIMARY KEY,
            canonical_name TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS tag_implications (
            antecedent TEXT NOT NULL,
            consequent TEXT NOT NULL,
            PRIMARY KEY (antecedent, consequent)
        );
        CREATE TABLE IF NOT EXISTS embeddings (
            media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
            model_id TEXT NOT NULL,
            dim INTEGER NOT NULL,
            vector BLOB NOT NULL,
            PRIMARY KEY (media_id, model_id)
        );
        CREATE TABLE IF NOT EXISTS tag_failures (
            media_id  INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
            reason    TEXT NOT NULL,
            failed_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS ignored_duplicate_pairs (
            media_id_a INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
            media_id_b INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
            ignored_at TEXT NOT NULL,
            PRIMARY KEY (media_id_a, media_id_b),
            CHECK (media_id_a < media_id_b)
        );
        CREATE TABLE IF NOT EXISTS smart_albums (
            id         INTEGER PRIMARY KEY,
            name       TEXT NOT NULL UNIQUE,
            query_json TEXT NOT NULL,
            created_at TEXT NOT NULL
        );",
    )?;
    rebuild_media_tags(&tx)?;
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS ix_media_taken ON media(taken_at);
         CREATE INDEX IF NOT EXISTS ix_media_kind ON media(kind);
         CREATE INDEX IF NOT EXISTS ix_media_rel ON media(rel_path);
         CREATE INDEX IF NOT EXISTS ix_media_hash ON media(content_hash);
         CREATE INDEX IF NOT EXISTS ix_media_phash ON media(perceptual_hash);
         CREATE INDEX IF NOT EXISTS ix_media_folder ON media(folder_id);
         CREATE INDEX IF NOT EXISTS ix_media_missing ON media(is_missing);
         CREATE INDEX IF NOT EXISTS ix_media_folder_missing_tags ON media(folder_id, is_missing, tag_count);
CREATE INDEX IF NOT EXISTS ix_media_folder_missing_ignored_tags ON media(folder_id, is_missing, tag_ignored, tag_count);
         CREATE INDEX IF NOT EXISTS ix_mt_tag ON media_tags(tag_id);
         CREATE INDEX IF NOT EXISTS ix_mt_media ON media_tags(media_id);
         CREATE INDEX IF NOT EXISTS ix_mt_source_model_media ON media_tags(source, model_id, media_id);
         CREATE INDEX IF NOT EXISTS ix_tags_cat_use ON tags(category, use_count DESC, name ASC);
         CREATE INDEX IF NOT EXISTS ix_alias_canonical ON tag_aliases(canonical_name);
         CREATE INDEX IF NOT EXISTS ix_impl_consequent ON tag_implications(consequent);
         CREATE INDEX IF NOT EXISTS ix_impl_antecedent ON tag_implications(antecedent);
         CREATE INDEX IF NOT EXISTS ix_tag_failures_at ON tag_failures(failed_at DESC);",
    )?;
    backfill_tag_failures(&tx)?;
    set_version(&tx, 6)?;
    tx.commit()?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(())
}

fn backfill_tag_failures(conn: &Connection) -> Result<(), DbError> {
    conn.execute(
        "INSERT OR IGNORE INTO tag_failures (media_id, reason, failed_at)
         SELECT id, tag_error, COALESCE(tagged_at, added_at)
         FROM media
         WHERE tag_error IS NOT NULL AND length(trim(tag_error)) > 0",
        [],
    )?;
    Ok(())
}

fn ensure_folder_columns(conn: &Connection) -> Result<(), DbError> {
    if !table_exists(conn, "folders")? {
        return Ok(());
    }
    let have = column_names(conn, "folders")?;
    if !have
        .iter()
        .any(|column| column.eq_ignore_ascii_case("last_rescanned_at"))
    {
        conn.execute("ALTER TABLE folders ADD COLUMN last_rescanned_at TEXT", [])?;
    }
    Ok(())
}

fn ensure_media_columns(conn: &Connection) -> Result<(), DbError> {
    let have = column_names(conn, "media")?;
    for (name, ddl) in [
        ("folder_id", "INTEGER"),
        ("sidecar_mtime", "TEXT"),
        ("tag_error", "TEXT"),
        ("color_bucket", "TEXT"),
        ("perceptual_hash", "INTEGER"),
        ("seiri_mtime", "TEXT"),
        ("tag_ignored", "INTEGER NOT NULL DEFAULT 0"),
        ("is_animated", "INTEGER"),
    ] {
        if !have.iter().any(|column| column.eq_ignore_ascii_case(name)) {
            conn.execute(&format!("ALTER TABLE media ADD COLUMN {name} {ddl}"), [])?;
        }
    }
    Ok(())
}

fn rebuild_media_tags(conn: &Connection) -> Result<(), DbError> {
    let columns = column_names(conn, "media_tags")?;
    let has = |name: &str| {
        columns
            .iter()
            .any(|column| column.eq_ignore_ascii_case(name))
    };
    let source_expr = if has("source") {
        "CASE
            WHEN lower(mt.source) = 'manual' THEN 'manual'
            WHEN lower(mt.source) = 'model' THEN 'model'
            WHEN lower(mt.source) = 'sidecar'
                 AND (m.sidecar_rel IS NULL OR length(trim(m.sidecar_rel)) = 0) THEN 'manual'
            WHEN lower(mt.source) = 'sidecar' THEN 'sidecar'
            ELSE 'sidecar'
         END"
    } else {
        "'sidecar'"
    };
    let model_expr = if has("model_id") {
        "mt.model_id"
    } else {
        "NULL"
    };
    let confidence_expr = if has("confidence") {
        "mt.confidence"
    } else {
        "NULL"
    };
    let sql = format!(
        "DROP TABLE IF EXISTS media_tags_v6;
         CREATE TABLE media_tags_v6 (
            media_id   INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
            tag_id     INTEGER NOT NULL REFERENCES tags(id),
            source     TEXT NOT NULL CHECK (source IN ('manual', 'sidecar', 'model')),
            model_id   TEXT,
            confidence REAL,
            PRIMARY KEY (media_id, tag_id, source)
         );
         INSERT INTO media_tags_v6 (media_id, tag_id, source, model_id, confidence)
         SELECT mt.media_id, mt.tag_id, {source_expr}, {model_expr}, {confidence_expr}
         FROM media_tags mt
         JOIN media m ON m.id = mt.media_id;
         DROP TABLE media_tags;
         ALTER TABLE media_tags_v6 RENAME TO media_tags;"
    );
    conn.execute_batch(&sql)?;
    Ok(())
}
