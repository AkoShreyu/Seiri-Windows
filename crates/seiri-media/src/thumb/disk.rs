//! On-disk thumbnail cache. The default cap is 512 MB. Eviction drops the
//! least-recently-written files until usage is at or below 90% of the cap.
//! Opaque thumbs are JPEG; thumbs with alpha are QOI.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, RgbaImage};

use crate::error::MediaError;
use crate::thumb::RgbaThumb;

/// Default disk budget from the milestone: 512 MB.
pub const DEFAULT_LIMIT_BYTES: u64 = 512 * 1024 * 1024;

const JPEG_QUALITY: u8 = 85;
const TOUCH_AFTER: Duration = Duration::from_secs(3600);

/// Identity of one cached thumbnail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbKey {
    pub path: String,
    pub byte_size: u64,
    pub mtime_utc: String,
    pub edge_px: u32,
}

impl ThumbKey {
    #[must_use]
    pub fn file_stem(&self) -> String {
        let mut hasher = blake3::Hasher::new();
        hasher.update(self.path.as_bytes());
        hasher.update(&self.byte_size.to_le_bytes());
        hasher.update(self.mtime_utc.as_bytes());
        hasher.update(&self.edge_px.to_le_bytes());
        hasher.finalize().to_hex().to_string()
    }
}

/// A file loaded from the cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedThumb {
    pub path: PathBuf,
    pub file_name: String,
    pub width: u32,
    pub height: u32,
}

/// Hit and miss counters plus the bytes currently stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiskStats {
    pub hits: u64,
    pub misses: u64,
    pub bytes: u64,
    pub files: u64,
}

/// Directory of thumbnail files with a byte cap.
pub struct ThumbDisk {
    root: PathBuf,
    limit_bytes: u64,
    hits: AtomicU64,
    misses: AtomicU64,
    written_since_trim: AtomicU64,
    trimmed_once: AtomicBool,
}

impl ThumbDisk {
    pub const DEFAULT_LIMIT_BYTES: u64 = DEFAULT_LIMIT_BYTES;

    #[must_use]
    pub fn with_default_limit(root: impl Into<PathBuf>) -> Self {
        Self::new(root, DEFAULT_LIMIT_BYTES)
    }

    #[must_use]
    pub fn new(root: impl Into<PathBuf>, limit_bytes: u64) -> Self {
        Self {
            root: root.into(),
            limit_bytes: limit_bytes.max(1),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            written_since_trim: AtomicU64::new(0),
            trimmed_once: AtomicBool::new(false),
        }
    }

    #[must_use]
    pub fn limit_bytes(&self) -> u64 {
        self.limit_bytes
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Store `thumb`, replacing any previous file for `key`.
    ///
    /// # Errors
    ///
    /// Returns an I/O or encode error.
    pub fn store(&self, key: &ThumbKey, thumb: &RgbaThumb) -> Result<CachedThumb, MediaError> {
        ensure_dir(&self.root)?;
        let (bytes, ext) = encode(thumb)?;
        let file_name = format!("{}.{}", key.file_stem(), ext);
        let final_path = self.root.join(&file_name);
        let tmp = self.root.join(format!("{file_name}.tmp"));
        write_atomic(&tmp, &final_path, &bytes)?;
        self.misses.fetch_add(1, Ordering::Relaxed);
        let written = self
            .written_since_trim
            .fetch_add(bytes.len() as u64, Ordering::Relaxed)
            + bytes.len() as u64;
        if !self.trimmed_once.swap(true, Ordering::Relaxed) || written > self.limit_bytes / 32 {
            self.trim()?;
            self.written_since_trim.store(0, Ordering::Relaxed);
        }
        Ok(CachedThumb {
            path: final_path,
            file_name,
            width: thumb.width,
            height: thumb.height,
        })
    }

    /// Read a cached thumbnail. A hit refreshes mtime when the file is old.
    ///
    /// # Errors
    ///
    /// Returns an I/O or decode error when a cache file exists but is unreadable.
    pub fn load(&self, key: &ThumbKey) -> Result<Option<CachedThumb>, MediaError> {
        let stem = key.file_stem();
        for ext in ["jpg", "qoi"] {
            let file_name = format!("{stem}.{ext}");
            let path = self.root.join(&file_name);
            if !path.is_file() {
                continue;
            }
            let thumb = match decode_file(&path) {
                Ok(thumb) => thumb,
                Err(_) => {
                    let _ = fs::remove_file(&path);
                    continue;
                }
            };
            if is_legacy_poster(&thumb) {
                let _ = fs::remove_file(&path);
                continue;
            }
            self.hits.fetch_add(1, Ordering::Relaxed);
            touch_if_stale(&path);
            return Ok(Some(CachedThumb {
                path,
                file_name,
                width: thumb.width,
                height: thumb.height,
            }));
        }
        Ok(None)
    }

    #[must_use]
    pub fn stats(&self) -> DiskStats {
        let (bytes, files) = directory_usage(&self.root);
        DiskStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            bytes,
            files,
        }
    }

