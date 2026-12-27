//! Pure-Rust GitHub Releases update client (`M5-T06`, ADR-007).
//!
//! Queries the GitHub Releases **list** endpoint (`GET /repos/AkoShreyu/Seiri-Windows/releases`)
//! rather than `/releases/latest` so pre-releases (`0.1.0-alpha.*`, `0.2.0-beta.*`) are discovered,
//! verifies `SHA256SUMS.txt` strictly before staging, and extracts the portable zip safely.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use seiri_core::UpdateChannel;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// GitHub Releases list API URL (never `/releases/latest`).
pub const DEFAULT_RELEASES_API_URL: &str =
    "https://api.github.com/repos/AkoShreyu/Seiri-Windows/releases";

/// Human-facing GitHub Releases page fallback.
pub const RELEASES_PAGE_URL: &str = "https://github.com/AkoShreyu/Seiri-Windows/releases";

/// Checksums file uploaded alongside every portable release zip (`M5-T05`).
pub const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";

/// Installed workspace version compiled directly from root `Cargo.toml`.
#[must_use]
pub const fn installed_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// User-Agent header sent on all GitHub API / release asset requests.
#[must_use]
pub fn user_agent() -> String {
    format!(
        "Seiri-Windows/{} (+https://github.com/AkoShreyu/Seiri-Windows)",
        installed_version()
    )
}

/// Default update channel for an installed version (`PreRelease` while version has `-pre`).
#[must_use]
pub fn default_channel_for_version(version: &str) -> UpdateChannel {
    match parse_version_tag(version) {
        Ok(ver) if !ver.pre.is_empty() => UpdateChannel::PreRelease,
        _ => UpdateChannel::Stable,
    }
}

/// Canonical portable zip asset filename for a release version (`Seiri-Windows-v<ver>-x86_64-portable.zip`).
#[must_use]
pub fn expected_zip_name(version: &str) -> String {
    let clean = version.strip_prefix('v').unwrap_or(version);
    format!("Seiri-Windows-v{clean}-x86_64-portable.zip")
}

