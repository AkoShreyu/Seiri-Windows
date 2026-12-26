use std::path::PathBuf;

/// Failures from scanning, watching, thumbnails, and file operations.
#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("database: {0}")]
    Db(#[from] seiri_db::DbError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("{message}")]
    Message { message: String },
    #[error("cancelled")]
    Cancelled,
    #[error("permanent delete requires explicit confirmation")]
    PermanentNotConfirmed,
    #[error("watch {path}: {message}")]
    Watch { path: PathBuf, message: String },
}

impl MediaError {
    pub(crate) fn message(text: impl Into<String>) -> Self {
        Self::Message {
            message: text.into(),
        }
    }
}
