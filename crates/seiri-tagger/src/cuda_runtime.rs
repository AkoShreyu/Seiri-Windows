//! Self-contained NVIDIA CUDA 13 + cuDNN 9 runtime DLL installer (`Phase C2`).
//!
//! Resolves official `win_amd64` wheels from PyPI (`nvidia-cuda-runtime`,
//! `nvidia-cublas`, `nvidia-cuda-nvrtc`, `nvidia-cufft`, `nvidia-nvjitlink`,
//! `nvidia-cudnn-cu13`), verifies SHA-256 digests against PyPI metadata, and
//! extracts only `*.dll` files into `<data_dir>/cuda/` (typically
//! `%LOCALAPPDATA%\Seiri\cuda\`).

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::TaggerError;

const PYPI_BASE_URL: &str = "https://pypi.org/pypi";

/// PyPI packages shipping the CUDA 13 + cuDNN 9 Windows x64 runtime DLLs
/// required by ONNX Runtime's CUDA Execution Provider (`onnxruntime_providers_cuda.dll`).
pub const CUDA_RUNTIME_PACKAGES: &[&str] = &[
    "nvidia-cuda-runtime",
    "nvidia-cublas",
    "nvidia-cuda-nvrtc",
    "nvidia-cufft",
    "nvidia-nvjitlink",
    "nvidia-cudnn-cu13",
];

/// Core DLLs checked to decide whether the CUDA runtime folder is complete.
pub const REQUIRED_CUDA_DLLS: &[&str] = &[
    "cudart64_13.dll",
    "cublas64_13.dll",
    "cublasLt64_13.dll",
    "cudnn64_9.dll",
    "cufft64_12.dll",
];

/// Installation directory holding extracted CUDA/cuDNN DLLs under `data_dir`.
#[must_use]
pub fn cuda_directory(data_dir: &Path) -> PathBuf {
    data_dir.join("cuda")
}

/// Installation state reported for `<data_dir>/cuda`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CudaRuntimeStatus {
    pub installed: bool,
    pub dir: PathBuf,
    pub dll_count: usize,
    pub total_bytes: u64,
    pub missing_required: Vec<&'static str>,
}

/// Phase reported during [`install_cuda_runtime`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CudaInstallPhase {
    Querying,
    Downloading,
    Extracting,
}

/// Progress update emitted while downloading and extracting CUDA runtime wheels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CudaInstallProgress {
    pub package: String,
    pub package_index: usize,
    pub package_total: usize,
    pub bytes_received: u64,
    pub total_bytes: Option<u64>,
    pub phase: CudaInstallPhase,
}

/// Metadata for a resolved PyPI `win_amd64` `.whl` artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PyPiWheel {
    pub package: String,
    pub version: String,
    pub file_name: String,
    pub url: String,
    pub sha256: String,
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct PyPiProjectResponse {
    info: PyPiInfo,
    #[serde(default)]
    releases: std::collections::HashMap<String, Vec<PyPiReleaseFile>>,
    #[serde(default)]
    urls: Vec<PyPiReleaseFile>,
}

#[derive(Debug, Deserialize)]
struct PyPiInfo {
    version: String,
}

#[derive(Debug, Deserialize)]
struct PyPiReleaseFile {
    filename: String,
    url: String,
    packagetype: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    yanked: bool,
    digests: PyPiDigests,
}

#[derive(Debug, Deserialize)]
struct PyPiDigests {
    #[serde(default)]
    sha256: String,
}

/// Inspect `<data_dir>/cuda` and report present DLL count, total size, and missing required DLLs.
#[must_use]
pub fn cuda_runtime_status(data_dir: &Path) -> CudaRuntimeStatus {
    let dir = cuda_directory(data_dir);
    let mut dll_count = 0usize;
    let mut total_bytes = 0u64;
    let mut present_lower = std::collections::HashSet::new();

    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if Path::new(name)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
            {
                dll_count += 1;
                if let Ok(meta) = entry.metadata() {
                    total_bytes = total_bytes.saturating_add(meta.len());
                }
                present_lower.insert(name.to_ascii_lowercase());
            }
        }
    }

    let missing_required: Vec<&'static str> = REQUIRED_CUDA_DLLS
        .iter()
        .copied()
        .filter(|req| !present_lower.contains(&req.to_ascii_lowercase()))
        .collect();

    CudaRuntimeStatus {
        installed: missing_required.is_empty() && dll_count > 0,
        dir,
        dll_count,
        total_bytes,
        missing_required,
    }
}