/// Parse a version or git tag (`v0.1.0-alpha.5` or `0.1.0-alpha.5`) into a strict [`Version`].
///
/// # Errors
///
/// Returns [`UpdateError::SemVer`] when the input is not valid SemVer.
pub fn parse_version_tag(raw: &str) -> Result<Version, UpdateError> {
    let clean = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    Version::parse(clean).map_err(|err| UpdateError::SemVer(format!("{raw}: {err}")))
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("HTTP request failed: {0}")]
    Http(String),
    #[error("invalid releases JSON: {0}")]
    Json(String),
    #[error("invalid version string: {0}")]
    SemVer(String),
    #[error("release is missing required asset: {0}")]
    AssetMissing(String),
    #[error("SHA256SUMS.txt does not list {0}")]
    ChecksumMissing(String),
    #[error("checksum mismatch: expected {expected}, actual {actual}")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("invalid portable archive: {0}")]
    Zip(String),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseCandidate {
    pub version: String,
    pub tag_name: String,
    pub prerelease: bool,
    pub html_url: String,
    pub body: String,
    pub published_at: Option<String>,
    pub zip_name: String,
    pub zip_url: String,
    pub zip_size: u64,
    pub checksums_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheck {
    UpToDate { current: String },
    Available(ReleaseCandidate),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedUpdate {
    pub version: String,
    pub tag_name: String,
    pub zip_path: PathBuf,
    pub staging_dir: PathBuf,
    pub sha256_hex: String,
    pub release_url: String,
}

/// True when the candidate matches a version the user opted to skip (`v`-prefix tolerant).
#[must_use]
pub fn is_version_skipped(candidate: &ReleaseCandidate, skipped_version: Option<&str>) -> bool {
    let Some(skipped) = skipped_version.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    match (
        parse_version_tag(&candidate.version),
        parse_version_tag(skipped),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => candidate.version == skipped || candidate.tag_name == skipped,
    }
}

/// Select the newest non-draft release matching `channel` that is strictly newer than `current_version`.
///
/// # Errors
///
/// Returns an error if `current_version` or `releases_json` is invalid, or if the winning release
/// lacks its portable zip or `SHA256SUMS.txt` asset.
pub fn select_best_release(
    releases_json: &str,
    current_version: &str,
    channel: UpdateChannel,
) -> Result<UpdateCheck, UpdateError> {
    let current = parse_version_tag(current_version)?;
    let releases: Vec<GitHubRelease> =
        serde_json::from_str(releases_json).map_err(|err| UpdateError::Json(err.to_string()))?;

    let mut best: Option<(Version, GitHubRelease)> = None;
    for release in releases {
        if release.draft {
            continue;
        }
        let Ok(ver) = parse_version_tag(&release.tag_name) else {
            continue;
        };
        let is_pre = release.prerelease || !ver.pre.is_empty();
        if channel == UpdateChannel::Stable && is_pre {
            continue;
        }
        if ver <= current {
            continue;
        }
        match &best {
            Some((best_ver, _)) if ver <= *best_ver => {}
            _ => best = Some((ver, release)),
        }
    }

    let Some((ver, release)) = best else {
        return Ok(UpdateCheck::UpToDate {
            current: current.to_string(),
        });
    };

    let version_str = ver.to_string();
    let zip_name = expected_zip_name(&version_str);
    let zip_asset = release
        .assets
        .iter()
        .find(|a| a.name == zip_name)
        .ok_or_else(|| UpdateError::AssetMissing(zip_name.clone()))?;
    let sums_asset = release
        .assets
        .iter()
        .find(|a| a.name == CHECKSUMS_ASSET_NAME)
        .ok_or_else(|| UpdateError::AssetMissing(CHECKSUMS_ASSET_NAME.to_string()))?;

    let html_url = if release.html_url.is_empty() {
        format!("{RELEASES_PAGE_URL}/tag/{}", release.tag_name)
    } else {
        release.html_url
    };

    Ok(UpdateCheck::Available(ReleaseCandidate {
        version: version_str,
        tag_name: release.tag_name,
        prerelease: release.prerelease || !ver.pre.is_empty(),
        html_url,
        body: release.body.unwrap_or_default(),
        published_at: release.published_at,
        zip_name,
        zip_url: zip_asset.browser_download_url.clone(),
        zip_size: zip_asset.size,
        checksums_url: sums_asset.browser_download_url.clone(),
    }))
}

/// Parse `<hex>  <filename>` (or `<hex> *<filename>`) from `SHA256SUMS.txt`.
///
/// # Errors
///
/// Returns [`UpdateError::ChecksumMissing`] if no valid 64-hex SHA-256 entry matches `target_filename`.
pub fn parse_sha256sums(contents: &str, target_filename: &str) -> Result<String, UpdateError> {
    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((hex_part, name_part)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let filename = name_part.trim_start().trim_start_matches('*');
        let filename = Path::new(filename)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(filename);
        let hex_lower = hex_part.trim().to_ascii_lowercase();
        if filename == target_filename
            && hex_lower.len() == 64
            && hex_lower.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Ok(hex_lower);
        }
    }
    Err(UpdateError::ChecksumMissing(target_filename.to_string()))
}

/// Compute and verify the SHA-256 digest of `path` against `expected_hex`.
///
/// # Errors
///
/// Returns [`UpdateError::ChecksumMismatch`] when the computed digest differs.
pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<String, UpdateError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = hex::encode(hasher.finalize());
    let expected = expected_hex.trim().to_ascii_lowercase();
    if actual != expected {
        return Err(UpdateError::ChecksumMismatch { expected, actual });
    }
    Ok(actual)
}

/// Extract a portable zip safely into `dest_dir`, rejecting zip-slip traversal or empty archives.
///
/// # Errors
///
/// Returns [`UpdateError::Zip`] on corrupt/empty archives or traversal paths.
pub fn extract_zip_safely(zip_path: &Path, dest_dir: &Path) -> Result<Vec<PathBuf>, UpdateError> {
    let file = File::open(zip_path)?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|err| UpdateError::Zip(err.to_string()))?;
    if archive.is_empty() {
        return Err(UpdateError::Zip("archive contains no entries".to_string()));
    }
    if dest_dir.exists() {
        fs::remove_dir_all(dest_dir)?;
    }
    fs::create_dir_all(dest_dir)?;

    let mut extracted = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|err| UpdateError::Zip(err.to_string()))?;
        let Some(rel) = entry.enclosed_name() else {
            return Err(UpdateError::Zip(format!(
                "unsafe archive path: {}",
                entry.name()
            )));
        };
        let out_path = dest_dir.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&out_path)?;
            io::copy(&mut entry, &mut out)?;
            out.flush()?;
            extracted.push(out_path);
        }
    }
    if extracted.is_empty() {
        return Err(UpdateError::Zip(
            "archive contains no extracted files".to_string(),
        ));
    }
    Ok(extracted)
}

