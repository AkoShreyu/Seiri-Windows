//! Domain records, state constants, and wire DTOs matching `seiri-bridge-contract/1.0`.

use serde::{Deserialize, Serialize};

pub const PROTOCOL_MIN: i32 = 1;
pub const PROTOCOL_MAX: i32 = 1;
pub const MAX_ITEMS_PER_JOB: usize = 2000;
pub const MAX_OPEN_JOBS_PER_DEVICE: usize = 3;
pub const MAX_PROXY_BYTES: i64 = 5 * 1024 * 1024;
pub const MAX_ORIGINAL_BYTES: i64 = 500 * 1024 * 1024;
pub const MAX_JSON_BYTES: usize = 2 * 1024 * 1024;
pub const UPLOAD_CHUNK_BYTES: i32 = 1_048_576;
pub const TAG_INPUT_EDGE: i32 = 448;

pub mod job_states {
    pub const CREATED: &str = "created";
    pub const AWAITING_APPROVAL: &str = "awaitingApproval";
    pub const UPLOADING: &str = "uploading";
    pub const QUEUED: &str = "queued";
    pub const RUNNING: &str = "running";
    pub const COMPLETED: &str = "completed";
    pub const COMPLETED_WITH_ERRORS: &str = "completedWithErrors";
    pub const CANCELLED: &str = "cancelled";
    pub const FAILED: &str = "failed";
    pub const EXPIRED: &str = "expired";

    #[must_use]
    pub fn is_terminal(state: &str) -> bool {
        matches!(
            state,
            COMPLETED | COMPLETED_WITH_ERRORS | CANCELLED | FAILED | EXPIRED
        )
    }
}

