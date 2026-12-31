//! Incremental multi-folder scan into SQLite v6.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use seiri_core::{MediaKind, MediaUpsert, TagSource};
use seiri_db::{CaptionKind, LibraryDb, MediaCaptionRecord, MediaStamp, ScoredTag};

use crate::error::MediaError;
use crate::probe::probe_file;
use crate::sidecar::{SeiriMetadataSidecar, read_seiri_sidecar, seiri_sidecar_path_for};
use crate::timefmt::format_system_time;
use crate::walk::{
    WalkedFile, normalize_lexical, relative_unix, walk_under, walk_under_with_progress,
};

/// One library root to scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanRoot {
    pub path: PathBuf,
    pub label: Option<String>,
}

impl ScanRoot {
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            label: None,
        }
    }

    #[must_use]
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }
}

/// What one scan did. Dimensions are on the SQLite rows after this returns.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScanReport {
    pub seen: usize,
    pub added: usize,
    pub updated: usize,
    pub skipped: usize,
    pub missing: usize,
    pub errors: Vec<String>,
    pub folders: Vec<ScannedFolder>,
}

/// A folder row written by the scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedFolder {
    pub folder_id: i64,
    pub root: PathBuf,
}

/// A library change the watcher (and a rescan) can show without rebuilding the gallery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryChange {
    Upserted { id: i64, rel_path: String },
    Modified { id: i64, rel_path: String },
    Renamed { id: i64, from: String, to: String },
    Missing { id: i64, rel_path: String },
}

/// True when size, mtime, hash, and the dimensions a layout needs are already stored.
#[must_use]
pub fn is_unchanged(stamp: &MediaStamp, file: &WalkedFile) -> bool {
    let Ok(size) = i64::try_from(file.byte_size) else {
        return false;
    };
    if stamp.byte_size != size || stamp.mtime_utc != file.mtime_utc {
        return false;
    }
    if stamp.content_hash.as_deref().unwrap_or("").is_empty() {
        return false;
    }
    match file.kind {
        MediaKind::Image => {
            stamp.width.is_some() && stamp.height.is_some() && stamp.is_animated.is_some()
        }
        MediaKind::Video => {
            stamp.duration_ms.is_some_and(|d| d > 0)
                && stamp.width.is_some()
                && stamp.height.is_some()
        }
    }
}

/// Stage reported by [`scan_roots_with_progress`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanPhase {
    Discovering,
    Indexing,
    Finalizing,
}

/// Live progress emitted while discovering and indexing library folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanProgress {
    pub phase: ScanPhase,
    pub root_label: String,
    pub discovered: usize,
    pub processed: usize,
    pub total: usize,
}

/// Scan each root into `db`. Unchanged files are not hashed or decoded again.
///
/// # Errors
///
/// Returns an error when a root cannot be opened or the database write fails.
/// A single unreadable file is recorded on [`ScanReport::errors`] and the scan continues.
pub fn scan_roots(db: &LibraryDb, roots: &[ScanRoot]) -> Result<ScanReport, MediaError> {
    scan_roots_with_progress(db, roots, &mut |_| {})
}

/// Scan each root into `db`, reporting phase, discovered count, and processed items.
///
/// # Errors
///
/// Returns an error when a root cannot be opened or the database write fails.
pub fn scan_roots_with_progress(
    db: &LibraryDb,
    roots: &[ScanRoot],
    on_progress: &mut dyn FnMut(&ScanProgress),
) -> Result<ScanReport, MediaError> {
    let mut report = ScanReport::default();
    for root in roots {
        scan_one(db, root, &mut report, on_progress)?;
    }
    Ok(report)
}

/// Number of walked files committed per SQLite write transaction during `scan_roots`.
const SCAN_CHUNK_SIZE: usize = 250;

fn scan_one(
    db: &LibraryDb,
    root: &ScanRoot,
    report: &mut ScanReport,
    on_progress: &mut dyn FnMut(&ScanProgress),
) -> Result<(), MediaError> {
    let canonical = root
        .path
        .canonicalize()
        .map_err(|err| MediaError::message(format!("{}: {err}", root.path.display())))?;
    let root_label = root
        .label
        .clone()
        .or_else(|| {
            canonical
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| seiri_core::strip_verbatim_str(&canonical.to_string_lossy()));
    let folder_id = db.upsert_folder(&canonical.display().to_string(), root.label.as_deref())?;
    on_progress(&ScanProgress {
        phase: ScanPhase::Discovering,
        root_label: root_label.clone(),
        discovered: 0,
        processed: 0,
        total: 0,
    });
    let walked = walk_under_with_progress(&canonical, &canonical, &mut |discovered| {
        on_progress(&ScanProgress {
            phase: ScanPhase::Discovering,
            root_label: root_label.clone(),
            discovered,
            processed: 0,
            total: 0,
        });
    })?;
    report.errors.extend(walked.errors);
    apply_walk(
        db,
        folder_id,
        &canonical,
        &root_label,
        &walked.files,
        report,
        on_progress,
    )?;
    db.set_folder_rescanned_at(folder_id, &format_system_time(SystemTime::now()))?;
    report.folders.push(ScannedFolder {
        folder_id,
        root: canonical,
    });
    Ok(())
}

struct PreparedSeiriSync {
    media_id: i64,
    seiri_mtime: Option<String>,
    doc: Option<SeiriMetadataSidecar>,
}

struct PreparedIngestOp<'a> {
    file: &'a WalkedFile,
    rel: String,
    existing: Option<&'a MediaStamp>,
    probe: crate::probe::Probe,
    seiri_mtime: Option<String>,
    seiri_doc: Option<SeiriMetadataSidecar>,
}

