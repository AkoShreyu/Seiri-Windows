//! Off-thread library operations, SQLite querying, `scan_roots`, `LibraryWatcher`,
//! and M2 safe file operations (`delete_paths`, `reveal_path`, `open_path`, `copy_paths`,
//! and sidecar `.txt` helpers).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use seiri_core::{
    ExecutionProvider, Group, MediaItem, QueryExpr, Settings, TagCategory, TagSource,
};
use seiri_db::{
    DuplicateItem, ExactDuplicateGroup, FolderCoverage, FolderRecord, LibraryCounts, LibraryDb,
    NearDuplicateGroup, TagExplorerRow, TagFailureRecord, TagHit, TagLink, TagSuggestion,
    TaggingDashboardItem, TaggingListFilter,
};
use seiri_media::{
    ConfirmedPermanent, DEFAULT_DEBOUNCE, DeleteMode, DeleteReport, LibraryChange, LibraryWatcher,
    ScanReport, ScanRoot, SidecarTag, TrashLayout, compute_dhash_for_media, delete_paths,
    open_path, read_exif_summary, read_sidecar, recycle_media_with_sidecars, resolve_media_path,
    reveal_path, scan_roots, sidecar_path_for, write_sidecar,
};
use seiri_tagger::catalog::PreprocessKind;
use seiri_tagger::labels::TagThresholdConfig;
use seiri_tagger::models_directory;
use seiri_tagger::protocol::{HelloModelSpec, WorkerRequest};
use seiri_tagger::queue::{TagPriority, TagWorkItem};
use seiri_tagger::supervisor::{WorkerSupervisor, resolve_worker_exe_path};

use crate::state::{
    NavSection, TabState, build_query_expr_with_chips, sort_and_group_items_with_seed,
};

/// Snapshot of library data returned from a background query.
#[derive(Debug, Clone)]
pub struct LibrarySnapshot {
    pub groups: Vec<Group<MediaItem>>,
    pub total_matching: usize,
    pub folders: Vec<FolderRecord>,
    pub counts: LibraryCounts,
    pub folder_roots: HashMap<i64, PathBuf>,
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
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let scan_list: Vec<ScanRoot> = roots
        .iter()
        .filter(|path| Path::new(path).is_dir())
        .map(ScanRoot::new)
        .collect();
    scan_roots(&db, &scan_list).map_err(|err| err.to_string())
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
    Ok(LibrarySnapshot {
        groups,
        total_matching,
        folders,
        counts,
        folder_roots,
    })
}

fn normalize_root_key(path: &str) -> String {
    let p = Path::new(path);
    let canonical = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    canonical.display().to_string().to_ascii_lowercase()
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
    pub tags: Vec<TagLink>,
    pub exif: Vec<(String, String)>,
    pub sidecar: Option<(PathBuf, Vec<SidecarTag>)>,
}

/// Load tags, EXIF metadata, and sidecar `.txt` tags off the UI thread.
pub fn load_item_inspector(
    db_path: &Path,
    media_id: i64,
    abs_path: Option<&Path>,
) -> Result<InspectorData, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let tags = db.tags_for(media_id).map_err(|err| err.to_string())?;
    let exif = abs_path.map(read_exif_summary).unwrap_or_default();
    let sidecar = abs_path.and_then(|p| read_media_sidecar(p).ok());
    Ok(InspectorData {
        tags,
        exif,
        sidecar,
    })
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

/// Read sidecar `.txt` tags for a media file (returns empty if no `.txt` sidecar exists).
pub fn read_media_sidecar(media_path: &Path) -> Result<(PathBuf, Vec<SidecarTag>), String> {
    let sidecar = sidecar_path_for(media_path);
    if !sidecar.is_file() {
        return Ok((sidecar, Vec::new()));
    }
    let tags = read_sidecar(&sidecar).map_err(|err| err.to_string())?;
    Ok((sidecar, tags))
}

