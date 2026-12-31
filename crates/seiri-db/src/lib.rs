//! SQLite v6 library index: WAL, media/tag/embedding CRUD, distinct tag sources,
//! Danbooru aliases and implications, Legacy v5 migration, and `MediaQuery` SQL.

mod crud;
mod dashboard;
mod dir_tree;
mod duplicates;
mod schema;
mod search;
mod similarity;
mod smart_albums;

pub use crud::{
    CaptionKind, FolderRecord, FolderStats, LibraryCounts, MediaCaptionRecord, MediaStamp,
    ScoredTag, TagLink, dedup_tag_links,
};
pub use dashboard::{
    FolderCoverage, OlderModelItem, RatingDistribution, TagFailureRecord, TaggingDashboardItem,
    TaggingItemStatus, TaggingListFilter,
};
pub use dir_tree::{DirTreeNode, FolderDirectoryTree};
pub use duplicates::{
    DuplicateItem, ExactDuplicateGroup, NearDuplicateGroup, PendingPhashItem,
    cluster_near_duplicates, compare_best_pick, phash_distance, similarity_percent, sort_best_pick,
};
pub use schema::MigrationKind;
pub use search::{SimilarHit, TagExplorerRow, TagHit, TagSuggestion};
pub use similarity::{
    EmbeddingCoverage, EmbeddingEntry, SimilarImageGroup, cluster_similar_embeddings,
};
pub use smart_albums::{
    SmartAlbumChip, SmartAlbumChipMode, SmartAlbumMediaType, SmartAlbumQuery, SmartAlbumRecord,
    SmartAlbumSummary,
};

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::Connection;

/// Errors from the library database.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("backup {path}: {message}")]
    Backup { path: String, message: String },
    #[error("unknown media kind `{0}`")]
    UnknownKind(String),
    #[error("unknown tag category `{0}`")]
    UnknownCategory(String),
    #[error("unknown tag source `{0}`")]
    UnknownSource(String),
    #[error("empty tag name")]
    EmptyTag,
    #[error("{0}")]
    InvalidInput(String),
    #[error("media {0} was not found")]
    NotFound(i64),
}

/// Open library database. File opens migrate Legacy v5 to v6 after a backup.
pub struct LibraryDb {
    conn: Connection,
}

impl LibraryDb {
    pub fn open(path: &Path) -> Result<Self, DbError> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).map_err(|err| DbError::Backup {
                path: parent.display().to_string(),
                message: err.to_string(),
            })?;
        }
        for attempt in 0..8 {
            let conn = Connection::open(path)?;
            match configure(&conn).and_then(|()| schema::prepare(&conn, Some(path))) {
                Ok(_) => return Ok(Self { conn }),
                Err(err) if is_busy(&err) && attempt < 7 => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(err) => return Err(err),
            }
        }
        unreachable!("loop returns on final attempt")
    }

    pub fn open_in_memory() -> Result<Self, DbError> {
        let conn = Connection::open_in_memory()?;
        configure(&conn)?;
        schema::prepare(&conn, None)?;
        Ok(Self { conn })
    }

    #[must_use]
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Run `body` in one `BEGIN IMMEDIATE` SQLite transaction so SQLite's
    /// `busy_timeout` waits cleanly for concurrent writers without immediate
    /// `SQLITE_BUSY` read-to-write upgrade errors. `Err` rolls back.
    ///
    /// # Errors
    ///
    /// Returns the body's error, or a SQLite error if the transaction cannot start or commit.
    pub fn in_transaction<T>(
        &self,
        body: impl FnOnce(&Self) -> Result<T, DbError>,
    ) -> Result<T, DbError> {
        let guard = ImmediateTx::begin(&self.conn)?;
        match body(self) {
            Ok(value) => {
                guard.commit()?;
                Ok(value)
            }
            Err(err) => Err(err),
        }
    }
}

struct ImmediateTx<'conn> {
    conn: &'conn Connection,
    committed: bool,
}

impl<'conn> ImmediateTx<'conn> {
    fn begin(conn: &'conn Connection) -> Result<Self, DbError> {
        conn.execute_batch("BEGIN IMMEDIATE")?;
        Ok(Self {
            conn,
            committed: false,
        })
    }

    fn commit(mut self) -> Result<(), DbError> {
        self.conn.execute_batch("COMMIT")?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for ImmediateTx<'_> {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.conn.execute_batch("ROLLBACK");
        }
    }
}

fn is_busy(err: &DbError) -> bool {
    matches!(
        err,
        DbError::Sqlite(rusqlite::Error::SqliteFailure(inner, _))
            if matches!(
                inner.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            )
    )
}

fn configure(conn: &Connection) -> Result<(), DbError> {
    conn.busy_timeout(Duration::from_millis(5000))?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    let _mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    Ok(())
}

pub(crate) fn backup_file(src: &Connection, db_path: &Path) -> Result<PathBuf, DbError> {
    let backup_path = v5_backup_path(db_path);
    if backup_path.exists() {
        return Ok(backup_path);
    }
    if let Some(parent) = backup_path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| DbError::Backup {
            path: backup_path.display().to_string(),
            message: err.to_string(),
        })?;
    }
    let mut dest = Connection::open(&backup_path).map_err(|err| DbError::Backup {
        path: backup_path.display().to_string(),
        message: err.to_string(),
    })?;
    let backup = rusqlite::backup::Backup::new(src, &mut dest).map_err(|err| DbError::Backup {
        path: backup_path.display().to_string(),
        message: err.to_string(),
    })?;
    backup
        .run_to_completion(64, Duration::from_millis(5), None)
        .map_err(|err| DbError::Backup {
            path: backup_path.display().to_string(),
            message: err.to_string(),
        })?;
    Ok(backup_path)
}

pub(crate) fn v5_backup_path(db_path: &Path) -> PathBuf {
    let mut name = db_path
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("library.db"))
        .to_os_string();
    name.push(".v5.bak");
    db_path.with_file_name(name)
}