fn build_pypi_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(None)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_body(Some(Duration::from_secs(60)))
        .build()
        .into()
}

/// Query PyPI JSON metadata for `package` and resolve the latest compatible `win_amd64` wheel.
///
/// # Errors
///
/// Returns [`TaggerError::Http`] on network/API failure or [`TaggerError::InvalidModel`] when no
/// `win_amd64` wheel or SHA-256 digest is published.
pub fn resolve_win_amd64_wheel(
    pypi_base_url: &str,
    package: &str,
) -> Result<PyPiWheel, TaggerError> {
    let agent = build_pypi_agent();
    resolve_win_amd64_wheel_with_agent(&agent, pypi_base_url, package)
}

fn resolve_win_amd64_wheel_with_agent(
    agent: &ureq::Agent,
    pypi_base_url: &str,
    package: &str,
) -> Result<PyPiWheel, TaggerError> {
    let url = format!("{}/{package}/json", pypi_base_url.trim_end_matches('/'));
    let mut resp = agent
        .get(&url)
        .header("User-Agent", concat!("Seiri/", env!("CARGO_PKG_VERSION")))
        .call()
        .map_err(|e| TaggerError::Http(format!("GET {url}: {e}")))?;

    let status = resp.status().as_u16();
    if status != 200 {
        return Err(TaggerError::Http(format!(
            "GET {url} returned HTTP {status}"
        )));
    }
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| TaggerError::Http(format!("read PyPI JSON for {package}: {e}")))?;
    let parsed: PyPiProjectResponse = serde_json::from_str(&body)?;

    let version = parsed.info.version;
    let candidates = parsed
        .releases
        .get(&version)
        .filter(|list| !list.is_empty())
        .unwrap_or(&parsed.urls);

    let chosen = candidates
        .iter()
        .find(|f| {
            !f.yanked
                && f.packagetype == "bdist_wheel"
                && f.filename.to_ascii_lowercase().ends_with("win_amd64.whl")
        })
        .ok_or_else(|| {
            TaggerError::InvalidModel(format!("no win_amd64 wheel found for {package}=={version}"))
        })?;

    if chosen.digests.sha256.trim().is_empty() {
        return Err(TaggerError::InvalidModel(format!(
            "PyPI wheel {} is missing a SHA-256 digest",
            chosen.filename
        )));
    }

    Ok(PyPiWheel {
        package: package.to_string(),
        version,
        file_name: chosen.filename.clone(),
        url: chosen.url.clone(),
        sha256: chosen.digests.sha256.to_ascii_lowercase(),
        size_bytes: chosen.size,
    })
}

/// Download and install all required NVIDIA CUDA 13 + cuDNN 9 DLLs into `<data_dir>/cuda/`.
///
/// # Errors
///
/// Returns [`TaggerError::Cancelled`], [`TaggerError::ChecksumMismatch`], [`TaggerError::Http`],
/// or [`TaggerError::Io`]. Partial temporary files are always cleaned up.
pub fn install_cuda_runtime(
    data_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(CudaInstallProgress),
) -> Result<CudaRuntimeStatus, TaggerError> {
    install_cuda_runtime_with_pypi_base(
        PYPI_BASE_URL,
        CUDA_RUNTIME_PACKAGES,
        data_dir,
        cancel,
        on_progress,
    )
}