    /// Delete least-recently-modified files until usage is at or below 90% of the cap.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when a victim cannot be removed.
    pub fn trim(&self) -> Result<(), MediaError> {
        let target = self.limit_bytes / 10 * 9;
        let mut entries = list_entries(&self.root);
        let mut total: u64 = entries.iter().map(|entry| entry.len).sum();
        entries.sort_by_key(|entry| entry.modified);
        for entry in entries {
            if total <= target {
                break;
            }
            fs::remove_file(&entry.path)?;
            total = total.saturating_sub(entry.len);
        }
        Ok(())
    }

    /// Delete every cached thumbnail file in the disk cache directory.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when a file cannot be removed.
    pub fn clear(&self) -> Result<usize, MediaError> {
        let mut removed = 0usize;
        let Ok(read) = fs::read_dir(&self.root) else {
            return Ok(0);
        };
        for entry in read.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(".jpg") || name.ends_with(".qoi") || name.ends_with(".tmp") {
                fs::remove_file(&path)?;
                removed += 1;
            }
        }
        Ok(removed)
    }
}

/// Detect the synthetic slate-blue `[32, 48, 64]` video placeholder poster even after JPEG
/// compression so stale placeholder entries auto-invalidate once a real decoder is available.
#[must_use]
pub fn is_legacy_poster(thumb: &RgbaThumb) -> bool {
    if thumb.pixels.len() < 4 {
        return false;
    }
    thumb.pixels.as_chunks::<4>().0.iter().all(|px| {
        px[0].abs_diff(32) <= 6
            && px[1].abs_diff(48) <= 6
            && px[2].abs_diff(64) <= 6
            && px[3] >= 250
    })
}

struct Listed {
    path: PathBuf,
    len: u64,
    modified: SystemTime,
}

/// `create_dir_all` on Windows can return "Access is denied" (os error 5)
/// when several threads create the same missing directory together.
fn ensure_dir(path: &Path) -> Result<(), MediaError> {
    for attempt in 0..8 {
        match fs::create_dir_all(path) {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied && attempt < 7 => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(err) => return Err(err.into()),
        }
    }
    Err(MediaError::message("cache directory was not created"))
}

fn write_atomic(tmp: &Path, final_path: &Path, bytes: &[u8]) -> Result<(), MediaError> {
    for attempt in 0..8 {
        fs::write(tmp, bytes)?;
        match fs::rename(tmp, final_path) {
            Ok(()) => return Ok(()),
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound
                ) && attempt < 7 =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(err) => return Err(err.into()),
        }
    }
    Err(MediaError::message("cache file was not renamed"))
}

fn encode(thumb: &RgbaThumb) -> Result<(Vec<u8>, &'static str), MediaError> {
    if thumb.pixels.len() != thumb.width as usize * thumb.height as usize * 4 {
        return Err(MediaError::message(
            "thumbnail pixel buffer has the wrong length",
        ));
    }
    if has_alpha(&thumb.pixels) {
        let bytes = qoi::encode_to_vec(&thumb.pixels, thumb.width, thumb.height)
            .map_err(|err| MediaError::message(format!("qoi encode: {err}")))?;
        return Ok((bytes, "qoi"));
    }
    let rgb = RgbaImage::from_raw(thumb.width, thumb.height, thumb.pixels.clone())
        .ok_or_else(|| MediaError::message("thumbnail pixels are not rgba"))?;
    let rgb = image::DynamicImage::ImageRgba8(rgb).to_rgb8();
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY);
    encoder
        .encode(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            ExtendedColorType::Rgb8,
        )
        .map_err(|err| MediaError::message(format!("jpeg encode: {err}")))?;
    Ok((bytes, "jpg"))
}

