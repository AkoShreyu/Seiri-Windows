//! Off-thread library operations, SQLite querying, `scan_roots`, `LibraryWatcher`,
//! and M2 safe file operations (`delete_paths`, `reveal_path`, `open_path`, `copy_paths`,
//! and sidecar `.txt` helpers).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use seiri_core::{Group, MediaItem, Settings, TagCategory, TagSource};
use seiri_db::{FolderRecord, LibraryCounts, LibraryDb, TagExplorerRow, TagLink, TagSuggestion};
use seiri_media::{
    ConfirmedPermanent, DEFAULT_DEBOUNCE, DeleteMode, DeleteReport, LibraryChange, LibraryWatcher,
    ScanReport, ScanRoot, SidecarTag, TrashLayout, delete_paths, open_path, read_exif_summary,
    read_sidecar, resolve_media_path, reveal_path, scan_roots, sidecar_path_for, write_sidecar,
};

use crate::state::{NavSection, TabState, build_query_expr, sort_and_group_items};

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
        let expr = build_query_expr(&tab.section, &tab.filters, &tab.search_text);
        let mut raw = db.search(&expr, 50_000, 0).map_err(|err| err.to_string())?;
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
        sort_and_group_items(
            items,
            tab.sort_key,
            tab.sort_dir,
            tab.group_by,
            &folder_names,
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

/// Copy one or more media paths (`CF_HDROP` + text list on Windows).
pub fn copy_media_paths(paths: &[PathBuf]) -> Result<(), String> {
    #[cfg(windows)]
    {
        seiri_media::copy_paths(&seiri_media::WindowsClipboard, paths)
            .map_err(|err| err.to_string())
    }
    #[cfg(not(windows))]
    {
        let store = seiri_media::MemoryClipboard::new();
        seiri_media::copy_paths(&store, paths).map_err(|err| err.to_string())
    }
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
    let sidecar = sidecar_path_for(media_path);
    let tags: Vec<SidecarTag> = links
        .into_iter()
        .map(|link| SidecarTag {
            name: link.name,
            category: link.category,
        })
        .collect();
    write_sidecar(&sidecar, &tags).map_err(|err| err.to_string())?;
    Ok(sidecar)
}

/// Toggle favorite flag in SQLite.
pub fn set_media_favorite(db_path: &Path, media_id: i64, favorite: bool) -> Result<(), String> {
    let db = LibraryDb::open(db_path).map_err(|err| err.to_string())?;
    db.set_favorite(media_id, favorite)
        .map_err(|err| err.to_string())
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
}