/// Abstraction over release checking and staging so UI and tests share one contract.
pub trait UpdateBackend: Send + Sync {
    /// Check whether a newer update exists for `current_version` on `channel`.
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError`] on network, parse, or release metadata failures.
    fn check_for_update(
        &self,
        current_version: &str,
        channel: UpdateChannel,
    ) -> Result<UpdateCheck, UpdateError>;

    /// Download `SHA256SUMS.txt` and `candidate.zip_url`, verify SHA-256, and extract into staging.
    ///
    /// # Errors
    ///
    /// Deletes invalid/mismatched downloads and returns [`UpdateError`].
    fn download_and_stage(
        &self,
        candidate: &ReleaseCandidate,
        work_dir: &Path,
        on_progress: &mut dyn FnMut(DownloadProgress),
    ) -> Result<StagedUpdate, UpdateError>;
}

#[derive(Debug, Clone)]
pub struct GitHubReleaseBackend {
    api_url: String,
    user_agent: String,
}

impl Default for GitHubReleaseBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl GitHubReleaseBackend {
    #[must_use]
    pub fn new() -> Self {
        Self {
            api_url: DEFAULT_RELEASES_API_URL.to_string(),
            user_agent: user_agent(),
        }
    }

    #[must_use]
    pub fn with_api_url(api_url: impl Into<String>) -> Self {
        Self {
            api_url: api_url.into(),
            user_agent: user_agent(),
        }
    }

    fn agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .into()
    }

    fn fetch_text(&self, url: &str) -> Result<String, UpdateError> {
        let agent = Self::agent();
        let mut resp = agent
            .get(url)
            .header("User-Agent", &self.user_agent)
            .header("Accept", "application/vnd.github+json")
            .call()
            .map_err(|err| UpdateError::Http(err.to_string()))?;
        resp.body_mut()
            .read_to_string()
            .map_err(|err| UpdateError::Http(err.to_string()))
    }
}

impl UpdateBackend for GitHubReleaseBackend {
    fn check_for_update(
        &self,
        current_version: &str,
        channel: UpdateChannel,
    ) -> Result<UpdateCheck, UpdateError> {
        let json = self.fetch_text(&self.api_url)?;
        select_best_release(&json, current_version, channel)
    }

    fn download_and_stage(
        &self,
        candidate: &ReleaseCandidate,
        work_dir: &Path,
        on_progress: &mut dyn FnMut(DownloadProgress),
    ) -> Result<StagedUpdate, UpdateError> {
        fs::create_dir_all(work_dir)?;
        let sums_text = self.fetch_text(&candidate.checksums_url)?;
        let expected_hex = parse_sha256sums(&sums_text, &candidate.zip_name)?;

        let part_path = work_dir.join(format!("{}.part", candidate.zip_name));
        let zip_path = work_dir.join(&candidate.zip_name);
        let staging_dir = work_dir.join(format!("staged-{}", candidate.version));

        let _ = fs::remove_file(&part_path);
        let _ = fs::remove_file(&zip_path);
        if staging_dir.exists() {
            let _ = fs::remove_dir_all(&staging_dir);
        }

        let agent = Self::agent();
        let mut resp = agent
            .get(&candidate.zip_url)
            .header("User-Agent", &self.user_agent)
            .call()
            .map_err(|err| UpdateError::Http(err.to_string()))?;

        let header_len = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok());
        let total_bytes = header_len.or((candidate.zip_size > 0).then_some(candidate.zip_size));

        {
            let mut reader = resp.body_mut().as_reader();
            let mut out = File::create(&part_path)?;
            let mut buf = [0u8; 64 * 1024];
            let mut downloaded = 0u64;
            on_progress(DownloadProgress {
                downloaded_bytes: 0,
                total_bytes,
            });
            loop {
                let n = match reader.read(&mut buf) {
                    Ok(n) => n,
                    Err(err) => {
                        drop(out);
                        let _ = fs::remove_file(&part_path);
                        return Err(UpdateError::Io(err));
                    }
                };
                if n == 0 {
                    break;
                }
                if let Err(err) = out.write_all(&buf[..n]) {
                    drop(out);
                    let _ = fs::remove_file(&part_path);
                    return Err(UpdateError::Io(err));
                }
                downloaded = downloaded.saturating_add(n as u64);
                on_progress(DownloadProgress {
                    downloaded_bytes: downloaded,
                    total_bytes,
                });
            }
            out.flush()?;
        }

        let actual_hex = match verify_file_sha256(&part_path, &expected_hex) {
            Ok(hex) => hex,
            Err(err) => {
                let _ = fs::remove_file(&part_path);
                return Err(err);
            }
        };

        fs::rename(&part_path, &zip_path)?;
        if let Err(err) = extract_zip_safely(&zip_path, &staging_dir) {
            let _ = fs::remove_file(&zip_path);
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(err);
        }

        Ok(StagedUpdate {
            version: candidate.version.clone(),
            tag_name: candidate.tag_name.clone(),
            zip_path,
            staging_dir,
            sha256_hex: actual_hex,
            release_url: candidate.html_url.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::thread;

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("seiri-updater-{label}-{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, data) in entries {
                writer.start_file(*name, opts).unwrap();
                writer.write_all(data).unwrap();
            }
            writer.finish().unwrap();
        }
        buf.into_inner()
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    fn release_fixture(base_url: &str) -> String {
        format!(
            r#"[
  {{
    "tag_name": "v0.3.0-alpha.0",
    "prerelease": true,
    "draft": true,
    "html_url": "https://github.com/AkoShreyu/Seiri-Windows/releases/tag/v0.3.0-alpha.0",
    "body": "Draft",
    "assets": []
  }},
  {{
    "tag_name": "v0.2.0-beta.0",
    "prerelease": true,
    "draft": false,
    "html_url": "https://github.com/AkoShreyu/Seiri-Windows/releases/tag/v0.2.0-beta.0",
    "body": "Beta build",
    "published_at": "2026-12-27T00:00:00Z",
    "assets": [
      {{
        "name": "Seiri-Windows-v0.2.0-beta.0-x86_64-portable.zip",
        "browser_download_url": "{base_url}/Seiri-Windows-v0.2.0-beta.0-x86_64-portable.zip",
        "size": 123
      }},
      {{
        "name": "SHA256SUMS.txt",
        "browser_download_url": "{base_url}/SHA256SUMS.txt",
        "size": 90
      }}
    ]
  }},
  {{
    "tag_name": "v0.1.0-alpha.5",
    "prerelease": true,
    "draft": false,
    "html_url": "https://github.com/AkoShreyu/Seiri-Windows/releases/tag/v0.1.0-alpha.5",
    "body": "Alpha 5",
    "assets": [
      {{
        "name": "Seiri-Windows-v0.1.0-alpha.5-x86_64-portable.zip",
        "browser_download_url": "{base_url}/alpha5.zip",
        "size": 100
      }},
      {{
        "name": "SHA256SUMS.txt",
        "browser_download_url": "{base_url}/SHA256SUMS.txt",
        "size": 90
      }}
    ]
  }},
  {{
    "tag_name": "v0.1.0",
    "prerelease": false,
    "draft": false,
    "html_url": "https://github.com/AkoShreyu/Seiri-Windows/releases/tag/v0.1.0",
    "body": "Stable 0.1.0",
    "assets": [
      {{
        "name": "Seiri-Windows-v0.1.0-x86_64-portable.zip",
        "browser_download_url": "{base_url}/v0.1.0.zip",
        "size": 100
      }},
      {{
        "name": "SHA256SUMS.txt",
        "browser_download_url": "{base_url}/SHA256SUMS.txt",
        "size": 90
      }}
    ]
  }}
]"#
        )
    }

    struct MockServer {
        base_url: String,
        user_agents: Arc<Mutex<Vec<String>>>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl MockServer {
        fn start(routes: HashMap<String, Vec<u8>>, max_requests: usize) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let base_url = format!("http://{addr}");
            let user_agents = Arc::new(Mutex::new(Vec::new()));
            let ua_log = Arc::clone(&user_agents);

            let handle = thread::spawn(move || {
                for _ in 0..max_requests {
                    let Ok((mut stream, _)) = listener.accept() else {
                        break;
                    };
                    let mut req_buf = [0u8; 4096];
                    let n = stream.read(&mut req_buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&req_buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let path = first_line.split_whitespace().nth(1).unwrap_or("/");
                    for line in req.lines() {
                        if let Some((k, v)) = line.split_once(':')
                            && k.eq_ignore_ascii_case("user-agent")
                        {
                            ua_log.lock().unwrap().push(v.trim().to_string());
                        }
                    }
                    if let Some(body) = routes.get(path) {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(body);
                    } else {
                        let _ = stream.write_all(
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    }
                    let _ = stream.flush();
                }
            });

            Self {
                base_url,
                user_agents,
                handle: Some(handle),
            }
        }
    }

    impl Drop for MockServer {
        fn drop(&mut self) {
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    #[test]
    fn installed_version_matches_cargo_package_and_channel_defaults() {
        assert_eq!(installed_version(), env!("CARGO_PKG_VERSION"));
        assert_eq!(
            default_channel_for_version("0.1.0-alpha.0"),
            UpdateChannel::PreRelease
        );
        assert_eq!(default_channel_for_version("1.0.0"), UpdateChannel::Stable);
    }

    #[test]
    fn semver_ordering_and_channel_filtering_cover_alpha_beta_and_stable() {
        let json = release_fixture("https://example.invalid");

        // PreRelease channel finds v0.2.0-beta.0 when on 0.1.0-alpha.5 or 0.1.0-alpha.0.
        match select_best_release(&json, "0.1.0-alpha.5", UpdateChannel::PreRelease).unwrap() {
            UpdateCheck::Available(c) => {
                assert_eq!(c.version, "0.2.0-beta.0");
                assert!(c.prerelease);
            }
            other => panic!("expected Available, got {other:?}"),
        }

        // Stable channel skips v0.2.0-beta.0 and v0.1.0-alpha.5, picking v0.1.0 over 0.1.0-alpha.5.
        match select_best_release(&json, "0.1.0-alpha.5", UpdateChannel::Stable).unwrap() {
            UpdateCheck::Available(c) => {
                assert_eq!(c.version, "0.1.0");
                assert!(!c.prerelease);
            }
            other => panic!("expected Available, got {other:?}"),
        }

        // Equal or older version reports UpToDate.
        assert_eq!(
            select_best_release(&json, "0.2.0-beta.0", UpdateChannel::PreRelease).unwrap(),
            UpdateCheck::UpToDate {
                current: "0.2.0-beta.0".to_string()
            }
        );
        assert_eq!(
            select_best_release(&json, "0.3.0", UpdateChannel::PreRelease).unwrap(),
            UpdateCheck::UpToDate {
                current: "0.3.0".to_string()
            }
        );
    }

    #[test]
    fn local_http_backend_checks_sends_user_agent_verifies_sha256_and_stages_zip() {
        let zip_bytes = make_zip_bytes(&[
            ("seiri.exe", b"new-seiri-binary"),
            ("seiri-update-helper.exe", b"new-helper-binary"),
        ]);
        let zip_name = "Seiri-Windows-v0.2.0-beta.0-x86_64-portable.zip";
        let sum_line = format!("{}  {}\n", sha256_hex(&zip_bytes), zip_name);

        let mut routes = HashMap::new();
        routes.insert("/SHA256SUMS.txt".to_string(), sum_line.into_bytes());
        routes.insert(format!("/{zip_name}"), zip_bytes);

        let listener_probe = TcpListener::bind("127.0.0.1:0").unwrap();
        drop(listener_probe);
        // Start server first, then inject its address into releases JSON route.
        let releases_placeholder = Arc::new(Mutex::new(Vec::<u8>::new()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        *releases_placeholder.lock().unwrap() = release_fixture(&base_url).into_bytes();

        let ua_log = Arc::new(Mutex::new(Vec::new()));
        let ua_ref = Arc::clone(&ua_log);
        let rel_ref = Arc::clone(&releases_placeholder);
        let handle = thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut req_buf = [0u8; 4096];
                let n = stream.read(&mut req_buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&req_buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .unwrap_or("")
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/");
                for line in req.lines() {
                    if let Some((k, v)) = line.split_once(':')
                        && k.eq_ignore_ascii_case("user-agent")
                    {
                        ua_ref.lock().unwrap().push(v.trim().to_string());
                    }
                }
                let body = if path == "/releases" {
                    rel_ref.lock().unwrap().clone()
                } else {
                    routes.get(path).cloned().unwrap_or_default()
                };
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(hdr.as_bytes()).unwrap();
                stream.write_all(&body).unwrap();
                stream.flush().unwrap();
            }
        });

        let backend = GitHubReleaseBackend::with_api_url(format!("{base_url}/releases"));
        let candidate = match backend
            .check_for_update("0.1.0-alpha.0", UpdateChannel::PreRelease)
            .unwrap()
        {
            UpdateCheck::Available(c) => c,
            other => panic!("expected Available, got {other:?}"),
        };
        assert_eq!(candidate.version, "0.2.0-beta.0");

        let work = temp_dir("stage-ok");
        let mut seen_progress = Vec::new();
        let staged = backend
            .download_and_stage(&candidate, &work, &mut |p| seen_progress.push(p))
            .unwrap();
        assert!(staged.staging_dir.join("seiri.exe").exists());
        assert!(staged.staging_dir.join("seiri-update-helper.exe").exists());
        assert!(!seen_progress.is_empty());

        handle.join().unwrap();
        let uas = ua_log.lock().unwrap();
        assert_eq!(uas.len(), 3);
        assert!(uas.iter().all(|u| u.contains("Seiri-Windows/")));
        let _ = fs::remove_dir_all(work);
    }

    #[test]
    fn checksum_mismatch_aborts_and_deletes_downloaded_file() {
        let zip_bytes = make_zip_bytes(&[("seiri.exe", b"tampered")]);
        let zip_name = "Seiri-Windows-v0.2.0-beta.0-x86_64-portable.zip";
        let bad_sums = format!("{}  {zip_name}\n", "0".repeat(64));

        let mut routes = HashMap::new();
        routes.insert("/SHA256SUMS.txt".to_string(), bad_sums.into_bytes());
        routes.insert(format!("/{zip_name}"), zip_bytes);
        let server = MockServer::start(routes, 2);

        let backend = GitHubReleaseBackend::with_api_url(format!("{}/releases", server.base_url));
        let candidate = ReleaseCandidate {
            version: "0.2.0-beta.0".to_string(),
            tag_name: "v0.2.0-beta.0".to_string(),
            prerelease: true,
            html_url: "https://example.invalid".to_string(),
            body: String::new(),
            published_at: None,
            zip_name: zip_name.to_string(),
            zip_url: format!("{}/{zip_name}", server.base_url),
            zip_size: 0,
            checksums_url: format!("{}/SHA256SUMS.txt", server.base_url),
        };
        let work = temp_dir("bad-sum");
        let err = backend
            .download_and_stage(&candidate, &work, &mut |_| {})
            .unwrap_err();
        assert!(matches!(err, UpdateError::ChecksumMismatch { .. }));
        assert!(!work.join(zip_name).exists());
        assert!(!work.join(format!("{zip_name}.part")).exists());
        assert_eq!(server.user_agents.lock().unwrap().len(), 2);
        let _ = fs::remove_dir_all(work);
    }

    #[test]
    fn corrupt_zip_is_rejected_and_cleaned_up() {
        let corrupt = b"not-a-valid-zip-payload".to_vec();
        let zip_name = "Seiri-Windows-v0.2.0-beta.0-x86_64-portable.zip";
        let sum_line = format!("{}  {zip_name}\n", sha256_hex(&corrupt));

        let mut routes = HashMap::new();
        routes.insert("/SHA256SUMS.txt".to_string(), sum_line.into_bytes());
        routes.insert(format!("/{zip_name}"), corrupt);
        let server = MockServer::start(routes, 2);

        let backend = GitHubReleaseBackend::with_api_url(format!("{}/releases", server.base_url));
        let candidate = ReleaseCandidate {
            version: "0.2.0-beta.0".to_string(),
            tag_name: "v0.2.0-beta.0".to_string(),
            prerelease: true,
            html_url: "https://example.invalid".to_string(),
            body: String::new(),
            published_at: None,
            zip_name: zip_name.to_string(),
            zip_url: format!("{}/{zip_name}", server.base_url),
            zip_size: 0,
            checksums_url: format!("{}/SHA256SUMS.txt", server.base_url),
        };
        let work = temp_dir("bad-zip");
        let err = backend
            .download_and_stage(&candidate, &work, &mut |_| {})
            .unwrap_err();
        assert!(matches!(err, UpdateError::Zip(_)));
        assert!(!work.join(zip_name).exists());
        assert!(!work.join("staged-0.2.0-beta.0").exists());
        let _ = fs::remove_dir_all(work);
    }
}
