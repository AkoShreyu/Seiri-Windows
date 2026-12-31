//! Off-thread library operations, SQLite querying, `scan_roots`, `LibraryWatcher`,
//! and M2 safe file operations (`delete_paths`, `reveal_path`, `open_path`, `copy_paths`,
//! and sidecar `.txt` helpers).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use seiri_core::{
    ExecutionProvider, Group, MediaItem, MediaKind, QueryExpr, Settings, TagCategory, TagSource,
};
use seiri_db::{
    CaptionKind, DuplicateItem, ExactDuplicateGroup, FolderCoverage, FolderDirectoryTree,
    FolderRecord, FolderStats, LibraryCounts, LibraryDb, MediaCaptionRecord, NearDuplicateGroup,
    SimilarImageGroup, SmartAlbumQuery, SmartAlbumSummary, TagExplorerRow, TagFailureRecord,
    TagHit, TagLink, TagSuggestion, TaggingDashboardItem, TaggingListFilter, dedup_tag_links,
};
use seiri_media::{
    ConfirmedPermanent, DEFAULT_DEBOUNCE, DeleteMode, DeleteReport, LibraryChange, LibraryWatcher,
    ScanProgress, ScanReport, ScanRoot, TrashLayout, apply_model_tags_to_seiri,
    clear_tags_in_seiri, compute_dhash_for_media, delete_paths, is_file_corrupt_or_unreadable,
    is_screenshot_candidate, open_path, read_exif_summary, recycle_empty_directories,
    recycle_media_with_sidecars, remove_seiri_entry, resolve_media_path, reveal_path,
    scan_filesystem_cleanup, scan_roots_with_progress, seiri_sidecar_path_for,
    sync_manual_edits_to_seiri, upsert_seiri_caption, upsert_seiri_transcript,
};
use seiri_tagger::catalog::{MediaTargets, PreprocessKind, TagMediaKind};
use seiri_tagger::labels::TagThresholdConfig;
use seiri_tagger::models_directory;
use seiri_tagger::protocol::{HelloModelSpec, WorkerRequest};
use seiri_tagger::queue::{TagPriority, TagWorkItem};
use seiri_tagger::supervisor::{WorkerSupervisor, resolve_worker_exe_path};
use seiri_tagger::vlm_whisper::current_utc_iso_string;

use crate::state::{
    NavSection, TabState, build_query_expr_with_chips, sort_and_group_items_with_seed,
};

/// Snapshot of library data returned from a background query.
///
/// Gallery rows stay immutable after publication. Smart albums are behind a
/// lock so every tab that shares this snapshot can refresh them without
/// copying the media rows.
#[derive(Debug)]
pub struct LibrarySnapshot {
    pub groups: Vec<Group<MediaItem>>,
    pub total_matching: usize,
    pub folders: Vec<FolderRecord>,
    pub folder_stats: HashMap<i64, FolderStats>,
    pub counts: LibraryCounts,
    pub folder_roots: HashMap<i64, PathBuf>,
    /// Saved smart albums for this library. Shared by every `Arc` clone.
    pub smart_albums: RwLock<Vec<SmartAlbumSummary>>,
}

impl Clone for LibrarySnapshot {
    fn clone(&self) -> Self {
        Self {
            groups: self.groups.clone(),
            total_matching: self.total_matching,
            folders: self.folders.clone(),
            folder_stats: self.folder_stats.clone(),
            counts: self.counts,
            folder_roots: self.folder_roots.clone(),
            smart_albums: RwLock::new(self.smart_albums()),
        }
    }
}

impl PartialEq for LibrarySnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.groups == other.groups
            && self.total_matching == other.total_matching
            && self.folders == other.folders
            && self.folder_stats == other.folder_stats
            && self.counts == other.counts
            && self.folder_roots == other.folder_roots
            && self.smart_albums_eq(other)
    }
}

impl LibrarySnapshot {
    /// Empty snapshot used before the first library query finishes.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            groups: Vec::new(),
            total_matching: 0,
            folders: Vec::new(),
            folder_stats: HashMap::new(),
            counts: LibraryCounts::default(),
            folder_roots: HashMap::new(),
            smart_albums: RwLock::new(Vec::new()),
        }
    }

    /// Saved albums currently attached to this snapshot.
    ///
    /// The returned list is a copy. Gallery rows are not copied.
    #[must_use]
    pub fn smart_albums(&self) -> Vec<SmartAlbumSummary> {
        self.smart_albums
            .read()
            .expect("smart albums lock poisoned")
            .clone()
    }

    /// Replace saved albums in place.
    ///
    /// Every `Arc` clone of this snapshot observes the new list. Media rows
    /// stay where they are. Call [`share_smart_albums`] to cover galleries
    /// that do not share this allocation.
    pub fn set_smart_albums(&self, albums: Vec<SmartAlbumSummary>) {
        let mut guard = self
            .smart_albums
            .write()
            .expect("smart albums lock poisoned");
        if *guard == albums {
            return;
        }
        *guard = albums;
    }

    fn smart_albums_eq(&self, other: &Self) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        let left = self
            .smart_albums
            .read()
            .expect("smart albums lock poisoned");
        let right = other
            .smart_albums
            .read()
            .expect("smart albums lock poisoned");
        *left == *right
    }
}

/// Write `albums` into each distinct snapshot.
///
/// Clones of one `Arc` are updated once, so tabs that share a gallery see the
/// new albums without copying that gallery's media rows.
pub fn share_smart_albums<'a>(
    snapshots: impl IntoIterator<Item = &'a Arc<LibrarySnapshot>>,
    albums: &[SmartAlbumSummary],
) {
    let mut seen: Vec<&Arc<LibrarySnapshot>> = Vec::new();
    for snapshot in snapshots {
        if seen.iter().any(|previous| Arc::ptr_eq(previous, snapshot)) {
            continue;
        }
        seen.push(snapshot);
        snapshot.set_smart_albums(albums.to_vec());
    }
}

/// A background reload either keeps the snapshot already on screen or publishes a new one.
///
/// The Windows shell compares a reload with the snapshot it is already showing.
pub enum SnapshotReuse {
    /// `next` matched `previous`, so callers should keep this allocation.
    Unchanged(Arc<LibrarySnapshot>),
    /// `next` differed from `previous`, or there was no previous snapshot.
    Fresh(Arc<LibrarySnapshot>),
}

/// Share `previous` when a reload produced the same library contents.
pub fn reuse_snapshot(
    previous: Option<Arc<LibrarySnapshot>>,
    next: LibrarySnapshot,
) -> SnapshotReuse {
    if let Some(prev) = previous
        && prev.as_ref() == &next
    {
        SnapshotReuse::Unchanged(prev)
    } else {
        SnapshotReuse::Fresh(Arc::new(next))
    }
}

/// Active watchers for all configured library roots.
pub struct WatcherPool {
    watchers: Vec<LibraryWatcher>,
    tx: Sender<Vec<LibraryChange>>,
    rx: Receiver<Vec<LibraryChange>>,
}

impl Default for WatcherPool {
    fn default() -> Self {
        Self::new()
    }
}

impl WatcherPool {
    #[must_use]
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            watchers: Vec::new(),
            tx,
            rx,
        }
    }

    /// Replace active watchers to match the roots currently in `folders`.
    pub fn sync_roots(&mut self, db_path: &Path, folders: &[FolderRecord]) -> Vec<String> {
        self.watchers.clear();
        let mut errors = Vec::new();
        for folder in folders {
            let root = PathBuf::from(&folder.root_path);
            if !root.is_dir() {
                continue;
            }
            match LibraryWatcher::spawn(
                db_path,
                &root,
                folder.id,
                DEFAULT_DEBOUNCE,
                self.tx.clone(),
            ) {
                Ok(watcher) => self.watchers.push(watcher),
                Err(err) => {
                    tracing::warn!(root = %root.display(), error = %err, "failed to start library watcher");
                    errors.push(format!("{}: {err}", root.display()));
                }
            }
        }
        errors
    }

    /// Drain any pending watcher change batches without blocking.
    pub fn drain_changes(&self) -> Vec<LibraryChange> {
        let mut all = Vec::new();
        while let Ok(batch) = self.rx.try_recv() {
            all.extend(batch);
        }
        all
    }

    #[must_use]
    pub fn active_count(&self) -> usize {
        self.watchers.len()
    }

    /// Stop all active directory watchers prior to update handoff.
    pub fn clear(&mut self) {
        self.watchers.clear();
    }
}

/// Run `scan_roots` on the configured roots (reconciling missing/removed roots).
///
/// # Errors
///
/// Returns an error if opening the database or scanning fails.
pub fn rescan_roots(db_path: &Path, roots: &[String]) -> Result<ScanReport, String> {
    rescan_roots_with_progress(db_path, roots, &mut |_| {})
}

/// Run `scan_roots_with_progress` on the configured roots, emitting live discovery/indexing updates.
///
/// # Errors
///
/// Returns an error if opening the database or scanning fails.
pub fn rescan_roots_with_progress(
    db_path: &Path,
    roots: &[String],
    on_progress: &mut dyn FnMut(&ScanProgress),
) -> Result<ScanReport, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let mut scan_list: Vec<ScanRoot> = Vec::new();
    let mut seen_keys = std::collections::HashSet::new();
    for path in roots {
        if Path::new(path).is_dir() && seen_keys.insert(normalize_root_key(path)) {
            scan_list.push(ScanRoot::new(path));
        }
    }
    scan_roots_with_progress(&db, &scan_list, on_progress).map_err(|err| err.to_string())
}

/// Ensure every folder row tracked in SQLite is present in `settings.library.roots`
/// using normalized paths (`\\?\` stripped) so Settings and `Rescan All` stay in sync.
pub fn reconcile_roots_with_folders(roots: &mut Vec<String>, folders: &[FolderRecord]) -> bool {
    let mut known: std::collections::HashSet<String> =
        roots.iter().map(|r| normalize_root_key(r)).collect();
    let mut changed = false;
    for folder in folders {
        let key = normalize_root_key(&folder.root_path);
        if known.insert(key) {
            roots.push(seiri_core::strip_verbatim_str(&folder.root_path));
            changed = true;
        }
    }
    changed
}

/// Build cached directory trees off the UI thread for each library folder.
///
/// # Errors
///
/// Returns a database error string if querying SQLite fails.
pub fn load_folder_trees(
    db_path: &Path,
    folders: &[FolderRecord],
) -> Result<HashMap<i64, FolderDirectoryTree>, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let mut out = HashMap::with_capacity(folders.len());
    for folder in folders {
        let tree = db
            .folder_directory_tree(folder.id, &folder.root_path)
            .map_err(|err| err.to_string())?;
        out.insert(folder.id, tree);
    }
    Ok(out)
}