enum PreparedWalkOp<'a> {
    SeiriJson {
        raw_rel: &'a str,
        op: PreparedSeiriSync,
    },
    Ingest(PreparedIngestOp<'a>),
}

fn apply_walk(
    db: &LibraryDb,
    folder_id: i64,
    root: &Path,
    root_label: &str,
    files: &[WalkedFile],
    report: &mut ScanReport,
    on_progress: &mut dyn FnMut(&ScanProgress),
) -> Result<(), MediaError> {
    let total = files.len();
    on_progress(&ScanProgress {
        phase: ScanPhase::Indexing,
        root_label: root_label.to_string(),
        discovered: total,
        processed: 0,
        total,
    });
    let stamps = db.media_stamps(folder_id)?;
    let by_path: HashMap<&str, &MediaStamp> = stamps
        .iter()
        .map(|stamp| (stamp.rel_path.as_str(), stamp))
        .collect();
    let walked_rels: HashSet<&str> = files.iter().map(|f| f.relative_unix.as_str()).collect();
    let mut missing_by_hash: HashMap<&str, Vec<&MediaStamp>> = HashMap::new();
    for stamp in &stamps {
        if let Some(hash) = stamp.content_hash.as_deref()
            && !hash.is_empty()
            && (stamp.is_missing
                || (!walked_rels.contains(stamp.rel_path.as_str())
                    && !join_rel(root, &stamp.rel_path).exists()))
        {
            missing_by_hash.entry(hash).or_default().push(stamp);
        }
    }
    let mut present = Vec::with_capacity(files.len());
    let mut processed = 0usize;
    for chunk in files.chunks(SCAN_CHUNK_SIZE) {
        let mut ops = Vec::new();
        for file in chunk {
            let rel = match allocate_rel(db, folder_id, &file.relative_unix, root, &by_path) {
                Ok(rel) => rel,
                Err(err) => {
                    report.errors.push(err.to_string());
                    continue;
                }
            };
            present.push(rel.clone());
            report.seen += 1;
            if let Some(stamp) = by_path.get(rel.as_str())
                && is_unchanged(stamp, file)
            {
                match prepare_seiri_sync(&file.absolute, stamp.id, stamp.seiri_mtime.as_deref()) {
                    Ok(Some(op)) => {
                        ops.push(PreparedWalkOp::SeiriJson {
                            raw_rel: &file.relative_unix,
                            op,
                        });
                    }
                    Ok(None) => {
                        report.skipped += 1;
                    }
                    Err(err) => {
                        report.errors.push(format!("{}: {err}", file.relative_unix));
                    }
                }
                continue;
            }
            let existing = by_path.get(rel.as_str()).copied();
            match prepare_ingest(root, file, rel, existing) {
                Ok(op) => ops.push(PreparedWalkOp::Ingest(op)),
                Err(err) => report.errors.push(format!("{}: {err}", file.relative_unix)),
            }
        }
        if !ops.is_empty() {
            db.in_transaction(|db| {
                for op in ops {
                    match op {
                        PreparedWalkOp::SeiriJson { raw_rel, op } => {
                            match apply_seiri_sync_op(db, op) {
                                Ok(()) => report.updated += 1,
                                Err(err) => {
                                    report.errors.push(format!("{raw_rel}: {err}"));
                                }
                            }
                        }
                        PreparedWalkOp::Ingest(op) => {
                            let raw_rel = &op.file.relative_unix;
                            match apply_ingest_op(db, folder_id, op, &mut missing_by_hash) {
                                Ok(Ingest::Added) => report.added += 1,
                                Ok(Ingest::Updated) => report.updated += 1,
                                Err(err) => report.errors.push(format!("{raw_rel}: {err}")),
                            }
                        }
                    }
                }
                Ok(())
            })?;
        }
        processed = processed.saturating_add(chunk.len());
        on_progress(&ScanProgress {
            phase: ScanPhase::Indexing,
            root_label: root_label.to_string(),
            discovered: total,
            processed,
            total,
        });
    }
    on_progress(&ScanProgress {
        phase: ScanPhase::Finalizing,
        root_label: root_label.to_string(),
        discovered: total,
        processed: total,
        total,
    });
    db.in_transaction(|db| {
        report.missing += db.reconcile_present(folder_id, &present)?;
        Ok(())
    })?;
    Ok(())
}

enum Ingest {
    Added,
    Updated,
}

fn prepare_seiri_sync(
    media_abs: &Path,
    media_id: i64,
    prev_mtime: Option<&str>,
) -> Result<Option<PreparedSeiriSync>, MediaError> {
    let cur_mtime = seiri_sidecar_mtime(media_abs);
    if cur_mtime.as_deref() == prev_mtime {
        return Ok(None);
    }
    let doc = if cur_mtime.is_some() {
        Some(read_seiri_sidecar(&seiri_sidecar_path_for(media_abs))?)
    } else {
        None
    };
    Ok(Some(PreparedSeiriSync {
        media_id,
        seiri_mtime: cur_mtime,
        doc,
    }))
}

