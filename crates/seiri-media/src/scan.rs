//! Incremental multi-folder scan into SQLite v6.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use seiri_core::{MediaKind, MediaUpsert};
use seiri_db::{LibraryDb, MediaStamp};

use crate::error::MediaError;
use crate::probe::probe_file;
use crate::sidecar::{sidecar_path_for, sidecar_rel_for};
use crate::timefmt::format_system_time;
use crate::walk::{WalkedFile, normalize_lexical, relative_unix, walk_under};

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
        MediaKind::Image => stamp.width.is_some() && stamp.height.is_some(),
        MediaKind::Video => {
            stamp.duration_ms.is_some() || (stamp.width.is_some() && stamp.height.is_some())
        }
    }
}

/// Scan each root into `db`. Unchanged files are not hashed or decoded again.
///
/// # Errors
///
/// Returns an error when a root cannot be opened or the database write fails.
/// A single unreadable file is recorded on [`ScanReport::errors`] and the scan continues.
pub fn scan_roots(db: &LibraryDb, roots: &[ScanRoot]) -> Result<ScanReport, MediaError> {
    let mut report = ScanReport::default();
    for root in roots {
        scan_one(db, root, &mut report)?;
    }
    Ok(report)
}

fn scan_one(db: &LibraryDb, root: &ScanRoot, report: &mut ScanReport) -> Result<(), MediaError> {
    let canonical = root
        .path
        .canonicalize()
        .map_err(|err| MediaError::message(format!("{}: {err}", root.path.display())))?;
    let folder_id = db.upsert_folder(&canonical.display().to_string(), root.label.as_deref())?;
    let walked = walk_under(&canonical, &canonical)?;
    report.errors.extend(walked.errors);
    db.in_transaction(|db| {
        apply_walk(db, folder_id, &canonical, &walked.files, report)?;
        Ok(())
    })?;
    report.folders.push(ScannedFolder {
        folder_id,
        root: canonical,
    });
    Ok(())
}

fn apply_walk(
    db: &LibraryDb,
    folder_id: i64,
    root: &Path,
    files: &[WalkedFile],
    report: &mut ScanReport,
) -> Result<(), seiri_db::DbError> {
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
    for file in files {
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
            report.skipped += 1;
            continue;
        }
        match ingest_file(
            db,
            folder_id,
            root,
            file,
            &rel,
            by_path.get(rel.as_str()).copied(),
            &mut missing_by_hash,
        ) {
            Ok(Ingest::Added) => report.added += 1,
            Ok(Ingest::Updated) => report.updated += 1,
            Err(err) => report.errors.push(format!("{}: {err}", file.relative_unix)),
        }
    }
    report.missing += db.reconcile_present(folder_id, &present)?;
    Ok(())
}

enum Ingest {
    Added,
    Updated,
}