/// Ensure configured roots exist as `folders` rows, then query and sort/group
/// items for the active tab off the UI thread.
///
/// # Errors
///
/// Returns a database error string if querying SQLite fails.
pub fn query_snapshot(
    db_path: &Path,
    settings: &Settings,
    tab: &TabState,
) -> Result<LibrarySnapshot, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let mut folders = db.list_folders().map_err(|err| err.to_string())?;
    let mut added_missing_root = false;
    for root in &settings.library.roots {
        let norm_root = normalize_root_key(root);
        if !folders
            .iter()
            .any(|f| normalize_root_key(&f.root_path) == norm_root)
        {
            let path = Path::new(root);
            let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
            let _ = db.upsert_folder(&canonical.display().to_string(), None);
            added_missing_root = true;
        }
    }
    if added_missing_root {
        folders = db.list_folders().map_err(|err| err.to_string())?;
    }
    let counts = db.library_counts().map_err(|err| err.to_string())?;

    let mut folder_roots = HashMap::with_capacity(folders.len());
    let mut folder_names = HashMap::with_capacity(folders.len());
    for f in &folders {
        let p = PathBuf::from(&f.root_path);
        let label = f
            .label
            .clone()
            .or_else(|| {
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| f.root_path.clone());
        folder_names.insert(f.id, label);
        folder_roots.insert(f.id, p);
    }

    let (items, similarity_ranked) = if tab.section.is_gallery() {
        let expr = build_query_expr_with_chips(
            &tab.section,
            &tab.filters,
            &tab.search_chips,
            &tab.search_text,
        );
        let mut raw = db
            .search(&expr, 1_000_000, 0)
            .map_err(|err| err.to_string())?;
        if let NavSection::Folder(ref target_root) = tab.section {
            let norm_target = normalize_root_key(target_root);
            let target_id = folders
                .iter()
                .find(|f| normalize_root_key(&f.root_path) == norm_target)
                .map(|f| f.id);
            raw.retain(|item| item.folder_id == target_id && target_id.is_some());
        } else if let NavSection::Subfolder {
            ref root,
            ref rel_dir,
        } = tab.section
        {
            let norm_target = normalize_root_key(root);
            if let Some(folder) = folders
                .iter()
                .find(|f| normalize_root_key(&f.root_path) == norm_target)
            {
                let tree = db
                    .folder_directory_tree(folder.id, &folder.root_path)
                    .map_err(|err| err.to_string())?;
                let prefixes = tree
                    .nodes
                    .get(rel_dir)
                    .map(|n| n.db_prefixes.clone())
                    .unwrap_or_else(|| vec![rel_dir.clone()]);
                let allowed_ids = db
                    .media_ids_in_subtree(folder.id, &prefixes)
                    .map_err(|err| err.to_string())?;
                raw.retain(|item| allowed_ids.contains(&item.id));
            } else {
                raw.clear();
            }
        }
        let mut sim_ranked = false;
        if let Some((seed_id, _)) = tab.similar_to.as_ref()
            && let Some((model_id, query_vec)) = db
                .first_embedding_for_media(*seed_id)
                .map_err(|err| err.to_string())?
        {
            let hits = db
                .similar(&model_id, &query_vec, 500, Some(*seed_id))
                .map_err(|err| err.to_string())?;
            let rank: HashMap<i64, usize> = hits
                .into_iter()
                .enumerate()
                .map(|(ix, hit)| (hit.media_id, ix))
                .collect();
            raw.retain(|item| rank.contains_key(&item.id));
            raw.sort_by_key(|item| rank.get(&item.id).copied().unwrap_or(usize::MAX));
            sim_ranked = true;
        }
        (raw, sim_ranked)
    } else {
        (Vec::new(), false)
    };

    let total_matching = items.len();
    let groups = if similarity_ranked && tab.group_by == crate::state::GroupMode::None {
        vec![Group {
            key: String::new(),
            items,
        }]
    } else {
        sort_and_group_items_with_seed(
            items,
            tab.sort_key,
            tab.sort_dir,
            tab.group_by,
            &folder_names,
            tab.random_seed,
        )
    };
    let smart_albums = db
        .list_smart_album_summaries()
        .map_err(|err| err.to_string())?;
    let folder_stats = db
        .folder_stats_all()
        .map_err(|err| err.to_string())?
        .into_iter()
        .map(|s| (s.folder_id, s))
        .collect();

    Ok(LibrarySnapshot {
        groups,
        total_matching,
        folders,
        folder_stats,
        counts,
        folder_roots,
        smart_albums: RwLock::new(smart_albums),
    })
}

#[must_use]
pub fn normalize_root_key(path: &str) -> String {
    let p = Path::new(path);
    let canonical = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    seiri_core::strip_verbatim_str(&canonical.to_string_lossy()).to_ascii_lowercase()
}

/// Query live Danbooru tag autocomplete suggestions off the UI thread.
pub fn suggest_query_tags(
    db_path: &Path,
    prefix: &str,
    category: Option<TagCategory>,
    limit: i64,
) -> Result<Vec<TagSuggestion>, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    db.suggest_tags_rich(prefix, category, limit)
        .map_err(|err| err.to_string())
}

/// Load tags for the virtualized Tags Explorer off the UI thread.
pub fn load_tags_directory(
    db_path: &Path,
    filter: &str,
    category: Option<TagCategory>,
) -> Result<Vec<TagExplorerRow>, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    db.browse_tags(filter, category, 50_000)
        .map_err(|err| err.to_string())
}

/// Full inspector data loaded off the UI thread for one selected media item (`M5-T01`).
#[derive(Debug, Clone, Default)]
pub struct InspectorData {
    /// Deduplicated tags for UI display (`Manual > Model > Sidecar` precedence).
    pub tags: Vec<TagLink>,
    /// Distinct underlying tag sources present in SQLite before deduplication.
    pub tag_sources: Vec<TagSource>,
    pub exif: Vec<(String, String)>,
    pub captions: Vec<MediaCaptionRecord>,
    /// Model IDs that tagged this item (from `<stem>.seiri.json`, falling back to SQLite `media_tags`).
    pub models_used: Vec<String>,
    /// RFC3339 UTC timestamp when this item was last tagged (from `.seiri.json`, falling back to `media.tagged_at`).
    pub last_tagged_at: Option<String>,
}

/// Load tags, EXIF metadata, tagging provenance, and cached captions/transcripts off the UI thread.
pub fn load_item_inspector(
    db_path: &Path,
    media_id: i64,
    abs_path: Option<&Path>,
) -> Result<InspectorData, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let raw_tags = db.tags_for(media_id).map_err(|err| err.to_string())?;
    let mut tag_sources = Vec::with_capacity(3);
    for src in [TagSource::Manual, TagSource::Sidecar, TagSource::Model] {
        if raw_tags.iter().any(|t| t.source == src) {
            tag_sources.push(src);
        }
    }
    let db_models: Vec<String> = {
        let mut seen = Vec::new();
        for t in &raw_tags {
            if let Some(m) = t
                .model_id
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty())
                && !seen.iter().any(|s: &String| s.eq_ignore_ascii_case(m))
            {
                seen.push(m.to_string());
            }
        }
        seen
    };
    let db_tagged_at = db
        .media_by_id(media_id)
        .ok()
        .flatten()
        .and_then(|m| m.tagged_at);
    let tags = dedup_tag_links(raw_tags);
    let captions = db
        .list_media_captions(media_id)
        .map_err(|err| err.to_string())?;
    let exif = abs_path.map(read_exif_summary).unwrap_or_default();
    let sidecar_meta = abs_path
        .map(seiri_sidecar_path_for)
        .and_then(|p| seiri_media::read_seiri_sidecar(&p).ok());
    let models_used = sidecar_meta
        .as_ref()
        .map(|d| d.models_used.clone())
        .filter(|v| !v.is_empty())
        .unwrap_or(db_models);
    let last_tagged_at = sidecar_meta
        .and_then(|d| d.last_tagged_at)
        .filter(|s| !s.trim().is_empty())
        .or(db_tagged_at);
    Ok(InspectorData {
        tags,
        tag_sources,
        exif,
        captions,
        models_used,
        last_tagged_at,
    })
}

fn current_seiri_mtime(media_abs: &Path) -> Option<String> {
    let p = seiri_sidecar_path_for(media_abs);
    let m = std::fs::metadata(p).ok()?.modified().ok()?;
    let d = m.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(seiri_tagger::vlm_whisper::format_unix_utc(d.as_secs()))
}

/// Save a generated or manually edited caption/transcript atomically to `<stem>.seiri.json`
/// and update `library.db`'s `media_captions` cache immediately.
///
/// Empty or whitespace-only text removes the entry.
pub fn save_item_caption_or_transcript(
    db_path: &Path,
    media_abs: &Path,
    record: &MediaCaptionRecord,
) -> Result<Vec<MediaCaptionRecord>, String> {
    let trimmed = record.text.trim();
    if trimmed.is_empty() {
        return delete_item_caption_or_transcript(
            db_path,
            media_abs,
            record.media_id,
            &record.model_id,
            record.kind,
        );
    }
    let updated_at = if record.updated_at.trim().is_empty() {
        current_utc_iso_string()
    } else {
        record.updated_at.clone()
    };
    match record.kind {
        CaptionKind::Caption => {
            upsert_seiri_caption(media_abs, &record.model_id, trimmed, &updated_at)
                .map_err(|e| e.to_string())?;
        }
        CaptionKind::Transcript => {
            upsert_seiri_transcript(
                media_abs,
                &record.model_id,
                trimmed,
                record.lang.as_deref(),
                &updated_at,
            )
            .map_err(|e| e.to_string())?;
        }
    }
    let db = LibraryDb::open(db_path).map_err(|e| e.to_string())?;
    db.upsert_media_caption(&MediaCaptionRecord {
        media_id: record.media_id,
        model_id: record.model_id.clone(),
        kind: record.kind,
        text: trimmed.to_string(),
        lang: record.lang.clone(),
        updated_at,
    })
    .map_err(|e| e.to_string())?;
    let mtime = current_seiri_mtime(media_abs);
    db.set_seiri_mtime(record.media_id, mtime.as_deref())
        .map_err(|e| e.to_string())?;
    db.list_media_captions(record.media_id)
        .map_err(|e| e.to_string())
}

/// Remove one model's caption/transcript entry from `<stem>.seiri.json` and `library.db`.
pub fn delete_item_caption_or_transcript(
    db_path: &Path,
    media_abs: &Path,
    media_id: i64,
    model_id: &str,
    kind: CaptionKind,
) -> Result<Vec<MediaCaptionRecord>, String> {
    remove_seiri_entry(media_abs, model_id, kind == CaptionKind::Transcript)
        .map_err(|e| e.to_string())?;
    let db = LibraryDb::open(db_path).map_err(|e| e.to_string())?;
    db.delete_media_caption(media_id, model_id, kind)
        .map_err(|e| e.to_string())?;
    let mtime = current_seiri_mtime(media_abs);
    db.set_seiri_mtime(media_id, mtime.as_deref())
        .map_err(|e| e.to_string())?;
    db.list_media_captions(media_id).map_err(|e| e.to_string())
}

/// Add a `source = 'manual'` tag across `media_ids` (`M5-T02`).
pub fn add_manual_tags(
    db_path: &Path,
    media_ids: &[i64],
    name: &str,
    category: TagCategory,
) -> Result<(), String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    db.batch_add_manual_tag(media_ids, name, category)
        .map_err(|err| err.to_string())
}

/// Remove a tag from a single media item (`source = None` clears clicked source/all).
pub fn remove_item_tag(
    db_path: &Path,
    media_id: i64,
    name: &str,
    source: Option<TagSource>,
) -> Result<bool, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    db.remove_media_tag(media_id, name, source)
        .map_err(|err| err.to_string())
}

/// Remove a manual tag across multiple selected items (`M5-T02`).
pub fn batch_remove_manual_tags(
    db_path: &Path,
    media_ids: &[i64],
    name: &str,
) -> Result<usize, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    db.batch_remove_manual_tag(media_ids, name)
        .map_err(|err| err.to_string())
}

