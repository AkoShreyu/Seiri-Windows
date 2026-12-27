//! Safe server-controlled spool path management matching Legacy `SpoolManager.cs`.

use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use uuid::Uuid;

use crate::error::BridgeError;
use crate::store::is_valid_item_key;

pub const DEFAULT_MIN_FREE_RESERVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone)]
pub struct SpoolManager {
    spool_root: PathBuf,
}

impl SpoolManager {
    pub fn new(spool_root: impl AsRef<Path>) -> Result<Self, BridgeError> {
        let root = spool_root.as_ref();
        if root.as_os_str().is_empty() {
            return Err(BridgeError::InvalidArgument(
                "Spool root cannot be empty.".to_string(),
            ));
        }
        fs::create_dir_all(root)?;
        let canonical = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        Ok(Self {
            spool_root: canonical,
        })
    }

    #[must_use]
    pub fn spool_root(&self) -> &Path {
        &self.spool_root
    }

    #[must_use]
    pub fn is_valid_job_id(job_id: &str) -> bool {
        !job_id.trim().is_empty() && Uuid::parse_str(job_id.trim()).is_ok()
    }

    #[must_use]
    pub fn is_valid_item_key(item_key: &str) -> bool {
        is_valid_item_key(item_key)
    }

    pub fn get_job_directory(&self, job_id: &str) -> Result<PathBuf, BridgeError> {
        let parsed = Uuid::parse_str(job_id.trim())
            .map_err(|_| BridgeError::InvalidArgument(format!("Invalid jobId '{job_id}'")))?;
        let candidate = self.spool_root.join(parsed.hyphenated().to_string());
        self.ensure_contained(&candidate)
    }

    pub fn get_proxy_path(
        &self,
        job_id: &str,
        item_key: &str,
        ext: &str,
    ) -> Result<PathBuf, BridgeError> {
        if !Self::is_valid_item_key(item_key) {
            return Err(BridgeError::InvalidArgument(format!(
                "Invalid itemKey '{item_key}'"
            )));
        }
        let safe_ext = normalize_image_ext(ext);
        let dir = self.get_job_directory(job_id)?;
        let candidate = dir.join(format!("{item_key}{safe_ext}"));
        self.ensure_contained(&candidate)
    }

    pub fn get_original_part_path(
        &self,
        job_id: &str,
        item_key: &str,
    ) -> Result<PathBuf, BridgeError> {
        if !Self::is_valid_item_key(item_key) {
            return Err(BridgeError::InvalidArgument(format!(
                "Invalid itemKey '{item_key}'"
            )));
        }
        let dir = self.get_job_directory(job_id)?;
        self.ensure_contained(&dir.join(format!("{item_key}.orig.part")))
    }

    pub fn get_part_path(&self, final_path: &Path) -> Result<PathBuf, BridgeError> {
        let mut s = final_path.as_os_str().to_os_string();
        s.push(".part");
        self.ensure_contained(&PathBuf::from(s))
    }

    pub fn delete_spool_file(&self, path: &Path) {
        if self.ensure_contained(path).is_err() {
            return;
        }
        let _ = fs::remove_file(path);
        let mut part_os = path.as_os_str().to_os_string();
        part_os.push(".part");
        let _ = fs::remove_file(PathBuf::from(part_os));
        if let Some(parent) = path.parent()
            && parent != self.spool_root
            && fs::read_dir(parent)
                .ok()
                .is_some_and(|mut it| it.next().is_none())
        {
            let _ = fs::remove_dir(parent);
        }
    }

    pub fn delete_job_folder(&self, job_id: &str) {
        if let Ok(dir) = self.get_job_directory(job_id)
            && dir.exists()
        {
            let _ = fs::remove_dir_all(dir);
        }
    }

    pub fn sweep_orphans(&self, active_job_ids: &HashSet<String>, stale_part_age: Duration) {
        let Ok(entries) = fs::read_dir(&self.spool_root) else {
            return;
        };
        let cutoff = SystemTime::now()
            .checked_sub(stale_part_age)
            .unwrap_or(SystemTime::UNIX_EPOCH);
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if !active_job_ids
                .iter()
                .any(|id| id.eq_ignore_ascii_case(&name))
            {
                let _ = fs::remove_dir_all(path);
                continue;
            }
            if let Ok(files) = fs::read_dir(&path) {
                for f in files.flatten() {
                    let fp = f.path();
                    if fp.extension().is_some_and(|e| e == "part")
                        && f.metadata()
                            .and_then(|m| m.modified())
                            .is_ok_and(|mtime| mtime < cutoff)
                    {
                        let _ = fs::remove_file(fp);
                    }
                }
            }
        }
    }

    #[must_use]
    pub fn total_spool_bytes(&self) -> u64 {
        dir_bytes_recursive(&self.spool_root)
    }

    #[must_use]
    pub fn has_enough_disk_space(&self, incoming_bytes: u64) -> bool {
        available_free_bytes(&self.spool_root)
            >= incoming_bytes.saturating_add(DEFAULT_MIN_FREE_RESERVE_BYTES)
    }

    fn ensure_contained(&self, candidate: &Path) -> Result<PathBuf, BridgeError> {
        let normalized = normalize_lexical(candidate);
        if !normalized.starts_with(&self.spool_root) {
            return Err(BridgeError::InvalidArgument(format!(
                "Path '{}' escapes spool root",
                candidate.display()
            )));
        }
        Ok(normalized)
    }
}

fn dir_bytes_recursive(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            total = total.saturating_add(dir_bytes_recursive(&p));
        } else if let Ok(m) = entry.metadata() {
            total = total.saturating_add(m.len());
        }
    }
    total
}

fn normalize_image_ext(raw: &str) -> &'static str {
    let clean = raw.trim().trim_start_matches('.').to_ascii_lowercase();
    match clean.as_str() {
        "jpg" | "jpeg" => ".jpg",
        "webp" => ".webp",
        _ => ".png",
    }
}

pub(crate) fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Query free bytes available to the current user on the volume containing `path`.
#[must_use]
pub fn available_free_bytes(path: &Path) -> u64 {
    #[cfg(windows)]
    {
        win_disk::available_free_bytes(path).unwrap_or(u64::MAX)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        u64::MAX
    }
}

#[cfg(windows)]
mod win_disk {
    #![expect(
        unsafe_code,
        reason = "Win32 GetDiskFreeSpaceExW queries available user bytes on backup/spool drives"
    )]

    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::core::PCWSTR;

    pub(super) fn available_free_bytes(path: &Path) -> Option<u64> {
        let probe = existing_ancestor(path);
        let wide: Vec<u16> = probe
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut free_avail = 0u64;
        // SAFETY: `wide` is NUL-terminated and stays alive across the synchronous API call.
        unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free_avail), None, None) }
            .ok()?;
        Some(free_avail)
    }

    fn existing_ancestor(path: &Path) -> std::path::PathBuf {
        let mut cur = path;
        while !cur.exists() {
            let Some(p) = cur.parent() else {
                break;
            };
            cur = p;
        }
        if cur.as_os_str().is_empty() {
            std::path::PathBuf::from(".")
        } else {
            cur.to_path_buf()
        }
    }
}
