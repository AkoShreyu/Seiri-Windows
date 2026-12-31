//! Safe PC-side backup of phone originals (`seiri-bridge-contract/1.0` §6.7):
//! path sanitization, drive-space quota, SHA-256 deduplication, atomic file placement,
//! and desktop `.seiri.json` sidecars (`merge` / `replace`).

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use seiri_core::{BridgeSettings, TagCategory, normalize_tag_name};
use seiri_media::{
    SeiriMetadataSidecar, read_seiri_sidecar_or_default, round_confidence, seiri_sidecar_path_for,
    write_seiri_sidecar_atomic,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::BridgeError;
use crate::models::{BackupIndexEntry, BackupUploadItemInfo, CachedTagEntry, DeviceRecord};
use crate::sniffer::try_validate_original;
use crate::spool::{available_free_bytes, normalize_lexical};
use crate::store::{JobStore, is_valid_item_key};

pub const MAX_FULL_PATH_LENGTH: usize = 248;

const RESERVED_DEVICE_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupGate {
    pub allowed: bool,
    pub http_status: u16,
    pub error_code: String,
    pub error_message: String,
    pub backup_root: PathBuf,
    pub min_free_gb: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupCommitOutcome {
    pub succeeded: bool,
    pub http_status: u16,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub offset: i64,
    pub complete: bool,
    pub state: Option<String>,
    pub deduplicated: bool,
    pub rel_path: Option<String>,
}

impl BackupCommitOutcome {
    #[must_use]
    pub fn error(status: u16, code: &str, message: &str) -> Self {
        Self {
            succeeded: false,
            http_status: status,
            error_code: Some(code.to_string()),
            error_message: Some(message.to_string()),
            offset: 0,
            complete: false,
            state: None,
            deduplicated: false,
            rel_path: None,
        }
    }

    #[must_use]
    pub fn stored(offset: i64, deduplicated: bool, rel_path: String) -> Self {
        Self {
            succeeded: true,
            http_status: 200,
            error_code: None,
            error_message: None,
            offset,
            complete: true,
            state: Some("stored".to_string()),
            deduplicated,
            rel_path: Some(rel_path),
        }
    }
}

// ---------------------------------------------------------------------------
// Path sanitization (`BackupPathSanitizer.cs`)
// ---------------------------------------------------------------------------

#[must_use]
pub fn sanitize_segment(raw: Option<&str>, fallback: &str) -> String {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return fallback.to_string();
    };
    if trimmed == "." || trimmed == ".." || is_bare_drive_prefix(trimmed) {
        return fallback.to_string();
    }
    let mut cleaned = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if (ch as u32) < 0x20
            || ch as u32 == 0x7F
            || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        {
            cleaned.push('_');
        } else {
            cleaned.push(ch);
        }
    }
    while cleaned.contains("..") {
        cleaned = cleaned.replace("..", ".");
    }
    let mut out = cleaned.trim().trim_end_matches(['.', ' ']).to_string();
    if out.is_empty() || out == "." || out == ".." {
        return fallback.to_string();
    }
    if is_reserved_windows_name(&out) {
        out.insert(0, '_');
    }
    out
}

#[must_use]
pub fn sanitize_album_segments(
    album_rel_path: Option<&str>,
    album_name: Option<&str>,
) -> Vec<String> {
    let source = album_rel_path
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| album_name.map(str::trim).filter(|s| !s.is_empty()));
    let Some(source) = source else {
        return vec!["Unsorted".to_string()];
    };
    let mut result = Vec::new();
    for part in source.split(['/', '\\']) {
        let t = part.trim();
        if t.is_empty() || t == "." || t == ".." || is_bare_drive_prefix(t) {
            continue;
        }
        let clean = sanitize_segment(Some(t), "");
        if !clean.is_empty() {
            result.push(clean);
        }
    }
    if result.is_empty() {
        vec!["Unsorted".to_string()]
    } else {
        result
    }
}

