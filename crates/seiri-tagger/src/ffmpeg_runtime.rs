//! Self-contained static `ffmpeg.exe` downloader/installer (`Phase D2`).
//!
//! Resolves the latest `ffmpeg-*-essentials_build.zip` asset from
//! `GyanD/codexffmpeg` on GitHub Releases, verifies its SHA-256 digest (when
//! published in GitHub's asset metadata), and extracts `ffmpeg.exe` into
//! `<data_dir>/bin/ffmpeg.exe` (typically `%LOCALAPPDATA%\Seiri\bin\ffmpeg.exe`).

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::TaggerError;

const GITHUB_LATEST_FFMPEG_URL: &str =
    "https://api.github.com/repos/GyanD/codexffmpeg/releases/latest";

/// Directory holding user-installed CLI tools such as `ffmpeg.exe`.
#[must_use]
pub fn ffmpeg_bin_directory(data_dir: &Path) -> PathBuf {
    data_dir.join("bin")
}

/// Target binary path under `<data_dir>/bin/`.
#[must_use]
pub fn ffmpeg_exe_path(data_dir: &Path) -> PathBuf {
    ffmpeg_bin_directory(data_dir).join(if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfmpegInstallStatus {
    pub installed: bool,
    pub path: Option<PathBuf>,
    pub size_bytes: u64,
    pub on_system_path: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfmpegInstallPhase {
    Querying,
    Downloading,
    Extracting,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfmpegInstallProgress {
    pub phase: FfmpegInstallPhase,
    pub bytes_received: u64,
    pub total_bytes: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    digest: Option<String>,
}

/// Check `<data_dir>/bin/ffmpeg.exe` and `PATH` for `ffmpeg`.
#[must_use]
pub fn ffmpeg_install_status(data_dir: &Path) -> FfmpegInstallStatus {
    let target = ffmpeg_exe_path(data_dir);
    let local_ok = target.is_file();
    let size_bytes = if local_ok {
        fs::metadata(&target).map(|m| m.len()).unwrap_or(0)
    } else {
        0
    };
    let found = seiri_media::find_ffmpeg_path(Some(data_dir));
    let on_system_path = !local_ok && found.is_some();
    FfmpegInstallStatus {
        installed: found.is_some(),
        path: found,
        size_bytes,
        on_system_path,
    }
}

/// Download and install static `ffmpeg.exe` into `<data_dir>/bin/ffmpeg.exe`.
///
/// # Errors
///
/// Returns [`TaggerError::Cancelled`] if `cancel` becomes true,
/// [`TaggerError::ChecksumMismatch`] if SHA-256 verification fails, or HTTP/I/O errors.
pub fn install_ffmpeg_runtime(
    data_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(FfmpegInstallProgress),
) -> Result<FfmpegInstallStatus, TaggerError> {
    install_ffmpeg_runtime_from_release_url(GITHUB_LATEST_FFMPEG_URL, data_dir, cancel, on_progress)
}

/// Injectable release-API variant used by [`install_ffmpeg_runtime`] and unit tests.
///
/// # Errors
///
/// Propagates HTTP, I/O, archive, checksum, and cancellation errors.
pub fn install_ffmpeg_runtime_from_release_url(
    release_api_url: &str,
    data_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(FfmpegInstallProgress),
) -> Result<FfmpegInstallStatus, TaggerError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(TaggerError::Cancelled);
    }
    on_progress(FfmpegInstallProgress {
        phase: FfmpegInstallPhase::Querying,
        bytes_received: 0,
        total_bytes: None,
    });

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(None)
        .http_status_as_error(false)
        .build()
        .into();

    let ua = format!(
        "Seiri-Windows/{} (ffmpeg-installer)",
        env!("CARGO_PKG_VERSION")
    );
    let mut meta_resp = agent
        .get(release_api_url)
        .header("User-Agent", &ua)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| TaggerError::Http(e.to_string()))?;
    let meta_status = meta_resp.status().as_u16();
    if meta_status != 200 {
        return Err(TaggerError::Http(format!(
            "HTTP {meta_status} querying ffmpeg release metadata"
        )));
    }
    let body = meta_resp
        .body_mut()
        .read_to_string()
        .map_err(|e| TaggerError::Http(e.to_string()))?;
    let rel: GhRelease = serde_json::from_str(&body)?;
    let asset = rel
        .assets
        .into_iter()
        .find(|a| {
            let low = a.name.to_ascii_lowercase();
            low.ends_with("essentials_build.zip") && !low.contains("arm")
        })
        .ok_or_else(|| {
            TaggerError::InvalidModel("release lacks Windows essentials_build.zip".to_string())
        })?;

    let bin_dir = ffmpeg_bin_directory(data_dir);
    let tmp_dir = bin_dir.join(".tmp");
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir)?;

    struct TmpGuard(PathBuf);
    impl Drop for TmpGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _guard = TmpGuard(tmp_dir.clone());

    let zip_path = tmp_dir.join("ffmpeg.zip");
    let mut dl_resp = agent
        .get(&asset.browser_download_url)
        .header("User-Agent", &ua)
        .call()
        .map_err(|e| TaggerError::Http(e.to_string()))?;
    let dl_status = dl_resp.status().as_u16();
    if dl_status != 200 {
        return Err(TaggerError::Http(format!(
            "unexpected HTTP {dl_status} downloading {}",
            asset.name
        )));
    }
    let total_bytes = dl_resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&n| n > 0)
        .or(asset.size);

    let mut out = File::create(&zip_path)?;
    let mut reader = dl_resp.body_mut().as_reader();
    let mut buf = vec![0u8; 256 * 1024];
    let mut received = 0u64;
    let mut hasher = Sha256::new();
    let mut last_report = std::time::Instant::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or_else(std::time::Instant::now);

    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(out);
            return Err(TaggerError::Cancelled);
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
        received = received.saturating_add(n as u64);
        if last_report.elapsed() >= Duration::from_millis(80) {
            on_progress(FfmpegInstallProgress {
                phase: FfmpegInstallPhase::Downloading,
                bytes_received: received,
                total_bytes,
            });
            last_report = std::time::Instant::now();
        }
    }
    out.flush()?;
    drop(out);

    if let Some(expected_raw) = asset.digest.as_deref() {
        let expected = expected_raw
            .trim()
            .strip_prefix("sha256:")
            .unwrap_or(expected_raw.trim())
            .to_ascii_lowercase();
        if !expected.is_empty() {
            let actual = hex::encode(hasher.finalize());
            if actual != expected {
                return Err(TaggerError::ChecksumMismatch {
                    file: asset.name,
                    expected,
                    actual,
                });
            }
        }
    }

    if cancel.load(Ordering::Relaxed) {
        return Err(TaggerError::Cancelled);
    }

    on_progress(FfmpegInstallProgress {
        phase: FfmpegInstallPhase::Extracting,
        bytes_received: received,
        total_bytes: total_bytes.or(Some(received)),
    });

    let staged_exe = tmp_dir.join("ffmpeg.exe");
    extract_ffmpeg_exe_from_zip(&zip_path, &staged_exe)?;
    let _ = fs::remove_file(&zip_path);

    let dest = ffmpeg_exe_path(data_dir);
    if dest.exists() {
        let _ = fs::remove_file(&dest);
    }
    fs::rename(&staged_exe, &dest)?;

    Ok(ffmpeg_install_status(data_dir))
}