fn ingest_file(
    db: &LibraryDb,
    folder_id: i64,
    root: &Path,
    file: &WalkedFile,
    rel: &str,
    existing: Option<&MediaStamp>,
    missing_by_hash: &mut HashMap<&str, Vec<&MediaStamp>>,
) -> Result<Ingest, MediaError> {
    let probe = probe_file(&file.absolute, file.kind)?;
    let (sidecar_rel, sidecar_mtime) = sidecar_facts(root, &file.absolute);
    let item = media_upsert(folder_id, file, rel, &probe, sidecar_rel, sidecar_mtime);
    if existing.is_none()
        && let Some(old) = take_missing_by_hash(missing_by_hash, &probe.content_hash, rel)
    {
        db.rebind_media(old.id, &item)?;
        db.set_color_bucket(old.id, probe.color_bucket.as_deref())?;
        return Ok(Ingest::Updated);
    }
    let id = if let Some(old) = existing {
        db.rebind_media(old.id, &item)?;
        old.id
    } else {
        db.upsert_media(&item)?
    };
    db.set_color_bucket(id, probe.color_bucket.as_deref())?;
    Ok(if existing.is_some() {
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
    for path in paths {
        let path = normalize_lexical(path);
        if path.is_dir() {
            match walk_under(&root, &path) {
                Ok(walked) => ingest.extend(walked.files),
                Err(err) => gone.push(path_rel(&root, &path).unwrap_or_else(|| err.to_string())),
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
    Ok(changes)
}

fn sync_one(
    db: &LibraryDb,
    root: &Path,
    folder_id: i64,
    file: &WalkedFile,
) -> Result<Option<LibraryChange>, MediaError> {
    let existing = db.media_by_path(&file.relative_unix)?;
    if let Some(row) = &existing
        && row.folder_id == Some(folder_id)
    {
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
        };
        if is_unchanged(&stamp, file) {
            if row.is_missing {
                db.set_missing(row.id, false)?;
                return Ok(Some(LibraryChange::Upserted {
                    id: row.id,
                    rel_path: row.rel_path.clone(),
                }));
            }
            return Ok(None);
        }
    }
    let probe = probe_file(&file.absolute, file.kind)?;
    let (sidecar_rel, sidecar_mtime) = sidecar_facts(root, &file.absolute);
    let same_folder = existing
        .as_ref()
        .is_some_and(|row| row.folder_id == Some(folder_id));
    if !same_folder
        && let Some(old) =
            rename_candidate(db, folder_id, &probe.content_hash, &file.relative_unix)?
    {
        let from = old.rel_path.clone();
        let item = media_upsert(
            folder_id,
            file,
            &file.relative_unix,
            &probe,
            sidecar_rel,
            sidecar_mtime,
        );
        db.rebind_media(old.id, &item)?;
        db.set_color_bucket(old.id, probe.color_bucket.as_deref())?;
        return Ok(Some(LibraryChange::Renamed {
            id: old.id,
            from,
            to: file.relative_unix.clone(),
        }));
    }
    let item = media_upsert(
        folder_id,
        file,
        &file.relative_unix,
        &probe,
        sidecar_rel,
        sidecar_mtime,
    );
    let id = db.upsert_media(&item)?;
    db.set_color_bucket(id, probe.color_bucket.as_deref())?;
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
    }
}

fn sidecar_facts(root: &Path, media: &Path) -> (Option<String>, Option<String>) {
    let sidecar = sidecar_path_for(media);
    if !sidecar.is_file() {
        return (None, None);
    }
    let rel = relative_unix(root, &sidecar)
        .unwrap_or_else(|| sidecar_rel_for(&media.display().to_string()));
    let mtime = sidecar
        .metadata()
        .ok()
        .and_then(|meta| meta.modified().ok())
        .map(format_system_time);
    (Some(rel), mtime)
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
        };
        assert!(is_unchanged(&stamp, &file));
        stamp.width = None;
        assert!(!is_unchanged(&stamp, &file));
    }

    #[test]
    fn rescan_skips_unchanged_files_and_keeps_tags_across_rename() {
        let root = temp_dir("one");
        write_png(&root.join("red.png"), [255, 0, 0], 8, 4);
        std::fs::write(root.join("red.txt"), "smile, black_hair").unwrap();
        let db = LibraryDb::open_in_memory().unwrap();
        let first = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
        assert_eq!(first.added, 1);
        assert!(first.errors.is_empty(), "{:?}", first.errors);
        let row = db.media_by_path("red.png").unwrap().unwrap();
        assert_eq!(row.width, Some(8));
        assert_eq!(row.height, Some(4));
        assert_eq!(row.color_bucket.as_deref(), Some("red"));
        assert_eq!(row.sidecar_rel.as_deref(), Some("red.txt"));
        assert!(!row.content_hash.as_deref().unwrap_or("").is_empty());
        db.set_color_bucket(row.id, Some("sentinel")).unwrap();
        db.replace_tags(
            row.id,
            seiri_core::TagSource::Manual,
            None,
            &[seiri_db::ScoredTag {
                name: "smile".to_string(),
                category: seiri_core::TagCategory::General,
                confidence: None,
                model_id: None,
            }],
        )
        .unwrap();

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
        std::fs::rename(root.join("red.txt"), root.join("moved.txt")).unwrap();
        let third = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
        assert_eq!(third.added, 0);
        let moved = db.media_by_path("moved.png").unwrap().unwrap();
        assert_eq!(moved.id, row.id);
        assert_eq!(db.tags_for(moved.id).unwrap()[0].name, "smile");
        assert!(db.media_by_path("red.png").unwrap().is_none());
        assert!(!moved.is_missing);

        std::fs::remove_file(root.join("moved.png")).unwrap();
        let fourth = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
        assert_eq!(fourth.missing, 1);
        assert!(db.media_by_id(row.id).unwrap().unwrap().is_missing);
        let _ = std::fs::remove_dir_all(root);
    }
}