fn apply_seiri_sync_op(db: &LibraryDb, op: PreparedSeiriSync) -> Result<(), seiri_db::DbError> {
    if let Some(ref doc) = op.doc {
        let records = seiri_doc_to_records(op.media_id, doc);
        db.replace_media_captions(op.media_id, &records)?;

        let default_model = doc.models_used.first().cloned();
        let model_tags: Vec<ScoredTag> = doc
            .iter_model_tags()
            .map(|(category, name, confidence)| ScoredTag {
                name: name.to_string(),
                category,
                confidence,
                model_id: default_model.clone(),
            })
            .collect();
        db.replace_tags(op.media_id, TagSource::Model, None, &model_tags)?;

        let manual_tags: Vec<ScoredTag> = doc
            .iter_manual_tags()
            .map(|(category, name)| ScoredTag {
                name: name.to_string(),
                category,
                confidence: None,
                model_id: None,
            })
            .collect();
        db.replace_tags(op.media_id, TagSource::Manual, None, &manual_tags)?;
        db.set_rating(op.media_id, doc.effective_rating())?;
    } else {
        db.replace_media_captions(op.media_id, &[])?;
        db.replace_tags(op.media_id, TagSource::Model, None, &[])?;
        db.replace_tags(op.media_id, TagSource::Manual, None, &[])?;
        db.set_rating(op.media_id, None)?;
    }
    db.set_seiri_mtime(op.media_id, op.seiri_mtime.as_deref())?;
    Ok(())
}

fn seiri_sidecar_mtime(media: &Path) -> Option<String> {
    let p = seiri_sidecar_path_for(media);
    let meta = std::fs::metadata(p).ok()?;
    if !meta.is_file() {
        return None;
    }
    meta.modified().ok().map(format_system_time)
}

fn seiri_doc_to_records(media_id: i64, doc: &SeiriMetadataSidecar) -> Vec<MediaCaptionRecord> {
    let mut out = Vec::with_capacity(doc.captions.len() + doc.transcripts.len());
    for (model_id, cap) in &doc.captions {
        out.push(MediaCaptionRecord {
            media_id,
            model_id: model_id.clone(),
            kind: CaptionKind::Caption,
            text: cap.text.clone(),
            lang: None,
            updated_at: cap.updated_at.clone(),
        });
    }
    for (model_id, tr) in &doc.transcripts {
        out.push(MediaCaptionRecord {
            media_id,
            model_id: model_id.clone(),
            kind: CaptionKind::Transcript,
            text: tr.text.clone(),
            lang: tr.lang.clone(),
            updated_at: tr.updated_at.clone(),
        });
    }
    out
}

fn prepare_ingest<'a>(
    _root: &Path,
    file: &'a WalkedFile,
    rel: String,
    existing: Option<&'a MediaStamp>,
) -> Result<PreparedIngestOp<'a>, MediaError> {
    let probe = probe_file(&file.absolute, file.kind)?;
    let seiri_mtime = seiri_sidecar_mtime(&file.absolute);
    let seiri_doc = if seiri_mtime.is_some() {
        read_seiri_sidecar(&seiri_sidecar_path_for(&file.absolute)).ok()
    } else {
        None
    };
    Ok(PreparedIngestOp {
        file,
        rel,
        existing,
        probe,
        seiri_mtime,
        seiri_doc,
    })
}

fn apply_ingest_op(
    db: &LibraryDb,
    folder_id: i64,
    op: PreparedIngestOp<'_>,
    missing_by_hash: &mut HashMap<&str, Vec<&MediaStamp>>,
) -> Result<Ingest, seiri_db::DbError> {
    let item = media_upsert(folder_id, op.file, &op.rel, &op.probe, None, None);
    if op.existing.is_none()
        && let Some(old) = take_missing_by_hash(missing_by_hash, &op.probe.content_hash, &op.rel)
    {
        db.rebind_media(old.id, &item)?;
        db.set_color_bucket(old.id, op.probe.color_bucket.as_deref())?;
        if op.seiri_doc.is_some() || old.seiri_mtime.is_some() {
            apply_seiri_sync_op(
                db,
                PreparedSeiriSync {
                    media_id: old.id,
                    seiri_mtime: op.seiri_mtime,
                    doc: op.seiri_doc,
                },
            )?;
        }
        return Ok(Ingest::Updated);
    }
    let id = if let Some(old) = op.existing {
        db.rebind_media(old.id, &item)?;
        old.id
    } else {
        db.upsert_media(&item)?
    };
    db.set_color_bucket(id, op.probe.color_bucket.as_deref())?;
    if op.seiri_doc.is_some() || op.existing.is_some_and(|old| old.seiri_mtime.is_some()) {
        apply_seiri_sync_op(
            db,
            PreparedSeiriSync {
                media_id: id,
                seiri_mtime: op.seiri_mtime,
                doc: op.seiri_doc,
            },
        )?;
    }
    Ok(if op.existing.is_some() {
        Ingest::Updated
    } else {
        Ingest::Added
    })
}

