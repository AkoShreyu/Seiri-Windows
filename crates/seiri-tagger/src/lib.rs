//! Local AI tagging infrastructure (`M6-T01`–`M6-T03`):
//! - [`catalog`]: Legacy `ModelCatalog` (WD EVA02-Large v3, WD SwinV2 v3, PixAI v0.9/v1.0, CLIP ViT-B/32) + custom ONNX models.
//! - [`download`]: Resumable HuggingFace model downloader with byte progress, cancellation & SHA-256 verification.
//! - [`labels`]: CSV / `config.json` Danbooru tag vocabulary parsers and multi-model Union-Max tag merging.
//! - [`danbooru`]: Danbooru active alias & implication graph sync into `seiri-db`.
//! - [`dml_sanitizer`]: Strips `allowzero` from `Reshape` nodes for DirectML compatibility (`RSK-004`).
//! - [`preprocess`]: Model-specific `WdV3`, `PixaiV09`, `PixaiV10`, and `Clip224` tensor preprocessors.
//! - [`protocol`]: Newline-delimited JSON IPC messages for `seiri-tagger-worker`.
//! - [`supervisor`]: Worker child-process IPC client with crash restart & timeout handling.
//! - [`queue`]: Pause/resume/cancel/priority batch queue manager and Union-Max persistence.

pub mod catalog;
pub mod cuda_runtime;
pub mod danbooru;
pub mod dml_sanitizer;
pub mod download;
pub mod ffmpeg_runtime;
pub mod labels;
pub mod llama_runtime;
pub mod nudenet;
pub mod preprocess;
pub mod protocol;
pub mod queue;
pub mod supervisor;
pub mod vlm_whisper;
pub mod whisper_runtime;

use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum TaggerError {
    #[error("HTTP error: {0}")]
    Http(String),
    #[error("checksum mismatch for {file}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        file: String,
        expected: String,
        actual: String,
    },
    #[error("invalid model specification: {0}")]
    InvalidModel(String),
    #[error("invalid tag vocabulary: {0}")]
    InvalidLabels(String),
    #[error("download cancelled")]
    Cancelled,
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("database error: {0}")]
    Db(#[from] seiri_db::DbError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Directory containing downloaded ONNX model subdirectories under `data_dir`.
#[must_use]
pub fn models_directory(data_dir: &Path) -> PathBuf {
    data_dir.join("models")
}

/// Subdirectory holding one model (`data_dir/models/<model_id>`).
#[must_use]
pub fn model_directory(models_dir: &Path, model_id: &str) -> PathBuf {
    models_dir.join(model_id)
}