/// Same as [`install_cuda_runtime`] with configurable PyPI base URL and package list (for tests).
pub fn install_cuda_runtime_with_pypi_base(
    pypi_base_url: &str,
    packages: &[&str],
    data_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(CudaInstallProgress),
) -> Result<CudaRuntimeStatus, TaggerError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(TaggerError::Cancelled);
    }
    let cuda_dir = cuda_directory(data_dir);
    let tmp_dir = cuda_dir.join(".tmp");
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir)?;

    let agent = build_pypi_agent();
    let total_pkgs = packages.len();
    let result = (|| -> Result<(), TaggerError> {
        for (idx, &pkg) in packages.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err(TaggerError::Cancelled);
            }
            on_progress(CudaInstallProgress {
                package: pkg.to_string(),
                package_index: idx + 1,
                package_total: total_pkgs,
                bytes_received: 0,
                total_bytes: None,
                phase: CudaInstallPhase::Querying,
            });

            let wheel = resolve_win_amd64_wheel_with_agent(&agent, pypi_base_url, pkg)?;
            let wheel_path = tmp_dir.join(&wheel.file_name);

            download_wheel_and_verify(
                &agent,
                &wheel,
                &wheel_path,
                idx + 1,
                total_pkgs,
                cancel,
                on_progress,
            )?;

            on_progress(CudaInstallProgress {
                package: pkg.to_string(),
                package_index: idx + 1,
                package_total: total_pkgs,
                bytes_received: wheel.size_bytes.unwrap_or(0),
                total_bytes: wheel.size_bytes,
                phase: CudaInstallPhase::Extracting,
            });

            let extracted_dir = tmp_dir.join("dlls");
            fs::create_dir_all(&extracted_dir)?;
            extract_dlls_from_wheel(&wheel_path, &extracted_dir, cancel)?;
            let _ = fs::remove_file(&wheel_path);

            move_extracted_dlls(&extracted_dir, &cuda_dir)?;
        }
        Ok(())
    })();

    let _ = fs::remove_dir_all(&tmp_dir);
    result?;
    Ok(cuda_runtime_status(data_dir))
}

fn download_wheel_and_verify(
    agent: &ureq::Agent,
    wheel: &PyPiWheel,
    dest: &Path,
    package_index: usize,
    package_total: usize,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(CudaInstallProgress),
) -> Result<(), TaggerError> {
    let mut resp = agent
        .get(&wheel.url)
        .header("User-Agent", concat!("Seiri/", env!("CARGO_PKG_VERSION")))
        .call()
        .map_err(|e| TaggerError::Http(format!("GET {}: {e}", wheel.url)))?;

    let status = resp.status().as_u16();
    if status != 200 {
        return Err(TaggerError::Http(format!(
            "GET {} returned HTTP {status}",
            wheel.url
        )));
    }

    let content_len = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .or(wheel.size_bytes);

    let mut file = File::create(dest)?;
    let mut reader = resp.body_mut().as_reader();
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut received = 0u64;
    let mut last_reported = 0u64;

    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(file);
            let _ = fs::remove_file(dest);
            return Err(TaggerError::Cancelled);
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| TaggerError::Http(format!("stream read {}: {e}", wheel.file_name)))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
        received += n as u64;
        if received.saturating_sub(last_reported) >= 512 * 1024 {
            last_reported = received;
            on_progress(CudaInstallProgress {
                package: wheel.package.clone(),
                package_index,
                package_total,
                bytes_received: received,
                total_bytes: content_len,
                phase: CudaInstallPhase::Downloading,
            });
        }
    }
    file.flush()?;
    drop(file);

    on_progress(CudaInstallProgress {
        package: wheel.package.clone(),
        package_index,
        package_total,
        bytes_received: received,
        total_bytes: content_len.or(Some(received)),
        phase: CudaInstallPhase::Downloading,
    });

    let actual = hex::encode(hasher.finalize());
    if !actual.eq_ignore_ascii_case(&wheel.sha256) {
        let _ = fs::remove_file(dest);
        return Err(TaggerError::ChecksumMismatch {
            file: wheel.file_name.clone(),
            expected: wheel.sha256.clone(),
            actual,
        });
    }
    Ok(())
}

