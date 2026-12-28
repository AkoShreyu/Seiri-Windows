//! Self-contained `whisper.cpp` (`whisper-cli.exe` + CUDA 12.4 / CPU fallback)
//! installer for video audio transcription (`Item #6`).

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::TaggerError;
use crate::llama_runtime::{extract_executables_and_dlls, has_nvidia_cuda_driver};

const GITHUB_WHISPER_RELEASES_URL: &str =
    "https://api.github.com/repos/ggml-org/whisper.cpp/releases?per_page=20";

/// Directory holding `whisper-cli.exe` and bundled CUDA 12.4 DLLs.
#[must_use]
pub fn whisper_bin_directory(data_dir: &Path) -> PathBuf {
    data_dir.join("bin").join("whisper")
}

/// Expected path to `whisper-cli(.exe)`.
#[must_use]
pub fn whisper_cli_path(data_dir: &Path) -> PathBuf {
    whisper_bin_directory(data_dir).join(if cfg!(windows) {
        "whisper-cli.exe"
    } else {
        "whisper-cli"
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhisperInstallStatus {
    pub installed: bool,
    pub path: Option<PathBuf>,
    pub backend: Option<String>,
    pub dll_count: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhisperInstallPhase {
    Querying,
    Downloading,
    Extracting,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhisperInstallProgress {
    pub phase: WhisperInstallPhase,
    pub artifact: String,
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

/// Inspect `<data_dir>/bin/whisper` for `whisper-cli` and supporting DLLs.
#[must_use]
pub fn whisper_runtime_status(data_dir: &Path) -> WhisperInstallStatus {
    let dir = whisper_bin_directory(data_dir);
    let cli = whisper_cli_path(data_dir);
    if !cli.is_file() || !dir.is_dir() {
        return WhisperInstallStatus {
            installed: false,
            path: None,
            backend: None,
            dll_count: 0,
            total_bytes: 0,
        };
    }
    let mut dll_count = 0usize;
    let mut total_bytes = 0u64;
    let mut has_cuda = false;

    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            total_bytes = total_bytes.saturating_add(meta.len());
            let low = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if low.ends_with(".dll") {
                dll_count += 1;
                if low.contains("cuda") || low.contains("cublas") {
                    has_cuda = true;
                }
            }
        }
    }

    let backend = if has_cuda {
        Some("CUDA 12.4".to_string())
    } else {
        fs::read_to_string(dir.join(".backend"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| Some("CPU".to_string()))
    };

    WhisperInstallStatus {
        installed: true,
        path: Some(cli),
        backend,
        dll_count,
        total_bytes,
    }
}

/// Download and install `whisper-cli` + bundled CUDA 12.4 (or x64 CPU fallback) into `<data_dir>/bin/whisper`.
///
/// # Errors
///
/// Returns [`TaggerError`] on cancellation, HTTP failure, checksum mismatch, or archive error.
pub fn install_whisper_runtime(
    data_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(WhisperInstallProgress),
) -> Result<WhisperInstallStatus, TaggerError> {
    install_whisper_runtime_from_releases_url(
        GITHUB_WHISPER_RELEASES_URL,
        has_nvidia_cuda_driver(),
        data_dir,
        cancel,
        on_progress,
    )
}

/// Injectable release-list variant used by [`install_whisper_runtime`] and unit tests.
///
/// # Errors
///
/// Propagates HTTP, archive, checksum, cancellation, and filesystem errors.
pub fn install_whisper_runtime_from_releases_url(
    releases_api_url: &str,
    prefer_cuda: bool,
    data_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(WhisperInstallProgress),
) -> Result<WhisperInstallStatus, TaggerError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(TaggerError::Cancelled);
    }
    on_progress(WhisperInstallProgress {
        phase: WhisperInstallPhase::Querying,
        artifact: "whisper.cpp release".to_string(),
        bytes_received: 0,
        total_bytes: None,
    });

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(None)
        .http_status_as_error(false)
        .build()
        .into();
    let ua = format!(
        "Seiri-Windows/{} (whisper-installer)",
        env!("CARGO_PKG_VERSION")
    );

    let mut resp = agent
        .get(releases_api_url)
        .header("User-Agent", &ua)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| TaggerError::Http(e.to_string()))?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(TaggerError::Http(format!(
            "HTTP {status} querying whisper.cpp releases"
        )));
    }
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| TaggerError::Http(e.to_string()))?;
    let releases: Vec<GhRelease> = serde_json::from_str(&body)?;

    let (asset, backend_label) =
        pick_whisper_release_asset(&releases, prefer_cuda).ok_or_else(|| {
            TaggerError::InvalidModel(
                "no whisper.cpp release contained Windows CUDA 12.4 or x64 zip".to_string(),
            )
        })?;

    let bin_dir = whisper_bin_directory(data_dir);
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

    let zip_path = tmp_dir.join("whisper.zip");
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
            on_progress(WhisperInstallProgress {
                phase: WhisperInstallPhase::Downloading,
                artifact: asset.name.clone(),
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

    on_progress(WhisperInstallProgress {
        phase: WhisperInstallPhase::Extracting,
        artifact: asset.name,
        bytes_received: received,
        total_bytes: total_bytes.or(Some(received)),
    });

    let extract_dir = tmp_dir.join("out");
    fs::create_dir_all(&extract_dir)?;
    extract_executables_and_dlls(&zip_path, &extract_dir)?;
    let _ = fs::remove_file(&zip_path);

    let cli_name = if cfg!(windows) {
        "whisper-cli.exe"
    } else {
        "whisper-cli"
    };
    if !extract_dir.join(cli_name).is_file() {
        return Err(TaggerError::InvalidModel(format!(
            "extracted whisper.cpp archive lacked {cli_name}"
        )));
    }
    fs::write(extract_dir.join(".backend"), backend_label)?;

    if bin_dir.exists() {
        for entry in fs::read_dir(&bin_dir)? {
            let entry = entry?;
            if entry.file_name() == ".tmp" {
                continue;
            }
            let p = entry.path();
            if p.is_dir() {
                let _ = fs::remove_dir_all(&p);
            } else {
                let _ = fs::remove_file(&p);
            }
        }
    }
    for entry in fs::read_dir(&extract_dir)? {
        let entry = entry?;
        let dst = bin_dir.join(entry.file_name());
        if dst.exists() {
            let _ = fs::remove_file(&dst);
        }
        fs::rename(entry.path(), &dst)?;
    }

    Ok(whisper_runtime_status(data_dir))
}

/// Remove `<data_dir>/bin/whisper`.
///
/// # Errors
///
/// Propagates filesystem errors.
pub fn remove_whisper_runtime(data_dir: &Path) -> Result<(), TaggerError> {
    let dir = whisper_bin_directory(data_dir);
    if dir.exists() {
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}

fn pick_whisper_release_asset(
    releases: &[GhRelease],
    prefer_cuda: bool,
) -> Option<(GhAsset, &'static str)> {
    if prefer_cuda {
        for rel in releases {
            if let Some(a) = rel.assets.iter().find(|a| {
                let low = a.name.to_ascii_lowercase();
                low.contains("whisper-bin-win-cuda-12.4") && low.ends_with("-x64.zip")
            }) {
                return Some((clone_asset(a), "CUDA 12.4"));
            }
        }
    }
    for rel in releases {
        if let Some(a) = rel.assets.iter().find(|a| {
            let low = a.name.to_ascii_lowercase();
            low == "whisper-bin-x64.zip"
        }) {
            return Some((clone_asset(a), "CPU"));
        }
    }
    None
}

fn clone_asset(a: &GhAsset) -> GhAsset {
    GhAsset {
        name: a.name.clone(),
        browser_download_url: a.browser_download_url.clone(),
        size: a.size,
        digest: a.digest.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use zip::write::SimpleFileOptions;

    #[test]
    fn install_whisper_extracts_cli_and_verifies_sha256() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let data_dir = std::env::temp_dir().join(format!("seiri-whisper-test-{nanos}"));
        fs::create_dir_all(&data_dir).unwrap();

        let cli_name = if cfg!(windows) {
            "Release/whisper-cli.exe"
        } else {
            "Release/whisper-cli"
        };
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default();
            zw.start_file(cli_name, opts).unwrap();
            zw.write_all(b"fake-whisper-cli").unwrap();
            zw.start_file("Release/whisper.dll", opts).unwrap();
            zw.write_all(b"fake-whisper-dll").unwrap();
            zw.finish().unwrap();
        }
        let zip_bytes = cursor.into_inner();
        let sha = hex::encode(Sha256::digest(&zip_bytes));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let base_url_srv = base_url.clone();
        let zip_copy = zip_bytes.clone();
        let srv = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.starts_with("GET /releases ") {
                    let json = format!(
                        "[{{\"assets\":[{{\"name\":\"whisper-bin-x64.zip\",\"browser_download_url\":\"{base_url_srv}/w.zip\",\"size\":{},\"digest\":\"sha256:{sha}\"}}]}}]",
                        zip_copy.len()
                    );
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        json.len()
                    );
                    stream.write_all(hdr.as_bytes()).unwrap();
                    stream.write_all(json.as_bytes()).unwrap();
                } else {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        zip_copy.len()
                    );
                    stream.write_all(hdr.as_bytes()).unwrap();
                    stream.write_all(&zip_copy).unwrap();
                }
                stream.flush().unwrap();
            }
        });

        let cancel = AtomicBool::new(false);
        let status = install_whisper_runtime_from_releases_url(
            &format!("{base_url}/releases"),
            false,
            &data_dir,
            &cancel,
            &mut |_| {},
        )
        .unwrap();
        srv.join().unwrap();

        assert!(status.installed);
        assert_eq!(status.backend.as_deref(), Some("CPU"));
        assert!(whisper_cli_path(&data_dir).is_file());

        remove_whisper_runtime(&data_dir).unwrap();
        assert!(!whisper_runtime_status(&data_dir).installed);
        let _ = fs::remove_dir_all(data_dir);
    }
}