/// Remove a tag (any source) across multiple selected items.
pub fn batch_remove_all_tags(
    db_path: &Path,
    media_ids: &[i64],
    name: &str,
) -> Result<usize, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    db.batch_remove_tag(media_ids, name)
        .map_err(|err| err.to_string())
}

/// Load common tags shared across all selected media items off the UI thread.
pub fn load_common_tags(db_path: &Path, media_ids: &[i64]) -> Result<Vec<TagLink>, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    db.common_tags_for(media_ids).map_err(|err| err.to_string())
}

/// Commit a staged Inspector Edit Mode session (additions, removals across all sources,
/// rating change, and optional `.seiri.json` sync) in one background call.
pub fn apply_inspector_tag_edits(
    db_path: &Path,
    media_ids: &[i64],
    added: &[(String, TagCategory)],
    removed: &[String],
    rating_change: Option<Option<&str>>,
    write_sidecar: bool,
) -> Result<(), String> {
    if media_ids.is_empty() {
        return Ok(());
    }
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    for name in removed {
        if media_ids.len() == 1 {
            db.remove_media_tag(media_ids[0], name, None)
                .map_err(|err| err.to_string())?;
        } else {
            db.batch_remove_tag(media_ids, name)
                .map_err(|err| err.to_string())?;
        }
    }
    for (name, category) in added {
        db.batch_add_manual_tag(media_ids, name, *category)
            .map_err(|err| err.to_string())?;
    }
    if let Some(rating) = rating_change {
        db.batch_set_rating(media_ids, rating)
            .map_err(|err| err.to_string())?;
    }
    if write_sidecar {
        let roots = folder_root_map(&db)?;
        for &media_id in media_ids {
            let Some(item) = db.media_by_id(media_id).map_err(|err| err.to_string())? else {
                continue;
            };
            let Some(root) = item.folder_id.and_then(|fid| roots.get(&fid)) else {
                continue;
            };
            let abs = resolve_media_path(root, &item.rel_path);
            if abs.exists() {
                let _ = sync_manual_edits_to_seiri(&abs, added, removed, rating_change);
                let mtime = current_seiri_mtime(&abs);
                let _ = db.set_seiri_mtime(media_id, mtime.as_deref());
            }
        }
    }
    Ok(())
}

/// Update rating (`Some("general")`..`Some("explicit")` or `None`) for one or more items (`M5-T02`).
pub fn set_items_rating(
    db_path: &Path,
    media_ids: &[i64],
    rating: Option<&str>,
) -> Result<(), String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    db.batch_set_rating(media_ids, rating)
        .map_err(|err| err.to_string())
}

/// Check whether `media_id` has an indexed CLIP embedding in SQLite.
pub fn check_media_embedding(db_path: &Path, media_id: i64) -> Result<bool, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    Ok(db
        .first_embedding_for_media(media_id)
        .map_err(|err| err.to_string())?
        .is_some())
}

/// Remove a root from SQLite so its rows do not linger after removal in Settings.
pub fn remove_folder_from_db(db_path: &Path, root_path: &str) -> Result<(), String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let canonical = Path::new(root_path)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(root_path));
    let removed = db
        .remove_folder(&canonical.display().to_string())
        .map_err(|err| err.to_string())?;
    if !removed {
        db.remove_folder(root_path).map_err(|err| err.to_string())?;
    }
    Ok(())
}

/// Resolve the absolute disk path for `item` using `folder_roots`.
#[must_use]
pub fn abs_path_for(item: &MediaItem, folder_roots: &HashMap<i64, PathBuf>) -> Option<PathBuf> {
    let folder_id = item.folder_id?;
    let root = folder_roots.get(&folder_id)?;
    Some(resolve_media_path(root, &item.rel_path))
}

/// Delete or recycle `items`, then remove their rows from SQLite on success.
pub fn delete_media_items(
    db_path: &Path,
    items: &[(i64, PathBuf)],
    mode: DeleteMode,
    confirm: Option<ConfirmedPermanent>,
) -> Result<DeleteReport, String> {
    let paths: Vec<PathBuf> = items.iter().map(|(_, p)| p.clone()).collect();
    let trash = TrashLayout::new(crate::data_directory().join("trash"));
    let report = delete_paths(&paths, mode, confirm, &trash).map_err(|err| err.to_string())?;
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    for (id, _) in items {
        db.delete_media(*id).map_err(|err| err.to_string())?;
    }
    Ok(report)
}

/// Open a single file with the system default application.
pub fn open_media_file(path: &Path) -> Result<(), String> {
    open_path(path).map_err(|err| err.to_string())
}

/// Reveal a single file in Windows Explorer.
pub fn reveal_media_file(path: &Path) -> Result<(), String> {
    reveal_path(path).map_err(|err| err.to_string())
}

/// Copy a single image (real DIB bitmap + `CF_HDROP`) or multiple/video files (`CF_HDROP`).
/// Returns `Ok(true)` when an image bitmap was copied.
pub fn copy_media_paths(paths: &[PathBuf]) -> Result<bool, String> {
    seiri_media::copy_media_items(paths).map_err(|err| err.to_string())
}

/// Copy clean display file paths as plain text to the clipboard.
pub fn copy_paths_as_text(paths: &[PathBuf]) -> Result<(), String> {
    let text = paths
        .iter()
        .map(|p| seiri_core::display_path(p))
        .collect::<Vec<_>>()
        .join("\n");
    seiri_media::copy_text_to_clipboard(&text).map_err(|err| err.to_string())
}

/// Read the raw `<stem>.seiri.json` text for a media file, if present.
pub fn read_media_seiri_json(media_path: &Path) -> Result<(PathBuf, Option<String>), String> {
    let sidecar = seiri_sidecar_path_for(media_path);
    if !sidecar.is_file() {
        return Ok((sidecar, None));
    }
    let text = std::fs::read_to_string(&sidecar).map_err(|err| err.to_string())?;
    Ok((sidecar, Some(text)))
}

/// Remove all tags and rating from SQLite and clear tag sections in `<stem>.seiri.json`
/// (preserving captions/transcripts or deleting the JSON file when completely empty).
pub fn clear_media_tags_and_seiri(
    db_path: &Path,
    items: &[(i64, PathBuf)],
) -> Result<usize, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let mut cleared = 0usize;
    for (media_id, media_path) in items {
        db.replace_tags(*media_id, TagSource::Model, None, &[])
            .map_err(|err| err.to_string())?;
        db.replace_tags(*media_id, TagSource::Manual, None, &[])
            .map_err(|err| err.to_string())?;
        db.replace_tags(*media_id, TagSource::Sidecar, None, &[])
            .map_err(|err| err.to_string())?;
        db.set_rating(*media_id, None)
            .map_err(|err| err.to_string())?;
        let _ = clear_tags_in_seiri(media_path);
        let mtime = current_seiri_mtime(media_path);
        let _ = db.set_seiri_mtime(*media_id, mtime.as_deref());
        cleared += 1;
    }
    Ok(cleared)
}

/// Apply a single direct manual tag/rating edit to `<stem>.seiri.json` for `media_ids`.
pub fn sync_manual_edit_to_seiri_for_ids(
    db_path: &Path,
    media_ids: &[i64],
    added: &[(String, TagCategory)],
    removed: &[String],
    rating_change: Option<Option<&str>>,
) -> Result<(), String> {
    if media_ids.is_empty() {
        return Ok(());
    }
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let roots = folder_root_map(&db)?;
    for &media_id in media_ids {
        let Some(item) = db.media_by_id(media_id).map_err(|err| err.to_string())? else {
            continue;
        };
        let Some(root) = item.folder_id.and_then(|fid| roots.get(&fid)) else {
            continue;
        };
        let abs = resolve_media_path(root, &item.rel_path);
        if abs.exists() {
            let _ = sync_manual_edits_to_seiri(&abs, added, removed, rating_change);
            let mtime = current_seiri_mtime(&abs);
            let _ = db.set_seiri_mtime(media_id, mtime.as_deref());
        }
    }
    Ok(())
}

/// Rewrite `<stem>.seiri.json` sidecars for the given `media_ids` from SQLite state.
pub fn sync_sidecars_for_media_ids(db_path: &Path, media_ids: &[i64]) -> Result<(), String> {
    if media_ids.is_empty() {
        return Ok(());
    }
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let roots = folder_root_map(&db)?;
    for &media_id in media_ids {
        let Some(item) = db.media_by_id(media_id).map_err(|err| err.to_string())? else {
            continue;
        };
        let Some(root) = item.folder_id.and_then(|fid| roots.get(&fid)) else {
            continue;
        };
        let abs = resolve_media_path(root, &item.rel_path);
        if abs.exists() {
            let links = dedup_tag_links(db.tags_for(media_id).map_err(|err| err.to_string())?);
            let mut model_tags = Vec::new();
            let mut manual_added = Vec::new();
            for link in &links {
                if link.source == TagSource::Manual {
                    manual_added.push((link.name.clone(), link.category));
                } else {
                    model_tags.push((
                        link.name.clone(),
                        link.category,
                        link.confidence.unwrap_or(1.0),
                    ));
                }
            }
            let _ = apply_model_tags_to_seiri(
                &abs,
                item.rating.as_deref().map(|r| (r, 1.0)),
                &model_tags,
                &[],
                "",
                true,
            );
            if !manual_added.is_empty() {
                let _ = sync_manual_edits_to_seiri(&abs, &manual_added, &[], None);
            }
            let mtime = current_seiri_mtime(&abs);
            let _ = db.set_seiri_mtime(media_id, mtime.as_deref());
        }
    }
    Ok(())
}

/// Toggle favorite flag in SQLite.
pub fn set_media_favorite(db_path: &Path, media_id: i64, favorite: bool) -> Result<(), String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    db.set_favorite(media_id, favorite)
        .map_err(|err| err.to_string())
}

fn folder_root_map(db: &LibraryDb) -> Result<HashMap<i64, PathBuf>, String> {
    let folders = db.list_folders().map_err(|err| err.to_string())?;
    Ok(folders
        .into_iter()
        .map(|f| (f.id, PathBuf::from(f.root_path)))
        .collect())
}

/// Collect all non-missing items with `tag_count == 0` ready for AI tagging (`M6-T04`).
pub fn collect_untagged_work_items(db_path: &Path) -> Result<Vec<TagWorkItem>, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let ids = db
        .untagged_media_ids(None, 200_000)
        .map_err(|err| err.to_string())?;
    collect_work_items_from_db(&db, &ids, TagPriority::Normal)
}

/// Collect [`TagWorkItem`] entries for explicit media IDs (e.g. gallery selection, `M6-T04`).
pub fn collect_work_items_by_ids(
    db_path: &Path,
    ids: &[i64],
    priority: TagPriority,
) -> Result<Vec<TagWorkItem>, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    collect_work_items_from_db(&db, ids, priority)
}

fn collect_work_items_from_db(
    db: &LibraryDb,
    ids: &[i64],
    priority: TagPriority,
) -> Result<Vec<TagWorkItem>, String> {
    let roots = folder_root_map(db)?;
    let mut out = Vec::with_capacity(ids.len());
    for &id in ids {
        let Some(item) = db.media_by_id(id).map_err(|err| err.to_string())? else {
            continue;
        };
        if item.is_missing {
            continue;
        }
        if let Some(abs) = abs_path_for(&item, &roots) {
            let media_kind = TagMediaKind::from_ext_and_kind(&item.ext, item.kind);
            out.push(TagWorkItem {
                media_id: item.id,
                path: abs,
                display_name: item.file_name,
                priority,
                media_kind,
            });
        }
    }
    Ok(out)
}

