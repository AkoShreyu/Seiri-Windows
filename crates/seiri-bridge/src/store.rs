//! SQLite persistence (`bridge.db`) for `bridge_meta`, `devices`, `jobs`, `job_items`,
//! `results`, and `backup_index` with atomic state transitions.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::Mutex;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore as _;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::error::BridgeError;
use crate::models::{
    AuthFailureKind, AuthResult, BackupIndexEntry, BackupUploadItemInfo, CachedTagEntry,
    CachedTagResult, CreateJobItemResult, CreateJobOutcome, DeviceRecord, JobCounts, JobItemInput,
    JobOptionsSpec, JobQueueInfo, JobResultItemDto, JobResultsPage, JobSourceSpec, JobStatusInfo,
    JobSummaryRow, QueuedWorkItem, UploadItemInfo, item_states, job_states,
};
use crate::sidecar::{PROFILE_ANDROID, PROFILE_DESKTOP, count_tags, format_profile};

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS bridge_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS devices (
    device_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    platform TEXT NOT NULL,
    token_hash TEXT,
    created_at TEXT NOT NULL,
    last_seen_at TEXT,
    last_ip TEXT,
    revoked_at TEXT,
    allow_backup INTEGER NOT NULL DEFAULT 0,
    require_approval INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS jobs (
    job_id TEXT PRIMARY KEY,
    client_job_id TEXT NOT NULL,
    device_id TEXT NOT NULL,
    state TEXT NOT NULL,
    album_path TEXT,
    album_name TEXT,
    profile TEXT NOT NULL,
    backup INTEGER NOT NULL DEFAULT 0,
    policy TEXT NOT NULL,
    model_sig TEXT,
    last_seq INTEGER NOT NULL DEFAULT 0,
    message TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE(device_id, client_job_id)
);

CREATE TABLE IF NOT EXISTS job_items (
    job_id TEXT NOT NULL,
    item_key TEXT NOT NULL,
    state TEXT NOT NULL,
    ext TEXT,
    orig_name TEXT,
    orig_bytes INTEGER NOT NULL DEFAULT 0,
    proxy_bytes INTEGER NOT NULL DEFAULT 0,
    spool_path TEXT,
    error TEXT,
    error_message TEXT,
    seq INTEGER,
    result_json TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    backup_state TEXT,
    orig_sha256 TEXT,
    backup_rel_path TEXT,
    PRIMARY KEY(job_id, item_key),
    FOREIGN KEY(job_id) REFERENCES jobs(job_id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_job_items_state ON job_items(state, job_id);
CREATE INDEX IF NOT EXISTS idx_job_items_job_seq ON job_items(job_id, seq);

CREATE TABLE IF NOT EXISTS results (
    item_key TEXT NOT NULL,
    model_sig TEXT NOT NULL,
    json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY(item_key, model_sig)
);

CREATE TABLE IF NOT EXISTS backup_index (
    sha256_original TEXT NOT NULL,
    rel_path TEXT NOT NULL,
    orig_bytes INTEGER NOT NULL DEFAULT 0,
    device_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY(sha256_original, rel_path)
);

CREATE INDEX IF NOT EXISTS idx_backup_index_rel_path ON backup_index(rel_path);
"#;

pub struct JobStore {
    conn: Mutex<Connection>,
}

impl JobStore {
    /// Open or create `bridge.db` at `path`, applying WAL, busy timeout, and v1 schema.
    pub fn open(path: &Path) -> Result<Self, BridgeError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        configure_and_prepare(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Open an isolated in-memory `bridge.db` (for unit tests).
    pub fn open_in_memory() -> Result<Self, BridgeError> {
        let conn = Connection::open_in_memory()?;
        configure_and_prepare(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn lock_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>, BridgeError> {
        self.conn
            .lock()
            .map_err(|_| BridgeError::Other("bridge db mutex poisoned".to_string()))
    }

    /// Return the persistent `bridge_id` UUID or create one atomically on first run.
    pub fn get_or_create_bridge_id(&self) -> Result<String, BridgeError> {
        let conn = self.lock_conn()?;
        if let Some(existing) = conn
            .query_row(
                "SELECT value FROM bridge_meta WHERE key = 'bridge_id'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            && !existing.trim().is_empty()
        {
            return Ok(existing);
        }
        let id = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT OR IGNORE INTO bridge_meta (key, value) VALUES ('bridge_id', ?1)",
            [&id],
        )?;
        let stored: String = conn.query_row(
            "SELECT value FROM bridge_meta WHERE key = 'bridge_id'",
            [],
            |r| r.get(0),
        )?;
        Ok(stored)
    }

    /// Register a newly paired device, returning `(DeviceRecord, plain_token)`.
    pub fn register_device(
        &self,
        name: &str,
        platform: &str,
        remote_ip: Option<&str>,
        allow_backup: bool,
    ) -> Result<(DeviceRecord, String), BridgeError> {
        let mut token_bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut token_bytes);
        let plain_token = URL_SAFE_NO_PAD.encode(token_bytes);
        let token_hash = hex::encode(Sha256::digest(plain_token.as_bytes()));
        let device_id = Uuid::new_v4().to_string();
        let now = now_iso();

        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO devices (device_id, name, platform, token_hash, created_at, last_seen_at, last_ip, revoked_at, allow_backup, require_approval)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, NULL, ?7, 0)",
            params![
                device_id,
                name,
                platform,
                token_hash,
                now,
                remote_ip,
                i64::from(allow_backup),
            ],
        )?;

        Ok((
            DeviceRecord {
                device_id,
                name: name.to_string(),
                platform: platform.to_string(),
                created_at: now.clone(),
                last_seen_at: Some(now),
                last_ip: remote_ip.map(ToOwned::to_owned),
                revoked_at: None,
                allow_backup,
                require_approval: false,
            },
            plain_token,
        ))
    }

    /// Verify a `Bearer <deviceId>.<token>` header and update `last_seen_at` / `last_ip`.
    pub fn authenticate_device(
        &self,
        authorization_header: Option<&str>,
        remote_ip: Option<&str>,
    ) -> Result<AuthResult, BridgeError> {
        let Some(raw_header) = authorization_header.map(str::trim) else {
            return Ok(AuthResult {
                succeeded: false,
                failure_kind: AuthFailureKind::MissingOrMalformed,
                device: None,
            });
        };
        if raw_header.len() < 7 || !raw_header[..7].eq_ignore_ascii_case("Bearer ") {
            return Ok(AuthResult {
                succeeded: false,
                failure_kind: AuthFailureKind::MissingOrMalformed,
                device: None,
            });
        }
        let bearer = raw_header[7..].trim();
        let Some((device_id, plain_token)) = bearer.split_once('.') else {
            return Ok(AuthResult {
                succeeded: false,
                failure_kind: AuthFailureKind::InvalidCredentials,
                device: None,
            });
        };
        if device_id.is_empty() || plain_token.is_empty() {
            return Ok(AuthResult {
                succeeded: false,
                failure_kind: AuthFailureKind::InvalidCredentials,
                device: None,
            });
        }

        let incoming_hash: [u8; 32] = Sha256::digest(plain_token.as_bytes()).into();
        let conn = self.lock_conn()?;
        let row = conn
            .query_row(
                "SELECT device_id, name, platform, token_hash, created_at, last_seen_at, last_ip, revoked_at, allow_backup, require_approval
                 FROM devices WHERE device_id = ?1",
                [device_id],
                |r| Ok((read_device(r)?, r.get::<_, Option<String>>(3)?)),
            )
            .optional()?;

        let Some((mut device, stored_hash_hex)) = row else {
            return Ok(AuthResult {
                succeeded: false,
                failure_kind: AuthFailureKind::InvalidCredentials,
                device: None,
            });
        };

        let Some(stored_hex) = stored_hash_hex.filter(|s| !s.is_empty()) else {
            return Ok(AuthResult {
                succeeded: false,
                failure_kind: AuthFailureKind::DeviceRevoked,
                device: None,
            });
        };
        if device.revoked_at.is_some() {
            return Ok(AuthResult {
                succeeded: false,
                failure_kind: AuthFailureKind::DeviceRevoked,
                device: None,
            });
        }

        let Ok(expected_bytes) = hex::decode(&stored_hex) else {
            return Ok(AuthResult {
                succeeded: false,
                failure_kind: AuthFailureKind::InvalidCredentials,
                device: None,
            });
        };
        if !constant_time_eq(&incoming_hash, &expected_bytes) {
            return Ok(AuthResult {
                succeeded: false,
                failure_kind: AuthFailureKind::InvalidCredentials,
                device: None,
            });
        }

        let now = now_iso();
        conn.execute(
            "UPDATE devices SET last_seen_at = ?1, last_ip = ?2 WHERE device_id = ?3",
            params![now, remote_ip, device_id],
        )?;
        device.last_seen_at = Some(now);
        device.last_ip = remote_ip.map(ToOwned::to_owned);
        Ok(AuthResult {
            succeeded: true,
            failure_kind: AuthFailureKind::None,
            device: Some(device),
        })
    }

    pub fn list_devices(&self) -> Result<Vec<DeviceRecord>, BridgeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT device_id, name, platform, token_hash, created_at, last_seen_at, last_ip, revoked_at, allow_backup, require_approval
             FROM devices ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map([], read_device)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn set_device_flags(
        &self,
        device_id: &str,
        allow_backup: bool,
        require_approval: bool,
    ) -> Result<(), BridgeError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE devices SET allow_backup = ?1, require_approval = ?2 WHERE device_id = ?3",
            params![
                i64::from(allow_backup),
                i64::from(require_approval),
                device_id
            ],
        )?;
        Ok(())
    }

    pub fn revoke_device(&self, device_id: &str) -> Result<bool, BridgeError> {
        let conn = self.lock_conn()?;
        let changed = conn.execute(
            "UPDATE devices SET revoked_at = ?1, token_hash = NULL WHERE device_id = ?2",
            params![now_iso(), device_id],
        )?;
        Ok(changed > 0)
    }

    pub fn count_open_jobs_for_device(&self, device_id: &str) -> Result<i32, BridgeError> {
        let conn = self.lock_conn()?;
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM jobs
             WHERE device_id = ?1 AND state NOT IN (?2, ?3, ?4, ?5, ?6)",
            params![
                device_id,
                job_states::COMPLETED,
                job_states::COMPLETED_WITH_ERRORS,
                job_states::CANCELLED,
                job_states::FAILED,
                job_states::EXPIRED,
            ],
            |r| r.get(0),
        )?;
        Ok(i32::try_from(n).unwrap_or(i32::MAX))
    }

    pub fn count_pending_jobs(&self) -> Result<i32, BridgeError> {
        let conn = self.lock_conn()?;
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM jobs WHERE state NOT IN (?1, ?2, ?3, ?4, ?5)",
            params![
                job_states::COMPLETED,
                job_states::COMPLETED_WITH_ERRORS,
                job_states::CANCELLED,
                job_states::FAILED,
                job_states::EXPIRED,
            ],
            |r| r.get(0),
        )?;
        Ok(i32::try_from(n).unwrap_or(i32::MAX))
    }

    pub fn find_job_id_by_client_job_id(
        &self,
        device_id: &str,
        client_job_id: &str,
    ) -> Result<Option<String>, BridgeError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT job_id FROM jobs WHERE device_id = ?1 AND client_job_id = ?2",
            params![device_id, client_job_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(BridgeError::from)
    }

    pub fn get_job_owner(&self, job_id: &str) -> Result<Option<String>, BridgeError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT device_id FROM jobs WHERE job_id = ?1",
            [job_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(BridgeError::from)
    }

    /// Requeue crash-interrupted `'tagging'` items, purge expired jobs & stale cache,
    /// and return active (non-terminal) job IDs for orphan spool cleanup.
    pub fn recover_on_startup(
        &self,
        expire_jobs_after_days: u32,
        result_cache_days: u32,
    ) -> Result<HashSet<String>, BridgeError> {
        let now = OffsetDateTime::now_utc();
        let now_str = format_rfc3339(now);
        let job_cutoff =
            format_rfc3339(now - Duration::days(i64::from(expire_jobs_after_days.max(1))));
        let cache_cutoff =
            format_rfc3339(now - Duration::days(i64::from(result_cache_days.max(1))));

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE job_items SET state = ?1, updated_at = ?2
             WHERE state = ?3
               AND job_id NOT IN (SELECT job_id FROM jobs WHERE state = ?4)",
            params![
                item_states::QUEUED,
                now_str,
                item_states::TAGGING,
                job_states::CANCELLED
            ],
        )?;
        tx.execute("DELETE FROM jobs WHERE updated_at < ?1", [&job_cutoff])?;
        tx.execute("DELETE FROM results WHERE created_at < ?1", [&cache_cutoff])?;

        let mut active = HashSet::new();
        {
            let mut stmt =
                tx.prepare("SELECT job_id FROM jobs WHERE state NOT IN (?1, ?2, ?3, ?4, ?5)")?;
            let rows = stmt.query_map(
                params![
                    job_states::COMPLETED,
                    job_states::COMPLETED_WITH_ERRORS,
                    job_states::CANCELLED,
                    job_states::FAILED,
                    job_states::EXPIRED,
                ],
                |r| r.get::<_, String>(0),
            )?;
            for row in rows {
                active.insert(row?);
            }
        }
        tx.commit()?;
        Ok(active)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_or_get_job(
        &self,
        device_id: &str,
        client_job_id: &str,
        source: &JobSourceSpec,
        options: &JobOptionsSpec,
        items: &[JobItemInput],
        model_sig: &str,
        result_cache_days: u32,
        upload_chunk_bytes: i32,
        require_approval: bool,
        mut copy_local_to_spool: impl FnMut(&str, &str, &str) -> Result<Option<String>, BridgeError>,
    ) -> Result<CreateJobOutcome, BridgeError> {
        let mut conn = self.lock_conn()?;
        if let Some((existing_job_id, existing_state)) = conn
            .query_row(
                "SELECT job_id, state FROM jobs WHERE device_id = ?1 AND client_job_id = ?2",
                params![device_id, client_job_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
        {
            let existing_items = load_create_job_item_results(&conn, &existing_job_id, items)?;
            return Ok(CreateJobOutcome {
                job_id: existing_job_id,
                state: existing_state,
                upload_chunk_bytes,
                is_existing: true,
                items: existing_items,
            });
        }

        let job_id = Uuid::new_v4().to_string();
        let now = OffsetDateTime::now_utc();
        let now_str = format_rfc3339(now);
        let cache_cutoff =
            format_rfc3339(now - Duration::days(i64::from(result_cache_days.max(1))));
        let profile = if options.profile.eq_ignore_ascii_case(PROFILE_DESKTOP) {
            PROFILE_DESKTOP
        } else {
            PROFILE_ANDROID
        };
        let policy = if options.policy.trim().is_empty() {
            "merge".to_string()
        } else {
            options.policy.trim().to_string()
        };

        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO jobs (job_id, client_job_id, device_id, state, album_path, album_name, profile, backup, policy, model_sig, last_seq, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11, ?11)",
            params![
                job_id,
                client_job_id,
                device_id,
                if require_approval {
                    job_states::AWAITING_APPROVAL
                } else {
                    job_states::UPLOADING
                },
                source.album_path,
                source.album_name,
                profile,
                i64::from(options.backup),
                policy,
                model_sig,
                now_str,
            ],
        )?;

        let mut outcomes = Vec::with_capacity(items.len());
        let mut seen: HashMap<String, CreateJobItemResult> = HashMap::new();
        let mut last_seq = 0i32;
        let mut has_queued = false;
        let mut has_pending_upload = false;

        for item in items {
            if let Some(dup) = seen.get(&item.item_key) {
                outcomes.push(dup.clone());
                continue;
            }
            if !is_valid_item_key(&item.item_key) {
                let res = CreateJobItemResult {
                    item_key: item.item_key.clone(),
                    state: "rejected".to_string(),
                    error: Some("invalid_item_key".to_string()),
                };
                seen.insert(item.item_key.clone(), res.clone());
                outcomes.push(res);
                continue;
            }

            let cached = if model_sig != "none" {
                lookup_cache_in_tx(&tx, &item.item_key, model_sig, &cache_cutoff)?
            } else {
                None
            };

            if let Some(cached) = cached {
                last_seq += 1;
                let sidecar = format_profile(&cached.tags, cached.rating.as_deref(), profile);
                let result_dto = JobResultItemDto {
                    seq: last_seq,
                    item_key: item.item_key.clone(),
                    status: item_states::TAGGED.to_string(),
                    tag_count: Some(count_tags(&sidecar)),
                    sidecar: Some(sidecar),
                    rating: cached.rating,
                    model_sig: Some(cached.model_sig),
                    error: None,
                    message: None,
                    retryable: None,
                };
                insert_job_item_in_tx(
                    &tx,
                    &job_id,
                    item,
                    item_states::TAGGED,
                    None,
                    None,
                    None,
                    Some(last_seq),
                    Some(&serde_json::to_string(&result_dto)?),
                    &now_str,
                )?;
                let hit = CreateJobItemResult {
                    item_key: item.item_key.clone(),
                    state: "haveResult".to_string(),
                    error: None,
                };
                seen.insert(item.item_key.clone(), hit.clone());
                outcomes.push(hit);
                continue;
            }

            if let Some(local_path) = item.local_source_path.as_deref()
                && let Some(spool_dest) = copy_local_to_spool(&job_id, &item.item_key, local_path)?
            {
                insert_job_item_in_tx(
                    &tx,
                    &job_id,
                    item,
                    item_states::QUEUED,
                    Some(&spool_dest),
                    None,
                    None,
                    None,
                    None,
                    &now_str,
                )?;
                has_queued = true;
                let queued = CreateJobItemResult {
                    item_key: item.item_key.clone(),
                    state: "queued".to_string(),
                    error: None,
                };
                seen.insert(item.item_key.clone(), queued.clone());
                outcomes.push(queued);
                continue;
            }

            insert_job_item_in_tx(
                &tx,
                &job_id,
                item,
                item_states::DECLARED,
                None,
                None,
                None,
                None,
                None,
                &now_str,
            )?;
            has_pending_upload = true;
            let need = CreateJobItemResult {
                item_key: item.item_key.clone(),
                state: "needUpload".to_string(),
                error: None,
            };
            seen.insert(item.item_key.clone(), need.clone());
            outcomes.push(need);
        }

        let initial_state = if require_approval {
            job_states::AWAITING_APPROVAL
        } else if seen.is_empty() {
            job_states::COMPLETED
        } else if has_pending_upload {
            job_states::UPLOADING
        } else if has_queued {
            job_states::QUEUED
        } else {
            job_states::COMPLETED
        };

        tx.execute(
            "UPDATE jobs SET state = ?1, last_seq = ?2 WHERE job_id = ?3",
            params![initial_state, last_seq, job_id],
        )?;
        tx.commit()?;

        Ok(CreateJobOutcome {
            job_id,
            state: initial_state.to_string(),
            upload_chunk_bytes,
            is_existing: false,
            items: outcomes,
        })
    }

    pub fn get_upload_item(
        &self,
        job_id: &str,
        device_id: &str,
        item_key: &str,
    ) -> Result<Option<UploadItemInfo>, BridgeError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT j.device_id, i.state, i.ext, i.proxy_bytes, i.spool_path
             FROM job_items i
             JOIN jobs j ON j.job_id = i.job_id
             WHERE i.job_id = ?1 AND i.item_key = ?2 AND j.device_id = ?3",
            params![job_id, item_key, device_id],
            |r| {
                Ok(UploadItemInfo {
                    job_id: job_id.to_string(),
                    device_id: r.get(0)?,
                    state: r.get(1)?,
                    ext: r
                        .get::<_, Option<String>>(2)?
                        .unwrap_or_else(|| "png".into()),
                    proxy_bytes: r.get(3)?,
                    spool_path: r.get(4)?,
                })
            },
        )
        .optional()
        .map_err(BridgeError::from)
    }

    pub fn mark_item_uploading(
        &self,
        job_id: &str,
        item_key: &str,
        spool_path: &str,
    ) -> Result<(), BridgeError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE job_items SET state = ?1, spool_path = COALESCE(spool_path, ?2), updated_at = ?3
             WHERE job_id = ?4 AND item_key = ?5 AND state = ?6",
            params![
                item_states::UPLOADING,
                spool_path,
                now_iso(),
                job_id,
                item_key,
                item_states::DECLARED
            ],
        )?;
        Ok(())
    }

    pub fn mark_item_queued(
        &self,
        job_id: &str,
        item_key: &str,
        spool_path: &str,
    ) -> Result<(), BridgeError> {
        let mut conn = self.lock_conn()?;
        let now = now_iso();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE job_items SET state = ?1, spool_path = ?2, updated_at = ?3
             WHERE job_id = ?4 AND item_key = ?5 AND state IN (?6, ?7)",
            params![
                item_states::QUEUED,
                spool_path,
                now,
                job_id,
                item_key,
                item_states::DECLARED,
                item_states::UPLOADING,
            ],
        )?;
        refresh_job_state_in_tx(&tx, job_id, &now, None)?;
        tx.commit()?;
        Ok(())
    }

    /// Pick next queued item round-robin across devices and FIFO within the device.
    pub fn try_dequeue_next_work_item(
        &self,
        last_device_id: Option<&str>,
    ) -> Result<Option<QueuedWorkItem>, BridgeError> {
        let mut conn = self.lock_conn()?;
        let mut devices = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT j.device_id
                 FROM job_items i
                 JOIN jobs j ON j.job_id = i.job_id
                 WHERE i.state = ?1 AND j.state IN (?2, ?3, ?4)
                 ORDER BY j.device_id ASC",
            )?;
            let rows = stmt.query_map(
                params![
                    item_states::QUEUED,
                    job_states::UPLOADING,
                    job_states::QUEUED,
                    job_states::RUNNING,
                ],
                |r| r.get::<_, String>(0),
            )?;
            for d in rows {
                devices.push(d?);
            }
        }
        if devices.is_empty() {
            return Ok(None);
        }

        let target_device = match last_device_id.filter(|s| !s.is_empty()) {
            Some(prev) => devices
                .iter()
                .find(|d| d.as_str() > prev)
                .unwrap_or(&devices[0])
                .clone(),
            None => devices[0].clone(),
        };

        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let picked = tx
            .query_row(
                "SELECT i.job_id, j.device_id, i.item_key, j.profile, i.spool_path
                 FROM job_items i
                 JOIN jobs j ON j.job_id = i.job_id
                 WHERE j.device_id = ?1
                   AND i.state = ?2
                   AND j.state IN (?3, ?4, ?5)
                 ORDER BY j.created_at ASC, i.rowid ASC
                 LIMIT 1",
                params![
                    target_device,
                    item_states::QUEUED,
                    job_states::UPLOADING,
                    job_states::QUEUED,
                    job_states::RUNNING,
                ],
                |r| {
                    Ok(QueuedWorkItem {
                        job_id: r.get(0)?,
                        device_id: r.get(1)?,
                        item_key: r.get(2)?,
                        profile: r.get(3)?,
                        spool_path: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    })
                },
            )
            .optional()?;

        let Some(work) = picked else {
            return Ok(None);
        };

        let now = now_iso();
        tx.execute(
            "UPDATE job_items SET state = ?1, updated_at = ?2 WHERE job_id = ?3 AND item_key = ?4",
            params![item_states::TAGGING, now, work.job_id, work.item_key],
        )?;
        tx.execute(
            "UPDATE jobs SET state = ?1, updated_at = ?2 WHERE job_id = ?3 AND state IN (?4, ?5)",
            params![
                job_states::RUNNING,
                now,
                work.job_id,
                job_states::UPLOADING,
                job_states::QUEUED
            ],
        )?;
        tx.commit()?;
        Ok(Some(work))
    }

    pub fn complete_item_tagged(
        &self,
        work_item: &QueuedWorkItem,
        tags: &[CachedTagEntry],
        rating: Option<&str>,
        model_sig: &str,
    ) -> Result<(), BridgeError> {
        let mut conn = self.lock_conn()?;
        let now = now_iso();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if late_result_already_settled_in_tx(&tx, &work_item.job_id, &work_item.item_key)? {
            return Ok(());
        }

        let sidecar = format_profile(tags, rating, &work_item.profile);
        let cached = CachedTagResult {
            rating: rating.map(ToOwned::to_owned),
            tags: tags.to_vec(),
            model_sig: model_sig.to_string(),
        };
        let seq = allocate_seq_in_tx(&tx, &work_item.job_id, &now)?;
        let dto = JobResultItemDto {
            seq,
            item_key: work_item.item_key.clone(),
            status: item_states::TAGGED.to_string(),
            tag_count: Some(count_tags(&sidecar)),
            sidecar: Some(sidecar),
            rating: rating.map(ToOwned::to_owned),
            model_sig: Some(model_sig.to_string()),
            error: None,
            message: None,
            retryable: None,
        };
        tx.execute(
            "UPDATE job_items SET state = ?1, seq = ?2, result_json = ?3, updated_at = ?4
             WHERE job_id = ?5 AND item_key = ?6",
            params![
                item_states::TAGGED,
                seq,
                serde_json::to_string(&dto)?,
                now,
                work_item.job_id,
                work_item.item_key
            ],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO results (item_key, model_sig, json, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                work_item.item_key,
                model_sig,
                serde_json::to_string(&cached)?,
                now
            ],
        )?;
        refresh_job_state_in_tx(&tx, &work_item.job_id, &now, Some(model_sig))?;
        tx.commit()?;
        Ok(())
    }

    pub fn complete_item_failed(
        &self,
        work_item: &QueuedWorkItem,
        error_code: &str,
        message: &str,
        retryable: bool,
    ) -> Result<(), BridgeError> {
        let mut conn = self.lock_conn()?;
        let now = now_iso();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if late_result_already_settled_in_tx(&tx, &work_item.job_id, &work_item.item_key)? {
            return Ok(());
        }
        assign_item_result_in_tx(
            &tx,
            &work_item.job_id,
            &work_item.item_key,
            item_states::FAILED,
            error_code,
            message,
            Some(retryable),
            &now,
        )?;
        refresh_job_state_in_tx(&tx, &work_item.job_id, &now, None)?;
        tx.commit()?;
        Ok(())
    }

    pub fn fail_remaining_work_items(
        &self,
        job_id: &str,
        error_code: &str,
        message: &str,
        retryable: bool,
    ) -> Result<Vec<String>, BridgeError> {
        let mut conn = self.lock_conn()?;
        let pending = {
            let mut stmt = conn.prepare(
                "SELECT item_key, spool_path FROM job_items WHERE job_id = ?1 AND state IN (?2, ?3)",
            )?;
            let rows = stmt.query_map(
                params![job_id, item_states::QUEUED, item_states::TAGGING],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        if pending.is_empty() {
            return Ok(Vec::new());
        }
        let now = now_iso();
        let mut spools = Vec::new();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (key, spool) in pending {
            assign_item_result_in_tx(
                &tx,
                job_id,
                &key,
                item_states::FAILED,
                error_code,
                message,
                Some(retryable),
                &now,
            )?;
            if let Some(s) = spool.filter(|s| !s.is_empty()) {
                spools.push(s);
            }
        }
        refresh_job_state_in_tx(&tx, job_id, &now, None)?;
        tx.commit()?;
        Ok(spools)
    }

    pub fn approve_job(&self, job_id: &str) -> Result<(), BridgeError> {
        let mut conn = self.lock_conn()?;
        let now = now_iso();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE jobs SET state = ?1, updated_at = ?2 WHERE job_id = ?3 AND state = ?4",
            params![
                job_states::UPLOADING,
                now,
                job_id,
                job_states::AWAITING_APPROVAL
            ],
        )?;
        refresh_job_state_in_tx(&tx, job_id, &now, None)?;
        tx.commit()?;
        Ok(())
    }

    pub fn cancel_job(&self, job_id: &str) -> Result<(bool, Vec<String>), BridgeError> {
        let mut conn = self.lock_conn()?;
        let now = now_iso();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE jobs SET state = ?1, updated_at = ?2
             WHERE job_id = ?3 AND state NOT IN (?4, ?5, ?6, ?7)",
            params![
                job_states::CANCELLED,
                now,
                job_id,
                job_states::COMPLETED,
                job_states::COMPLETED_WITH_ERRORS,
                job_states::FAILED,
                job_states::EXPIRED,
            ],
        )?;
        let tagging_remains = count_items_in_tx(&tx, job_id, &[item_states::TAGGING])? > 0;
        let released = select_spool_paths_in_tx(
            &tx,
            job_id,
            &[
                item_states::DECLARED,
                item_states::UPLOADING,
                item_states::QUEUED,
            ],
        )?;
        let cancelled = select_item_keys_in_tx(
            &tx,
            job_id,
            &[
                item_states::DECLARED,
                item_states::UPLOADING,
                item_states::QUEUED,
                item_states::TAGGING,
            ],
        )?;
        for key in cancelled {
            assign_item_result_in_tx(
                &tx,
                job_id,
                &key,
                item_states::SKIPPED,
                "cancelled",
                "cancelled",
                None,
                &now,
            )?;
        }
        tx.commit()?;
        Ok((tagging_remains, released))
    }

    pub fn get_job_status(
        &self,
        job_id: &str,
        waiting_for: Option<&str>,
    ) -> Result<Option<JobStatusInfo>, BridgeError> {
        let conn = self.lock_conn()?;
        let row = conn
            .query_row(
                "SELECT device_id, state, last_seq, model_sig, message, created_at
                 FROM jobs WHERE job_id = ?1",
                [job_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i32>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((device_id, state, last_seq, model_sig, message, created_at)) = row else {
            return Ok(None);
        };

        let mut counts = JobCounts::default();
        {
            let mut stmt = conn.prepare(
                "SELECT state, COUNT(*) FROM job_items WHERE job_id = ?1 GROUP BY state",
            )?;
            let rows = stmt.query_map([job_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i32>(1)?))
            })?;
            for r in rows {
                let (st, n) = r?;
                counts.total += n;
                if matches!(
                    st.as_str(),
                    item_states::QUEUED
                        | item_states::TAGGING
                        | item_states::TAGGED
                        | item_states::FAILED
                ) {
                    counts.uploaded += n;
                }
                match st.as_str() {
                    item_states::TAGGED => counts.tagged += n,
                    item_states::FAILED | item_states::REJECTED => counts.failed += n,
                    item_states::SKIPPED => counts.skipped += n,
                    _ => {}
                }
            }
        }

        let position = if state == job_states::QUEUED || state == job_states::UPLOADING {
            let n: i64 = conn.query_row(
                "SELECT COUNT(*) FROM jobs other
                 WHERE other.job_id != ?1
                   AND other.state IN (?2, ?3, ?4)
                   AND (other.state = ?4 OR other.created_at < ?5)
                   AND EXISTS (
                       SELECT 1 FROM job_items qi
                       WHERE qi.job_id = other.job_id AND qi.state IN (?6, ?7)
                   )",
                params![
                    job_id,
                    job_states::UPLOADING,
                    job_states::QUEUED,
                    job_states::RUNNING,
                    created_at,
                    item_states::QUEUED,
                    item_states::TAGGING,
                ],
                |r| r.get(0),
            )?;
            i32::try_from(n).unwrap_or(0)
        } else {
            0
        };

        let effective_waiting = if state == job_states::AWAITING_APPROVAL {
            Some("approval".to_string())
        } else {
            waiting_for.map(ToOwned::to_owned)
        };

        Ok(Some(JobStatusInfo {
            job_id: job_id.to_string(),
            device_id,
            state,
            counts,
            queue: JobQueueInfo {
                position,
                waiting_for: effective_waiting,
            },
            last_seq,
            model_sig,
            message,
        }))
    }

    pub fn get_results(
        &self,
        job_id: &str,
        after_seq: i32,
        limit: i32,
    ) -> Result<Option<JobResultsPage>, BridgeError> {
        let conn = self.lock_conn()?;
        let row = conn
            .query_row(
                "SELECT state, last_seq FROM jobs WHERE job_id = ?1",
                [job_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i32>(1)?)),
            )
            .optional()?;
        let Some((job_state, job_last_seq)) = row else {
            return Ok(None);
        };

        let clamped_limit = limit.clamp(1, 500);
        let mut results = Vec::new();
        let mut page_last_seq = after_seq;
        {
            let mut stmt = conn.prepare(
                "SELECT seq, result_json FROM job_items
                 WHERE job_id = ?1 AND seq IS NOT NULL AND seq > ?2 AND result_json IS NOT NULL
                 ORDER BY seq ASC LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![job_id, after_seq, clamped_limit], |r| {
                Ok((r.get::<_, i32>(0)?, r.get::<_, String>(1)?))
            })?;
            for r in rows {
                let (seq, json) = r?;
                if let Ok(dto) = serde_json::from_str::<JobResultItemDto>(&json) {
                    results.push(dto);
                }
                if seq > page_last_seq {
                    page_last_seq = seq;
                }
            }
        }
        let done = job_states::is_terminal(&job_state) && page_last_seq >= job_last_seq;
        Ok(Some(JobResultsPage {
            last_seq: page_last_seq,
            done,
            results,
        }))
    }

    pub fn ack_results(&self, job_id: &str, up_to_seq: i32) -> Result<usize, BridgeError> {
        let conn = self.lock_conn()?;
        let updated = conn.execute(
            "UPDATE job_items SET result_json = NULL, updated_at = ?1
             WHERE job_id = ?2 AND seq IS NOT NULL AND seq <= ?3 AND result_json IS NOT NULL",
            params![now_iso(), job_id, up_to_seq],
        )?;
        Ok(updated)
    }

    pub fn delete_job(&self, job_id: &str) -> Result<bool, BridgeError> {
        let conn = self.lock_conn()?;
        let deleted = conn.execute("DELETE FROM jobs WHERE job_id = ?1", [job_id])?;
        Ok(deleted > 0)
    }

    pub fn list_jobs(&self, limit: i32) -> Result<Vec<JobSummaryRow>, BridgeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT j.job_id, j.device_id, COALESCE(d.name, j.device_id), COALESCE(j.album_name, j.album_path, ''),
                    j.state, j.created_at, j.updated_at, j.message,
                    (SELECT COUNT(*) FROM job_items WHERE job_id = j.job_id),
                    (SELECT COUNT(*) FROM job_items WHERE job_id = j.job_id AND state = 'tagged'),
                    (SELECT COUNT(*) FROM job_items WHERE job_id = j.job_id AND state IN ('failed', 'rejected')),
                    (SELECT COUNT(*) FROM job_items WHERE job_id = j.job_id AND state = 'skipped')
             FROM jobs j
             LEFT JOIN devices d ON d.device_id = j.device_id
             ORDER BY j.created_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit.clamp(1, 500)], |r| {
            Ok(JobSummaryRow {
                job_id: r.get(0)?,
                device_id: r.get(1)?,
                device_name: r.get(2)?,
                album_name: r.get(3)?,
                state: r.get(4)?,
                created_at: r.get(5)?,
                updated_at: r.get(6)?,
                message: r.get(7)?,
                total: r.get(8)?,
                tagged: r.get(9)?,
                failed: r.get(10)?,
                skipped: r.get(11)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    // -----------------------------------------------------------------------
    // Backup index queries
    // -----------------------------------------------------------------------

    pub fn get_backup_upload_item(
        &self,
        job_id: &str,
        device_id: &str,
        item_key: &str,
    ) -> Result<Option<BackupUploadItemInfo>, BridgeError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT j.device_id, i.state, i.ext, i.orig_name, i.orig_bytes,
                    j.album_path, j.album_name, j.model_sig,
                    i.backup_state, i.orig_sha256, i.backup_rel_path
             FROM job_items i
             JOIN jobs j ON j.job_id = i.job_id
             WHERE i.job_id = ?1 AND i.item_key = ?2 AND j.device_id = ?3",
            params![job_id, item_key, device_id],
            |r| {
                let ext = r
                    .get::<_, Option<String>>(2)?
                    .unwrap_or_else(|| "jpg".into());
                Ok(BackupUploadItemInfo {
                    job_id: job_id.to_string(),
                    device_id: r.get(0)?,
                    item_key: item_key.to_string(),
                    item_state: r.get(1)?,
                    orig_name: r
                        .get::<_, Option<String>>(3)?
                        .unwrap_or_else(|| format!("{item_key}.{ext}")),
                    ext,
                    orig_bytes: r.get(4)?,
                    album_path: r.get(5)?,
                    album_name: r.get(6)?,
                    model_sig: r.get(7)?,
                    backup_state: r.get(8)?,
                    orig_sha256: r.get(9)?,
                    backup_rel_path: r.get(10)?,
                })
            },
        )
        .optional()
        .map_err(BridgeError::from)
    }

    pub fn get_cached_tags_for_item(
        &self,
        item_key: &str,
        model_sig: Option<&str>,
    ) -> Result<Option<CachedTagResult>, BridgeError> {
        let conn = self.lock_conn()?;
        let json: Option<String> = match model_sig.map(str::trim).filter(|s| !s.is_empty()) {
            Some(sig) => conn
                .query_row(
                    "SELECT json FROM results WHERE item_key = ?1 AND model_sig = ?2 LIMIT 1",
                    params![item_key, sig],
                    |r| r.get(0),
                )
                .optional()?,
            None => conn
                .query_row(
                    "SELECT json FROM results WHERE item_key = ?1 ORDER BY created_at DESC LIMIT 1",
                    [item_key],
                    |r| r.get(0),
                )
                .optional()?,
        };
        Ok(json.and_then(|s| serde_json::from_str(&s).ok()))
    }

    pub fn get_job_policy(&self, job_id: &str) -> Result<Option<String>, BridgeError> {
        let conn = self.lock_conn()?;
        conn.query_row("SELECT policy FROM jobs WHERE job_id = ?1", [job_id], |r| {
            r.get(0)
        })
        .optional()
        .map_err(BridgeError::from)
    }

    pub fn find_backups_by_hash(
        &self,
        sha256_original: &str,
    ) -> Result<Vec<BackupIndexEntry>, BridgeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT sha256_original, rel_path, orig_bytes, device_id, created_at
             FROM backup_index WHERE sha256_original = ?1 ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([sha256_original.to_ascii_lowercase()], |r| {
            Ok(BackupIndexEntry {
                sha256_original: r.get(0)?,
                rel_path: r.get(1)?,
                orig_bytes: r.get(2)?,
                device_id: r.get(3)?,
                created_at: r.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn find_hash_at_rel_path(&self, rel_path: &str) -> Result<Option<String>, BridgeError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT sha256_original FROM backup_index WHERE rel_path = ?1 LIMIT 1",
            [rel_path],
            |r| r.get(0),
        )
        .optional()
        .map_err(BridgeError::from)
    }

    pub fn mark_backup_uploading(&self, job_id: &str, item_key: &str) -> Result<(), BridgeError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE job_items SET backup_state = 'uploading', updated_at = ?1
             WHERE job_id = ?2 AND item_key = ?3 AND backup_state IS NULL",
            params![now_iso(), job_id, item_key],
        )?;
        Ok(())
    }

    pub fn record_backup_stored(
        &self,
        job_id: &str,
        item_key: &str,
        sha256_original: &str,
        rel_path: &str,
        orig_bytes: i64,
        device_id: &str,
    ) -> Result<(), BridgeError> {
        let mut conn = self.lock_conn()?;
        let now = now_iso();
        let sha_lower = sha256_original.to_ascii_lowercase();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE job_items
             SET backup_state = 'stored', orig_sha256 = ?1, backup_rel_path = ?2, updated_at = ?3
             WHERE job_id = ?4 AND item_key = ?5",
            params![sha_lower, rel_path, now, job_id, item_key],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO backup_index (sha256_original, rel_path, orig_bytes, device_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![sha_lower, rel_path, orig_bytes, device_id, now],
        )?;
        tx.commit()?;
        Ok(())
    }
}

