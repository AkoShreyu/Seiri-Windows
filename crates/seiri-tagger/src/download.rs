//! Resumable HuggingFace model downloader with Range resume & SHA-256 verification (`M6-T01`).

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::catalog::ModelCatalogEntry;
use crate::{TaggerError, model_directory};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadProgress {
    pub model_id: String,
    pub file_name: String,
    pub bytes_received: u64,
    pub total_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadResumeAction {
    Append,
    Truncate,
    Complete,
    Restart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadResumeDecision {
    pub action: DownloadResumeAction,
    pub received_base: u64,
    pub total: Option<u64>,
}

/// Decide how to apply an HTTP status + range headers to an existing `.partial` file.
#[must_use]
pub fn decide_download_resume(
    status: u16,
    existing_bytes: u64,
    content_range_from: Option<u64>,
    content_range_total: Option<u64>,
    content_length: Option<u64>,
) -> DownloadResumeDecision {
    match status {
        416 => {
            if existing_bytes > 0 && content_range_total == Some(existing_bytes) {
                DownloadResumeDecision {
                    action: DownloadResumeAction::Complete,
                    received_base: existing_bytes,
                    total: content_range_total,
                }
            } else {
                DownloadResumeDecision {
                    action: DownloadResumeAction::Restart,
                    received_base: 0,
                    total: None,
                }
            }
        }
        200 => DownloadResumeDecision {
            action: DownloadResumeAction::Truncate,
            received_base: 0,
            total: content_length,
        },
        206 if content_range_from == Some(existing_bytes) => {
            let total = content_range_total
                .or_else(|| content_length.map(|rem| existing_bytes.saturating_add(rem)));
            DownloadResumeDecision {
                action: DownloadResumeAction::Append,
                received_base: existing_bytes,
                total,
            }
        }
        _ => DownloadResumeDecision {
            action: DownloadResumeAction::Restart,
            received_base: 0,
            total: None,
        },
    }
}

fn parse_content_range(header: &str) -> (Option<u64>, Option<u64>) {
    // Expected: "bytes <start>-<end>/<total|*> " or "bytes */<total>"
    let rest = header.trim().strip_prefix("bytes").unwrap_or(header).trim();
    let Some((range_part, total_part)) = rest.split_once('/') else {
        return (None, None);
    };
    let total = if total_part.trim() == "*" {
        None
    } else {
        total_part.trim().parse::<u64>().ok()
    };
    let start = if range_part.trim() == "*" {
        None
    } else {
        range_part
            .split_once('-')
            .and_then(|(a, _)| a.trim().parse::<u64>().ok())
    };
    (start, total)
}

/// Download all files declared in `entry` from HuggingFace into `models_dir/<id>/`.
///
/// # Errors
///
/// Returns [`TaggerError::ChecksumMismatch`] if SHA-256 fails, [`TaggerError::Cancelled`]
/// when `cancel` is set, or [`TaggerError::Http`] / [`TaggerError::Io`].
pub fn download_model(
    entry: &ModelCatalogEntry,
    models_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(DownloadProgress),
) -> Result<(), TaggerError> {
    download_model_with_url_builder(
        entry,
        models_dir,
        cancel,
        &|repo, file| format!("https://huggingface.co/{repo}/resolve/main/{file}?download=true"),
        on_progress,
    )
}

/// Same as [`download_model`] with an injectable URL builder for deterministic local HTTP tests.
///
/// # Errors
///
/// Propagates HTTP, I/O, cancellation, and checksum errors.
pub fn download_model_with_url_builder(
    entry: &ModelCatalogEntry,
    models_dir: &Path,
    cancel: &AtomicBool,
    url_for: &dyn Fn(&str, &str) -> String,
    on_progress: &mut dyn FnMut(DownloadProgress),
) -> Result<(), TaggerError> {
    if entry.files.is_empty()
        || (entry.repo.trim().is_empty() && entry.files.iter().any(|f| f.url.is_none()))
    {
        return Err(TaggerError::InvalidModel(format!(
            "model '{}' has no repository or file manifest",
            entry.id
        )));
    }
    let dir = model_directory(models_dir, &entry.id);
    fs::create_dir_all(&dir)?;

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(None)
        .http_status_as_error(false)
        .build()
        .into();

    for file in &entry.files {
        if cancel.load(Ordering::Relaxed) {
            return Err(TaggerError::Cancelled);
        }
        let dest = dir.join(&file.name);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let partial = dest.with_extension(format!(
            "{}.partial",
            dest.extension().and_then(|e| e.to_str()).unwrap_or("bin")
        ));
        let url = file
            .url
            .clone()
            .unwrap_or_else(|| url_for(&entry.repo, &file.name));
        let mut resume = true;

        for attempt in 0..2 {
            if cancel.load(Ordering::Relaxed) {
                return Err(TaggerError::Cancelled);
            }
            let existing = if resume && partial.is_file() {
                fs::metadata(&partial).map(|m| m.len()).unwrap_or(0)
            } else {
                let _ = fs::remove_file(&partial);
                0
            };

            let mut req = agent.get(&url).header(
                "User-Agent",
                &format!("Seiri-Windows/{} (local-tagger)", env!("CARGO_PKG_VERSION")),
            );
            if existing > 0 {
                req = req.header("Range", &format!("bytes={existing}-"));
            }

            let mut resp = req.call().map_err(|e| TaggerError::Http(e.to_string()))?;
            let status = resp.status().as_u16();
            if !matches!(status, 200 | 206 | 416) {
                return Err(TaggerError::Http(format!(
                    "unexpected HTTP {status} downloading {}",
                    file.name
                )));
            }

            let content_len = resp
                .headers()
                .get("content-length")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok());
            let (cr_from, cr_total) = resp
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .map(parse_content_range)
                .unwrap_or((None, None));

            let decision = decide_download_resume(status, existing, cr_from, cr_total, content_len);
            if decision.action == DownloadResumeAction::Restart {
                resume = false;
                let _ = fs::remove_file(&partial);
                if attempt == 1 {
                    return Err(TaggerError::Http(format!(
                        "could not resume or download {}",
                        file.name
                    )));
                }
                continue;
            }

            if decision.action != DownloadResumeAction::Complete {
                let mut out = if decision.action == DownloadResumeAction::Append {
                    OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&partial)?
                } else {
                    File::create(&partial)?
                };
                let mut reader = resp.body_mut().as_reader();
                let mut buf = vec![0u8; 256 * 1024];
                let mut received = decision.received_base;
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
                    received = received.saturating_add(n as u64);
                    if last_report.elapsed() >= Duration::from_millis(80) {
                        on_progress(DownloadProgress {
                            model_id: entry.id.clone(),
                            file_name: file.name.clone(),
                            bytes_received: received,
                            total_bytes: decision.total,
                        });
                        last_report = std::time::Instant::now();
                    }
                }
                out.flush()?;
                on_progress(DownloadProgress {
                    model_id: entry.id.clone(),
                    file_name: file.name.clone(),
                    bytes_received: received,
                    total_bytes: decision.total.or(Some(received)),
                });
            }

            if let Some(expected_hex) = file.sha256.as_deref() {
                let actual = sha256_file(&partial)?;
                let expected = expected_hex.trim().to_ascii_lowercase();
                if actual != expected {
                    let _ = fs::remove_file(&partial);
                    return Err(TaggerError::ChecksumMismatch {
                        file: file.name.clone(),
                        expected,
                        actual,
                    });
                }
            }

            if dest.exists() {
                let _ = fs::remove_file(&dest);
            }
            fs::rename(&partial, &dest)?;
            break;
        }
    }

    Ok(())
}