/// Collect untagged items for one specific folder (`folder_id`).
pub fn collect_untagged_work_items_for_folder(
    db_path: &Path,
    folder_id: i64,
) -> Result<Vec<TagWorkItem>, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let ids = db
        .untagged_media_ids(Some(folder_id), 200_000)
        .map_err(|err| err.to_string())?;
    collect_work_items_from_db(&db, &ids, TagPriority::Normal)
}

/// Collect all items whose AI tags came from a model not in `enabled_model_ids`.
pub fn collect_older_model_work_items(
    db_path: &Path,
    enabled_model_ids: &[String],
) -> Result<Vec<TagWorkItem>, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let ids = db
        .older_model_media_ids(enabled_model_ids, 200_000)
        .map_err(|err| err.to_string())?;
    collect_work_items_from_db(&db, &ids, TagPriority::Normal)
}

/// Collect all failed items from `tag_failures` for Retry All.
pub fn collect_failed_work_items(db_path: &Path) -> Result<Vec<TagWorkItem>, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let fails = db
        .list_tag_failures(10_000)
        .map_err(|err| err.to_string())?;
    let ids: Vec<i64> = fails.into_iter().map(|f| f.media_id).collect();
    collect_work_items_from_db(&db, &ids, TagPriority::High)
}

/// Snapshot of Tagging Dashboard metrics loaded off the UI thread.
#[derive(Debug, Clone, Default)]
pub struct TaggingDashboardSnapshot {
    pub total_items: usize,
    pub tagged_items: usize,
    pub untagged_items: usize,
    pub ignored_items: usize,
    pub folder_coverage: Vec<FolderCoverage>,
    pub folder_roots: HashMap<i64, PathBuf>,
    pub failures: Vec<TagFailureRecord>,
    pub failure_count: usize,
    pub older_model_count: usize,
    pub rating_distribution: seiri_db::RatingDistribution,
    pub top_general_tags: Vec<TagHit>,
    pub top_character_tags: Vec<TagHit>,
    pub list_items: Vec<TaggingDashboardItem>,
}

/// Load all Tagging Dashboard cards and the unified item list off the UI thread.
pub fn load_tagging_dashboard(
    db_path: &Path,
    enabled_model_ids: &[String],
    list_filter: TaggingListFilter,
    filter_folder_id: Option<i64>,
    search_query: &str,
) -> Result<TaggingDashboardSnapshot, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let folder_roots = folder_root_map(&db)?;
    let folder_coverage = db.folder_coverage().map_err(|err| err.to_string())?;
    let total_items = folder_coverage.iter().map(|f| f.total).sum();
    let tagged_items = folder_coverage.iter().map(|f| f.tagged).sum();
    let untagged_items = folder_coverage.iter().map(|f| f.untagged).sum();
    let ignored_items = folder_coverage.iter().map(|f| f.ignored).sum();
    let failure_count = db.count_tag_failures().map_err(|err| err.to_string())?;
    let failures = db.list_tag_failures(50).map_err(|err| err.to_string())?;
    let older_model_count = db
        .count_older_model_media(enabled_model_ids)
        .map_err(|err| err.to_string())?;
    let rating_distribution = db.rating_distribution().map_err(|err| err.to_string())?;
    let top_general_tags = db
        .top_tags_by_category(TagCategory::General, 15)
        .map_err(|err| err.to_string())?;
    let top_character_tags = db
        .top_tags_by_category(TagCategory::Character, 15)
        .map_err(|err| err.to_string())?;
    let search_opt = (!search_query.trim().is_empty()).then_some(search_query.trim());
    let list_items = db
        .list_tagging_items_filtered(
            list_filter,
            enabled_model_ids,
            filter_folder_id,
            search_opt,
            200,
        )
        .map_err(|err| err.to_string())?;

    Ok(TaggingDashboardSnapshot {
        total_items,
        tagged_items,
        untagged_items,
        ignored_items,
        folder_coverage,
        folder_roots,
        failures,
        failure_count,
        older_model_count,
        rating_distribution,
        top_general_tags,
        top_character_tags,
        list_items,
    })
}

/// Snapshot of Organize tab state (exact, near duplicates, similar CLIP groups, smart albums).
#[derive(Debug, Clone, Default)]
pub struct OrganizeSnapshot {
    pub exact_groups: Vec<ExactDuplicateGroup>,
    pub near_groups: Vec<NearDuplicateGroup>,
    pub similar_groups: Vec<SimilarImageGroup>,
    pub phash_hashed: usize,
    pub phash_total: usize,
    pub clip_indexed: usize,
    pub clip_total: usize,
    pub smart_albums: Vec<SmartAlbumSummary>,
    pub suggested_albums: Vec<SuggestedSmartAlbum>,
    pub folder_roots: HashMap<i64, PathBuf>,
    pub folder_names: HashMap<i64, String>,
}

/// Auto-suggested single-tag Smart Album derived from top library Characters and Artists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestedSmartAlbum {
    pub title: String,
    pub tag_name: String,
    pub category: TagCategory,
    pub use_count: i64,
}

/// Cleanup finder categories for `Organize -> Cleanup`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CleanupCategory {
    Tiny,
    Huge,
    Corrupt,
    Screenshot,
    OrphanedSidecar,
    EmptyFolder,
}

impl CleanupCategory {
    pub const ALL: &[Self] = &[
        Self::Tiny,
        Self::Huge,
        Self::Corrupt,
        Self::Screenshot,
        Self::OrphanedSidecar,
        Self::EmptyFolder,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Tiny => "Tiny / Low-Res",
            Self::Huge => "Huge Files",
            Self::Corrupt => "Corrupt / Unreadable",
            Self::Screenshot => "Screenshots",
            Self::OrphanedSidecar => "Orphaned .txt",
            Self::EmptyFolder => "Empty Folders",
        }
    }

    #[must_use]
    pub const fn hint(self) -> Option<&'static str> {
        match self {
            Self::Screenshot => Some("Smart suggestion — review before recycling"),
            Self::OrphanedSidecar => {
                Some(".txt files with no matching media file in the same folder")
            }
            Self::EmptyFolder => Some("Subdirectories containing zero files anywhere inside"),
            Self::Corrupt => Some("0-byte or unreadable files verified on disk"),
            _ => None,
        }
    }
}

/// One candidate discovered by [`run_cleanup_scan`].
#[derive(Debug, Clone)]
pub struct CleanupCandidate {
    pub key: String,
    pub category: CleanupCategory,
    pub media_id: Option<i64>,
    pub media_stub: Option<MediaItem>,
    pub path: PathBuf,
    pub display_name: String,
    pub detail: String,
    pub byte_size: u64,
    pub is_dir: bool,
}

/// Aggregated Cleanup scan results grouped by category.
#[derive(Debug, Clone, Default)]
pub struct CleanupScanResult {
    pub items: Vec<CleanupCandidate>,
    pub counts_by_cat: HashMap<CleanupCategory, (usize, u64)>,
    pub errors: Vec<String>,
}

/// Progress emitted during background perceptual hash scanning.
#[derive(Debug, Clone)]
pub struct PhashScanProgress {
    pub done: usize,
    pub total: usize,
    pub failed: usize,
    pub current_file: String,
}

/// Convert a [`DuplicateItem`] to a minimal [`MediaItem`] for thumbnail cache lookup.
#[must_use]
pub fn duplicate_to_media_item(item: &DuplicateItem) -> MediaItem {
    MediaItem {
        id: item.media_id,
        folder_id: item.folder_id,
        rel_path: item.rel_path.clone(),
        file_name: item.file_name.clone(),
        ext: item.ext.clone(),
        kind: item.kind,
        byte_size: item.byte_size,
        width: item.width,
        height: item.height,
        duration_ms: None,
        content_hash: item.content_hash.clone(),
        mtime_utc: item.mtime_utc.clone(),
        taken_at: None,
        added_at: String::new(),
        is_favorite: item.is_favorite,
        is_missing: false,
        sidecar_rel: None,
        sidecar_mtime: None,
        tag_count: item.tag_count,
        tagged_at: None,
        thumb_rel: None,
        rating: item.rating.clone(),
        tag_error: None,
        color_bucket: None,
    }
}

/// Resolve the filesystem path for a [`DuplicateItem`] matching `abs_path_for`
/// (preserving the folder root format so [`GpuThumbCache`] hits existing disk thumbnails).
#[must_use]
pub fn duplicate_abs_path(
    item: &DuplicateItem,
    folder_roots: &HashMap<i64, PathBuf>,
) -> Option<PathBuf> {
    let fid = item.folder_id?;
    let root = folder_roots.get(&fid)?;
    Some(resolve_media_path(root, &item.rel_path))
}

const CLIP_SIMILAR_MODEL_ID: &str = "clip-vit-b32-openai";

fn build_suggested_smart_albums(
    db: &LibraryDb,
    saved: &[SmartAlbumSummary],
) -> Result<Vec<SuggestedSmartAlbum>, String> {
    let mut existing_single_tags = std::collections::HashSet::new();
    for s in saved {
        if s.album.query.chips.len() == 1
            && s.album.query.rating.is_none()
            && s.album.query.media_type.is_none()
            && !s.album.query.favorites_only
        {
            existing_single_tags
                .insert(seiri_core::normalize_tag_name(&s.album.query.chips[0].name));
        }
    }
    let chars = db
        .top_tags_by_category(TagCategory::Character, 10)
        .map_err(|err| err.to_string())?;
    let artists = db
        .top_tags_by_category(TagCategory::Artist, 8)
        .map_err(|err| err.to_string())?;
    let mut out = Vec::new();
    for hit in chars.into_iter().chain(artists) {
        if existing_single_tags.contains(&hit.name) {
            continue;
        }
        out.push(SuggestedSmartAlbum {
            title: prettify_tag_title(&hit.name),
            tag_name: hit.name,
            category: hit.category,
            use_count: hit.use_count,
        });
        if out.len() >= 10 {
            break;
        }
    }
    Ok(out)
}