#[must_use]
pub fn sanitize_file_name(
    orig_name: Option<&str>,
    fallback_ext: Option<&str>,
    sha256_hex: &str,
) -> (String, String) {
    let short_hash: String = if sha256_hex.is_empty() {
        "00000000".to_string()
    } else {
        sha256_hex.to_ascii_lowercase().chars().take(8).collect()
    };

    let mut leaf = String::new();
    if let Some(raw) = orig_name.map(str::trim).filter(|s| !s.is_empty()) {
        for part in raw.split(['/', '\\']).rev() {
            let p = part.trim();
            if !p.is_empty() && p != "." && p != ".." && !is_bare_drive_prefix(p) {
                leaf = p.to_string();
                break;
            }
        }
    }

    let clean_leaf = sanitize_segment(Some(&leaf), "");
    if clean_leaf.is_empty() {
        return (
            format!("item_{short_hash}"),
            normalize_extension(fallback_ext),
        );
    }

    let p = Path::new(&clean_leaf);
    let raw_ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
    let ext = if raw_ext.trim().is_empty() {
        normalize_extension(fallback_ext)
    } else {
        normalize_extension(Some(raw_ext))
    };
    let mut stem = p
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
        .trim_end_matches(['.', ' '])
        .to_string();
    if stem.is_empty() {
        stem = format!("item_{short_hash}");
    } else if is_reserved_windows_name(&stem) {
        stem.insert(0, '_');
    }
    (stem, ext)
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_target_path(
    backup_root: &Path,
    device_name: &str,
    album_rel_path: Option<&str>,
    album_name: Option<&str>,
    orig_name: Option<&str>,
    fallback_ext: Option<&str>,
    sha256_hex: &str,
    existing_hash_at_rel_path: &dyn Fn(&str) -> Option<String>,
    file_exists: &dyn Fn(&Path) -> bool,
) -> Result<(PathBuf, String), BridgeError> {
    if backup_root.as_os_str().is_empty() {
        return Err(BridgeError::InvalidArgument(
            "Backup root cannot be empty.".to_string(),
        ));
    }
    let root_full = normalize_lexical(&absolutize(backup_root)?);

    let mut safe_device = sanitize_segment(Some(device_name), "Phone");
    if safe_device.chars().count() > 40 {
        safe_device = safe_device
            .chars()
            .take(40)
            .collect::<String>()
            .trim_end_matches(['.', ' '])
            .to_string();
        if safe_device.is_empty() {
            safe_device = "Phone".to_string();
        }
    }

    let mut album_segments = sanitize_album_segments(album_rel_path, album_name);
    let (mut stem, ext) = sanitize_file_name(orig_name, fallback_ext, sha256_hex);

    const SUFFIX_HEADROOM: usize = 12;
    let base_len = root_full.to_string_lossy().len() + 1 + safe_device.len() + 1;
    let max_album_and_file = MAX_FULL_PATH_LENGTH.saturating_sub(base_len + SUFFIX_HEADROOM);
    if max_album_and_file < 24 {
        return Err(BridgeError::InvalidArgument(
            "Backup root path is too long to safely store files.".to_string(),
        ));
    }

    let joined_album = album_segments.join("/");
    let max_album_chars = max_album_and_file
        .saturating_sub((stem.len() + ext.len()).min(48))
        .max(12);
    if joined_album.len() > max_album_chars {
        let album_hash: String = hex::encode(Sha256::digest(joined_album.as_bytes()))
            .chars()
            .take(8)
            .collect();
        let last = album_segments
            .last()
            .cloned()
            .unwrap_or_else(|| "Album".into());
        let room = max_album_chars.saturating_sub(9).max(4);
        let truncated: String = last
            .chars()
            .take(room)
            .collect::<String>()
            .trim_end_matches(['.', ' '])
            .to_string();
        let collapsed = format!("{truncated}_{album_hash}");
        album_segments = vec![collapsed];
    }

    let mut dir_full = root_full.join(&safe_device);
    for seg in &album_segments {
        dir_full.push(seg);
    }
    let max_stem_len = MAX_FULL_PATH_LENGTH
        .saturating_sub(dir_full.to_string_lossy().len() + 1 + ext.len() + SUFFIX_HEADROOM)
        .max(8);
    if stem.len() > max_stem_len {
        let short_hash: String = sha256_hex.to_ascii_lowercase().chars().take(6).collect();
        let keep = max_stem_len.saturating_sub(short_hash.len() + 1).max(1);
        let trunc: String = stem
            .chars()
            .take(keep)
            .collect::<String>()
            .trim_end_matches(['.', ' '])
            .to_string();
        stem = format!("{trunc}_{short_hash}");
    }

    let candidate_rel = |cand_stem: &str| -> String {
        let mut parts = Vec::with_capacity(2 + album_segments.len());
        parts.push(safe_device.clone());
        parts.extend(album_segments.iter().cloned());
        parts.push(format!("{cand_stem}{ext}"));
        parts.join("/")
    };

    for n in 1..=100 {
        let cand_stem = if n == 1 {
            stem.clone()
        } else {
            format!("{stem} ({n})")
        };
        let rel_unix = candidate_rel(&cand_stem);
        let full = join_contained(&root_full, &rel_unix)?;
        if let Some(tracked_hash) = existing_hash_at_rel_path(&rel_unix) {
            if tracked_hash.eq_ignore_ascii_case(sha256_hex) {
                return Ok((full, rel_unix));
            }
            continue;
        }
        if file_exists(&full) {
            continue;
        }
        return Ok((full, rel_unix));
    }

    let short8: String = sha256_hex.to_ascii_lowercase().chars().take(8).collect();
    let final_rel = candidate_rel(&format!("{stem}~{short8}"));
    let final_full = join_contained(&root_full, &final_rel)?;
    Ok((final_full, final_rel))
}

fn absolutize(path: &Path) -> Result<PathBuf, BridgeError> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(std::env::current_dir()?.join(path))
    }
}