fn decode_file(path: &Path) -> Result<RgbaThumb, MediaError> {
    decode_cached_thumb(path)
}

/// Decode a cached `.jpg` or `.qoi` thumbnail file back into RGBA pixels.
///
/// # Errors
///
/// Returns an I/O or decode error if the cache file cannot be read or decoded.
pub fn decode_cached_thumb(path: &Path) -> Result<RgbaThumb, MediaError> {
    let bytes = fs::read(path)?;
    if path.extension().and_then(|ext| ext.to_str()) == Some("qoi") {
        let (header, pixels) = qoi::decode_to_vec(&bytes)
            .map_err(|err| MediaError::message(format!("qoi decode: {err}")))?;
        return Ok(RgbaThumb {
            width: header.width,
            height: header.height,
            pixels,
        });
    }
    let image = image::load_from_memory(&bytes)
        .map_err(|err| MediaError::message(format!("jpeg decode: {err}")))?;
    Ok(RgbaThumb::from_rgba(&image.to_rgba8()))
}

fn has_alpha(pixels: &[u8]) -> bool {
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|pixel| pixel[3] != 255)
}

fn touch_if_stale(path: &Path) {
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    let Ok(modified) = meta.modified() else {
        return;
    };
    if modified.elapsed().unwrap_or(Duration::ZERO) < TOUCH_AFTER {
        return;
    }
    let _ = file_set_modified(path, SystemTime::now());
}

fn file_set_modified(path: &Path, time: SystemTime) -> std::io::Result<()> {
    let file = fs::File::options().write(true).open(path)?;
    file.set_modified(time)
}

fn list_entries(root: &Path) -> Vec<Listed> {
    let Ok(read) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.ends_with(".tmp") {
            // A store in another thread may still be writing this file. Only
            // drop temps that have been sitting around.
            if let Ok(meta) = entry.metadata()
                && let Ok(modified) = meta.modified()
                && modified.elapsed().unwrap_or(Duration::ZERO) >= Duration::from_secs(60)
            {
                let _ = fs::remove_file(&path);
            }
            continue;
        }
        if !(name.ends_with(".jpg") || name.ends_with(".qoi")) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        entries.push(Listed {
            path,
            len: meta.len(),
            modified: meta.modified().unwrap_or(UNIX_EPOCH),
        });
    }
    entries
}

