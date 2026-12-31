//! Newline-delimited JSON protocol over stdin/stdout between parent supervisor
//! (`seiri-tagger`) and isolated inference child (`seiri-tagger-worker`, `M6-T02`/`M6-T03`).

use std::path::PathBuf;

use seiri_core::ExecutionProvider;
use serde::{Deserialize, Serialize};

use crate::catalog::{MediaTargets, PreprocessKind, TagMediaKind};
use crate::labels::{ModelScoredTag, RatingScore, TagThresholdConfig};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HelloModelSpec {
    pub id: String,
    pub preprocess: PreprocessKind,
    pub thresholds: TagThresholdConfig,
    #[serde(default = "MediaTargets::image_only")]
    pub targets: MediaTargets,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum WorkerRequest {
    Hello {
        models_dir: PathBuf,
        #[serde(default)]
        log_dir: Option<PathBuf>,
        provider: ExecutionProvider,
        max_tags: usize,
        video_keyframes: u32,
        models: Vec<HelloModelSpec>,
    },
    Tag {
        id: String,
        path: PathBuf,
        #[serde(default)]
        media_kind: TagMediaKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_confidence_override: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_tags_override: Option<usize>,
    },
    Embed {
        id: String,
        path: PathBuf,
        model_id: String,
    },
    Cancel,
    Bye,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadyModelInfo {
    pub id: String,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum WorkerResponse {
    Ready {
        pid: u32,
        models: Vec<ReadyModelInfo>,
    },
    Decoded {
        id: String,
        file_name: String,
        width: u32,
        height: u32,
    },
    Ok {
        id: String,
        file_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rating: Option<RatingScore>,
        tags: Vec<ModelScoredTag>,
    },
    EmbedOk {
        id: String,
        file_name: String,
        model_id: String,
        vector: Vec<f32>,
    },
    Fail {
        id: String,
        file_name: String,
        message: String,
        retryable: bool,
    },
    Fatal {
        message: String,
    },
}

/// Serialize a request or response into a single JSON line (without trailing newline).
///
/// # Errors
///
/// Propagates `serde_json` serialization errors.
pub fn encode_line<T: Serialize>(msg: &T) -> Result<String, serde_json::Error> {
    serde_json::to_string(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_round_trips_requests_and_responses() {
        let req = WorkerRequest::Hello {
            models_dir: PathBuf::from("models"),
            log_dir: None,
            provider: ExecutionProvider::Auto,
            max_tags: 128,
            video_keyframes: 3,
            models: vec![HelloModelSpec {
                id: "wd-swinv2-tagger-v3".to_string(),
                preprocess: PreprocessKind::WdV3,
                thresholds: TagThresholdConfig::default(),
                targets: MediaTargets::image_only(),
            }],
        };
        let line = encode_line(&req).unwrap();
        let back: WorkerRequest = serde_json::from_str(&line).unwrap();
        assert_eq!(back, req);

        let ok = WorkerResponse::Ok {
            id: "42".to_string(),
            file_name: "art.png".to_string(),
            rating: Some(RatingScore {
                name: "general".to_string(),
                score: 0.99,
                model_id: Some("wd".to_string()),
            }),
            tags: Vec::new(),
        };
        let ok_line = encode_line(&ok).unwrap();
        let ok_back: WorkerResponse = serde_json::from_str(&ok_line).unwrap();
        assert_eq!(ok_back, ok);
    }
}