fn join_contained(root_full: &Path, rel_unix: &str) -> Result<PathBuf, BridgeError> {
    let mut candidate = root_full.to_path_buf();
    for seg in rel_unix.split('/') {
        if !seg.is_empty() {
            candidate.push(seg);
        }
    }
    let normalized = normalize_lexical(&candidate);
    if !normalized.starts_with(root_full) {
        return Err(BridgeError::InvalidArgument(format!(
            "Backup path '{}' escapes backup root",
            normalized.display()
        )));
    }
    Ok(normalized)
}

fn is_bare_drive_prefix(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn is_reserved_windows_name(segment: &str) -> bool {
    let upper = segment.to_ascii_uppercase();
    if RESERVED_DEVICE_NAMES.contains(&upper.as_str()) {
        return true;
    }
    if let Some((stem, _)) = upper.split_once('.') {
        return RESERVED_DEVICE_NAMES.contains(&stem);
    }
    false
}

fn normalize_extension(ext: Option<&str>) -> String {
    let Some(raw) = ext.map(str::trim).filter(|s| !s.is_empty()) else {
        return ".jpg".to_string();
    };
    let mut cleaned: String = raw
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '.')
        .collect();
    if cleaned.is_empty() {
        return ".jpg".to_string();
    }
    if !cleaned.starts_with('.') {
        cleaned.insert(0, '.');
    }
    cleaned = cleaned.to_ascii_lowercase();
    if cleaned.len() > 10 {
        cleaned.truncate(10);
    }
    cleaned
}

// ---------------------------------------------------------------------------
// Desktop `.seiri.json` sidecar writer
// ---------------------------------------------------------------------------