/// True when `item_key` is a 64-character lowercase hex SHA-256 digest.
#[must_use]
pub fn is_valid_item_key(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn configure_and_prepare(conn: &Connection) -> Result<(), BridgeError> {
    conn.busy_timeout(std::time::Duration::from_millis(5000))?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    let _mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
    conn.execute_batch(SCHEMA_SQL)?;
    ensure_backup_columns(conn)?;
    Ok(())
}

fn ensure_backup_columns(conn: &Connection) -> Result<(), BridgeError> {
    let mut existing = HashSet::new();
    {
        let mut stmt = conn.prepare("PRAGMA table_info(job_items)")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
        for r in rows {
            existing.insert(r?.to_ascii_lowercase());
        }
    }
    for (col, sql) in [
        (
            "backup_state",
            "ALTER TABLE job_items ADD COLUMN backup_state TEXT;",
        ),
        (
            "orig_sha256",
            "ALTER TABLE job_items ADD COLUMN orig_sha256 TEXT;",
        ),
        (
            "backup_rel_path",
            "ALTER TABLE job_items ADD COLUMN backup_rel_path TEXT;",
        ),
    ] {
        if !existing.contains(col) {
            conn.execute_batch(sql)?;
        }
    }
    Ok(())
}

fn read_device(row: &rusqlite::Row<'_>) -> Result<DeviceRecord, rusqlite::Error> {
    Ok(DeviceRecord {
        device_id: row.get(0)?,
        name: row.get(1)?,
        platform: row.get(2)?,
        created_at: row.get(4)?,
        last_seen_at: row.get(5)?,
        last_ip: row.get(6)?,
        revoked_at: row.get(7)?,
        allow_backup: row.get::<_, i64>(8)? != 0,
        require_approval: row.get::<_, i64>(9)? != 0,
    })
}

fn load_create_job_item_results(
    conn: &Connection,
    job_id: &str,
    requested: &[JobItemInput],
) -> Result<Vec<CreateJobItemResult>, BridgeError> {
    let mut map = HashMap::new();
    let mut stmt = conn.prepare("SELECT item_key, state FROM job_items WHERE job_id = ?1")?;
    let rows = stmt.query_map([job_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    for r in rows {
        let (k, st) = r?;
        map.insert(k, st);
    }
    let mut out = Vec::with_capacity(requested.len());
    for item in requested {
        let mapped = match map.get(&item.item_key).map(String::as_str) {
            None => CreateJobItemResult {
                item_key: item.item_key.clone(),
                state: "rejected".to_string(),
                error: Some("invalid_item_key".to_string()),
            },
            Some(item_states::TAGGED) => CreateJobItemResult {
                item_key: item.item_key.clone(),
                state: "haveResult".to_string(),
                error: None,
            },
            Some(item_states::DECLARED | item_states::UPLOADING) => CreateJobItemResult {
                item_key: item.item_key.clone(),
                state: "needUpload".to_string(),
                error: None,
            },
            Some(other) => CreateJobItemResult {
                item_key: item.item_key.clone(),
                state: other.to_string(),
                error: None,
            },
        };
        out.push(mapped);
    }
    Ok(out)
}

fn lookup_cache_in_tx(
    tx: &Transaction<'_>,
    item_key: &str,
    model_sig: &str,
    cutoff_iso: &str,
) -> Result<Option<CachedTagResult>, BridgeError> {
    let json: Option<String> = tx
        .query_row(
            "SELECT json FROM results WHERE item_key = ?1 AND model_sig = ?2 AND created_at >= ?3",
            params![item_key, model_sig, cutoff_iso],
            |r| r.get(0),
        )
        .optional()?;
    Ok(json.and_then(|s| serde_json::from_str(&s).ok()))
}

#[allow(clippy::too_many_arguments)]
fn insert_job_item_in_tx(
    tx: &Transaction<'_>,
    job_id: &str,
    item: &JobItemInput,
    state: &str,
    spool_path: Option<&str>,
    error: Option<&str>,
    error_message: Option<&str>,
    seq: Option<i32>,
    result_json: Option<&str>,
    now_str: &str,
) -> Result<(), BridgeError> {
    tx.execute(
        "INSERT INTO job_items (job_id, item_key, state, ext, orig_name, orig_bytes, proxy_bytes, spool_path, error, error_message, seq, result_json, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
        params![
            job_id,
            item.item_key,
            state,
            item.ext,
            item.orig_name,
            item.orig_bytes,
            item.proxy_bytes,
            spool_path,
            error,
            error_message,
            seq,
            result_json,
            now_str,
        ],
    )?;
    Ok(())
}

fn late_result_already_settled_in_tx(
    tx: &Transaction<'_>,
    job_id: &str,
    item_key: &str,
) -> Result<bool, BridgeError> {
    let row = tx
        .query_row(
            "SELECT j.state, i.state FROM jobs j
             LEFT JOIN job_items i ON i.job_id = j.job_id AND i.item_key = ?1
             WHERE j.job_id = ?2",
            params![item_key, job_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
        )
        .optional()?;
    Ok(match row {
        Some((job_state, item_state)) => {
            job_state == job_states::CANCELLED
                || item_state.as_deref() == Some(item_states::SKIPPED)
        }
        None => false,
    })
}

fn allocate_seq_in_tx(
    tx: &Transaction<'_>,
    job_id: &str,
    now_str: &str,
) -> Result<i32, BridgeError> {
    let seq: i32 = tx.query_row(
        "UPDATE jobs SET last_seq = last_seq + 1, updated_at = ?1 WHERE job_id = ?2 RETURNING last_seq",
        params![now_str, job_id],
        |r| r.get(0),
    )?;
    Ok(seq)
}

#[allow(clippy::too_many_arguments)]
fn assign_item_result_in_tx(
    tx: &Transaction<'_>,
    job_id: &str,
    item_key: &str,
    state: &str,
    error_code: &str,
    message: &str,
    retryable: Option<bool>,
    now_str: &str,
) -> Result<(), BridgeError> {
    let seq = allocate_seq_in_tx(tx, job_id, now_str)?;
    let dto = JobResultItemDto {
        seq,
        item_key: item_key.to_string(),
        status: state.to_string(),
        sidecar: None,
        tag_count: None,
        rating: None,
        model_sig: None,
        error: Some(error_code.to_string()),
        message: Some(message.to_string()),
        retryable,
    };
    tx.execute(
        "UPDATE job_items SET state = ?1, error = ?2, error_message = ?3, seq = ?4, result_json = ?5, updated_at = ?6
         WHERE job_id = ?7 AND item_key = ?8",
        params![
            state,
            error_code,
            message,
            seq,
            serde_json::to_string(&dto)?,
            now_str,
            job_id,
            item_key,
        ],
    )?;
    Ok(())
}

fn count_items_in_tx(
    tx: &Transaction<'_>,
    job_id: &str,
    states: &[&str],
) -> Result<i64, BridgeError> {
    let mut count = 0i64;
    let mut stmt = tx.prepare("SELECT COUNT(*) FROM job_items WHERE job_id = ?1 AND state = ?2")?;
    for st in states {
        let n: i64 = stmt.query_row(params![job_id, st], |r| r.get(0))?;
        count += n;
    }
    Ok(count)
}

fn select_spool_paths_in_tx(
    tx: &Transaction<'_>,
    job_id: &str,
    states: &[&str],
) -> Result<Vec<String>, BridgeError> {
    let state_set: HashSet<&str> = states.iter().copied().collect();
    let mut out = Vec::new();
    let mut stmt = tx.prepare(
        "SELECT state, spool_path FROM job_items
         WHERE job_id = ?1 AND spool_path IS NOT NULL ORDER BY item_key",
    )?;
    let rows = stmt.query_map([job_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    for r in rows {
        let (st, path) = r?;
        if state_set.contains(st.as_str()) && !path.is_empty() {
            out.push(path);
        }
    }
    Ok(out)
}

fn select_item_keys_in_tx(
    tx: &Transaction<'_>,
    job_id: &str,
    states: &[&str],
) -> Result<Vec<String>, BridgeError> {
    let state_set: HashSet<&str> = states.iter().copied().collect();
    let mut out = Vec::new();
    let mut stmt =
        tx.prepare("SELECT state, item_key FROM job_items WHERE job_id = ?1 ORDER BY item_key")?;
    let rows = stmt.query_map([job_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    for r in rows {
        let (st, key) = r?;
        if state_set.contains(st.as_str()) {
            out.push(key);
        }
    }
    Ok(out)
}

fn refresh_job_state_in_tx(
    tx: &Transaction<'_>,
    job_id: &str,
    now_str: &str,
    model_sig: Option<&str>,
) -> Result<(), BridgeError> {
    let current_state: String = tx
        .query_row("SELECT state FROM jobs WHERE job_id = ?1", [job_id], |r| {
            r.get(0)
        })
        .optional()?
        .unwrap_or_else(|| job_states::UPLOADING.to_string());
    if matches!(
        current_state.as_str(),
        job_states::CANCELLED
            | job_states::FAILED
            | job_states::EXPIRED
            | job_states::AWAITING_APPROVAL
    ) {
        return Ok(());
    }

    let mut pending_upload = 0i32;
    let mut queued_or_tagging = 0i32;
    let mut failed = 0i32;
    {
        let mut stmt =
            tx.prepare("SELECT state, COUNT(*) FROM job_items WHERE job_id = ?1 GROUP BY state")?;
        let rows = stmt.query_map([job_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i32>(1)?))
        })?;
        for r in rows {
            let (st, n) = r?;
            match st.as_str() {
                item_states::DECLARED | item_states::UPLOADING => pending_upload += n,
                item_states::QUEUED | item_states::TAGGING => queued_or_tagging += n,
                item_states::FAILED | item_states::REJECTED => failed += n,
                _ => {}
            }
        }
    }

    let next_state = if pending_upload > 0 {
        if current_state == job_states::RUNNING {
            job_states::RUNNING
        } else {
            job_states::UPLOADING
        }
    } else if queued_or_tagging > 0 {
        if current_state == job_states::RUNNING {
            job_states::RUNNING
        } else {
            job_states::QUEUED
        }
    } else if failed > 0 {
        job_states::COMPLETED_WITH_ERRORS
    } else {
        job_states::COMPLETED
    };

    if let Some(sig) = model_sig {
        tx.execute(
            "UPDATE jobs SET state = ?1, model_sig = ?2, updated_at = ?3 WHERE job_id = ?4",
            params![next_state, sig, now_str, job_id],
        )?;
    } else {
        tx.execute(
            "UPDATE jobs SET state = ?1, updated_at = ?2 WHERE job_id = ?3",
            params![next_state, now_str, job_id],
        )?;
    }
    Ok(())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[must_use]
pub fn now_iso() -> String {
    format_rfc3339(OffsetDateTime::now_utc())
}

#[must_use]
pub fn format_rfc3339(ts: OffsetDateTime) -> String {
    ts.format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_key(seed: &str) -> String {
        hex::encode(Sha256::digest(seed.as_bytes()))
    }

    #[test]
    fn store_schema_device_auth_and_revocation() {
        let store = JobStore::open_in_memory().unwrap();
        let id1 = store.get_or_create_bridge_id().unwrap();
        let id2 = store.get_or_create_bridge_id().unwrap();
        assert_eq!(id1, id2);

        let (dev, token) = store
            .register_device("Pixel 9", "android", Some("192.168.1.50"), true)
            .unwrap();
        let header = format!("Bearer {}.{token}", dev.device_id);
        let ok = store
            .authenticate_device(Some(&header), Some("192.168.1.55"))
            .unwrap();
        assert!(ok.succeeded);
        assert_eq!(ok.device.unwrap().last_ip.as_deref(), Some("192.168.1.55"));

        let bad = store
            .authenticate_device(Some(&format!("Bearer {}.wrong", dev.device_id)), None)
            .unwrap();
        assert!(!bad.succeeded);
        assert_eq!(bad.failure_kind, AuthFailureKind::InvalidCredentials);

        assert!(store.revoke_device(&dev.device_id).unwrap());
        let revoked = store.authenticate_device(Some(&header), None).unwrap();
        assert!(!revoked.succeeded);
        assert_eq!(revoked.failure_kind, AuthFailureKind::DeviceRevoked);
    }

    #[test]
    fn store_recovers_interrupted_tagging_and_round_robins_devices() {
        let store = JobStore::open_in_memory().unwrap();
        let (dev_a, _) = store
            .register_device("Phone A", "android", None, false)
            .unwrap();
        let (dev_b, _) = store
            .register_device("Phone B", "android", None, false)
            .unwrap();
        let k_a = hex_key("a1");
        let k_b = hex_key("b1");

        let j_a = store
            .create_or_get_job(
                &dev_a.device_id,
                "client-a",
                &JobSourceSpec::default(),
                &JobOptionsSpec::default(),
                &[JobItemInput {
                    item_key: k_a.clone(),
                    ext: "png".into(),
                    orig_name: "a.png".into(),
                    orig_bytes: 10,
                    proxy_bytes: 10,
                    width: 64,
                    height: 64,
                    local_source_path: None,
                }],
                "sig1",
                30,
                1_048_576,
                false,
                |_, _, _| Ok(None),
            )
            .unwrap();
        let j_b = store
            .create_or_get_job(
                &dev_b.device_id,
                "client-b",
                &JobSourceSpec::default(),
                &JobOptionsSpec::default(),
                &[JobItemInput {
                    item_key: k_b.clone(),
                    ext: "png".into(),
                    orig_name: "b.png".into(),
                    orig_bytes: 10,
                    proxy_bytes: 10,
                    width: 64,
                    height: 64,
                    local_source_path: None,
                }],
                "sig1",
                30,
                1_048_576,
                false,
                |_, _, _| Ok(None),
            )
            .unwrap();

        store.mark_item_queued(&j_a.job_id, &k_a, "a.png").unwrap();
        store.mark_item_queued(&j_b.job_id, &k_b, "b.png").unwrap();

        let first = store.try_dequeue_next_work_item(None).unwrap().unwrap();
        let second = store
            .try_dequeue_next_work_item(Some(&first.device_id))
            .unwrap()
            .unwrap();
        assert_ne!(first.device_id, second.device_id);

        // Simulate crash while `first` was in `tagging`: recover_on_startup requeues it.
        let active = store.recover_on_startup(7, 30).unwrap();
        assert!(active.contains(&j_a.job_id));
        assert!(active.contains(&j_b.job_id));
        let requeued = store.try_dequeue_next_work_item(None).unwrap().unwrap();
        assert!(requeued.item_key == k_a || requeued.item_key == k_b);
    }
}
