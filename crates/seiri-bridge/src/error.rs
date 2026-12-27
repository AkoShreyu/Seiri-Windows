//! Errors returned by `seiri-bridge`.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum BridgeError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("certificate error: {0}")]
    Cert(String),
    #[error("TLS error: {0}")]
    Tls(String),
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("bridge error: {0}")]
    Other(String),
}