fn take_missing_by_hash<'a>(
    missing_by_hash: &mut HashMap<&str, Vec<&'a MediaStamp>>,
    hash: &str,
    new_rel: &str,
) -> Option<&'a MediaStamp> {
    let list = missing_by_hash.get_mut(hash)?;
    let idx = list.iter().position(|stamp| stamp.rel_path != new_rel)?;
    Some(list.remove(idx))
}

fn rename_candidate(
    db: &LibraryDb,
    folder_id: i64,
    hash: &str,
    new_rel: &str,
) -> Result<Option<MediaStamp>, MediaError> {
    let matches = db.media_with_hash(folder_id, hash)?;
    for stamp in matches {
        if stamp.rel_path == new_rel {
            continue;
        }
        let absolute = root_join_rel_from_stamp(db, folder_id, &stamp.rel_path)?;
        if stamp.is_missing || absolute.as_ref().is_none_or(|path| !path.exists()) {
            return Ok(Some(stamp));
        }
    }
    Ok(None)
}

fn root_join_rel_from_stamp(
    db: &LibraryDb,
    folder_id: i64,
    rel: &str,
) -> Result<Option<PathBuf>, MediaError> {
    let root: Option<String> = db
        .connection()
        .query_row(
            "SELECT root_path FROM folders WHERE id = ?1",
            [folder_id],
            |row| row.get(0),
        )
        .map_err(seiri_db::DbError::from)?;
    let Some(root) = root else {
        return Ok(None);
    };
    Ok(Some(join_rel(Path::new(&root), rel)))
}

/// Apply filesystem paths that appeared or disappeared under `root`.
///
/// Existing files are ingested first, so a rename can rebind by hash before the
/// old path is marked missing. This is the call the debounced watcher makes.
///
/// # Errors
///
/// Returns a database or I/O error. Individual probe failures become no change
/// for that path and are skipped.
pub fn sync_paths(
    db: &LibraryDb,
    root: &Path,
    folder_id: i64,
    paths: &[PathBuf],
) -> Result<Vec<LibraryChange>, MediaError> {
    let root = if root.exists() {
        root.canonicalize().unwrap_or_else(|_| root.to_path_buf())
    } else {
        normalize_lexical(root)
    };
    let mut ingest = Vec::new();
    let mut gone = Vec::new();
    let mut sidecars = Vec::new();
    for path in paths {
        let path = normalize_lexical(path);
        if path.is_dir() {
            match walk_under(&root, &path) {
                Ok(walked) => ingest.extend(walked.files),
                Err(err) => gone.push(path_rel(&root, &path).unwrap_or_else(|| err.to_string())),
            }
        } else if is_seiri_json(&path) {
            if !sidecars.iter().any(|seen| seen == &path) {
                sidecars.push(path);
            }
        } else if path.is_file() {
            if let Some(file) = crate::walk::file_record(
                &root,
                &path,
                path.metadata().map(|meta| meta.len()).unwrap_or(0),
                path.metadata()
                    .and_then(|meta| meta.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH),
            ) {
                ingest.push(file);
            }
        } else if let Some(rel) = path_rel(&root, &path) {
            gone.push(rel);
        }
    }
    let mut changes = Vec::new();
    for file in ingest {
        if let Some(change) = sync_one(db, &root, folder_id, &file)? {
            changes.push(change);
        }
    }
    for rel in gone {
        changes.extend(mark_gone(db, &root, folder_id, &rel)?);
    }
    for sidecar_path in sidecars {
        sync_seiri_json_path(db, &root, folder_id, &sidecar_path, &mut changes)?;
    }
    Ok(changes)
}

fn sync_one(
    db: &LibraryDb,
    _root: &Path,
    folder_id: i64,
    file: &WalkedFile,
) -> Result<Option<LibraryChange>, MediaError> {
    let existing = db.media_by_path(&file.relative_unix)?;
    if let Some(row) = &existing
        && row.folder_id == Some(folder_id)
    {
        let has_sidecar_tags = db.media_has_sidecar_tags(row.id)?;
        let prev_stamp = db
            .media_stamps_for_sidecar(folder_id, &row.rel_path, &[])?
            .into_iter()
            .find(|s| s.id == row.id);
        let prev_seiri_mtime = prev_stamp.as_ref().and_then(|s| s.seiri_mtime.clone());
        let prev_is_animated = prev_stamp.as_ref().and_then(|s| s.is_animated);
        let stamp = MediaStamp {
            id: row.id,
            rel_path: row.rel_path.clone(),
            byte_size: row.byte_size,
            mtime_utc: row.mtime_utc.clone(),
            content_hash: row.content_hash.clone(),
            width: row.width,
            height: row.height,
            duration_ms: row.duration_ms,
            is_missing: row.is_missing,
            sidecar_rel: row.sidecar_rel.clone(),
            sidecar_mtime: row.sidecar_mtime.clone(),
            has_sidecar_tags,
            seiri_mtime: prev_seiri_mtime.clone(),
            is_animated: prev_is_animated,
        };
        if is_unchanged(&stamp, file) {
            let seiri_changed = if let Some(op) =
                prepare_seiri_sync(&file.absolute, row.id, prev_seiri_mtime.as_deref())?
            {
                apply_seiri_sync_op(db, op)?;
                true
            } else {
                false
            };
            if row.is_missing {
                db.set_missing(row.id, false)?;
                return Ok(Some(LibraryChange::Upserted {
                    id: row.id,
                    rel_path: row.rel_path.clone(),
                }));
            }
            if seiri_changed {
                return Ok(Some(LibraryChange::Modified {
                    id: row.id,
                    rel_path: row.rel_path.clone(),
                }));
            }
            return Ok(None);
        }
    }
    let probe = probe_file(&file.absolute, file.kind)?;
    let same_folder = existing
        .as_ref()
        .is_some_and(|row| row.folder_id == Some(folder_id));
    if !same_folder
        && let Some(old) =
            rename_candidate(db, folder_id, &probe.content_hash, &file.relative_unix)?
    {
        let from = old.rel_path.clone();
        let item = media_upsert(folder_id, file, &file.relative_unix, &probe, None, None);
        db.rebind_media(old.id, &item)?;
        db.set_color_bucket(old.id, probe.color_bucket.as_deref())?;
        if let Some(op) = prepare_seiri_sync(&file.absolute, old.id, old.seiri_mtime.as_deref())? {
            apply_seiri_sync_op(db, op)?;
        }
        return Ok(Some(LibraryChange::Renamed {
            id: old.id,
            from,
            to: file.relative_unix.clone(),
        }));
    }
    let item = media_upsert(folder_id, file, &file.relative_unix, &probe, None, None);
    let id = db.upsert_media(&item)?;
    db.set_color_bucket(id, probe.color_bucket.as_deref())?;
    if let Some(op) = prepare_seiri_sync(&file.absolute, id, None)? {
        apply_seiri_sync_op(db, op)?;
    }
    let change = if same_folder {
        LibraryChange::Modified {
            id,
            rel_path: file.relative_unix.clone(),
        }
    } else {
        LibraryChange::Upserted {
            id,
            rel_path: file.relative_unix.clone(),
        }
    };
    Ok(Some(change))
}

