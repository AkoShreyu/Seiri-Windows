//! Windows end-to-end swap-and-relaunch test (`M5-T07`, ADR-007).
//!
//! Spins up a local HTTP release server, serves a portable zip containing a
//! newly compiled `seiri.exe` (`0.1.0-alpha.5`) plus the real `seiri-update-helper.exe`,
//! checks + downloads + SHA-256-verifies + stages with `seiri-updater`, runs the
//! out-of-process helper against an actively running `0.1.0-alpha.0` `seiri.exe`,
//! and confirms `seiri.exe` swaps, relaunches on `0.1.0-alpha.5`, and leaves library
//! data intact.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use seiri_core::UpdateChannel;
use seiri_updater::{GitHubReleaseBackend, UpdateBackend, UpdateCheck};
use sha2::{Digest, Sha256};

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("seiri-e2e-{label}-{nanos}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn compile_mock_seiri(out_exe: &Path, version: &str) {
    let src = out_exe.with_extension("rs");
    let code = format!(
        r#"use std::env;
use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

fn main() {{
    let args: Vec<String> = env::args().collect();
    let mut i = 1;
    let mut wait_stop: Option<PathBuf> = None;
    let mut marker: Option<PathBuf> = None;
    while i < args.len() {{
        match args[i].as_str() {{
            "--wait-stop" => {{
                wait_stop = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }}
            "--marker" => {{
                marker = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }}
            _ => i += 1,
        }}
    }}
    if let Some(m) = marker {{
        fs::write(m, "{version}").unwrap();
    }}
    if let Some(stop) = wait_stop {{
        for _ in 0..200 {{
            if stop.exists() {{
                break;
            }}
            thread::sleep(Duration::from_millis(50));
        }}
    }}
}}
"#
    );
    fs::write(&src, code).unwrap();
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    let status = Command::new(rustc)
        .arg("--edition")
        .arg("2024")
        .arg(&src)
        .arg("-o")
        .arg(out_exe)
        .status()
        .expect("invoke rustc for mock seiri.exe");
    assert!(status.success(), "rustc failed compiling mock seiri.exe");
    let _ = fs::remove_file(&src);
}

fn make_zip_bytes(entries: &[(&str, PathBuf)]) -> Vec<u8> {
    let mut cursor = io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, path) in entries {
            writer.start_file(*name, opts).unwrap();
            let bytes = fs::read(path).unwrap();
            writer.write_all(&bytes).unwrap();
        }
        writer.finish().unwrap();
    }
    cursor.into_inner()
}