/// Write a media item's tags from SQLite into its `.txt` sidecar file.
pub fn export_media_sidecar(
    db_path: &Path,
    media_id: i64,
    media_path: &Path,
) -> Result<PathBuf, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let links = db.tags_for(media_id).map_err(|err| err.to_string())?;
    let media_rating = db
        .media_by_id(media_id)
        .map_err(|err| err.to_string())?
        .and_then(|m| m.rating);
    let sidecar = sidecar_path_for(media_path);
    let mut tags: Vec<SidecarTag> = links
        .into_iter()
        .map(|link| SidecarTag {
            name: link.name,
            category: link.category,
        })
        .collect();
    if let Some(rating) = media_rating
        && !tags.iter().any(|t| t.category == TagCategory::Rating)
    {
        tags.push(SidecarTag {
            name: rating,
            category: TagCategory::Rating,
        });
    }
    write_sidecar(&sidecar, &tags).map_err(|err| err.to_string())?;
    Ok(sidecar)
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
    let roots = folder_root_map(&db)?;
    let items = db
        .search(&QueryExpr::Untagged, 50_000, 0)
        .map_err(|err| err.to_string())?;
    Ok(items
        .into_iter()
        .filter_map(|item| {
            let abs = abs_path_for(&item, &roots)?;
            Some(TagWorkItem {
                media_id: item.id,
                path: abs,
                display_name: item.file_name,
                priority: TagPriority::Normal,
            })
        })
        .collect())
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
            out.push(TagWorkItem {
                media_id: item.id,
                path: abs,
                display_name: item.file_name,
                priority,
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
    pub folder_coverage: Vec<FolderCoverage>,
    pub failures: Vec<TagFailureRecord>,
    pub failure_count: usize,
    pub older_model_count: usize,
    pub top_general_tags: Vec<TagHit>,
    pub top_character_tags: Vec<TagHit>,
    pub list_items: Vec<TaggingDashboardItem>,
}

/// Load all Tagging Dashboard cards and the unified item list off the UI thread.
pub fn load_tagging_dashboard(
    db_path: &Path,
    enabled_model_ids: &[String],
    list_filter: TaggingListFilter,
) -> Result<TaggingDashboardSnapshot, String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    let counts = db.library_counts().map_err(|err| err.to_string())?;
    let folder_coverage = db.folder_coverage().map_err(|err| err.to_string())?;
    let failure_count = db.count_tag_failures().map_err(|err| err.to_string())?;
    let failures = db.list_tag_failures(50).map_err(|err| err.to_string())?;
    let older_model_count = db
        .count_older_model_media(enabled_model_ids)
        .map_err(|err| err.to_string())?;
    let top_general_tags = db
        .top_tags_by_category(TagCategory::General, 15)
        .map_err(|err| err.to_string())?;
    let top_character_tags = db
        .top_tags_by_category(TagCategory::Character, 15)
        .map_err(|err| err.to_string())?;
    let list_items = db
        .list_tagging_items(list_filter, enabled_model_ids, 200)
        .map_err(|err| err.to_string())?;

    Ok(TaggingDashboardSnapshot {
        total_items: counts.total,
        tagged_items: counts.total.saturating_sub(counts.untagged),
        untagged_items: counts.untagged,
        folder_coverage,
        failures,
        failure_count,
        older_model_count,
        top_general_tags,
        top_character_tags,
        list_items,
    })
}

/// Snapshot of Organize tab state (exact + near duplicates & perceptual hash coverage).
#[derive(Debug, Clone, Default)]
pub struct OrganizeSnapshot {
    pub exact_groups: Vec<ExactDuplicateGroup>,
    pub near_groups: Vec<NearDuplicateGroup>,
    pub phash_hashed: usize,
    pub phash_total: usize,
    pub folder_roots: HashMap<i64, PathBuf>,
    pub folder_names: HashMap<i64, String>,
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

/// Load exact duplicate groups, near-duplicate clusters, and perceptual hash coverage off the UI thread.
pub fn load_organize_snapshot(
    db_path: &Path,
    near_threshold: u32,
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

    Ok(OrganizeSnapshot {
        exact_groups,
        near_groups,
        phash_hashed,
        phash_total,
        folder_roots,
        folder_names,
    })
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
            Some(TagWorkItem {
                media_id: item.id,
                path: abs,
                display_name: item.file_name,
                priority: TagPriority::Normal,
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
            provider: ExecutionProvider::Cpu,
            max_tags: 1,
            video_keyframes: 1,
            models: vec![HelloModelSpec {
                id: clip_model_id.to_string(),
                preprocess: PreprocessKind::Clip224,
                thresholds: TagThresholdConfig::default(),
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
        std::fs::write(
            root.join("miku.txt"),
            "rating: sensitive\ncharacter: hatsune_miku\nmeta: highres\n1girl, twin_tails\n",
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
        assert!(
            inspector
                .tags
                .iter()
                .all(|t| t.source == TagSource::Sidecar)
        );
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
        std::fs::write(
            root_a.join("file2.txt"),
            "rating: general\ncharacter: hatsune_miku\n1girl, black_shirt\n",
        )
        .unwrap();
        std::fs::write(
            root_a.join("file10.txt"),
            "rating: explicit\ncharacter: kagamine_rin\n1girl, white_shirt\n",
        )
        .unwrap();
        std::fs::write(root_b.join("clip.txt"), "rating: sensitive\n1boy, solo\n").unwrap();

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
        let exported = export_media_sidecar(&db_path, file2.id, &p1).unwrap();
        let exported_txt = std::fs::read_to_string(&exported).unwrap();
        assert!(exported_txt.contains("rating: questionable"));
        assert!(exported_txt.contains("twintails"));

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
}