pub mod item_states {
    pub const DECLARED: &str = "declared";
    pub const UPLOADING: &str = "uploading";
    pub const QUEUED: &str = "queued";
    pub const TAGGING: &str = "tagging";
    pub const TAGGED: &str = "tagged";
    pub const FAILED: &str = "failed";
    pub const SKIPPED: &str = "skipped";
    pub const REJECTED: &str = "rejected";
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JobSourceSpec {
    pub album_path: Option<String>,
    pub album_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobOptionsSpec {
    pub profile: String,
    pub backup: bool,
    pub policy: String,
}

impl Default for JobOptionsSpec {
    fn default() -> Self {
        Self {
            profile: "android".to_string(),
            backup: false,
            policy: "merge".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobItemInput {
    pub item_key: String,
    pub ext: String,
    pub orig_name: String,
    pub orig_bytes: i64,
    pub proxy_bytes: i64,
    pub width: i32,
    pub height: i32,
    pub local_source_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateJobItemResult {
    pub item_key: String,
    pub state: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateJobOutcome {
    pub job_id: String,
    pub state: String,
    pub upload_chunk_bytes: i32,
    pub is_existing: bool,
    pub items: Vec<CreateJobItemResult>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JobCounts {
    pub total: i32,
    pub uploaded: i32,
    pub tagged: i32,
    pub failed: i32,
    pub skipped: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JobQueueInfo {
    pub position: i32,
    pub waiting_for: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobStatusInfo {
    pub job_id: String,
    pub device_id: String,
    pub state: String,
    pub counts: JobCounts,
    pub queue: JobQueueInfo,
    pub last_seq: i32,
    pub model_sig: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedTagEntry {
    pub name: String,
    pub category: String,
    pub confidence: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedTagResult {
    pub rating: Option<String>,
    pub tags: Vec<CachedTagEntry>,
    pub model_sig: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobResultItemDto {
    pub seq: i32,
    pub item_key: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidecar: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag_count: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_sig: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retryable: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobResultsPage {
    pub last_seq: i32,
    pub done: bool,
    pub results: Vec<JobResultItemDto>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedWorkItem {
    pub job_id: String,
    pub device_id: String,
    pub item_key: String,
    pub profile: String,
    pub spool_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceRecord {
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub created_at: String,
    pub last_seen_at: Option<String>,
    pub last_ip: Option<String>,
    pub revoked_at: Option<String>,
    pub allow_backup: bool,
    pub require_approval: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthFailureKind {
    None,
    MissingOrMalformed,
    InvalidCredentials,
    DeviceRevoked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthResult {
    pub succeeded: bool,
    pub failure_kind: AuthFailureKind,
    pub device: Option<DeviceRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobSummaryRow {
    pub job_id: String,
    pub device_id: String,
    pub device_name: String,
    pub album_name: String,
    pub state: String,
    pub total: i32,
    pub tagged: i32,
    pub failed: i32,
    pub skipped: i32,
    pub created_at: String,
    pub updated_at: String,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadItemInfo {
    pub job_id: String,
    pub device_id: String,
    pub state: String,
    pub ext: String,
    pub proxy_bytes: i64,
    pub spool_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupUploadItemInfo {
    pub job_id: String,
    pub device_id: String,
    pub item_key: String,
    pub item_state: String,
    pub ext: String,
    pub orig_name: String,
    pub orig_bytes: i64,
    pub album_path: Option<String>,
    pub album_name: Option<String>,
    pub model_sig: Option<String>,
    pub backup_state: Option<String>,
    pub orig_sha256: Option<String>,
    pub backup_rel_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupIndexEntry {
    pub sha256_original: String,
    pub rel_path: String,
    pub orig_bytes: i64,
    pub device_id: String,
    pub created_at: String,
}

// ---------------------------------------------------------------------------
// Wire DTOs (`seiri-bridge-contract/1.0`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeProtocolRangeDto {
    pub min: i32,
    pub max: i32,
}

impl Default for BridgeProtocolRangeDto {
    fn default() -> Self {
        Self {
            min: PROTOCOL_MIN,
            max: PROTOCOL_MAX,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeInfoModelDto {
    pub id: String,
    pub sha256: String,
    pub preprocess: String,
    pub general: f32,
    pub character: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeInfoTaggerDto {
    pub ready: bool,
    pub provider: String,
    pub models: Vec<BridgeInfoModelDto>,
    pub model_sig: String,
    pub max_tags: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeInfoLimitsDto {
    pub max_items_per_job: i32,
    pub max_proxy_bytes: i64,
    pub max_original_bytes: i64,
    pub tag_input_edge: i32,
    pub upload_chunk_bytes: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeInfoLeaseDto {
    pub busy_with: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeInfoQueueDto {
    pub pending_jobs: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeInfoBackupDto {
    pub allowed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeInfoResponseDto {
    pub bridge_id: String,
    pub name: String,
    pub protocol: BridgeProtocolRangeDto,
    pub pairing_open: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tagger: Option<BridgeInfoTaggerDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<BridgeInfoLimitsDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<BridgeInfoLeaseDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<BridgeInfoQueueDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<BridgeInfoBackupDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PairRequestDto {
    pub device_name: String,
    pub platform: String,
    pub app_version: String,
    pub client_nonce: String,
    pub proof: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairResponseDto {
    pub device_id: String,
    pub token: String,
    pub bridge_id: String,
    pub bridge_name: String,
    pub protocol: BridgeProtocolRangeDto,
    pub server_proof: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CreateJobSourceDto {
    pub album_path: Option<String>,
    pub album_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CreateJobOptionsDto {
    pub profile: String,
    pub backup: bool,
    pub policy: String,
}

impl Default for CreateJobOptionsDto {
    fn default() -> Self {
        Self {
            profile: "android".to_string(),
            backup: false,
            policy: "merge".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CreateJobItemDto {
    pub item_key: String,
    pub ext: String,
    pub orig_name: String,
    pub orig_bytes: i64,
    pub proxy_bytes: i64,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CreateJobRequestDto {
    pub client_job_id: String,
    pub source: Option<CreateJobSourceDto>,
    pub options: Option<CreateJobOptionsDto>,
    pub items: Vec<CreateJobItemDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateJobResponseItemDto {
    pub item_key: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateJobResponseDto {
    pub job_id: String,
    pub state: String,
    pub upload_chunk_bytes: i32,
    pub items: Vec<CreateJobResponseItemDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobStatusCountsDto {
    pub total: i32,
    pub uploaded: i32,
    pub tagged: i32,
    pub failed: i32,
    pub skipped: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobStatusQueueDto {
    pub position: i32,
    pub waiting_for: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobStatusResponseDto {
    pub job_id: String,
    pub state: String,
    pub counts: JobStatusCountsDto,
    pub queue: JobStatusQueueDto,
    pub last_seq: i32,
    pub model_sig: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadProgressResponseDto {
    pub offset: i64,
    pub complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deduplicated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rel_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadConflictResponseDto {
    pub offset: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobResultsResponseDto {
    pub last_seq: i32,
    pub done: bool,
    pub results: Vec<JobResultItemDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct AckResultsRequestDto {
    pub up_to_seq: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeErrorDetailDto {
    pub code: String,
    pub message: String,
    pub retry_after_sec: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeErrorResponseDto {
    pub error: BridgeErrorDetailDto,
}
