//! Self-contained `llama.cpp` (`llama-mtmd-cli.exe` + `mtmd.dll` + CUDA 12.4 / Vulkan)
//! installer for multimodal GGUF VLM captioning (`Item #6`).

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::TaggerError;

const GITHUB_LLAMA_RELEASES_URL: &str =
    "https://api.github.com/repos/ggml-org/llama.cpp/releases?per_page=10";

/// Directory holding `llama-mtmd-cli.exe`, `mtmd.dll`, and backend runtime DLLs.
#[must_use]
pub fn llama_bin_directory(data_dir: &Path) -> PathBuf {
    data_dir.join("bin").join("llama")
}

/// Expected path to `llama-mtmd-cli(.exe)`.
#[must_use]
pub fn llama_mtmd_cli_path(data_dir: &Path) -> PathBuf {
    llama_bin_directory(data_dir).join(if cfg!(windows) {
        "llama-mtmd-cli.exe"
    } else {
        "llama-mtmd-cli"
    })
}

/// Returns `true` when an Nvidia CUDA display driver (`nvcuda.dll`) is present on Windows.
#[must_use]
pub fn has_nvidia_cuda_driver() -> bool {
    #[cfg(windows)]
    {
        if let Some(sys_root) = std::env::var_os("SystemRoot") {
            let p = PathBuf::from(sys_root).join("System32").join("nvcuda.dll");
            if p.is_file() {
                return true;
            }
        }
        Path::new("C:\\Windows\\System32\\nvcuda.dll").is_file()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlamaInstallStatus {
    pub installed: bool,
    pub path: Option<PathBuf>,
    pub backend: Option<String>,
    pub dll_count: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlamaInstallPhase {
    Querying,
    Downloading,
    Extracting,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlamaInstallProgress {
    pub phase: LlamaInstallPhase,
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

/// Inspect `<data_dir>/bin/llama` for `llama-mtmd-cli` and supporting DLLs.
#[must_use]
pub fn llama_runtime_status(data_dir: &Path) -> LlamaInstallStatus {
    let dir = llama_bin_directory(data_dir);
    let cli = llama_mtmd_cli_path(data_dir);
    if !cli.is_file() || !dir.is_dir() {
        return LlamaInstallStatus {
            installed: false,
            path: None,
            backend: None,
            dll_count: 0,
            total_bytes: 0,
        };
    }
    let mut dll_count = 0usize;
    let mut total_bytes = 0u64;
    let mut has_mtmd = !cfg!(windows);
    let mut has_cuda = false;
    let mut has_vulkan = false;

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
                if low == "mtmd.dll" {
                    has_mtmd = true;
                } else if low.contains("ggml-cuda") {
                    has_cuda = true;
                } else if low.contains("ggml-vulkan") {
                    has_vulkan = true;
                }
            }
        }
    }

    let backend = if has_cuda {
        Some("CUDA 12.4".to_string())
    } else if has_vulkan {
        Some("Vulkan".to_string())
    } else {
        fs::read_to_string(dir.join(".backend"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };

    let installed = cli.is_file() && has_mtmd;
    LlamaInstallStatus {
        installed,
        path: installed.then_some(cli),
        backend,
        dll_count,
        total_bytes,
    }
}

/// Download and install `llama-mtmd-cli` + `mtmd.dll` + CUDA 12.4 (or Vulkan fallback) into `<data_dir>/bin/llama`.
///
/// # Errors
///
/// Returns [`TaggerError`] on cancellation, HTTP error, checksum mismatch, or missing runtime binaries.
pub fn install_llama_runtime(
    data_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(LlamaInstallProgress),
) -> Result<LlamaInstallStatus, TaggerError> {
    install_llama_runtime_from_releases_url(
        GITHUB_LLAMA_RELEASES_URL,
        has_nvidia_cuda_driver(),
        data_dir,
        cancel,
        on_progress,
    )
}

/// Injectable release-list variant used by [`install_llama_runtime`] and unit tests.
///
/// # Errors
///
/// Propagates HTTP, archive, checksum, cancellation, and filesystem errors.
pub fn install_llama_runtime_from_releases_url(
    releases_api_url: &str,
    prefer_cuda: bool,
    data_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(LlamaInstallProgress),
) -> Result<LlamaInstallStatus, TaggerError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(TaggerError::Cancelled);
    }
    on_progress(LlamaInstallProgress {
        phase: LlamaInstallPhase::Querying,
        artifact: "llama.cpp release".to_string(),
        bytes_received: 0,
        total_bytes: None,
    });

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(None)
        .http_status_as_error(false)
        .build()
        .into();
    let ua = format!(
        "Seiri-Windows/{} (llama-installer)",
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
            "HTTP {status} querying llama.cpp releases"
        )));
    }
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| TaggerError::Http(e.to_string()))?;
    let releases: Vec<GhRelease> = serde_json::from_str(&body)?;

    let (chosen_assets, backend_label) = pick_llama_release_assets(&releases, prefer_cuda)
        .ok_or_else(|| {
            TaggerError::InvalidModel(
                "no llama.cpp release contained Windows CUDA 12.4 or Vulkan x64 zips".to_string(),
            )
        })?;

    let bin_dir = llama_bin_directory(data_dir);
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

    let extract_dir = tmp_dir.join("out");
    fs::create_dir_all(&extract_dir)?;

    for (idx, asset) in chosen_assets.into_iter().enumerate() {
        let zip_path = tmp_dir.join(format!("pkg_{idx}.zip"));
        download_asset_verified(&agent, &ua, &asset, &zip_path, cancel, on_progress)?;
        on_progress(LlamaInstallProgress {
            phase: LlamaInstallPhase::Extracting,
            artifact: asset.name.clone(),
            bytes_received: 0,
            total_bytes: None,
        });
        extract_executables_and_dlls(&zip_path, &extract_dir)?;
        let _ = fs::remove_file(&zip_path);
    }

    let cli_name = if cfg!(windows) {
        "llama-mtmd-cli.exe"
    } else {
        "llama-mtmd-cli"
    };
    if !extract_dir.join(cli_name).is_file() {
        return Err(TaggerError::InvalidModel(format!(
            "extracted llama.cpp archive lacked {cli_name}"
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

    Ok(llama_runtime_status(data_dir))
}

/// Remove `<data_dir>/bin/llama`.
///
/// # Errors
///
/// Propagates filesystem errors.
pub fn remove_llama_runtime(data_dir: &Path) -> Result<(), TaggerError> {
    let dir = llama_bin_directory(data_dir);
    if dir.exists() {
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}

fn pick_llama_release_assets(
    releases: &[GhRelease],
    prefer_cuda: bool,
) -> Option<(Vec<GhAsset>, &'static str)> {
    if prefer_cuda {
        for rel in releases {
            let main_cuda = rel.assets.iter().find(|a| {
                let low = a.name.to_ascii_lowercase();
                low.starts_with("llama-")
                    && low.contains("bin-win-cuda-12.4-x64.zip")
                    && !low.contains("arm")
            });
            let cudart = rel.assets.iter().find(|a| {
                let low = a.name.to_ascii_lowercase();
                low.contains("cudart-llama-bin-win-cuda-12.4-x64.zip")
            });
            if let (Some(m), Some(c)) = (main_cuda, cudart) {
                return Some((vec![clone_asset(m), clone_asset(c)], "CUDA 12.4"));
            }
        }
    }
    for rel in releases {
        if let Some(vk) = rel.assets.iter().find(|a| {
            let low = a.name.to_ascii_lowercase();
            low.starts_with("llama-") && low.contains("bin-win-vulkan-x64.zip")
        }) {
            return Some((vec![clone_asset(vk)], "Vulkan"));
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

fn download_asset_verified(
    agent: &ureq::Agent,
    ua: &str,
    asset: &GhAsset,
    dest: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(LlamaInstallProgress),
) -> Result<(), TaggerError> {
    let mut dl_resp = agent
        .get(&asset.browser_download_url)
        .header("User-Agent", ua)
        .call()
        .map_err(|e| TaggerError::Http(e.to_string()))?;
    let status = dl_resp.status().as_u16();
    if status != 200 {
        return Err(TaggerError::Http(format!(
            "unexpected HTTP {status} downloading {}",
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

    let mut out = File::create(dest)?;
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
            on_progress(LlamaInstallProgress {
                phase: LlamaInstallPhase::Downloading,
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
                    file: asset.name.clone(),
                    expected,
                    actual,
                });
            }
        }
    }
    Ok(())
}

/// Extract `.exe` and `.dll` files flat into `dest_dir`.
///
/// # Errors
///
/// Returns [`TaggerError`] on zip or I/O failures.
pub fn extract_executables_and_dlls(zip_path: &Path, dest_dir: &Path) -> Result<(), TaggerError> {
    let file = File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| TaggerError::InvalidModel(format!("invalid llama.cpp archive: {e}")))?;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| TaggerError::InvalidModel(format!("zip entry error: {e}")))?;
        if entry.is_dir() {
            continue;
        }
        let Some(name) = entry
            .enclosed_name()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        else {
            continue;
        };
        let low = name.to_ascii_lowercase();
        if !low.ends_with(".exe") && !low.ends_with(".dll") {
            continue;
        }
        let mut out = File::create(dest_dir.join(&name))?;
        std::io::copy(&mut entry, &mut out)?;
        out.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use zip::write::SimpleFileOptions;

    fn make_zip_bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default();
            for (name, data) in files {
                zw.start_file(*name, opts).unwrap();
                zw.write_all(data).unwrap();
            }
            zw.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn install_llama_vulkan_extracts_executables_and_dlls_verifying_sha256() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let data_dir = std::env::temp_dir().join(format!("seiri-llama-test-{nanos}"));
        fs::create_dir_all(&data_dir).unwrap();

        let cli_name = if cfg!(windows) {
            "build/bin/llama-mtmd-cli.exe"
        } else {
            "build/bin/llama-mtmd-cli"
        };
        let zip_bytes = make_zip_bytes(&[
            (cli_name, b"fake-llama-mtmd-cli"),
            ("build/bin/mtmd.dll", b"fake-mtmd-dll"),
            ("build/bin/ggml-vulkan.dll", b"fake-vulkan"),
            ("README.md", b"skip-me"),
        ]);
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
                        "[{{\"assets\":[{{\"name\":\"llama-b13742-bin-win-vulkan-x64.zip\",\"browser_download_url\":\"{base_url_srv}/vk.zip\",\"size\":{},\"digest\":\"sha256:{sha}\"}}]}}] ",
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
        let status = install_llama_runtime_from_releases_url(
            &format!("{base_url}/releases"),
            false,
            &data_dir,
            &cancel,
            &mut |_| {},
        )
        .unwrap();
        srv.join().unwrap();

        assert!(status.installed);
        assert_eq!(status.backend.as_deref(), Some("Vulkan"));
        assert!(llama_mtmd_cli_path(&data_dir).is_file());
        assert!(!llama_bin_directory(&data_dir).join("README.md").exists());

        remove_llama_runtime(&data_dir).unwrap();
        assert!(!llama_runtime_status(&data_dir).installed);
        let _ = fs::remove_dir_all(data_dir);
    }
}