fn prettify_tag_title(tag: &str) -> String {
    tag.split(['_', ' '])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Load exact duplicates, near-duplicate clusters, CLIP similarity groups, smart albums,
/// and coverage counts off the UI thread.
pub fn load_organize_snapshot(
    db_path: &Path,
    near_threshold: u32,
    similar_threshold: f32,
) -> Result<OrganizeSnapshot, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let folders = db.list_folders().map_err(|err| err.to_string())?;
    let mut folder_roots = HashMap::with_capacity(folders.len());
    let mut folder_names = HashMap::with_capacity(folders.len());
    for f in &folders {
        let p = PathBuf::from(&f.root_path);
        let name = f
            .label
            .clone()
            .or_else(|| {
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| seiri_core::strip_verbatim_str(&f.root_path));
        folder_names.insert(f.id, name);
        folder_roots.insert(f.id, p);
    }

    let exact_groups = db.exact_duplicate_groups().map_err(|err| err.to_string())?;
    let (phash_hashed, phash_total) = db.count_phash_coverage().map_err(|err| err.to_string())?;
    let near_groups = db
        .near_duplicate_groups(near_threshold)
        .map_err(|err| err.to_string())?;
    let cov = db
        .count_embedding_coverage(CLIP_SIMILAR_MODEL_ID)
        .map_err(|err| err.to_string())?;
    let similar_groups = if let Some(active_model) = db
        .active_embedding_model_id(CLIP_SIMILAR_MODEL_ID)
        .map_err(|err| err.to_string())?
    {
        db.similar_image_groups(&active_model, similar_threshold)
            .map_err(|err| err.to_string())?
    } else {
        Vec::new()
    };
    let smart_albums = db
        .list_smart_album_summaries()
        .map_err(|err| err.to_string())?;
    let suggested_albums = build_suggested_smart_albums(&db, &smart_albums)?;

    Ok(OrganizeSnapshot {
        exact_groups,
        near_groups,
        similar_groups,
        phash_hashed,
        phash_total,
        clip_indexed: cov.indexed,
        clip_total: cov.total_images,
        smart_albums,
        suggested_albums,
        folder_roots,
        folder_names,
    })
}

/// Re-cluster CLIP similar images at `similar_threshold` off the UI thread.
pub fn load_similar_groups_only(
    db_path: &Path,
    similar_threshold: f32,
) -> Result<(usize, usize, Vec<SimilarImageGroup>), String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let cov = db
        .count_embedding_coverage(CLIP_SIMILAR_MODEL_ID)
        .map_err(|err| err.to_string())?;
    let groups = if let Some(active_model) = db
        .active_embedding_model_id(CLIP_SIMILAR_MODEL_ID)
        .map_err(|err| err.to_string())?
    {
        db.similar_image_groups(&active_model, similar_threshold)
            .map_err(|err| err.to_string())?
    } else {
        Vec::new()
    };
    Ok((cov.indexed, cov.total_images, groups))
}

/// Reload saved Smart Albums with live counts and suggested Character/Artist albums.
pub fn load_smart_albums_bundle(
    db_path: &Path,
) -> Result<(Vec<SmartAlbumSummary>, Vec<SuggestedSmartAlbum>), String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let smart_albums = db
        .list_smart_album_summaries()
        .map_err(|err| err.to_string())?;
    let suggested = build_suggested_smart_albums(&db, &smart_albums)?;
    Ok((smart_albums, suggested))
}

/// Count matching items for a draft Smart Album query.
pub fn count_smart_album_preview(db_path: &Path, query: &SmartAlbumQuery) -> Result<usize, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    db.count_smart_album_matches(query)
        .map_err(|err| err.to_string())
}

/// Scan the library database and roots for cleanup candidates (Tiny, Huge, Corrupt, Screenshots,
/// Orphaned `.txt` sidecars, Empty folders) off the UI thread.
pub fn run_cleanup_scan(
    db_path: &Path,
    tiny_max_edge_px: u32,
    huge_min_bytes: u64,
    cancel: &AtomicBool,
) -> Result<CleanupScanResult, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let folders = db.list_folders().map_err(|err| err.to_string())?;
    let mut folder_roots = HashMap::with_capacity(folders.len());
    let mut folder_names = HashMap::with_capacity(folders.len());
    let mut root_paths = Vec::with_capacity(folders.len());
    for f in &folders {
        let p = PathBuf::from(&f.root_path);
        let name = f
            .label
            .clone()
            .or_else(|| {
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| seiri_core::strip_verbatim_str(&f.root_path));
        folder_names.insert(f.id, name);
        root_paths.push(p.clone());
        folder_roots.insert(f.id, p);
    }

    let present = db
        .list_present_duplicate_items()
        .map_err(|err| err.to_string())?;

    let mut tiny_items: Vec<(u32, u64, CleanupCandidate)> = Vec::new();
    let mut huge_items: Vec<(u64, CleanupCandidate)> = Vec::new();
    let mut corrupt_items: Vec<CleanupCandidate> = Vec::new();
    let mut screenshot_items: Vec<CleanupCandidate> = Vec::new();

    for item in present {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Some(abs) = duplicate_abs_path(&item, &folder_roots) else {
            continue;
        };
        let folder_label = item
            .folder_id
            .and_then(|fid| folder_names.get(&fid))
            .cloned()
            .unwrap_or_else(|| "Library".to_string());
        let byte_size = u64::try_from(item.byte_size.max(0)).unwrap_or(0);
        let is_image = item.kind == MediaKind::Image;
        let w_pos = item.width.and_then(|v| (v > 0).then_some(v as u32));
        let h_pos = item.height.and_then(|v| (v > 0).then_some(v as u32));
        let res_str = match (w_pos, h_pos) {
            (Some(w), Some(h)) => format!("{w}×{h}"),
            _ => "Unknown size".to_string(),
        };
        let stub = duplicate_to_media_item(&item);

        // 1. Corrupt / unreadable: 0-byte file OR missing/invalid image dimensions verified on disk
        if (byte_size == 0 || (is_image && (w_pos.is_none() || h_pos.is_none())))
            && is_file_corrupt_or_unreadable(&abs, is_image)
        {
            corrupt_items.push(CleanupCandidate {
                key: format!("corrupt:{}", item.media_id),
                category: CleanupCategory::Corrupt,
                media_id: Some(item.media_id),
                media_stub: Some(stub.clone()),
                path: seiri_core::strip_verbatim_path(&abs),
                display_name: item.file_name.clone(),
                detail: format!(
                    "{} • {} • {}",
                    if byte_size == 0 {
                        "0 bytes".to_string()
                    } else {
                        "Unreadable decode".to_string()
                    },
                    crate::state::format_bytes(item.byte_size),
                    folder_label
                ),
                byte_size,
                is_dir: false,
            });
            continue;
        }

        // 2. Tiny / low-res images
        if is_image && let (Some(w), Some(h)) = (w_pos, h_pos) {
            let longest = w.max(h);
            if longest < tiny_max_edge_px {
                tiny_items.push((
                    longest,
                    byte_size,
                    CleanupCandidate {
                        key: format!("tiny:{}", item.media_id),
                        category: CleanupCategory::Tiny,
                        media_id: Some(item.media_id),
                        media_stub: Some(stub.clone()),
                        path: seiri_core::strip_verbatim_path(&abs),
                        display_name: item.file_name.clone(),
                        detail: format!(
                            "{res_str} • {} • {} • {folder_label}",
                            crate::state::format_bytes(item.byte_size),
                            item.ext.to_ascii_uppercase()
                        ),
                        byte_size,
                        is_dir: false,
                    },
                ));
            }
        }

        // 3. Huge files
        if byte_size >= huge_min_bytes {
            huge_items.push((
                byte_size,
                CleanupCandidate {
                    key: format!("huge:{}", item.media_id),
                    category: CleanupCategory::Huge,
                    media_id: Some(item.media_id),
                    media_stub: Some(stub.clone()),
                    path: seiri_core::strip_verbatim_path(&abs),
                    display_name: item.file_name.clone(),
                    detail: format!(
                        "{} • {res_str} • {} • {folder_label}",
                        crate::state::format_bytes(item.byte_size),
                        item.ext.to_ascii_uppercase()
                    ),
                    byte_size,
                    is_dir: false,
                },
            ));
        }

        // 4. Screenshots (smart suggestion)
        if is_image && is_screenshot_candidate(&item.file_name, &item.ext, w_pos, h_pos) {
            screenshot_items.push(CleanupCandidate {
                key: format!("shot:{}", item.media_id),
                category: CleanupCategory::Screenshot,
                media_id: Some(item.media_id),
                media_stub: Some(stub),
                path: seiri_core::strip_verbatim_path(&abs),
                display_name: item.file_name,
                detail: format!(
                    "{res_str} • {} • {folder_label}",
                    crate::state::format_bytes(item.byte_size)
                ),
                byte_size,
                is_dir: false,
            });
        }
    }

    tiny_items.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    huge_items.sort_by_key(|a| std::cmp::Reverse(a.0));

    let fs_scan = if cancel.load(Ordering::Relaxed) {
        Default::default()
    } else {
        scan_filesystem_cleanup(&root_paths)
    };

    let mut all_items = Vec::with_capacity(
        tiny_items.len()
            + huge_items.len()
            + corrupt_items.len()
            + screenshot_items.len()
            + fs_scan.orphaned_sidecars.len()
            + fs_scan.empty_folders.len(),
    );
    all_items.extend(tiny_items.into_iter().map(|(_, _, c)| c));
    all_items.extend(huge_items.into_iter().map(|(_, c)| c));
    all_items.extend(corrupt_items);
    all_items.extend(screenshot_items);

    for txt in fs_scan.orphaned_sidecars {
        let display = seiri_core::display_path(&txt.path);
        all_items.push(CleanupCandidate {
            key: format!("txt:{}", display),
            category: CleanupCategory::OrphanedSidecar,
            media_id: None,
            media_stub: None,
            path: txt.path,
            display_name: txt.file_name,
            detail: format!(
                "{} • {}",
                crate::state::format_bytes(i64::try_from(txt.byte_size).unwrap_or(i64::MAX)),
                display
            ),
            byte_size: txt.byte_size,
            is_dir: false,
        });
    }

    for folder in fs_scan.empty_folders {
        let display = seiri_core::display_path(&folder.path);
        let sub_note = if folder.empty_subdir_count > 0 {
            format!(" ({} empty subfolder(s))", folder.empty_subdir_count)
        } else {
            String::new()
        };
        all_items.push(CleanupCandidate {
            key: format!("dir:{}", display),
            category: CleanupCategory::EmptyFolder,
            media_id: None,
            media_stub: None,
            path: folder.path,
            display_name: folder.folder_name,
            detail: format!("Empty folder{sub_note} • {display}"),
            byte_size: 0,
            is_dir: true,
        });
    }

    let mut counts_by_cat: HashMap<CleanupCategory, (usize, u64)> = HashMap::new();
    for &cat in CleanupCategory::ALL {
        counts_by_cat.insert(cat, (0, 0));
    }
    for item in &all_items {
        let entry = counts_by_cat.entry(item.category).or_insert((0, 0));
        entry.0 += 1;
        entry.1 = entry.1.saturating_add(item.byte_size);
    }

    Ok(CleanupScanResult {
        items: all_items,
        counts_by_cat,
        errors: fs_scan.errors,
    })
}

/// Move selected Cleanup candidates (files with paired `.txt` sidecars + verified empty folders)
/// strictly to the Windows Recycle Bin (`DeleteMode::Recycle`), and delete any indexed DB rows.
pub fn recycle_cleanup_candidates(
    db_path: &Path,
    targets: &[(Option<i64>, PathBuf, bool)],
) -> Result<(usize, usize), String> {
    if targets.is_empty() {
        return Ok((0, 0));
    }
    let files: Vec<PathBuf> = targets
        .iter()
        .filter(|(_, _, is_dir)| !*is_dir)
        .map(|(_, p, _)| p.clone())
        .collect();
    let dirs: Vec<PathBuf> = targets
        .iter()
        .filter(|(_, _, is_dir)| *is_dir)
        .map(|(_, p, _)| p.clone())
        .collect();

    let trash = TrashLayout::new(crate::data_directory().join("trash"));
    let mut recycled_total = 0usize;
    if !files.is_empty() {
        let r = recycle_media_with_sidecars(&files, &trash).map_err(|err| err.to_string())?;
        recycled_total += r.recycled;
    }
    if !dirs.is_empty() {
        let r = recycle_empty_directories(&dirs, &trash).map_err(|err| err.to_string())?;
        recycled_total += r.recycled;
    }

    let media_ids: Vec<i64> = targets.iter().filter_map(|(id, _, _)| *id).collect();
    if !media_ids.is_empty() {
        let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
        db.in_transaction(|db| {
            for id in media_ids {
                db.delete_media(id)?;
            }
            Ok(())
        })
        .map_err(|err| err.to_string())?;
    }

    Ok((targets.len(), recycled_total))
}