#[cfg(windows)]
#[test]
fn windows_e2e_update_swap_and_relaunch_preserves_library_data() {
    let root = temp_dir("swap");
    let install_dir = root.join("install");
    let build_dir = root.join("build");
    let updates_dir = root.join("updates");
    let logs_dir = root.join("logs");
    let user_data = root.join("user_data");
    fs::create_dir_all(&install_dir).unwrap();
    fs::create_dir_all(&build_dir).unwrap();
    fs::create_dir_all(&updates_dir).unwrap();
    fs::create_dir_all(&user_data).unwrap();

    // Seed user data in %LOCALAPPDATA%\Seiri equivalent: must stay byte-for-byte untouched.
    let db_path = user_data.join("library.db");
    let settings_path = user_data.join("settings.toml");
    fs::write(&db_path, b"sqlite-sentinel-payload-123").unwrap();
    fs::write(&settings_path, b"[updates]\nchannel = \"pre-release\"\n").unwrap();

    let helper_bin = PathBuf::from(env!("CARGO_BIN_EXE_seiri-update-helper"));
    let old_exe = install_dir.join("seiri.exe");
    compile_mock_seiri(&old_exe, "0.1.0-alpha.0");
    fs::copy(&helper_bin, install_dir.join("seiri-update-helper.exe")).unwrap();

    let new_exe_src = build_dir.join("seiri.exe");
    compile_mock_seiri(&new_exe_src, "0.1.0-alpha.5");

    let zip_name = "Seiri-Windows-v0.1.0-alpha.5-x86_64-portable.zip";
    let zip_bytes = make_zip_bytes(&[
        ("seiri.exe", new_exe_src),
        ("seiri-update-helper.exe", helper_bin.clone()),
    ]);
    let sha_hex = hex::encode(Sha256::digest(&zip_bytes));
    let sums = format!("{sha_hex}  {zip_name}\n");

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let releases_json = format!(
        r#"[{{
            "tag_name": "v0.1.0-alpha.5",
            "prerelease": true,
            "draft": false,
            "html_url": "https://github.com/AkoShreyu/Seiri-Windows/releases/tag/v0.1.0-alpha.5",
            "body": "E2E release",
            "assets": [
                {{ "name": "{zip_name}", "browser_download_url": "{base_url}/{zip_name}", "size": {} }},
                {{ "name": "SHA256SUMS.txt", "browser_download_url": "{base_url}/SHA256SUMS.txt", "size": {} }}
            ]
        }}]"#,
        zip_bytes.len(),
        sums.len()
    );

    let mut routes: HashMap<String, Vec<u8>> = HashMap::new();
    routes.insert("/releases".to_string(), releases_json.into_bytes());
    routes.insert("/SHA256SUMS.txt".to_string(), sums.into_bytes());
    routes.insert(format!("/{zip_name}"), zip_bytes);

    let srv = thread::spawn(move || {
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
            let body = routes.get(path).cloned().unwrap_or_default();
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(hdr.as_bytes()).unwrap();
            stream.write_all(&body).unwrap();
            stream.flush().unwrap();
        }
    });

    // 1. Check and stage update via `seiri-updater`.
    let backend = GitHubReleaseBackend::with_api_url(format!("{base_url}/releases"));
    let candidate = match backend
        .check_for_update("0.1.0-alpha.0", UpdateChannel::PreRelease)
        .unwrap()
    {
        UpdateCheck::Available(c) => c,
        other => panic!("expected Available update, got {other:?}"),
    };
    let staged = backend
        .download_and_stage(&candidate, &updates_dir, &mut |_| {})
        .unwrap();
    srv.join().unwrap();

    // 2. Launch old Seiri process so helper must wait for PID exit before swapping.
    let stop_flag = root.join("stop.flag");
    let marker_file = root.join("relaunch_version.txt");
    let mut old_child = Command::new(&old_exe)
        .arg("--wait-stop")
        .arg(&stop_flag)
        .arg("--marker")
        .arg(&marker_file)
        .spawn()
        .unwrap();
    let old_pid = old_child.id();

    // Wait briefly so old process writes its initial version marker.
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !marker_file.exists() {
        thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(fs::read_to_string(&marker_file).unwrap(), "0.1.0-alpha.0");
    let _ = fs::remove_file(&marker_file);

    // 3. Copy helper outside install_dir and spawn it against old PID, then let old process exit.
    let runner_helper = updates_dir.join("seiri-update-helper-runner.exe");
    fs::copy(&helper_bin, &runner_helper).unwrap();
    let mut helper_child = Command::new(&runner_helper)
        .arg("--pid")
        .arg(old_pid.to_string())
        .arg("--install-dir")
        .arg(&install_dir)
        .arg("--staging-dir")
        .arg(&staged.staging_dir)
        .arg("--exe-name")
        .arg("seiri.exe")
        .arg("--log-dir")
        .arg(&logs_dir)
        .arg("--extra-arg")
        .arg("--marker")
        .arg("--extra-arg")
        .arg(&marker_file)
        .spawn()
        .unwrap();

    fs::write(&stop_flag, b"quit").unwrap();
    assert!(old_child.wait().unwrap().success());
    let helper_status = helper_child.wait().unwrap();
    assert!(
        helper_status.success(),
        "helper exited with {:?}; log:\n{}",
        helper_status.code(),
        fs::read_to_string(logs_dir.join("seiri-updater.log")).unwrap_or_default()
    );

    // 4. Verify relaunched binary wrote the new version marker and backups/logs/data are clean.
    let relaunch_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < relaunch_deadline && !marker_file.exists() {
        thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(fs::read_to_string(&marker_file).unwrap(), "0.1.0-alpha.5");
    assert!(!install_dir.join("seiri.exe.old").exists());
    assert_eq!(fs::read(&db_path).unwrap(), b"sqlite-sentinel-payload-123");
    assert_eq!(
        fs::read(&settings_path).unwrap(),
        b"[updates]\nchannel = \"pre-release\"\n"
    );
    let log_text = fs::read_to_string(logs_dir.join("seiri-updater.log")).unwrap();
    assert!(log_text.contains("update helper finished cleanly"));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn helper_rejects_missing_or_unwritable_install_dir_cleanly() {
    let root = temp_dir("unwritable");
    let staging = root.join("staging");
    let logs = root.join("logs");
    fs::create_dir_all(&staging).unwrap();
    fs::write(staging.join("seiri.exe"), b"bin").unwrap();

    let job = seiri_update_helper::UpdateJob {
        pid: None,
        install_dir: root.join("nonexistent-install-dir"),
        staging_dir: staging,
        exe_name: "seiri.exe".to_string(),
        no_relaunch: true,
        extra_args: Vec::new(),
        log_dir: Some(logs.clone()),
    };
    let code = seiri_update_helper::run_job(&job);
    assert_eq!(code, 2);
    let log = fs::read_to_string(logs.join("seiri-updater.log")).unwrap();
    assert!(log.contains(seiri_update_helper::RELEASES_PAGE_URL));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn full_bundle_swap_replaces_all_release_files_and_rolls_back_on_error() {
    let root = temp_dir("full-bundle");
    let install = root.join("install");
    let staging = root.join("staging");
    fs::create_dir_all(&install).unwrap();
    fs::create_dir_all(&staging).unwrap();

    let bundle_files = [
        ("seiri.exe", b"v1-seiri".as_slice(), b"v2-seiri".as_slice()),
        (
            "seiri-update-helper.exe",
            b"v1-helper".as_slice(),
            b"v2-helper".as_slice(),
        ),
        (
            "seiri-tagger-worker.exe",
            b"v1-worker".as_slice(),
            b"v2-worker".as_slice(),
        ),
        ("DirectML.dll", b"v1-dml".as_slice(), b"v2-dml".as_slice()),
        (
            "THIRD-PARTY-NOTICES.md",
            b"v1-notices".as_slice(),
            b"v2-notices".as_slice(),
        ),
        ("LICENSE", b"v1-lic".as_slice(), b"v2-lic".as_slice()),
        (
            "README.md",
            b"v1-readme".as_slice(),
            b"v2-readme".as_slice(),
        ),
    ];

    for (name, old_bytes, new_bytes) in bundle_files {
        fs::write(install.join(name), old_bytes).unwrap();
        fs::write(staging.join(name), new_bytes).unwrap();
    }

    let swapped = seiri_update_helper::swap_staged_files(&install, &staging).unwrap();
    assert_eq!(swapped.len(), bundle_files.len());
    for (name, _, new_bytes) in bundle_files {
        assert_eq!(fs::read(install.join(name)).unwrap(), new_bytes);
        assert!(!install.join(format!("{name}.old")).exists());
    }

    // Now simulate a failed swap where `zzz_parent` is an existing file on disk while staging
    // expects `zzz_parent/child.txt` directory, forcing rollback of every earlier swapped file.
    fs::write(install.join("zzz_parent"), b"file-not-dir").unwrap();
    fs::create_dir_all(staging.join("zzz_parent")).unwrap();
    fs::write(staging.join("zzz_parent").join("child.txt"), b"fail").unwrap();
    for (name, old_bytes, _) in bundle_files {
        fs::write(staging.join(name), old_bytes).unwrap();
    }
    let err = seiri_update_helper::swap_staged_files(&install, &staging).unwrap_err();
    assert!(err.contains("rolled back"), "unexpected error: {err}");
    for (name, _, new_bytes) in bundle_files {
        assert_eq!(
            fs::read(install.join(name)).unwrap(),
            new_bytes,
            "{name} was not rolled back cleanly"
        );
        assert!(!install.join(format!("{name}.old")).exists());
    }

    let _ = fs::remove_dir_all(root);
}