fn mark_gone(
    db: &LibraryDb,
    root: &Path,
    folder_id: i64,
    rel: &str,
) -> Result<Vec<LibraryChange>, MediaError> {
    let mut changes = Vec::new();
    if let Some(item) = db.media_by_path(rel)?
        && item.folder_id == Some(folder_id)
        && !item.is_missing
    {
        let absolute = join_rel(root, rel);
        if !absolute.exists() {
            db.set_missing(item.id, true)?;
            changes.push(LibraryChange::Missing {
                id: item.id,
                rel_path: rel.to_string(),
            });
        }
    }
    let prefix = format!("{rel}/");
    for stamp in db.media_stamps(folder_id)? {
        if stamp.is_missing || !stamp.rel_path.starts_with(&prefix) {
            continue;
        }
        if !join_rel(root, &stamp.rel_path).exists() {
            db.set_missing(stamp.id, true)?;
            changes.push(LibraryChange::Missing {
                id: stamp.id,
                rel_path: stamp.rel_path,
            });
        }
    }
    Ok(changes)
}

fn allocate_rel(
    db: &LibraryDb,
    folder_id: i64,
    relative: &str,
    root: &Path,
    by_path: &HashMap<&str, &MediaStamp>,
) -> Result<String, MediaError> {
    if by_path.contains_key(relative) {
        return Ok(relative.to_string());
    }
    if path_is_free(db, folder_id, relative)? {
        return Ok(relative.to_string());
    }
    let name = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "root".to_string());
    let prefixed = format!("{name}/{relative}");
    if path_is_free(db, folder_id, &prefixed)? {
        return Ok(prefixed);
    }
    let tag = &blake3::hash(root.to_string_lossy().as_bytes())
        .to_hex()
        .to_string()[..8];
    Ok(format!("{name}-{tag}/{relative}"))
}

fn path_is_free(db: &LibraryDb, folder_id: i64, rel: &str) -> Result<bool, MediaError> {
    match db.media_by_path(rel)? {
        None => Ok(true),
        Some(row) => Ok(row.folder_id == Some(folder_id) || row.folder_id.is_none()),
    }
}

fn media_upsert(
    folder_id: i64,
    file: &WalkedFile,
    rel: &str,
    probe: &crate::probe::Probe,
    sidecar_rel: Option<String>,
    sidecar_mtime: Option<String>,
) -> MediaUpsert {
    let byte_size = i64::try_from(file.byte_size).unwrap_or(i64::MAX);
    MediaUpsert {
        folder_id: Some(folder_id),
        rel_path: rel.to_string(),
        file_name: file.file_name.clone(),
        ext: file.ext.clone(),
        kind: file.kind,
        byte_size,
        width: probe.width,
        height: probe.height,
        duration_ms: probe.duration_ms,
        content_hash: Some(probe.content_hash.clone()),
        mtime_utc: file.mtime_utc.clone(),
        taken_at: probe.taken_at.clone(),
        added_at: format_system_time(SystemTime::now()),
        sidecar_rel,
        sidecar_mtime,
        thumb_rel: None,
        is_animated: probe.is_animated,
    }
}

fn is_seiri_json(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        name.to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(".seiri.json")
    })
}

