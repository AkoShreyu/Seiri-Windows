//! Cleanup finders for `Organize -> Cleanup`: screenshot heuristics, corrupt media check,
//! orphaned `.txt` sidecar discovery, and empty directory detection.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::classify::{classify_ext, extension_of, skip_directory};
use crate::probe::probe_file;
use crate::thumb::decode_thumbnail;
use crate::timefmt::format_system_time;

/// Orphaned `.txt` file inside a library root that has no matching media file sharing its stem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrphanSidecar {
    pub path: PathBuf,
    pub file_name: String,
    pub byte_size: u64,
    pub mtime_utc: String,
}

/// Subdirectory inside a library root whose subtree contains zero files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmptyFolder {
    pub path: PathBuf,
    pub folder_name: String,
    pub empty_subdir_count: usize,
}

/// Filesystem cleanup scan results across library roots.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FsCleanupScan {
    pub orphaned_sidecars: Vec<OrphanSidecar>,
    pub empty_folders: Vec<EmptyFolder>,
    pub errors: Vec<String>,
}

const SCREENSHOT_RESOLUTIONS: &[(u32, u32)] = &[
    (1280, 720),
    (1280, 800),
    (1366, 768),
    (1440, 900),
    (1536, 864),
    (1600, 900),
    (1680, 1050),
    (1920, 1080),
    (1920, 1200),
    (2560, 1080),
    (2560, 1440),
    (2560, 1600),
    (2880, 1800),
    (3024, 1964),
    (3440, 1440),
    (3840, 1080),
    (3840, 2160),
    (5120, 1440),
];

/// Heuristic identifying likely screenshots for user review.
#[must_use]
pub fn is_screenshot_candidate(
    file_name: &str,
    ext: &str,
    width: Option<u32>,
    height: Option<u32>,
) -> bool {
    let lower = file_name.to_ascii_lowercase();
    if lower.contains("screenshot")
        || lower.contains("screen shot")
        || lower.contains("screen_shot")
        || lower.contains("snip")
        || lower.starts_with("capture")
        || lower.starts_with("screen-")
        || lower.starts_with("screen_")
        || lower.starts_with("shot_")
    {
        return true;
    }

    if ext
        .trim()
        .trim_start_matches('.')
        .eq_ignore_ascii_case("png")
        && let (Some(w), Some(h)) = (width, height)
    {
        return SCREENSHOT_RESOLUTIONS
            .iter()
            .any(|&(sw, sh)| (w == sw && h == sh) || (w == sh && h == sw));
    }
    false
}

/// Returns `true` if `path` exists on disk as a regular file and either has 0 bytes
/// or (when `is_image`) cannot be probed or decoded at thumbnail scale.
#[must_use]
pub fn is_file_corrupt_or_unreadable(path: &Path, is_image: bool) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        // Missing/unmounted drive is handled by library missing-reconcile, not corrupt cleanup.
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    if meta.len() == 0 {
        return true;
    }
    if !is_image {
        return false;
    }
    if let Ok(probe) = probe_file(path, seiri_core::MediaKind::Image)
        && probe.width.unwrap_or(0) > 0
        && probe.height.unwrap_or(0) > 0
    {
        return false;
    }
    decode_thumbnail(path, 64).is_err()
}

/// Return `true` if `dir` contains zero files anywhere in its non-symlink subtree.
#[must_use]
pub fn is_dir_subtree_empty(dir: &Path) -> bool {
    matches!(inspect_subtree(dir), Ok((false, _)))
}

/// Walk `roots` to find orphaned `.txt` sidecars and empty non-root subdirectories.
#[must_use]
pub fn scan_filesystem_cleanup(roots: &[PathBuf]) -> FsCleanupScan {
    let mut scan = FsCleanupScan::default();
    let mut seen_txts = HashSet::new();
    let mut seen_dirs = HashSet::new();

    for raw_root in roots {
        let root = seiri_core::strip_verbatim_path(raw_root);
        if !root.is_dir() {
            continue;
        }
        walk_cleanup_dir(&root, true, &mut seen_txts, &mut seen_dirs, &mut scan);
    }

    scan.orphaned_sidecars.sort_by(|a, b| {
        b.byte_size
            .cmp(&a.byte_size)
            .then_with(|| a.path.cmp(&b.path))
    });
    scan.empty_folders.sort_by(|a, b| a.path.cmp(&b.path));
    scan
}

