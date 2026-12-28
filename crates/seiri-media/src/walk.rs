//! Recursive media listing. Windows uses `FindFirstFileExW`; other targets use `walkdir`.

use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use seiri_core::MediaKind;

use crate::classify::{classify_ext, extension_of, skip_directory};
use crate::error::MediaError;
use crate::timefmt::format_system_time;

/// One indexed file, with a `/`-separated path relative to the library root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkedFile {
    pub absolute: PathBuf,
    pub relative_unix: String,
    pub file_name: String,
    pub ext: String,
    pub kind: MediaKind,
    pub byte_size: u64,
    pub mtime_utc: String,
}

/// Files under a start directory, plus per-directory errors that did not abort the walk.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Walked {
    pub files: Vec<WalkedFile>,
    pub errors: Vec<String>,
}

/// Name of the directory backend compiled into this build.
#[must_use]
pub fn walk_backend() -> &'static str {
    #[cfg(windows)]
    {
        "find_first_file"
    }
    #[cfg(not(windows))]
    {
        "walkdir"
    }
}

/// Whether a directory should be entered.
#[must_use]
pub fn should_descend(name: &str, is_symlink: bool) -> bool {
    !is_symlink && !skip_directory(name)
}

/// List media under `start`, with paths relative to `library_root`.
///
/// # Errors
///
/// Returns an error when `start` itself cannot be read. Failures inside child
/// directories are collected on [`Walked::errors`].
pub fn walk_under(library_root: &Path, start: &Path) -> Result<Walked, MediaError> {
    walk_under_with_progress(library_root, start, &mut |_| {})
}

/// List media under `start`, reporting cumulative discovered file counts during traversal.
///
/// # Errors
///
/// Returns an error when `start` itself cannot be read. Failures inside child
/// directories are collected on [`Walked::errors`].
pub fn walk_under_with_progress(
    library_root: &Path,
    start: &Path,
    on_discovered: &mut dyn FnMut(usize),
) -> Result<Walked, MediaError> {
    if !start.is_dir() {
        return Err(MediaError::message(format!(
            "{} is not a directory",
            start.display()
        )));
    }
    #[cfg(windows)]
    {
        crate::win::walk_tree_with_progress(library_root, start, on_discovered)
    }
    #[cfg(not(windows))]
    {
        walk_with_walkdir(library_root, start, on_discovered)
    }
}

#[cfg(not(windows))]
fn walk_with_walkdir(
    library_root: &Path,
    start: &Path,
    on_discovered: &mut dyn FnMut(usize),
) -> Result<Walked, MediaError> {
    let mut walked = Walked::default();
    let walker = walkdir::WalkDir::new(start).follow_links(false).into_iter();
    let walker = walker.filter_entry(|entry| {
        if entry.depth() == 0 {
            return true;
        }
        if entry.file_type().is_dir() {
            let name = entry.file_name().to_string_lossy();
            should_descend(&name, entry.file_type().is_symlink())
        } else {
            true
        }
    });
    for entry in walker {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                walked.errors.push(err.to_string());
                continue;
            }
        };
        if entry.file_type().is_dir() || entry.file_type().is_symlink() {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(err) => {
                walked.errors.push(err.to_string());
                continue;
            }
        };
        if let Some(file) = file_record(
            library_root,
            entry.path(),
            meta.len(),
            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        ) {
            walked.files.push(file);
            if walked.files.len().is_multiple_of(64) {
                on_discovered(walked.files.len());
            }
        }
    }
    on_discovered(walked.files.len());
    Ok(walked)
}

pub(crate) fn file_record(
    library_root: &Path,
    absolute: &Path,
    byte_size: u64,
    mtime: SystemTime,
) -> Option<WalkedFile> {
    let file_name = absolute.file_name()?.to_string_lossy().into_owned();
    let ext = extension_of(&file_name);
    let kind = classify_ext(&ext)?;
    let relative_unix = relative_unix(library_root, absolute)?;
    Some(WalkedFile {
        absolute: absolute.to_path_buf(),
        relative_unix,
        file_name,
        ext,
        kind,
        byte_size,
        mtime_utc: format_system_time(mtime),
    })
}

/// `/`-separated relative path. `None` when `path` is outside `root`.
#[must_use]
pub fn relative_unix(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Lexical cleanup so a missing path can still be stripped against a canonical root.
#[must_use]
pub fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_use_slashes_and_reject_parents() {
        let root = Path::new("/library");
        assert_eq!(
            relative_unix(root, Path::new("/library/a/b.jpg")).as_deref(),
            Some("a/b.jpg")
        );
        assert_eq!(relative_unix(root, Path::new("/other/a.jpg")), None);
        assert_eq!(
            normalize_lexical(Path::new("/library/sub/../a.jpg")),
            PathBuf::from("/library/a.jpg")
        );
    }

    #[test]
    fn does_not_follow_symlink_directories_or_dot_directories() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("seiri-walk-{nanos}"));
        std::fs::create_dir_all(root.join("keep")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("keep/a.jpg"), b"jpeg").unwrap();
        std::fs::write(root.join(".git/hidden.jpg"), b"jpeg").unwrap();
        std::fs::write(root.join("note.txt"), b"nope").unwrap();
        let outside = std::env::temp_dir().join(format!("seiri-walk-out-{nanos}"));
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.jpg"), b"jpeg").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();
        #[cfg(windows)]
        {
            let _ = std::os::windows::fs::symlink_dir(&outside, root.join("linked"));
        }
        assert!(!should_descend("linked", true));
        let walked = walk_under(&root, &root).unwrap();
        let rels: Vec<_> = walked
            .files
            .iter()
            .map(|file| file.relative_unix.as_str())
            .collect();
        assert_eq!(rels, vec!["keep/a.jpg"]);
        #[cfg(windows)]
        assert_eq!(walk_backend(), "find_first_file");
        #[cfg(not(windows))]
        assert_eq!(walk_backend(), "walkdir");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }
}