fn sync_seiri_json_path(
    db: &LibraryDb,
    root: &Path,
    folder_id: i64,
    seiri_path: &Path,
    changes: &mut Vec<LibraryChange>,
) -> Result<(), MediaError> {
    let Some(seiri_rel) = path_rel(root, seiri_path) else {
        return Ok(());
    };
    let stem_rel = seiri_rel.strip_suffix(".seiri.json").unwrap_or(&seiri_rel);
    let root_name = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "root".to_string());
    let tag = &blake3::hash(root.to_string_lossy().as_bytes())
        .to_hex()
        .to_string()[..8];
    let prefixes = [
        stem_rel.to_string(),
        format!("{root_name}/{stem_rel}"),
        format!("{root_name}-{tag}/{stem_rel}"),
    ];
    for stamp in db.media_stamps_for_sidecar(folder_id, &seiri_rel, &prefixes)? {
        if stamp.is_missing {
            continue;
        }
        let media_abs = resolve_media_path(root, &stamp.rel_path);
        if !media_abs.is_file() || !paths_match(&seiri_sidecar_path_for(&media_abs), seiri_path) {
            continue;
        }
        if let Some(op) = prepare_seiri_sync(&media_abs, stamp.id, stamp.seiri_mtime.as_deref())? {
            apply_seiri_sync_op(db, op)?;
            if !changes
                .iter()
                .any(|change| change_media_id(change) == stamp.id)
            {
                changes.push(LibraryChange::Modified {
                    id: stamp.id,
                    rel_path: stamp.rel_path,
                });
            }
        }
    }
    Ok(())
}