/// Extract `ffmpeg.exe` (ignoring `ffprobe`/`ffplay`/docs) from a downloaded archive into `dest`.
///
/// # Errors
///
/// Returns [`TaggerError::InvalidModel`] when `ffmpeg.exe` is missing from the zip, or I/O errors.
pub fn extract_ffmpeg_exe_from_zip(zip_path: &Path, dest: &Path) -> Result<(), TaggerError> {
    let file = File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| TaggerError::InvalidModel(format!("invalid ffmpeg archive: {e}")))?;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| TaggerError::InvalidModel(format!("zip entry error: {e}")))?;
        if entry.is_dir() {
            continue;
        }
        let is_ffmpeg = entry
            .enclosed_name()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .is_some_and(|n| n.eq_ignore_ascii_case("ffmpeg.exe"));
        if !is_ffmpeg {
            continue;
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = File::create(dest)?;
        std::io::copy(&mut entry, &mut out)?;
        out.flush()?;
        return Ok(());
    }

    Err(TaggerError::InvalidModel(
        "archive did not contain ffmpeg.exe".to_string(),
    ))
}

/// Delete `<data_dir>/bin/ffmpeg.exe`.
///
/// # Errors
///
/// Propagates I/O removal errors.
pub fn remove_ffmpeg_runtime(data_dir: &Path) -> Result<(), TaggerError> {
    let exe = ffmpeg_exe_path(data_dir);
    if exe.exists() {
        fs::remove_file(exe)?;
    }
    let tmp = ffmpeg_bin_directory(data_dir).join(".tmp");
    if tmp.exists() {
        let _ = fs::remove_dir_all(tmp);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Cursor};
    use std::net::TcpListener;
    use zip::write::SimpleFileOptions;

    fn build_mock_ffmpeg_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let opts = SimpleFileOptions::default();
            for &(name, data) in entries {
                zip.start_file(name, opts).unwrap();
                zip.write_all(data).unwrap();
            }
            zip.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn extracts_only_ffmpeg_exe_from_archive() {
        let dir = std::env::temp_dir().join(format!(
            "seiri-ffmpeg-zip-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        let zip_bytes = build_mock_ffmpeg_zip(&[
            ("ffmpeg-9.1-essentials_build/README.txt", b"readme"),
            ("ffmpeg-9.1-essentials_build/bin/ffplay.exe", b"FFPLAY"),
            ("ffmpeg-9.1-essentials_build/bin/ffmpeg.exe", b"FFMPEG-EXE"),
        ]);
        let zip_path = dir.join("ffmpeg.zip");
        fs::write(&zip_path, &zip_bytes).unwrap();
        let dest = dir.join("bin/ffmpeg.exe");
        extract_ffmpeg_exe_from_zip(&zip_path, &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"FFMPEG-EXE");
        assert!(!dir.join("bin/ffplay.exe").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn install_ffmpeg_verifies_sha256_and_cleans_temp() {
        let dir = std::env::temp_dir().join(format!(
            "seiri-ffmpeg-dl-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        let zip_bytes =
            build_mock_ffmpeg_zip(&[("ffmpeg-9.1-essentials_build/bin/ffmpeg.exe", b"FFMPEG-OK")]);
        let sha_good = format!("sha256:{}", hex::encode(Sha256::digest(&zip_bytes)));
        let zip_srv = zip_bytes.clone();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let api_url = format!("http://{addr}/release");
        let zip_url = format!("http://{addr}/ffmpeg-9.1-essentials_build.zip");

        let sha_lock = std::sync::Arc::new(std::sync::Mutex::new(sha_good));
        let sha_bg = std::sync::Arc::clone(&sha_lock);
        let srv = std::thread::spawn(move || {
            for _ in 0..4 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut reader = BufReader::new(&stream);
                let mut req_line = String::new();
                let _ = reader.read_line(&mut req_line);
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                        break;
                    }
                }
                if req_line.starts_with("GET /release") {
                    let digest = sha_bg.lock().unwrap().clone();
                    let body = serde_json::json!({
                        "assets": [{
                            "name": "ffmpeg-9.1-essentials_build.zip",
                            "browser_download_url": zip_url,
                            "size": zip_srv.len() as u64,
                            "digest": digest,
                        }]
                    })
                    .to_string();
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(body.as_bytes());
                } else {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        zip_srv.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(&zip_srv);
                }
            }
        });

        let cancel = AtomicBool::new(false);
        let mut events = Vec::new();
        let status = install_ffmpeg_runtime_from_release_url(&api_url, &dir, &cancel, &mut |p| {
            events.push(p)
        })
        .unwrap();
        assert!(status.installed);
        assert_eq!(fs::read(ffmpeg_exe_path(&dir)).unwrap(), b"FFMPEG-OK");
        assert!(!ffmpeg_bin_directory(&dir).join(".tmp").exists());
        assert!(!events.is_empty());

        *sha_lock.lock().unwrap() = format!("sha256:{}", "deadbeef".repeat(8));
        let err = install_ffmpeg_runtime_from_release_url(&api_url, &dir, &cancel, &mut |_| {})
            .unwrap_err();
        assert!(matches!(err, TaggerError::ChecksumMismatch { .. }));
        assert!(!ffmpeg_bin_directory(&dir).join(".tmp").exists());

        let _ = srv.join();
        let _ = fs::remove_dir_all(dir);
    }
}