/// Returns `(has_any_file_in_subtree, empty_descendant_dir_count)`.
fn walk_cleanup_dir(
    dir: &Path,
    is_root: bool,
    seen_txts: &mut HashSet<PathBuf>,
    seen_dirs: &mut HashSet<PathBuf>,
    out: &mut FsCleanupScan,
) -> (bool, usize) {
    let entries = match fs::read_dir(dir) {
        Ok(it) => it,
        Err(err) => {
            out.errors.push(format!("{}: {err}", dir.display()));
            return (true, 0);
        }
    };

    let mut media_stems: HashSet<String> = HashSet::new();
    let mut txt_candidates: Vec<(PathBuf, String, u64, String)> = Vec::new();
    let mut subdirs: Vec<PathBuf> = Vec::new();
    let mut has_any_file = false;

    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(err) => {
                out.errors.push(format!("{}: {err}", dir.display()));
                continue;
            }
        };
        let ft = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        if ft.is_symlink() {
            // Never traverse or delete symlinks/junctions during cleanup.
            has_any_file = true;
            continue;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if ft.is_dir() {
            if skip_directory(&name) {
                has_any_file = true;
            } else {
                subdirs.push(path);
            }
            continue;
        }

        has_any_file = true;
        let ext = extension_of(&name);
        if classify_ext(&ext).is_some() {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                media_stems.insert(stem.to_ascii_lowercase());
            }
        } else if ext == "txt"
            && let Ok(meta) = entry.metadata()
        {
            let mtime = format_system_time(meta.modified().unwrap_or(SystemTime::UNIX_EPOCH));
            txt_candidates.push((path, name, meta.len(), mtime));
        }
    }

    for (txt_path, file_name, byte_size, mtime_utc) in txt_candidates {
        let stem = txt_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !media_stems.contains(&stem) && seen_txts.insert(txt_path.clone()) {
            out.orphaned_sidecars.push(OrphanSidecar {
                path: txt_path,
                file_name,
                byte_size,
                mtime_utc,
            });
        }
    }

    let mut pending_empty_children: Vec<(PathBuf, usize)> = Vec::new();
    let mut subtree_has_file = has_any_file;
    let mut total_descendant_subdirs = 0usize;

    for sub in subdirs {
        let (sub_has_file, sub_empty_desc) =
            walk_cleanup_dir(&sub, false, seen_txts, seen_dirs, out);
        if sub_has_file {
            subtree_has_file = true;
        } else {
            total_descendant_subdirs += 1 + sub_empty_desc;
            pending_empty_children.push((sub, sub_empty_desc));
        }
    }

    if !is_root && !subtree_has_file {
        // Parent is empty too — let caller emit this higher folder once instead of every leaf.
        return (false, total_descendant_subdirs);
    }

    // Either root or parent has at least one file: emit each direct empty child subtree.
    for (sub, sub_empty_desc) in pending_empty_children {
        if seen_dirs.insert(sub.clone()) {
            let folder_name = sub
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| seiri_core::display_path(&sub));
            out.empty_folders.push(EmptyFolder {
                path: sub,
                folder_name,
                empty_subdir_count: sub_empty_desc,
            });
        }
    }

    (subtree_has_file, 0)
}

fn inspect_subtree(dir: &Path) -> Result<(bool, usize), std::io::Error> {
    let mut sub_count = 0usize;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            return Ok((true, sub_count));
        }
        if ft.is_dir() {
            let name = entry.file_name();
            if skip_directory(&name.to_string_lossy()) {
                return Ok((true, sub_count));
            }
            sub_count += 1;
            let (has_file, child_subs) = inspect_subtree(&entry.path())?;
            sub_count += child_subs;
            if has_file {
                return Ok((true, sub_count));
            }
        } else {
            return Ok((true, sub_count));
        }
    }
    Ok((false, sub_count))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{TrashLayout, recycle_empty_directories, recycle_media_with_sidecars};

    #[test]
    fn screenshot_heuristic_detects_names_and_monitor_pngs() {
        assert!(is_screenshot_candidate(
            "Screenshot 2026-12-27 101500.png",
            "png",
            Some(800),
            Some(600)
        ));
        assert!(is_screenshot_candidate(
            "desktop.png",
            "png",
            Some(2560),
            Some(1440)
        ));
        assert!(!is_screenshot_candidate(
            "wallpaper.jpg",
            "jpg",
            Some(1920),
            Some(1080)
        ));
        assert!(!is_screenshot_candidate(
            "character_art.png",
            "png",
            Some(1200),
            Some(1600)
        ));
    }

    #[test]
    fn finds_orphaned_sidecars_corrupt_files_and_empty_folders_safely() {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("seiri-cleanup-{stamp}"));
        let sub_keep = root.join("keep");
        let sub_empty = root.join("empty_outer");
        let sub_empty_nested = sub_empty.join("inner_empty");
        fs::create_dir_all(&sub_keep).unwrap();
        fs::create_dir_all(&sub_empty_nested).unwrap();

        let matched_img = sub_keep.join("hero.png");
        let matched_txt = sub_keep.join("hero.txt");
        let orphan_txt = sub_keep.join("deleted_img.txt");
        let zero_img = sub_keep.join("broken.jpg");

        fs::write(&matched_img, b"fake-png-bytes").unwrap();
        fs::write(&matched_txt, b"1girl").unwrap();
        fs::write(&orphan_txt, b"orphan tags").unwrap();
        fs::write(&zero_img, b"").unwrap();

        assert!(is_file_corrupt_or_unreadable(&zero_img, true));
        assert!(!is_file_corrupt_or_unreadable(
            &root.join("missing.jpg"),
            true
        ));

        let report = scan_filesystem_cleanup(std::slice::from_ref(&root));
        assert_eq!(report.orphaned_sidecars.len(), 1);
        assert_eq!(report.orphaned_sidecars[0].path, orphan_txt);

        assert_eq!(report.empty_folders.len(), 1);
        assert_eq!(report.empty_folders[0].path, sub_empty);
        assert_eq!(report.empty_folders[0].empty_subdir_count, 1);

        let trash = TrashLayout::new(root.join("trash"));
        // Recycle orphan sidecar & empty folder (never permanent delete)
        let r_txt = recycle_media_with_sidecars(std::slice::from_ref(&orphan_txt), &trash).unwrap();
        assert_eq!(r_txt.recycled, 1);
        assert!(!orphan_txt.exists());

        let r_dir = recycle_empty_directories(std::slice::from_ref(&sub_empty), &trash).unwrap();
        assert_eq!(r_dir.recycled, 1);
        assert!(!sub_empty.exists());
        assert!(matched_img.exists());
        assert!(matched_txt.exists());

        let _ = fs::remove_dir_all(root);
    }
}