/// Compute lowercase hex SHA-256 of a file on disk.
///
/// # Errors
///
/// Returns [`TaggerError::Io`] on open or read failure.
pub fn sha256_file(path: &Path) -> Result<String, TaggerError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{MediaTargets, ModelFile, ModelRole, PreprocessKind};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::thread;

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("seiri-tagger-dl-{label}-{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sha256_bytes(b: &[u8]) -> String {
        hex::encode(Sha256::digest(b))
    }

    #[test]
    fn resumable_downloader_supports_206_range_and_sha256_verification() {
        let full_onnx = b"0123456789abcdef-mock-onnx-payload".to_vec();
        let csv_bytes = b"tag_id,name,category,count\n1,1girl,0,99\n".to_vec();
        let partial_len = 8usize;

        let dir = temp_dir("resume");
        let models_dir = dir.join("models");
        let entry = ModelCatalogEntry {
            id: "test-model".to_string(),
            display_name: "Test".to_string(),
            repo: "org/test".to_string(),
            license: "MIT".to_string(),
            description: String::new(),
            role: ModelRole::ImageTagger,
            targets: MediaTargets::image_only(),
            approx_vram: String::new(),
            preprocess: PreprocessKind::WdV3,
            size_bytes: full_onnx.len() as u64,
            files: vec![
                ModelFile {
                    name: "model.onnx".to_string(),
                    sha256: Some(sha256_bytes(&full_onnx)),
                    url: None,
                },
                ModelFile {
                    name: "selected_tags.csv".to_string(),
                    sha256: None,
                    url: None,
                },
            ],
            balanced_general: 0.35,
            balanced_character: 0.85,
            precise_general: 0.5,
            precise_character: 0.85,
            recall_general: 0.25,
            recall_character: 0.7,
        };

        // Pre-seed partial download on disk so the client must request Range resume.
        let model_dir = models_dir.join("test-model");
        fs::create_dir_all(&model_dir).unwrap();
        fs::write(
            model_dir.join("model.onnx.partial"),
            &full_onnx[..partial_len],
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let onnx_copy = full_onnx.clone();
        let csv_copy = csv_bytes.clone();
        let srv = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut req = [0u8; 4096];
                let n = stream.read(&mut req).unwrap_or(0);
                let txt = String::from_utf8_lossy(&req[..n]);
                let path = txt
                    .lines()
                    .next()
                    .unwrap_or("")
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/");
                if path.ends_with("model.onnx") {
                    assert!(
                        txt.to_ascii_lowercase().contains("range: bytes=8-"),
                        "missing Range header:\n{txt}"
                    );
                    let rem = &onnx_copy[partial_len..];
                    let hdr = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {partial_len}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        onnx_copy.len() - 1,
                        onnx_copy.len(),
                        rem.len()
                    );
                    stream.write_all(hdr.as_bytes()).unwrap();
                    stream.write_all(rem).unwrap();
                } else {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        csv_copy.len()
                    );
                    stream.write_all(hdr.as_bytes()).unwrap();
                    stream.write_all(&csv_copy).unwrap();
                }
                stream.flush().unwrap();
            }
        });

        let cancel = AtomicBool::new(false);
        let mut updates = Vec::new();
        download_model_with_url_builder(
            &entry,
            &models_dir,
            &cancel,
            &|repo, file| format!("{base_url}/{repo}/{file}"),
            &mut |p| updates.push(p),
        )
        .unwrap();
        srv.join().unwrap();

        assert_eq!(fs::read(model_dir.join("model.onnx")).unwrap(), full_onnx);
        assert_eq!(
            fs::read(model_dir.join("selected_tags.csv")).unwrap(),
            csv_bytes
        );
        assert!(!updates.is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn bad_sha256_deletes_partial_and_rejects_model() {
        let dir = temp_dir("badsha");
        let models_dir = dir.join("models");
        let entry = ModelCatalogEntry {
            id: "bad-sha".to_string(),
            display_name: "Bad".to_string(),
            repo: "org/bad".to_string(),
            license: "MIT".to_string(),
            description: String::new(),
            role: ModelRole::ImageTagger,
            targets: MediaTargets::image_only(),
            approx_vram: String::new(),
            preprocess: PreprocessKind::WdV3,
            size_bytes: 10,
            files: vec![ModelFile {
                name: "model.onnx".to_string(),
                sha256: Some("0".repeat(64)),
                url: None,
            }],
            balanced_general: 0.35,
            balanced_character: 0.85,
            precise_general: 0.5,
            precise_character: 0.85,
            recall_general: 0.25,
            recall_character: 0.7,
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let srv = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let body = b"corrupted-onnx-payload";
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(hdr.as_bytes()).unwrap();
            stream.write_all(body).unwrap();
            stream.flush().unwrap();
        });

        let cancel = AtomicBool::new(false);
        let err = download_model_with_url_builder(
            &entry,
            &models_dir,
            &cancel,
            &|repo, file| format!("{base_url}/{repo}/{file}"),
            &mut |_| {},
        )
        .unwrap_err();
        srv.join().unwrap();

        assert!(matches!(err, TaggerError::ChecksumMismatch { .. }));
        assert!(!models_dir.join("bad-sha/model.onnx").exists());
        assert!(!models_dir.join("bad-sha/model.onnx.partial").exists());
        let _ = fs::remove_dir_all(dir);
    }
}