/// Move Organize duplicate items AND any paired `.txt` sidecars to the Windows Recycle Bin
/// (`DeleteMode::Recycle` only — never permanent delete), then remove rows from SQLite.
pub fn recycle_organize_items(
    db_path: &Path,
    items: &[(i64, PathBuf)],
) -> Result<(usize, usize), String> {
    if items.is_empty() {
        return Ok((0, 0));
    }
    let paths: Vec<PathBuf> = items.iter().map(|(_, p)| p.clone()).collect();
    let trash = TrashLayout::new(crate::data_directory().join("trash"));
    let report = recycle_media_with_sidecars(&paths, &trash).map_err(|err| err.to_string())?;
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    db.in_transaction(|db| {
        for &(id, _) in items {
            db.delete_media(id)?;
        }
        Ok(())
    })
    .map_err(|err| err.to_string())?;
    Ok((items.len(), report.recycled))
}

/// Mark a near-duplicate group's pairs as ignored ("Not duplicates") in SQLite.
pub fn ignore_near_duplicate_group(db_path: &Path, media_ids: &[i64]) -> Result<(), String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    db.ignore_duplicate_group(media_ids)
        .map_err(|err| err.to_string())
}

/// Compute missing 64-bit perceptual dHashes across non-missing library images,
/// skipping already-hashed items and persisting progress in 64-item batches.
pub fn compute_missing_phashes(
    db_path: &Path,
    thumbs_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(PhashScanProgress),
) -> Result<(usize, usize), String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let roots = folder_root_map(&db)?;
    let pending = db
        .media_needing_phash(250_000)
        .map_err(|err| err.to_string())?;
    let total = pending.len();
    if total == 0 {
        return Ok((0, 0));
    }

    let mut done = 0usize;
    let mut computed = 0usize;
    let mut failed = 0usize;
    let workers = 4usize.min(total);
    let next_idx = std::sync::atomic::AtomicUsize::new(0);
    let (tx, rx) = mpsc::channel::<(i64, Option<i64>, String)>();

    std::thread::scope(|s| {
        for _ in 0..workers {
            let tx = tx.clone();
            let pending_ref = &pending;
            let roots_ref = &roots;
            let next_ref = &next_idx;
            s.spawn(move || {
                while !cancel.load(Ordering::Relaxed) {
                    let ix = next_ref.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = pending_ref.get(ix) else {
                        break;
                    };
                    let abs = item
                        .folder_id
                        .and_then(|fid| roots_ref.get(&fid))
                        .map(|root| resolve_media_path(root, &item.rel_path));
                    let thumb = item.thumb_rel.as_deref().map(|rel| thumbs_dir.join(rel));
                    let res = abs
                        .as_deref()
                        .and_then(|p| compute_dhash_for_media(p, thumb.as_deref()).ok())
                        .map(|h| h as i64);
                    let _ = tx.send((item.media_id, res, item.rel_path.clone()));
                }
            });
        }
        drop(tx);

        let mut batch: Vec<(i64, i64)> = Vec::with_capacity(64);
        let mut last_emit = std::time::Instant::now();
        while let Ok((id, hash_opt, name)) = rx.recv() {
            done += 1;
            if let Some(h) = hash_opt {
                batch.push((id, h));
                computed += 1;
            } else {
                failed += 1;
            }
            if batch.len() >= 64 {
                let _ = db.set_perceptual_hashes(&batch);
                batch.clear();
            }
            if last_emit.elapsed() >= std::time::Duration::from_millis(80) || done == total {
                last_emit = std::time::Instant::now();
                on_progress(PhashScanProgress {
                    done,
                    total,
                    failed,
                    current_file: name,
                });
            }
        }
        if !batch.is_empty() {
            let _ = db.set_perceptual_hashes(&batch);
        }
    });

    Ok((computed, failed))
}

/// Collect all non-missing items lacking an embedding row for `clip_model_id` (`M6-T04`).
pub fn collect_missing_clip_work_items(
    db_path: &Path,
    clip_model_id: &str,
) -> Result<Vec<TagWorkItem>, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let roots = folder_root_map(&db)?;
    let all = db
        .search(&QueryExpr::And(Vec::new()), 50_000, 0)
        .map_err(|err| err.to_string())?;
    let mut stmt = db
        .connection()
        .prepare("SELECT media_id FROM embeddings WHERE model_id = ?1")
        .map_err(|err| err.to_string())?;
    let existing: std::collections::HashSet<i64> = stmt
        .query_map([clip_model_id], |r| r.get::<_, i64>(0))
        .map_err(|err| err.to_string())?
        .filter_map(Result::ok)
        .collect();
    Ok(all
        .into_iter()
        .filter(|item| !existing.contains(&item.id))
        .filter_map(|item| {
            let abs = abs_path_for(&item, &roots)?;
            let media_kind = TagMediaKind::from_ext_and_kind(&item.ext, item.kind);
            Some(TagWorkItem {
                media_id: item.id,
                path: abs,
                display_name: item.file_name,
                priority: TagPriority::Normal,
                media_kind,
            })
        })
        .collect())
}

/// Ensure a CLIP embedding exists for `media_id`, computing it via `seiri-tagger-worker` on demand (`M6-T05`).
/// Returns `(total_embeddings_for_model)`.
pub fn ensure_clip_embedding_for_item(
    db_path: &Path,
    data_dir: &Path,
    media_id: i64,
    media_path: &Path,
    clip_model_id: &str,
) -> Result<usize, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    if db
        .first_embedding_for_media(media_id)
        .map_err(|err| err.to_string())?
        .is_none()
    {
        let worker_exe = resolve_worker_exe_path(None).map_err(|err| err.to_string())?;
        let hello = WorkerRequest::Hello {
            models_dir: models_directory(data_dir),
            log_dir: Some(data_dir.join("logs")),
            provider: ExecutionProvider::Auto,
            max_tags: 1,
            video_keyframes: 1,
            models: vec![HelloModelSpec {
                id: clip_model_id.to_string(),
                preprocess: PreprocessKind::Clip224,
                thresholds: TagThresholdConfig::default(),
                targets: MediaTargets::image_and_video(),
            }],
        };
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut sup = WorkerSupervisor::new(worker_exe, hello);
        sup.start(&cancel).map_err(|err| err.to_string())?;
        let vec = sup
            .embed_item(&media_id.to_string(), media_path, clip_model_id, &cancel)
            .map_err(|err| err.to_string())?;
        sup.stop();
        db.upsert_embedding(media_id, clip_model_id, &vec)
            .map_err(|err| err.to_string())?;
    }
    let count: i64 = db
        .connection()
        .query_row("SELECT COUNT(*) FROM embeddings", [], |r| r.get(0))
        .unwrap_or(1);
    Ok(usize::try_from(count.max(0)).unwrap_or(0))
}