fn paths_match(a: &Path, b: &Path) -> bool {
    let a = seiri_core::strip_verbatim_path(a);
    let b = seiri_core::strip_verbatim_path(b);
    #[cfg(windows)]
    {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

fn change_media_id(change: &LibraryChange) -> i64 {
    match change {
        LibraryChange::Upserted { id, .. }
        | LibraryChange::Modified { id, .. }
        | LibraryChange::Renamed { id, .. }
        | LibraryChange::Missing { id, .. } => *id,
    }
}

fn path_rel(root: &Path, path: &Path) -> Option<String> {
    relative_unix(root, &normalize_lexical(path))
}

/// Resolve a stored `rel_path` under `root`, handling collision-prefixed paths
/// (`{root-name}/{rel}` or `{root-name}-{hash8}/{rel}`) from multi-root scans.
#[must_use]
pub fn resolve_media_path(root: &Path, rel: &str) -> PathBuf {
    let direct = join_rel(root, rel);
    if direct.exists() {
        return direct;
    }
    if let Some((_, rest)) = rel.split_once('/') {
        let root_name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "root".to_string());
        let first = &rel[..rel.len() - rest.len() - 1];
        if first == root_name || first.starts_with(&format!("{root_name}-")) {
            let candidate = join_rel(root, rest);
            if candidate.exists() {
                return candidate;
            }
        }
    }
    direct
}

fn join_rel(root: &Path, rel: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for part in rel.split('/') {
        if !part.is_empty() {
            path.push(part);
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};
    use seiri_core::TagCategory;

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("seiri-scan-{name}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_png(path: &Path, color: [u8; 3], width: u32, height: u32) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let image: ImageBuffer<Rgb<u8>, Vec<u8>> =
            ImageBuffer::from_fn(width, height, |_, _| Rgb(color));
        image.save(path).unwrap();
    }

    #[test]
    fn unchanged_requires_hash_size_mtime_and_dimensions() {
        let file = WalkedFile {
            absolute: PathBuf::from("a.jpg"),
            relative_unix: "a.jpg".to_string(),
            file_name: "a.jpg".to_string(),
            ext: "jpg".to_string(),
            kind: MediaKind::Image,
            byte_size: 10,
            mtime_utc: "t".to_string(),
        };
        let mut stamp = MediaStamp {
            id: 1,
            rel_path: "a.jpg".to_string(),
            byte_size: 10,
            mtime_utc: "t".to_string(),
            content_hash: Some("abc".to_string()),
            width: Some(2),
            height: Some(2),
            duration_ms: None,
            is_missing: false,
            sidecar_rel: None,
            sidecar_mtime: None,
            has_sidecar_tags: false,
            seiri_mtime: None,
            is_animated: Some(false),
        };
        assert!(is_unchanged(&stamp, &file));
        stamp.width = None;
        assert!(!is_unchanged(&stamp, &file));
        stamp.width = Some(2);
        stamp.is_animated = None;
        assert!(!is_unchanged(&stamp, &file));
    }

    #[test]
    fn rescan_skips_unchanged_files_and_keeps_tags_across_rename() {
        use crate::sidecar::apply_model_tags_to_seiri;

        let root = temp_dir("one");
        let red_png = root.join("red.png");
        write_png(&red_png, [255, 0, 0], 8, 4);
        apply_model_tags_to_seiri(
            &red_png,
            Some(("general", 0.96)),
            &[
                ("black hair".to_string(), TagCategory::General, 0.82),
                ("original".to_string(), TagCategory::Franchise, 0.77),
            ],
            &["pixai-tagger-v1.0".to_string()],
            "2026-12-31T10:00:00Z",
            true,
        )
        .unwrap();

        let db = LibraryDb::open_in_memory().unwrap();
        let first = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
        assert_eq!(first.added, 1);
        assert!(first.errors.is_empty(), "{:?}", first.errors);
        let row = db.media_by_path("red.png").unwrap().unwrap();
        assert_eq!(row.width, Some(8));
        assert_eq!(row.height, Some(4));
        assert_eq!(row.color_bucket.as_deref(), Some("red"));
        assert_eq!(row.rating.as_deref(), Some("general"));
        assert!(!row.content_hash.as_deref().unwrap_or("").is_empty());
        db.set_color_bucket(row.id, Some("sentinel")).unwrap();

        let second = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
        assert_eq!(second.skipped, 1);
        assert_eq!(second.updated, 0);
        assert_eq!(
            db.media_by_id(row.id)
                .unwrap()
                .unwrap()
                .color_bucket
                .as_deref(),
            Some("sentinel")
        );

        std::fs::rename(root.join("red.png"), root.join("moved.png")).unwrap();
        std::fs::rename(root.join("red.seiri.json"), root.join("moved.seiri.json")).unwrap();
        let third = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
        assert_eq!(third.added, 0);
        let moved = db.media_by_path("moved.png").unwrap().unwrap();
        assert_eq!(moved.id, row.id);
        let moved_tags = db.tags_for(moved.id).unwrap();
        assert!(moved_tags.iter().any(|t| {
            t.name == "black hair"
                && t.source == TagSource::Model
                && (t.confidence.unwrap_or(0.0) - 0.82).abs() < 1e-4
        }));
        assert!(
            moved_tags
                .iter()
                .any(|t| t.name == "original" && t.category == TagCategory::Franchise)
        );
        assert!(db.media_by_path("red.png").unwrap().is_none());
        assert!(!moved.is_missing);

        std::fs::remove_file(root.join("moved.png")).unwrap();
        let fourth = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
        assert_eq!(fourth.missing, 1);
        assert!(db.media_by_id(row.id).unwrap().unwrap().is_missing);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn initial_scan_imports_seiri_json_model_and_manual_tags_and_ignores_txt() {
        use crate::sidecar::{apply_model_tags_to_seiri, sync_manual_edits_to_seiri};

        let root = temp_dir("import");
        let miku = root.join("miku.png");
        write_png(&miku, [0, 128, 255], 8, 8);
        // Legacy .txt must be ignored.
        std::fs::write(root.join("miku.txt"), "should_be_ignored, legacy_tag").unwrap();
        apply_model_tags_to_seiri(
            &miku,
            Some(("general", 0.99)),
            &[
                ("hatsune miku".to_string(), TagCategory::Character, 0.91),
                ("highres".to_string(), TagCategory::Meta, 0.54),
                ("blue hair".to_string(), TagCategory::General, 0.77),
            ],
            &["pixai-tagger-v1.0".to_string()],
            "2026-12-31T15:10:00Z",
            true,
        )
        .unwrap();
        sync_manual_edits_to_seiri(
            &miku,
            &[("custom tag".to_string(), TagCategory::General)],
            &[],
            Some(Some("sensitive")),
        )
        .unwrap();

        let db = LibraryDb::open_in_memory().unwrap();
        let report = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
        assert_eq!(report.added, 1);
        assert!(report.errors.is_empty(), "{:?}", report.errors);

        let item = db.media_by_path("miku.png").unwrap().unwrap();
        assert_eq!(item.rating.as_deref(), Some("sensitive"));
        assert_eq!(item.tag_count, 4);

        let tags = db.tags_for(item.id).unwrap();
        assert!(!tags.iter().any(|t| t.name == "should be ignored"));
        assert!(
            tags.iter()
                .any(|t| t.name == "custom tag" && t.source == TagSource::Manual)
        );
        assert!(tags.iter().any(|t| {
            t.name == "hatsune miku"
                && t.category == TagCategory::Character
                && (t.confidence.unwrap_or(0.0) - 0.91).abs() < 1e-4
        }));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn editing_and_deleting_seiri_json_syncs_tags_and_captions() {
        use crate::sidecar::{apply_model_tags_to_seiri, seiri_sidecar_path_for};

        let root = temp_dir("edit-del");
        let art = root.join("art.png");
        write_png(&art, [255, 180, 0], 10, 10);
        apply_model_tags_to_seiri(
            &art,
            Some(("general", 0.95)),
            &[("smile".to_string(), TagCategory::General, 0.80)],
            &["wd-swinv2-tagger-v3".to_string()],
            "2026-12-31T10:00:00Z",
            true,
        )
        .unwrap();

        let db = LibraryDb::open_in_memory().unwrap();
        scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
        let item = db.media_by_path("art.png").unwrap().unwrap();
        assert_eq!(item.tag_count, 1);

        std::thread::sleep(std::time::Duration::from_millis(50));
        apply_model_tags_to_seiri(
            &art,
            Some(("explicit", 0.88)),
            &[("winking".to_string(), TagCategory::General, 0.72)],
            &["wd-swinv2-tagger-v3".to_string()],
            "2026-12-31T11:00:00Z",
            true,
        )
        .unwrap();
        let edited = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
        assert_eq!(edited.updated, 1);

        let after_edit = db.media_by_id(item.id).unwrap().unwrap();
        assert_eq!(after_edit.rating.as_deref(), Some("explicit"));
        let tags = db.tags_for(item.id).unwrap();
        assert!(tags.iter().any(|t| t.name == "winking"));
        assert!(!tags.iter().any(|t| t.name == "smile"));

        std::fs::remove_file(seiri_sidecar_path_for(&art)).unwrap();
        let deleted = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
        assert_eq!(deleted.updated, 1);
        let after_del = db.media_by_id(item.id).unwrap().unwrap();
        assert_eq!(after_del.rating, None);
        assert_eq!(after_del.tag_count, 0);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn chunked_scan_imports_over_550_items_and_reconciles_rename_and_missing() {
        use crate::sidecar::apply_model_tags_to_seiri;

        let root = temp_dir("chunked");
        const COUNT: usize = 550;
        for i in 0..COUNT {
            let p = root.join(format!("img_{i:04}.png"));
            write_png(&p, [(i % 255) as u8, 64, 128], 4, 4);
            apply_model_tags_to_seiri(
                &p,
                Some(("general", 0.99)),
                &[
                    ("1girl".to_string(), TagCategory::General, 0.95),
                    ("solo".to_string(), TagCategory::General, 0.90),
                ],
                &["wd-swinv2-tagger-v3".to_string()],
                "2026-12-31T10:00:00Z",
                true,
            )
            .unwrap();
        }

        let db = LibraryDb::open_in_memory().unwrap();
        let first = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
        assert_eq!(first.added, COUNT);
        assert!(first.errors.is_empty(), "{:?}", first.errors);

        let counts = db.library_counts().unwrap();
        assert_eq!(counts.total, COUNT);
        assert_eq!(counts.untagged, 0);
        let one_girl = db
            .browse_tags("1girl", None, 10)
            .unwrap()
            .into_iter()
            .find(|r| r.name == "1girl")
            .unwrap();
        assert_eq!(one_girl.use_count, COUNT as i64);

        let second = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
        assert_eq!(second.skipped, COUNT);
        assert_eq!(second.updated, 0);
        assert_eq!(second.missing, 0);

        std::fs::rename(root.join("img_0001.png"), root.join("img_9999.png")).unwrap();
        std::fs::rename(
            root.join("img_0001.seiri.json"),
            root.join("img_9999.seiri.json"),
        )
        .unwrap();
        std::fs::remove_file(root.join("img_0549.png")).unwrap();
        let third = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
        assert_eq!(third.missing, 1);
        assert!(db.media_by_path("img_9999.png").unwrap().is_some());
        assert!(
            db.media_by_path("img_0549.png")
                .unwrap()
                .unwrap()
                .is_missing
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn scan_roots_with_progress_emits_discovering_indexing_finalizing() {
        let root = temp_dir("progress");
        write_png(&root.join("a.png"), [10, 20, 30], 4, 4);
        write_png(&root.join("sub/b.png"), [40, 50, 60], 4, 4);

        let db = LibraryDb::open_in_memory().unwrap();
        let mut events = Vec::new();
        let report = scan_roots_with_progress(&db, &[ScanRoot::new(&root)], &mut |p| {
            events.push(p.clone());
        })
        .unwrap();
        assert_eq!(report.added, 2);
        assert!(events.iter().any(|e| e.phase == ScanPhase::Discovering));
        assert!(
            events
                .iter()
                .any(|e| e.phase == ScanPhase::Indexing && e.processed == 2 && e.total == 2)
        );
        assert!(
            events
                .iter()
                .any(|e| e.phase == ScanPhase::Finalizing && e.total == 2)
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn db_rebuild_restores_captions_and_transcripts_from_seiri_json() {
        use crate::sidecar::{upsert_seiri_caption, upsert_seiri_transcript};

        let root = temp_dir("seiri-json-rebuild");
        let img = root.join("hero.png");
        write_png(&img, [12, 34, 56], 8, 8);
        upsert_seiri_caption(
            &img,
            "toriigate-0.5",
            "sunset cityscape",
            "2026-12-28T00:00:00Z",
        )
        .unwrap();
        upsert_seiri_transcript(
            &img,
            "whisper-large-v3-turbo-q5_0",
            "ambient wind",
            Some("en"),
            "2026-12-28T00:01:00Z",
        )
        .unwrap();

        // First scan populates DB from `.seiri.json`.
        let db1 = LibraryDb::open_in_memory().unwrap();
        let rep1 = scan_roots(&db1, &[ScanRoot::new(&root)]).unwrap();
        assert_eq!(rep1.added, 1);
        let row1 = db1.media_by_path("hero.png").unwrap().unwrap();
        assert_eq!(db1.list_media_captions(row1.id).unwrap().len(), 2);

        // Fresh empty DB (simulating deleting & rebuilding library.db) restores identically.
        let db2 = LibraryDb::open_in_memory().unwrap();
        let rep2 = scan_roots(&db2, &[ScanRoot::new(&root)]).unwrap();
        assert_eq!(rep2.added, 1);
        let row2 = db2.media_by_path("hero.png").unwrap().unwrap();
        let captions = db2.list_media_captions(row2.id).unwrap();
        assert_eq!(captions.len(), 2);
        assert!(
            captions
                .iter()
                .any(|c| c.model_id == "toriigate-0.5" && c.text == "sunset cityscape")
        );
        assert!(captions.iter().any(|c| {
            c.model_id == "whisper-large-v3-turbo-q5_0"
                && c.text == "ambient wind"
                && c.lang.as_deref() == Some("en")
        }));

        let _ = std::fs::remove_dir_all(root);
    }
}