/// Extract **only** `*.dll` entries (basename only, flat) from a `.whl` zip archive into `dest_dir`.
///
/// Ignores `.dist-info`, `.h`, `.lib`, `.so`, `.py`, and any other non-DLL files.
///
/// # Errors
///
/// Returns [`TaggerError::Cancelled`], [`TaggerError::InvalidModel`], or [`TaggerError::Io`].
pub fn extract_dlls_from_wheel(
    wheel_path: &Path,
    dest_dir: &Path,
    cancel: &AtomicBool,
) -> Result<usize, TaggerError> {
    fs::create_dir_all(dest_dir)?;
    let file = File::open(wheel_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| TaggerError::InvalidModel(format!("open wheel archive: {e}")))?;

    let mut extracted = 0usize;
    for i in 0..archive.len() {
        if cancel.load(Ordering::Relaxed) {
            return Err(TaggerError::Cancelled);
        }
        let mut entry = archive
            .by_index(i)
            .map_err(|e| TaggerError::InvalidModel(format!("read wheel entry: {e}")))?;
        if entry.is_dir() {
            continue;
        }
        let Some(name_path) = entry.enclosed_name() else {
            continue;
        };
        let Some(file_name) = name_path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !Path::new(file_name)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
        {
            continue;
        }
        let out_path = dest_dir.join(file_name);
        let mut out_file = File::create(&out_path)?;
        std::io::copy(&mut entry, &mut out_file)?;
        out_file.flush()?;
        extracted += 1;
    }
    Ok(extracted)
}

fn move_extracted_dlls(src_dir: &Path, dst_dir: &Path) -> Result<(), TaggerError> {
    fs::create_dir_all(dst_dir)?;
    for entry in fs::read_dir(src_dir)? {
        let entry = entry?;
        let src = entry.path();
        if !src.is_file() {
            continue;
        }
        let Some(name) = src.file_name() else {
            continue;
        };
        let dst = dst_dir.join(name);
        if dst.exists() {
            let _ = fs::remove_file(&dst);
        }
        if fs::rename(&src, &dst).is_err() {
            fs::copy(&src, &dst)?;
            let _ = fs::remove_file(&src);
        }
    }
    Ok(())
}