#[must_use]
pub fn build_desktop_sidecar(
    new_tags: &[CachedTagEntry],
    new_rating: Option<&str>,
    existing_sidecar_json: Option<&str>,
    retag_policy: &str,
) -> String {
    let use_merge = !retag_policy.eq_ignore_ascii_case("replace");
    let mut doc = if use_merge
        && let Some(existing) = existing_sidecar_json.filter(|s| !s.trim().is_empty())
    {
        serde_json::from_str::<SeiriMetadataSidecar>(existing).unwrap_or_default()
    } else {
        SeiriMetadataSidecar::default()
    };

    if doc.manual_tags.rating.is_none()
        && let Some(r) = new_rating.map(normalize_tag_name).filter(|s| !s.is_empty())
        && (doc.rating.is_empty() || !use_merge)
    {
        doc.rating.clear();
        doc.rating.insert(r, None);
    }

    for rec in new_tags {
        let name = normalize_tag_name(&rec.name);
        if name.is_empty() {
            continue;
        }
        let cat = TagCategory::parse(&rec.category).unwrap_or(TagCategory::General);
        if cat == TagCategory::Rating {
            if doc.manual_tags.rating.is_none() && (doc.rating.is_empty() || !use_merge) {
                doc.rating.clear();
                doc.rating
                    .insert(name, Some(round_confidence(rec.confidence)));
            }
            continue;
        }
        if let Some(map) = doc.model_map_mut(cat) {
            let entry = map.entry(name).or_insert(None);
            let conf = round_confidence(rec.confidence);
            if entry.is_none_or(|cur| conf > cur) || !use_merge {
                *entry = Some(conf);
            }
        }
    }

    if doc.is_empty() {
        return String::new();
    }
    serde_json::to_string_pretty(&doc).unwrap_or_default()
}