/// Read stored `(alias_count, implication_count)` from `library.db` (`M6-T01`/`M6-T04`).
pub fn load_danbooru_counts(db_path: &Path) -> Result<(usize, usize), String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    db.danbooru_graph_counts().map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rescan_and_query_snapshot_populates_counts_and_items() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("seiri-lib-test-{nanos}"));
        let root = dir.join("photos");
        std::fs::create_dir_all(&root).unwrap();
        // Minimal valid 1x1 RGB PNG.
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        std::fs::write(root.join("sample.png"), PNG_1X1).unwrap();

        let db_path = dir.join("library.db");
        let root_str = root.display().to_string();
        let report = rescan_roots(&db_path, std::slice::from_ref(&root_str)).unwrap();
        assert_eq!(report.added, 1);

        let mut settings = Settings::default();
        settings.library.roots.push(root_str);
        let tab = TabState::new(1, NavSection::AllMedia, seiri_core::GalleryLayoutMode::Grid);
        let snap = query_snapshot(&db_path, &settings, &tab).unwrap();
        assert_eq!(snap.counts.total, 1);
        assert_eq!(snap.total_matching, 1);
        assert_eq!(snap.folders.len(), 1);
        assert!(
            abs_path_for(&snap.groups[0].items[0], &snap.folder_roots)
                .unwrap()
                .is_file()
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rescan_imports_sidecar_into_gallery_inspector_tags_explorer_and_search() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("seiri-lib-sidecar-{nanos}"));
        let root = dir.join("photos");
        std::fs::create_dir_all(&root).unwrap();
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let media_path = root.join("miku.png");
        std::fs::write(&media_path, PNG_1X1).unwrap();
        apply_model_tags_to_seiri(
            &media_path,
            Some(("sensitive", 0.96)),
            &[
                ("hatsune miku".to_string(), TagCategory::Character, 0.91),
                ("highres".to_string(), TagCategory::Meta, 0.54),
                ("1girl".to_string(), TagCategory::General, 0.98),
                ("twin tails".to_string(), TagCategory::General, 0.77),
            ],
            &["pixai-tagger-v1.0".to_string()],
            "2026-12-31T15:10:00Z",
            true,
        )
        .unwrap();

        let db_path = dir.join("library.db");
        let root_str = root.display().to_string();
        let report = rescan_roots(&db_path, std::slice::from_ref(&root_str)).unwrap();
        assert_eq!(report.added, 1);

        let mut settings = Settings::default();
        settings.library.roots.push(root_str);
        let mut tab = TabState::new(1, NavSection::AllMedia, seiri_core::GalleryLayoutMode::Grid);
        let snap = query_snapshot(&db_path, &settings, &tab).unwrap();
        assert_eq!(snap.counts.total, 1);
        assert_eq!(snap.counts.untagged, 0);
        assert_eq!(snap.counts.tag_count, 4);
        let item = &snap.groups[0].items[0];
        assert_eq!(item.tag_count, 4);
        assert_eq!(item.rating.as_deref(), Some("sensitive"));

        // Preview Pane inspector data carries TagSource::Sidecar tags ('S' badge)
        let inspector = load_item_inspector(&db_path, item.id, Some(&media_path)).unwrap();
        assert_eq!(inspector.tags.len(), 4);
        assert!(inspector.tags.iter().all(|t| t.source == TagSource::Model));
        assert!(
            inspector
                .tags
                .iter()
                .any(|t| t.name == "hatsune miku" && t.category == TagCategory::Character)
        );

        // Tags Explorer lists imported sidecar tags
        let explorer = load_tags_directory(&db_path, "", None).unwrap();
        assert!(
            explorer
                .iter()
                .any(|r| r.name == "hatsune miku" && r.use_count == 1)
        );

        // Danbooru search bar autocomplete & MediaQuery filter match imported sidecar tags & rating
        let suggestions = suggest_query_tags(&db_path, "hats", None, 8).unwrap();
        assert!(suggestions.iter().any(|s| s.name == "hatsune miku"));
        tab.search_text = "character:hatsune_miku rating:sensitive".to_string();
        let filtered = query_snapshot(&db_path, &settings, &tab).unwrap();
        assert_eq!(filtered.total_matching, 1);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn core_gallery_audit_sort_group_search_favorites_tags_and_sidecar_roundtrip() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("seiri-m8-audit-{nanos}"));
        let root_a = dir.join("root_a");
        let root_b = dir.join("root_b");
        std::fs::create_dir_all(&root_a).unwrap();
        std::fs::create_dir_all(&root_b).unwrap();
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let p1 = root_a.join("file2.png");
        let p2 = root_a.join("file10.png");
        let p3 = root_b.join("clip.png");
        std::fs::write(&p1, PNG_1X1).unwrap();
        std::fs::write(&p2, PNG_1X1).unwrap();
        std::fs::write(&p3, PNG_1X1).unwrap();
        apply_model_tags_to_seiri(
            &p1,
            Some(("general", 0.99)),
            &[
                ("hatsune miku".to_string(), TagCategory::Character, 0.90),
                ("1girl".to_string(), TagCategory::General, 0.97),
                ("black shirt".to_string(), TagCategory::General, 0.80),
            ],
            &["pixai-tagger-v1.0".to_string()],
            "2026-12-31T15:10:00Z",
            true,
        )
        .unwrap();
        apply_model_tags_to_seiri(
            &p2,
            Some(("explicit", 0.95)),
            &[
                ("kagamine rin".to_string(), TagCategory::Character, 0.88),
                ("1girl".to_string(), TagCategory::General, 0.96),
                ("white shirt".to_string(), TagCategory::General, 0.81),
            ],
            &["pixai-tagger-v1.0".to_string()],
            "2026-12-31T15:10:00Z",
            true,
        )
        .unwrap();
        apply_model_tags_to_seiri(
            &p3,
            Some(("sensitive", 0.92)),
            &[
                ("1boy".to_string(), TagCategory::General, 0.94),
                ("solo".to_string(), TagCategory::General, 0.91),
            ],
            &["pixai-tagger-v1.0".to_string()],
            "2026-12-31T15:10:00Z",
            true,
        )
        .unwrap();

        let db_path = dir.join("library.db");
        let roots = vec![root_a.display().to_string(), root_b.display().to_string()];
        let report = rescan_roots(&db_path, &roots).unwrap();
        assert_eq!(report.added, 3);

        let mut settings = Settings::default();
        settings.library.roots = roots.clone();

        // Favorite + manual tag add/remove + rating + sidecar export round-trip
        let all_tab = TabState::new(
            1,
            NavSection::AllMedia,
            seiri_core::GalleryLayoutMode::River,
        );
        let snap = query_snapshot(&db_path, &settings, &all_tab).unwrap();
        assert_eq!(snap.total_matching, 3);
        let file2 = snap.groups[0]
            .items
            .iter()
            .find(|i| i.file_name == "file2.png")
            .unwrap()
            .clone();
        set_media_favorite(&db_path, file2.id, true).unwrap();
        add_manual_tags(&db_path, &[file2.id], "twintails", TagCategory::General).unwrap();
        set_items_rating(&db_path, &[file2.id], Some("questionable")).unwrap();
        sync_manual_edit_to_seiri_for_ids(
            &db_path,
            &[file2.id],
            &[("twintails".to_string(), TagCategory::General)],
            &[],
            Some(Some("questionable")),
        )
        .unwrap();
        let (_, json_opt) = read_media_seiri_json(&p1).unwrap();
        let exported_json = json_opt.unwrap();
        assert!(!exported_json.contains("\"version\""));
        assert!(exported_json.contains("\"manual_tags\""));
        assert!(exported_json.contains("\"rating\": \"questionable\""));
        assert!(exported_json.contains("twintails"));

        // Verify Tag Search variants
        let run_q = |q: &str, section: NavSection| -> usize {
            let mut t = TabState::new(1, section, seiri_core::GalleryLayoutMode::Grid);
            t.search_text = q.to_string();
            query_snapshot(&db_path, &settings, &t)
                .unwrap()
                .total_matching
        };
        assert_eq!(run_q("1girl", NavSection::AllMedia), 2);
        assert_eq!(run_q("1girl black_shirt", NavSection::AllMedia), 1);
        assert_eq!(run_q("1girl -black_shirt", NavSection::AllMedia), 1);
        assert_eq!(
            run_q(
                "(black_shirt OR white_shirt) -rating:explicit",
                NavSection::AllMedia
            ),
            1
        );
        assert_eq!(run_q("black_shirt ~ solo", NavSection::AllMedia), 2);
        assert_eq!(run_q("*_shirt", NavSection::AllMedia), 2);
        assert_eq!(run_q("char:hatsune_miku", NavSection::AllMedia), 1);
        assert_eq!(run_q("fav:true", NavSection::AllMedia), 1);
        assert_eq!(run_q("-is:fav", NavSection::AllMedia), 2);
        assert_eq!(run_q("", NavSection::Favorites), 1);
        assert_eq!(run_q("", NavSection::Folder(roots[1].clone())), 1);
        assert_eq!(run_q("", NavSection::AllMedia), 3);

        // Verify Sort & Group combinations + GalleryLayout build across River/Grid/Masonry
        for &sort_key in seiri_core::SortKey::ALL {
            for sort_dir in [seiri_core::SortDir::Asc, seiri_core::SortDir::Desc] {
                for &group_by in seiri_core::GroupMode::ALL {
                    let mut t = TabState::new(
                        1,
                        NavSection::AllMedia,
                        seiri_core::GalleryLayoutMode::River,
                    );
                    t.sort_key = sort_key;
                    t.sort_dir = sort_dir;
                    t.group_by = group_by;
                    let s = query_snapshot(&db_path, &settings, &t).unwrap();
                    let count: usize = s.groups.iter().map(|g| g.items.len()).sum();
                    assert_eq!(
                        count, 3,
                        "mismatch for {sort_key:?}/{sort_dir:?}/{group_by:?}"
                    );
                    if group_by != seiri_core::GroupMode::None {
                        assert!(s.groups.iter().all(|g| !g.key.is_empty()));
                    }
                    for mode in [
                        seiri_core::GalleryLayoutMode::River,
                        seiri_core::GalleryLayoutMode::Grid,
                        seiri_core::GalleryLayoutMode::Masonry,
                    ] {
                        let layout = crate::gallery_layout::GalleryLayout::build(
                            &s.groups,
                            &Default::default(),
                            mode,
                            1024.0,
                            180.0,
                        );
                        assert_eq!(layout.ordered_ids.len(), 3);
                    }
                }
            }
        }

        // Remove manual tag cleans up cleanly while preserving sidecar tags
        assert!(remove_item_tag(&db_path, file2.id, "twintails", Some(TagSource::Manual)).unwrap());
        let insp = load_item_inspector(&db_path, file2.id, Some(&p1)).unwrap();
        assert!(!insp.tags.iter().any(|t| t.name == "twintails"));
        assert!(insp.tags.iter().any(|t| t.name == "hatsune miku"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn organize_phase_b2_cleanup_scan_and_smart_albums_roundtrip() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("seiri-b2-org-{nanos}"));
        let root = dir.join("lib");
        let empty_dir = root.join("empty_folder");
        std::fs::create_dir_all(&empty_dir).unwrap();

        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let tiny_shot = root.join("Screenshot_tiny.png");
        let tiny_json = root.join("Screenshot_tiny.seiri.json");
        let tiny_txt = root.join("Screenshot_tiny.txt");
        let orphan_txt = root.join("orphan.txt");
        let zero_jpg = root.join("corrupt.jpg");
        std::fs::write(&tiny_shot, PNG_1X1).unwrap();
        std::fs::write(
            &tiny_json,
            r#"{ "character": { "hatsune miku": 0.91 }, "general": { "1girl": 0.95 } }"#,
        )
        .unwrap();
        std::fs::write(&tiny_txt, "legacy_unpaired\n").unwrap();
        std::fs::write(&orphan_txt, "no_media_here\n").unwrap();
        std::fs::write(&zero_jpg, b"").unwrap();

        let db_path = dir.join("library.db");
        let roots = vec![root.display().to_string()];
        let _ = rescan_roots(&db_path, &roots).unwrap();

        // Suggested album picks up character tag from tiny_txt before recycling
        let (saved_before, suggested) = load_smart_albums_bundle(&db_path).unwrap();
        assert!(saved_before.is_empty());
        assert!(suggested.iter().any(|s| s.tag_name == "hatsune miku"));

        // Save Smart Album & verify query_snapshot returns it for the sidebar
        let db = LibraryDb::open(&db_path).unwrap();
        let sa = db
            .create_smart_album(
                "Hatsune Miku",
                &SmartAlbumQuery {
                    chips: vec![seiri_db::SmartAlbumChip {
                        name: "hatsune_miku".to_string(),
                        category: Some(TagCategory::Character),
                        mode: seiri_db::SmartAlbumChipMode::Include,
                    }],
                    ..Default::default()
                },
            )
            .unwrap();
        drop(db);

        let mut settings = Settings::default();
        settings.library.roots = roots;
        let tab = TabState::new(1, NavSection::AllMedia, seiri_core::GalleryLayoutMode::Grid);
        let qsnap = query_snapshot(&db_path, &settings, &tab).unwrap();
        assert_eq!(qsnap.smart_albums().len(), 1);
        assert_eq!(qsnap.smart_albums()[0].album.id, sa.id);
        assert_eq!(qsnap.smart_albums()[0].item_count, 1);

        // Suggested list excludes tags already saved as a Smart Album
        let (_, suggested_after) = load_smart_albums_bundle(&db_path).unwrap();
        assert!(!suggested_after.iter().any(|s| s.tag_name == "hatsune miku"));

        // Cleanup scan classifies Tiny, Corrupt, Screenshot, Orphaned .txt, and Empty folder
        let cancel = AtomicBool::new(false);
        let clean = run_cleanup_scan(&db_path, 400, 25 * 1024 * 1024, &cancel).unwrap();
        assert_eq!(
            clean
                .counts_by_cat
                .get(&CleanupCategory::Tiny)
                .map(|v| v.0)
                .unwrap_or(0),
            1
        );
        assert_eq!(
            clean
                .counts_by_cat
                .get(&CleanupCategory::Screenshot)
                .map(|v| v.0)
                .unwrap_or(0),
            1
        );
        assert_eq!(
            clean
                .counts_by_cat
                .get(&CleanupCategory::Corrupt)
                .map(|v| v.0)
                .unwrap_or(0),
            1
        );
        assert_eq!(
            clean
                .counts_by_cat
                .get(&CleanupCategory::OrphanedSidecar)
                .map(|v| v.0)
                .unwrap_or(0),
            1
        );
        assert_eq!(
            clean
                .counts_by_cat
                .get(&CleanupCategory::EmptyFolder)
                .map(|v| v.0)
                .unwrap_or(0),
            1
        );

        // Recycle orphan sidecar + empty folder + tiny screenshot (paired sidecar moves along!)
        let orphan_item = clean
            .items
            .iter()
            .find(|c| c.category == CleanupCategory::OrphanedSidecar)
            .unwrap();
        let empty_item = clean
            .items
            .iter()
            .find(|c| c.category == CleanupCategory::EmptyFolder)
            .unwrap();
        let shot_item = clean
            .items
            .iter()
            .find(|c| c.category == CleanupCategory::Screenshot)
            .unwrap();
        let (items_n, files_n) = recycle_cleanup_candidates(
            &db_path,
            &[
                (
                    orphan_item.media_id,
                    orphan_item.path.clone(),
                    orphan_item.is_dir,
                ),
                (
                    empty_item.media_id,
                    empty_item.path.clone(),
                    empty_item.is_dir,
                ),
                (shot_item.media_id, shot_item.path.clone(), shot_item.is_dir),
            ],
        )
        .unwrap();
        assert_eq!(items_n, 3);
        assert_eq!(files_n, 5); // orphan.txt + empty_folder + Screenshot_tiny.png + Screenshot_tiny.seiri.json + Screenshot_tiny.txt
        assert!(!orphan_txt.exists());
        assert!(!empty_dir.exists());
        assert!(!tiny_shot.exists());
        assert!(!tiny_txt.exists());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reconcile_roots_and_subfolder_query_filter_accurately() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("seiri-polish-sub-{nanos}"));
        let root = dir.join("Art Dump");
        std::fs::create_dir_all(root.join("2025/summer")).unwrap();
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        std::fs::write(root.join("top.png"), PNG_1X1).unwrap();
        std::fs::write(root.join("2025/a.png"), PNG_1X1).unwrap();
        std::fs::write(root.join("2025/summer/b.png"), PNG_1X1).unwrap();

        let db_path = dir.join("library.db");
        let root_str = root.display().to_string();
        rescan_roots(&db_path, std::slice::from_ref(&root_str)).unwrap();

        let mut settings = Settings::default();
        let tab = TabState::new(
            1,
            NavSection::Subfolder {
                root: root_str.clone(),
                rel_dir: "2025".to_string(),
            },
            seiri_core::GalleryLayoutMode::Grid,
        );
        let snap = query_snapshot(&db_path, &settings, &tab).unwrap();
        assert_eq!(snap.total_matching, 2);

        let trees = load_folder_trees(&db_path, &snap.folders).unwrap();
        let fid = snap.folders[0].id;
        assert_eq!(trees[&fid].children_of(None)[0].recursive_count, 2);

        assert!(reconcile_roots_with_folders(
            &mut settings.library.roots,
            &snap.folders
        ));
        assert_eq!(settings.library.roots.len(), 1);
        assert!(!reconcile_roots_with_folders(
            &mut settings.library.roots,
            &snap.folders
        ));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn inspector_caption_save_writes_seiri_json_and_survives_db_rebuild() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("seiri-cap-save-{nanos}"));
        let root = dir.join("art");
        std::fs::create_dir_all(&root).unwrap();
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let img = root.join("scene.png");
        std::fs::write(&img, PNG_1X1).unwrap();

        let db1_path = dir.join("lib1.db");
        let root_str = root.display().to_string();
        rescan_roots(&db1_path, std::slice::from_ref(&root_str)).unwrap();
        let db1 = LibraryDb::open(&db1_path).unwrap();
        let row1 = db1.media_by_path("scene.png").unwrap().unwrap();
        drop(db1);

        let caps = save_item_caption_or_transcript(
            &db1_path,
            &img,
            &MediaCaptionRecord {
                media_id: row1.id,
                model_id: "toriigate-0.5".to_string(),
                kind: CaptionKind::Caption,
                text: "moonlit rooftop".to_string(),
                lang: None,
                updated_at: "2026-12-28T10:00:00Z".to_string(),
            },
        )
        .unwrap();
        assert_eq!(caps.len(), 1);
        assert!(seiri_sidecar_path_for(&img).is_file());

        let caps2 = save_item_caption_or_transcript(
            &db1_path,
            &img,
            &MediaCaptionRecord {
                media_id: row1.id,
                model_id: "qwen3-vl-8b-abliterated".to_string(),
                kind: CaptionKind::Caption,
                text: "second model view".to_string(),
                lang: None,
                updated_at: "2026-12-28T10:01:00Z".to_string(),
            },
        )
        .unwrap();
        assert_eq!(caps2.len(), 2);

        // Rebuild a completely fresh DB and ensure both captions return from `.seiri.json`.
        let db2_path = dir.join("lib2.db");
        rescan_roots(&db2_path, std::slice::from_ref(&root_str)).unwrap();
        let db2 = LibraryDb::open(&db2_path).unwrap();
        let row2 = db2.media_by_path("scene.png").unwrap().unwrap();
        drop(db2);
        let insp = load_item_inspector(&db2_path, row2.id, Some(&img)).unwrap();
        assert_eq!(insp.captions.len(), 2);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn manual_tag_edit_syncs_txt_sidecar_when_requested() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("seiri-manual-sidecar-sync-{nanos}"));
        let root = dir.join("photos");
        std::fs::create_dir_all(&root).unwrap();
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let img = root.join("sample.png");
        std::fs::write(&img, PNG_1X1).unwrap();
        let db_path = dir.join("lib.db");
        let root_str = root.to_string_lossy().into_owned();
        rescan_roots(&db_path, std::slice::from_ref(&root_str)).unwrap();

        let db = LibraryDb::open(&db_path).unwrap();
        let row = db.media_by_path("sample.png").unwrap().unwrap();
        drop(db);

        add_manual_tags(&db_path, &[row.id], "1girl", TagCategory::General).unwrap();
        sync_sidecars_for_media_ids(&db_path, &[row.id]).unwrap();
        let json_path = seiri_sidecar_path_for(&img);
        assert!(json_path.is_file());
        let body = std::fs::read_to_string(&json_path).unwrap();
        assert!(body.contains("1girl"), "expected 1girl in sidecar: {body}");
        assert!(!body.contains("\"version\""));

        let _ = std::fs::remove_dir_all(dir);
    }

    fn empty_snapshot() -> LibrarySnapshot {
        LibrarySnapshot::empty()
    }

    fn sample_album(id: i64) -> SmartAlbumSummary {
        SmartAlbumSummary {
            album: seiri_db::SmartAlbumRecord {
                id,
                name: "Favorites".to_string(),
                query: SmartAlbumQuery::default(),
                created_at: "2026-01-01T00:00:00Z".to_string(),
            },
            item_count: 3,
            preview: None,
        }
    }

    #[test]
    fn shared_arc_sees_smart_album_refresh_without_copying_groups() {
        let mut snapshot = empty_snapshot();
        snapshot.groups.push(Group {
            key: "all".to_string(),
            items: Vec::new(),
        });
        let rows = snapshot.groups.as_ptr();
        let current = Arc::new(snapshot);
        let other_tab = Arc::clone(&current);
        let separate_query = Arc::new(empty_snapshot());
        let album = sample_album(7);

        share_smart_albums(
            [&current, &other_tab, &separate_query],
            std::slice::from_ref(&album),
        );

        assert!(Arc::ptr_eq(&current, &other_tab));
        assert_eq!(current.groups.as_ptr(), rows);
        assert_eq!(other_tab.smart_albums()[0].album.id, 7);
        assert_eq!(separate_query.smart_albums()[0].album.id, 7);
        assert!(separate_query.groups.is_empty());

        let mut reloaded = empty_snapshot();
        reloaded.groups.push(Group {
            key: "all".to_string(),
            items: Vec::new(),
        });
        reloaded.set_smart_albums(vec![album]);
        match reuse_snapshot(Some(Arc::clone(&current)), reloaded) {
            SnapshotReuse::Unchanged(kept) => assert!(Arc::ptr_eq(&current, &kept)),
            SnapshotReuse::Fresh(_) => {
                panic!("album refresh already applied should not rebuild the gallery")
            }
        }
    }

    #[test]
    fn unchanged_reload_keeps_the_previous_snapshot_allocation() {
        let previous = Arc::new(empty_snapshot());
        let same = empty_snapshot();
        match reuse_snapshot(Some(Arc::clone(&previous)), same) {
            SnapshotReuse::Unchanged(kept) => assert!(Arc::ptr_eq(&previous, &kept)),
            SnapshotReuse::Fresh(_) => {
                panic!("equal snapshot should reuse the previous allocation")
            }
        }

        let mut changed = empty_snapshot();
        changed.total_matching = 1;
        match reuse_snapshot(Some(previous), changed) {
            SnapshotReuse::Fresh(fresh) => assert_eq!(fresh.total_matching, 1),
            SnapshotReuse::Unchanged(_) => {
                panic!("different snapshot should publish a new allocation")
            }
        }

        match reuse_snapshot(None, empty_snapshot()) {
            SnapshotReuse::Fresh(fresh) => assert_eq!(fresh.total_matching, 0),
            SnapshotReuse::Unchanged(_) => panic!("first load has nothing to reuse"),
        }
    }

    #[test]
    fn inspector_dedups_overlapping_sources_and_edit_save_removes_all_sources() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("seiri-dedup-save-{nanos}"));
        let root = dir.join("photos");
        std::fs::create_dir_all(&root).unwrap();
        let img_path = root.join("sample.png");
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        std::fs::write(&img_path, PNG_1X1).unwrap();

        let db_path = dir.join("library.db");
        let root_str = root.display().to_string();
        rescan_roots(&db_path, &[root_str]).unwrap();

        let db = LibraryDb::open(&db_path).unwrap();
        let item = db.media_by_path("sample.png").unwrap().unwrap();
        db.replace_tags(
            item.id,
            TagSource::Model,
            Some("wd-v3"),
            &[
                seiri_db::ScoredTag {
                    name: "1girl".to_string(),
                    category: TagCategory::General,
                    confidence: Some(0.95),
                    model_id: Some("wd-v3".to_string()),
                },
                seiri_db::ScoredTag {
                    name: "solo".to_string(),
                    category: TagCategory::General,
                    confidence: Some(0.88),
                    model_id: Some("wd-v3".to_string()),
                },
            ],
        )
        .unwrap();
        db.replace_tags(
            item.id,
            TagSource::Sidecar,
            None,
            &[
                seiri_db::ScoredTag {
                    name: "1girl".to_string(),
                    category: TagCategory::General,
                    confidence: Some(1.0),
                    model_id: None,
                },
                seiri_db::ScoredTag {
                    name: "solo".to_string(),
                    category: TagCategory::General,
                    confidence: Some(1.0),
                    model_id: None,
                },
            ],
        )
        .unwrap();
        db.add_manual_tag(item.id, "solo", TagCategory::General)
            .unwrap();
        drop(db);

        let insp = load_item_inspector(&db_path, item.id, Some(&img_path)).unwrap();
        assert_eq!(insp.tags.len(), 2);
        assert_eq!(insp.tags[0].name, "1girl");
        assert_eq!(insp.tags[0].source, TagSource::Model);
        assert_eq!(insp.tags[1].name, "solo");
        assert_eq!(insp.tags[1].source, TagSource::Manual);
        assert_eq!(
            insp.tag_sources,
            vec![TagSource::Manual, TagSource::Sidecar, TagSource::Model]
        );

        apply_inspector_tag_edits(
            &db_path,
            &[item.id],
            &[("ako".to_string(), TagCategory::Artist)],
            &["1girl".to_string()],
            Some(Some("sensitive")),
            true,
        )
        .unwrap();

        let insp_after = load_item_inspector(&db_path, item.id, Some(&img_path)).unwrap();
        let names: Vec<&str> = insp_after.tags.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["ako", "solo"]);

        let sidecar = std::fs::read_to_string(seiri_sidecar_path_for(&img_path)).unwrap();
        assert!(!sidecar.contains("\"version\""));
        assert!(sidecar.contains("\"rating\": \"sensitive\""));
        assert!(sidecar.contains("\"ako\""));
        assert!(!sidecar.contains("1girl"));

        clear_media_tags_and_seiri(&db_path, &[(item.id, img_path.clone())]).unwrap();
        assert!(!seiri_sidecar_path_for(&img_path).exists());
        let insp_cleared = load_item_inspector(&db_path, item.id, Some(&img_path)).unwrap();
        assert!(insp_cleared.tags.is_empty());
    }
}