/// Remove `<data_dir>/cuda/` cleanly.
///
/// # Errors
///
/// Returns [`TaggerError::Io`] if directory removal fails (other than NotFound).
pub fn remove_cuda_runtime(data_dir: &Path) -> Result<(), TaggerError> {
    let dir = cuda_directory(data_dir);
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use zip::write::SimpleFileOptions;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let d = std::env::temp_dir().join(format!("seiri-cuda-rt-{tag}-{nanos}"));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn build_mock_wheel(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default();
            for &(name, data) in entries {
                zip.start_file(name, opts).unwrap();
                zip.write_all(data).unwrap();
            }
            zip.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn cuda_runtime_status_checks_required_dlls_and_sizes() {
        let dir = temp_dir("status");
        let empty = cuda_runtime_status(&dir);
        assert!(!empty.installed);
        assert_eq!(empty.dll_count, 0);
        assert_eq!(empty.missing_required.len(), REQUIRED_CUDA_DLLS.len());

        let cuda_dir = cuda_directory(&dir);
        fs::create_dir_all(&cuda_dir).unwrap();
        for &dll in &REQUIRED_CUDA_DLLS[..3] {
            fs::write(cuda_dir.join(dll), b"1234").unwrap();
        }
        fs::write(cuda_dir.join("ignore_me.txt"), b"abcdef").unwrap();
        let partial = cuda_runtime_status(&dir);
        assert!(!partial.installed);
        assert_eq!(partial.dll_count, 3);
        assert_eq!(partial.total_bytes, 12);
        assert_eq!(partial.missing_required.len(), 2);

        for &dll in &REQUIRED_CUDA_DLLS[3..] {
            fs::write(cuda_dir.join(dll), b"123456").unwrap();
        }
        let full = cuda_runtime_status(&dir);
        assert!(full.installed);
        assert_eq!(full.dll_count, REQUIRED_CUDA_DLLS.len());
        assert_eq!(full.total_bytes, 12 + 12);
        assert!(full.missing_required.is_empty());

        remove_cuda_runtime(&dir).unwrap();
        assert!(!cuda_dir.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn extract_dlls_filters_non_dll_entries_and_strips_subdirs() {
        let dir = temp_dir("extract");
        let whl = dir.join("nvidia_cuda-13.0-py3-none-win_amd64.whl");
        let out = dir.join("out");
        let bytes = build_mock_wheel(&[
            ("nvidia/cuda_runtime/bin/cudart64_13.dll", b"DLL_CUDART"),
            ("nvidia/cuda_runtime/include/cuda.h", b"HEADER"),
            ("nvidia_cuda_runtime-13.0.dist-info/METADATA", b"META"),
            ("nvidia/cuda_runtime/lib/x64/cudart.lib", b"LIB"),
            ("nvidia/cuda_runtime/bin/CUBLAS64_13.DLL", b"DLL_CUBLAS"),
        ]);
        fs::write(&whl, bytes).unwrap();

        let cancel = AtomicBool::new(false);
        let n = extract_dlls_from_wheel(&whl, &out, &cancel).unwrap();
        assert_eq!(n, 2);
        assert_eq!(
            fs::read(out.join("cudart64_13.dll")).unwrap(),
            b"DLL_CUDART"
        );
        assert_eq!(
            fs::read(out.join("CUBLAS64_13.DLL")).unwrap(),
            b"DLL_CUBLAS"
        );
        assert!(!out.join("cuda.h").exists());
        assert!(!out.join("METADATA").exists());
        assert!(!out.join("cudart.lib").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn install_cuda_runtime_verifies_sha256_and_cleans_temp_wheels() {
        let dir = temp_dir("pypi");
        let whl_bytes = build_mock_wheel(&[
            ("nvidia/cuda/bin/cudart64_13.dll", b"CUDART"),
            ("nvidia/cuda/bin/cublas64_13.dll", b"CUBLAS"),
            ("nvidia/cuda/bin/cublasLt64_13.dll", b"CUBLASLT"),
            ("nvidia/cudnn/bin/cudnn64_9.dll", b"CUDNN"),
            ("nvidia/cufft/bin/cufft64_12.dll", b"CUFFT"),
            ("nvidia/cuda/METADATA", b"skip"),
        ]);
        let sha_good = hex::encode(Sha256::digest(&whl_bytes));
        let whl_bytes_srv = whl_bytes.clone();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}/pypi");
        let whl_url = format!("http://{addr}/wheels/mock-1.0-py3-none-win_amd64.whl");

        let sha_srv = std::sync::Arc::new(std::sync::Mutex::new(sha_good.clone()));
        let sha_srv_bg = std::sync::Arc::clone(&sha_srv);
        let handle = std::thread::spawn(move || {
            for _ in 0..4 {
                let (mut stream, _) = match listener.accept() {
                    Ok(c) => c,
                    Err(_) => break,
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
                if req_line.starts_with("GET /pypi/") {
                    let sha = sha_srv_bg.lock().unwrap().clone();
                    let body = serde_json::json!({
                        "info": { "version": "13.0.0" },
                        "releases": {
                            "13.0.0": [
                                {
                                    "filename": "mock-13.0.0-py3-none-manylinux2014_x86_64.whl",
                                    "url": "http://invalid.example/linux.whl",
                                    "packagetype": "bdist_wheel",
                                    "size": 10,
                                    "yanked": false,
                                    "digests": { "sha256": "0000" }
                                },
                                {
                                    "filename": "mock-13.0.0-py3-none-win_amd64.whl",
                                    "url": whl_url,
                                    "packagetype": "bdist_wheel",
                                    "size": whl_bytes_srv.len() as u64,
                                    "yanked": false,
                                    "digests": { "sha256": sha }
                                }
                            ]
                        }
                    })
                    .to_string();
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(body.as_bytes());
                } else if req_line.starts_with("GET /wheels/") {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        whl_bytes_srv.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(&whl_bytes_srv);
                }
            }
        });

        let cancel = AtomicBool::new(false);
        let mut events = Vec::new();
        let status = install_cuda_runtime_with_pypi_base(
            &base_url,
            &["mock-cuda"],
            &dir,
            &cancel,
            &mut |p| events.push(p),
        )
        .unwrap();
        assert!(status.installed);
        assert_eq!(status.dll_count, 5);
        assert!(!cuda_directory(&dir).join(".tmp").exists());
        assert!(!events.is_empty());

        // Second request swaps SHA to a mismatch and ensures failure cleans up cleanly
        *sha_srv.lock().unwrap() = "deadbeef".repeat(8);
        let err = install_cuda_runtime_with_pypi_base(
            &base_url,
            &["mock-cuda"],
            &dir,
            &cancel,
            &mut |_| {},
        )
        .unwrap_err();
        assert!(matches!(err, TaggerError::ChecksumMismatch { .. }));
        assert!(!cuda_directory(&dir).join(".tmp").exists());

        let _ = handle.join();
        let _ = fs::remove_dir_all(dir);
    }
}