fn directory_usage(root: &Path) -> (u64, u64) {
    let entries = list_entries(root);
    (
        entries.iter().map(|entry| entry.len).sum(),
        entries.len() as u64,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(alpha: u8) -> RgbaThumb {
        let mut pixels = Vec::new();
        for index in 0..16 * 16 {
            let red = (index % 251) as u8;
            pixels.extend_from_slice(&[red, 20, 40, alpha]);
        }
        RgbaThumb {
            width: 16,
            height: 16,
            pixels,
        }
    }

    #[test]
    fn default_cap_is_512_mib_and_round_trips_jpeg_and_qoi() {
        assert_eq!(ThumbDisk::DEFAULT_LIMIT_BYTES, 512 * 1024 * 1024);
        let dir = std::env::temp_dir().join(format!(
            "seiri-disk-{}",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let disk = ThumbDisk::new(&dir, 200_000);
        let key = ThumbKey {
            path: "a.png".to_string(),
            byte_size: 10,
            mtime_utc: "t".to_string(),
            edge_px: 16,
        };
        let stored = disk.store(&key, &solid(255)).unwrap();
        assert!(stored.file_name.ends_with(".jpg"));
        let loaded = disk.load(&key).unwrap().unwrap();
        assert_eq!(loaded.width, 16);
        assert_eq!(disk.stats().hits, 1);

        let qoi_key = ThumbKey {
            path: "b.png".to_string(),
            byte_size: 11,
            mtime_utc: "t".to_string(),
            edge_px: 16,
        };
        let qoi = disk.store(&qoi_key, &solid(128)).unwrap();
        assert!(qoi.file_name.ends_with(".qoi"));
        let decoded = decode_file(&qoi.path).unwrap();
        assert_eq!(decoded.pixels[3], 128);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn trim_drops_the_oldest_files_down_to_ninety_percent() {
        let nanos = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!("seiri-trim-size-{nanos}"));
        let sample = ThumbDisk::new(&scratch, u64::MAX)
            .store(
                &ThumbKey {
                    path: "sample.png".to_string(),
                    byte_size: 1,
                    mtime_utc: "s".to_string(),
                    edge_px: 32,
                },
                &gradient(48),
            )
            .unwrap();
        let size = fs::metadata(&sample.path).unwrap().len().max(1);
        let dir = std::env::temp_dir().join(format!("seiri-trim-{nanos}"));
        let disk = ThumbDisk::new(&dir, size.saturating_mul(2));
        let first = disk
            .store(
                &ThumbKey {
                    path: "old.png".to_string(),
                    byte_size: 1,
                    mtime_utc: "1".to_string(),
                    edge_px: 32,
                },
                &gradient(48),
            )
            .unwrap();
        file_set_modified(&first.path, UNIX_EPOCH).unwrap();
        for index in 0..3 {
            disk.store(
                &ThumbKey {
                    path: format!("n{index}.png"),
                    byte_size: index,
                    mtime_utc: "2".to_string(),
                    edge_px: 32,
                },
                &gradient(48),
            )
            .unwrap();
        }
        disk.trim().unwrap();
        let stats = disk.stats();
        assert!(
            stats.bytes <= disk.limit_bytes() / 10 * 9,
            "bytes {} limit {}",
            stats.bytes,
            disk.limit_bytes()
        );
        assert!(!first.path.exists(), "oldest cache file should be evicted");
        assert!(stats.files >= 1);
        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(scratch);
    }

    #[test]
    fn concurrent_stores_create_one_cache_directory() {
        let dir = std::env::temp_dir().join(format!(
            "seiri-disk-race-{}",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let disk = std::sync::Arc::new(ThumbDisk::new(&dir, DEFAULT_LIMIT_BYTES));
        let mut handles = Vec::new();
        for index in 0..8 {
            let disk = std::sync::Arc::clone(&disk);
            handles.push(std::thread::spawn(move || {
                disk.store(
                    &ThumbKey {
                        path: format!("f{index}.png"),
                        byte_size: index,
                        mtime_utc: "t".to_string(),
                        edge_px: 16,
                    },
                    &solid(255),
                )
                .unwrap()
            }));
        }
        for handle in handles {
            let stored = handle.join().unwrap();
            assert!(stored.path.is_file(), "{}", stored.file_name);
        }
        assert_eq!(disk.stats().files, 8);
        assert!(disk.clear().unwrap() >= 8);
        assert_eq!(disk.stats().files, 0);

        // Stale slate-blue video placeholder poster auto-invalidates on load.
        let poster_thumb = RgbaThumb {
            width: 16,
            height: 16,
            pixels: [32u8, 48, 64, 255].repeat(16 * 16),
        };
        assert!(is_legacy_poster(&poster_thumb));
        assert!(!is_legacy_poster(&gradient(16)));
        let key = ThumbKey {
            path: "vid.mp4".to_string(),
            byte_size: 42,
            mtime_utc: "t".to_string(),
            edge_px: 16,
        };
        disk.store(&key, &poster_thumb).unwrap();
        assert_eq!(disk.load(&key).unwrap(), None);

        let _ = fs::remove_dir_all(dir);
    }

    fn gradient(side: u32) -> RgbaThumb {
        let mut pixels = Vec::new();
        for y in 0..side {
            for x in 0..side {
                pixels.extend_from_slice(&[(x * 3) as u8, (y * 5) as u8, ((x + y) * 2) as u8, 255]);
            }
        }
        RgbaThumb {
            width: side,
            height: side,
            pixels,
        }
    }
}