pub fn write_sidecar_next_to_image(
    image_full_path: &Path,
    new_tags: &[CachedTagEntry],
    new_rating: Option<&str>,
    retag_policy: &str,
) -> Result<(), BridgeError> {
    let sidecar_path = seiri_sidecar_path_for(image_full_path);
    let existing = read_seiri_sidecar_or_default(&sidecar_path).ok();
    let existing_json = existing.as_ref().and_then(|d| {
        (!d.is_empty())
            .then(|| serde_json::to_string(d).ok())
            .flatten()
    });
    let body = build_desktop_sidecar(new_tags, new_rating, existing_json.as_deref(), retag_policy);
    if body.trim().is_empty() {
        return Ok(());
    }
    if let Ok(doc) = serde_json::from_str::<SeiriMetadataSidecar>(&body) {
        write_seiri_sidecar_atomic(image_full_path, &doc)
            .map_err(|e| BridgeError::Other(e.to_string()))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// BackupStore (`BackupStore.cs`)
// ---------------------------------------------------------------------------

pub type SettingsProvider = Arc<dyn Fn() -> BridgeSettings + Send + Sync>;
pub type FreeBytesProvider = Arc<dyn Fn(&Path) -> u64 + Send + Sync>;
pub type LowDiskCallback = Arc<dyn Fn(String) + Send + Sync>;

#[derive(Clone)]
pub struct BackupStore {
    store: Arc<JobStore>,
    settings_fn: SettingsProvider,
    free_bytes_fn: FreeBytesProvider,
    low_disk_cb: Arc<Mutex<Option<LowDiskCallback>>>,
}

impl BackupStore {
    #[must_use]
    pub fn new(store: Arc<JobStore>, settings_fn: SettingsProvider) -> Self {
        Self {
            store,
            settings_fn,
            free_bytes_fn: Arc::new(available_free_bytes),
            low_disk_cb: Arc::new(Mutex::new(None)),
        }
    }

    #[must_use]
    pub fn with_free_bytes_provider(mut self, provider: FreeBytesProvider) -> Self {
        self.free_bytes_fn = provider;
        self
    }

    pub fn set_low_disk_callback(&self, cb: LowDiskCallback) {
        if let Ok(mut g) = self.low_disk_cb.lock() {
            *g = Some(cb);
        }
    }

    #[must_use]
    pub fn evaluate_gate(&self, device: &DeviceRecord) -> BackupGate {
        let settings = (self.settings_fn)();
        let min_free_gb = settings.backup_min_free_gb.max(1);
        if !settings.backup_enabled {
            return BackupGate {
                allowed: false,
                http_status: 403,
                error_code: "backup_unavailable".to_string(),
                error_message: "Originals backup is disabled on this PC.".to_string(),
                backup_root: PathBuf::new(),
                min_free_gb,
            };
        }
        if !device.allow_backup {
            return BackupGate {
                allowed: false,
                http_status: 403,
                error_code: "backup_unavailable".to_string(),
                error_message: "Originals backup is disabled for this device.".to_string(),
                backup_root: PathBuf::new(),
                min_free_gb,
            };
        }
        if settings.backup_root.trim().is_empty() {
            return BackupGate {
                allowed: false,
                http_status: 403,
                error_code: "backup_unavailable".to_string(),
                error_message: "Backup root folder is not configured on this PC.".to_string(),
                backup_root: PathBuf::new(),
                min_free_gb,
            };
        }
        let root = absolutize(Path::new(settings.backup_root.trim()))
            .unwrap_or_else(|_| PathBuf::from(settings.backup_root.trim()));
        BackupGate {
            allowed: true,
            http_status: 200,
            error_code: String::new(),
            error_message: String::new(),
            backup_root: normalize_lexical(&root),
            min_free_gb,
        }
    }

    #[must_use]
    pub fn has_enough_disk_space(
        &self,
        backup_root: &Path,
        incoming_bytes: u64,
        min_free_gb: u32,
    ) -> bool {
        let reserve = u64::from(min_free_gb.max(1)) * 1024 * 1024 * 1024;
        let free = (self.free_bytes_fn)(backup_root);
        if free < incoming_bytes.saturating_add(reserve) {
            let free_gb = (free as f64) / (1024.0 * 1024.0 * 1024.0);
            let msg = format!(
                "Backup paused: {free_gb:.1} GB free on backup drive (minimum {} GB required).",
                min_free_gb.max(1)
            );
            tracing::warn!("{msg}");
            if let Ok(g) = self.low_disk_cb.lock()
                && let Some(cb) = g.as_ref()
            {
                cb(msg);
            }
            return false;
        }
        true
    }

    pub fn try_deduplicate_by_header(
        &self,
        item: &BackupUploadItemInfo,
        device: &DeviceRecord,
        backup_root: &Path,
        header_sha256: &str,
        orig_part_path: &Path,
    ) -> Result<Option<BackupCommitOutcome>, BridgeError> {
        let normalized_sha = header_sha256.trim().to_ascii_lowercase();
        if !is_valid_item_key(&normalized_sha) {
            return Ok(None);
        }

        let entries = self.store.find_backups_by_hash(&normalized_sha)?;
        let Some(physical) = find_first_existing_on_disk(backup_root, &entries, &device.device_id)
        else {
            return Ok(None);
        };

        let (_, alias_rel) = self.resolve_target_path(
            backup_root,
            &device.name,
            item.album_path.as_deref(),
            item.album_name.as_deref(),
            Some(&item.orig_name),
            Some(&item.ext),
            &normalized_sha,
        )?;
        self.store.record_backup_stored(
            &item.job_id,
            &item.item_key,
            &normalized_sha,
            &alias_rel,
            item.orig_bytes,
            &device.device_id,
        )?;
        if let Ok(phys_full) = join_contained(&normalize_lexical(backup_root), &physical.rel_path) {
            let _ = self.write_sidecar_if_tags_exist(
                &item.job_id,
                &item.item_key,
                item.model_sig.as_deref(),
                &phys_full,
            );
        }
        let _ = fs::remove_file(orig_part_path);
        Ok(Some(BackupCommitOutcome::stored(
            item.orig_bytes,
            true,
            physical.rel_path,
        )))
    }

    pub fn commit_uploaded_original(
        &self,
        item: &BackupUploadItemInfo,
        device: &DeviceRecord,
        backup_root: &Path,
        min_free_gb: u32,
        part_path: &Path,
        declared_header_sha: Option<&str>,
    ) -> Result<BackupCommitOutcome, BridgeError> {
        let actual_sha = sha256_file_hex(part_path)?;
        let header_sha = declared_header_sha
            .map(str::trim)
            .unwrap_or("")
            .to_ascii_lowercase();
        if !header_sha.is_empty() && header_sha != actual_sha {
            let _ = fs::remove_file(part_path);
            return Ok(BackupCommitOutcome::error(
                400,
                "hash_mismatch",
                "Uploaded original SHA-256 did not match X-Content-SHA256.",
            ));
        }

        let sniffed_ext = match try_validate_original(part_path) {
            Ok(ext) => ext,
            Err(err) => {
                let _ = fs::remove_file(part_path);
                return Ok(BackupCommitOutcome::error(400, "unsupported_type", &err));
            }
        };

        let entries = self.store.find_backups_by_hash(&actual_sha)?;
        if let Some(physical) =
            find_first_existing_on_disk(backup_root, &entries, &device.device_id)
        {
            let (_, alias_rel) = self.resolve_target_path(
                backup_root,
                &device.name,
                item.album_path.as_deref(),
                item.album_name.as_deref(),
                Some(&item.orig_name),
                Some(sniffed_ext),
                &actual_sha,
            )?;
            self.store.record_backup_stored(
                &item.job_id,
                &item.item_key,
                &actual_sha,
                &alias_rel,
                item.orig_bytes,
                &device.device_id,
            )?;
            if let Ok(phys_full) =
                join_contained(&normalize_lexical(backup_root), &physical.rel_path)
            {
                let _ = self.write_sidecar_if_tags_exist(
                    &item.job_id,
                    &item.item_key,
                    item.model_sig.as_deref(),
                    &phys_full,
                );
            }
            let _ = fs::remove_file(part_path);
            return Ok(BackupCommitOutcome::stored(
                item.orig_bytes,
                true,
                physical.rel_path,
            ));
        }

        if !self.has_enough_disk_space(
            backup_root,
            u64::try_from(item.orig_bytes.max(0)).unwrap_or(0),
            min_free_gb,
        ) {
            return Ok(BackupCommitOutcome::error(
                507,
                "disk_full",
                "Insufficient free disk space on backup drive.",
            ));
        }

        let (dest_full, rel_unix) = self.resolve_target_path(
            backup_root,
            &device.name,
            item.album_path.as_deref(),
            item.album_name.as_deref(),
            Some(&item.orig_name),
            Some(sniffed_ext),
            &actual_sha,
        )?;
        if let Some(parent) = dest_full.parent() {
            fs::create_dir_all(parent)?;
        }

        let tmp_dest = dest_full
            .parent()
            .unwrap_or(backup_root)
            .join(format!(".~seiri-{}.tmp", Uuid::new_v4().simple()));
        {
            let mut src = File::open(part_path)?;
            let mut dst = File::options()
                .write(true)
                .create_new(true)
                .open(&tmp_dest)?;
            std::io::copy(&mut src, &mut dst)?;
            dst.sync_all()?;
        }
        if let Err(err) = fs::rename(&tmp_dest, &dest_full) {
            let _ = fs::remove_file(&tmp_dest);
            return Err(BridgeError::Io(err));
        }
        let _ = fs::remove_file(part_path);

        self.store.record_backup_stored(
            &item.job_id,
            &item.item_key,
            &actual_sha,
            &rel_unix,
            item.orig_bytes,
            &device.device_id,
        )?;
        self.write_sidecar_if_tags_exist(
            &item.job_id,
            &item.item_key,
            item.model_sig.as_deref(),
            &dest_full,
        )?;
        Ok(BackupCommitOutcome::stored(
            item.orig_bytes,
            false,
            rel_unix,
        ))
    }

    pub fn sync_sidecar_after_tagging(
        &self,
        job_id: &str,
        device_id: &str,
        item_key: &str,
    ) -> Result<(), BridgeError> {
        let settings = (self.settings_fn)();
        if !settings.backup_enabled || settings.backup_root.trim().is_empty() {
            return Ok(());
        }
        let Some(item) = self
            .store
            .get_backup_upload_item(job_id, device_id, item_key)?
        else {
            return Ok(());
        };
        if item.backup_state.as_deref() != Some("stored") {
            return Ok(());
        }
        let Some(orig_sha) = item.orig_sha256.as_deref() else {
            return Ok(());
        };
        let backup_root = normalize_lexical(&absolutize(Path::new(settings.backup_root.trim()))?);
        let by_hash = self.store.find_backups_by_hash(orig_sha)?;
        let Some(physical) = find_first_existing_on_disk(&backup_root, &by_hash, device_id) else {
            return Ok(());
        };
        let full = join_contained(&backup_root, &physical.rel_path)?;
        self.write_sidecar_if_tags_exist(job_id, item_key, item.model_sig.as_deref(), &full)
    }

    fn write_sidecar_if_tags_exist(
        &self,
        job_id: &str,
        item_key: &str,
        model_sig: Option<&str>,
        image_full_path: &Path,
    ) -> Result<(), BridgeError> {
        let Some(cached) = self.store.get_cached_tags_for_item(item_key, model_sig)? else {
            return Ok(());
        };
        let settings = (self.settings_fn)();
        let stored_policy = self.store.get_job_policy(job_id)?;
        let policy = stored_policy
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&settings.retag_policy);
        write_sidecar_next_to_image(
            image_full_path,
            &cached.tags,
            cached.rating.as_deref(),
            policy,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_target_path(
        &self,
        backup_root: &Path,
        device_name: &str,
        album_path: Option<&str>,
        album_name: Option<&str>,
        orig_name: Option<&str>,
        ext: Option<&str>,
        sha256_hex: &str,
    ) -> Result<(PathBuf, String), BridgeError> {
        let root_full = normalize_lexical(backup_root);
        let probe = resolve_target_path(
            &root_full,
            device_name,
            album_path,
            album_name,
            orig_name,
            ext,
            sha256_hex,
            &|_| None,
            &|_| false,
        )?;
        let mut known = std::collections::HashMap::new();
        if let Some(h) = self.store.find_hash_at_rel_path(&probe.1)? {
            known.insert(probe.1.clone(), h);
        }
        if !known.is_empty() || probe.0.exists() {
            let rel_path = Path::new(&probe.1);
            let dir_rel = rel_path
                .parent()
                .and_then(|p| p.to_str())
                .unwrap_or("")
                .replace('\\', "/");
            let base_stem = rel_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("item");
            let ext_dot = rel_path
                .extension()
                .and_then(|s| s.to_str())
                .map(|e| format!(".{e}"))
                .unwrap_or_default();
            for n in 2..=16 {
                let alt_rel = if dir_rel.is_empty() {
                    format!("{base_stem} ({n}){ext_dot}")
                } else {
                    format!("{dir_rel}/{base_stem} ({n}){ext_dot}")
                };
                if let Some(h) = self.store.find_hash_at_rel_path(&alt_rel)? {
                    known.insert(alt_rel, h);
                } else if join_contained(&root_full, &alt_rel)
                    .map(|p| !p.exists())
                    .unwrap_or(true)
                {
                    break;
                }
            }
        }
        resolve_target_path(
            &root_full,
            device_name,
            album_path,
            album_name,
            orig_name,
            ext,
            sha256_hex,
            &|rel| known.get(rel).cloned(),
            &|p| p.exists(),
        )
    }
}

fn find_first_existing_on_disk(
    backup_root: &Path,
    entries: &[BackupIndexEntry],
    device_id: &str,
) -> Option<BackupIndexEntry> {
    let root_full = normalize_lexical(backup_root);
    for entry in entries {
        if entry.device_id != device_id {
            continue;
        }
        if let Ok(full) = join_contained(&root_full, &entry.rel_path)
            && full.is_file()
        {
            return Some(entry.clone());
        }
    }
    None
}

pub(crate) fn sha256_file_hex(path: &Path) -> Result<String, BridgeError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizer_prevents_traversal_reserved_names_and_ads() {
        assert_eq!(sanitize_segment(Some(".."), "Fallback"), "Fallback");
        assert_eq!(sanitize_segment(Some("C:"), "Fallback"), "Fallback");
        assert_eq!(sanitize_segment(Some("CON"), "Fallback"), "_CON");
        assert_eq!(
            sanitize_segment(Some("file.png:zone"), "Fallback"),
            "file.png_zone"
        );
        assert_eq!(
            sanitize_album_segments(Some("../../DCIM/Camera"), None),
            vec!["DCIM".to_string(), "Camera".to_string()]
        );

        let root = std::env::temp_dir().join("seiri-san-test");
        let sha_a = "a".repeat(64);
        let sha_b = "b".repeat(64);
        let (full1, rel1) = resolve_target_path(
            &root,
            "Pixel 8",
            Some("Pictures/Reddit"),
            None,
            Some("img.png"),
            Some(".png"),
            &sha_a,
            &|_| None,
            &|_| false,
        )
        .unwrap();
        assert_eq!(rel1, "Pixel 8/Pictures/Reddit/img.png");
        assert!(full1.to_string_lossy().len() <= MAX_FULL_PATH_LENGTH);

        // Collision with different hash -> appends (2)
        let (_, rel2) = resolve_target_path(
            &root,
            "Pixel 8",
            Some("Pictures/Reddit"),
            None,
            Some("img.png"),
            Some(".png"),
            &sha_b,
            &|r| {
                if r == "Pixel 8/Pictures/Reddit/img.png" {
                    Some(sha_a.clone())
                } else {
                    None
                }
            },
            &|_| false,
        )
        .unwrap();
        assert_eq!(rel2, "Pixel 8/Pictures/Reddit/img (2).png");
    }

    #[test]
    fn desktop_sidecar_merge_and_replace_policies() {
        let existing = r#"{
            "rating": { "sensitive": 0.91 },
            "character": { "hatsune miku": 0.88 },
            "general": { "1girl": 0.97, "smile": 0.82 }
        }"#;
        let new_tags = vec![
            CachedTagEntry {
                name: "long_hair".into(),
                category: "general".into(),
                confidence: 0.9,
            },
            CachedTagEntry {
                name: "rem".into(),
                category: "character".into(),
                confidence: 0.95,
            },
        ];
        let merged = build_desktop_sidecar(&new_tags, Some("general"), Some(existing), "merge");
        let m_doc: SeiriMetadataSidecar = serde_json::from_str(&merged).unwrap();
        assert!(!merged.contains("\"version\""));
        assert!(m_doc.rating.contains_key("sensitive"));
        assert!(m_doc.character.contains_key("hatsune miku"));
        assert!(m_doc.character.contains_key("rem"));
        assert!(m_doc.general.contains_key("smile"));
        assert!(m_doc.general.contains_key("long hair"));

        let replaced = build_desktop_sidecar(&new_tags, Some("general"), Some(existing), "replace");
        let r_doc: SeiriMetadataSidecar = serde_json::from_str(&replaced).unwrap();
        assert!(r_doc.rating.contains_key("general"));
        assert!(!r_doc.character.contains_key("hatsune miku"));
        assert!(r_doc.character.contains_key("rem"));
    }
}
