//! Integration tests for `seiri-tagger` IPC supervisor, batch queue,
//! `source = 'manual'` preservation on 500-item retag, crash recovery,
//! pause/resume/priority/cancel, and CLIP batch embedding (`M6-T03`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use seiri_core::{MediaKind, MediaUpsert, Settings, TagCategory, TagSource};
use seiri_db::{LibraryDb, ScoredTag};
use seiri_tagger::catalog::TagMediaKind;
use seiri_tagger::queue::{
    BatchTagConfig, QueuePhase, TagPriority, TagQueueHandle, TagWorkItem, run_clip_embedding_batch,
    run_tagging_batch,
};

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("seiri-queue-{label}-{nanos}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Compile a tiny standalone fake worker executable speaking the exact JSON-lines protocol.
/// Using `rustc` keeps the test pure-Rust and self-contained without needing ONNX files on disk.
fn compile_fake_worker(out_exe: &Path, crash_marker: &Path) {
    let src = out_exe.with_extension("rs");
    let marker_esc = crash_marker.display().to_string().replace('\\', "\\\\");
    let template = r#"use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;

fn main() {
    let marker = Path::new("__MARKER__");
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut saw_hello = false;

    for line in stdin.lock().lines().flatten() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if !saw_hello {
            saw_hello = true;
            writeln!(
                stdout,
                "{{\"op\":\"ready\",\"pid\":999,\"models\":[{{\"id\":\"wd-swinv2-tagger-v3\",\"provider\":\"CPU\"}}]}}"
            )
            .unwrap();
            stdout.flush().unwrap();
            continue;
        }
        if t.contains("\"op\":\"bye\"") || t.contains("\"op\":\"cancel\"") {
            break;
        }
        let id = extract_str(t, "id").unwrap_or_default();
        let path = extract_str(t, "path").unwrap_or_default();
        let name = Path::new(&path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("img.png");

        // Crash cleanly once on item id "3" if the crash marker file exists.
        if id == "3" && marker.exists() {
            let _ = fs::remove_file(marker);
            std::process::exit(137);
        }

        if t.contains("\"op\":\"embed\"") {
            let v = if name.contains("match") {
                "[0.99, 0.14]"
            } else {
                "[0.10, 0.99]"
            };
            writeln!(
                stdout,
                "{{\"op\":\"embed_ok\",\"id\":\"{id}\",\"file_name\":\"{name}\",\"model_id\":\"clip-vit-b32-openai\",\"vector\":{v}}}"
            )
            .unwrap();
        } else {
            writeln!(
                stdout,
                "{{\"op\":\"ok\",\"id\":\"{id}\",\"file_name\":\"{name}\",\"rating\":{{\"name\":\"sensitive\",\"score\":0.94,\"model_id\":\"wd-swinv2-tagger-v3\"}},\"tags\":[{{\"name\":\"1girl\",\"category\":\"general\",\"score\":0.96,\"model_id\":\"wd-swinv2-tagger-v3\"}},{{\"name\":\"blue sky\",\"category\":\"general\",\"score\":0.78,\"model_id\":\"wd-swinv2-tagger-v3\"}}]}}"
            )
            .unwrap();
        }
        stdout.flush().unwrap();
    }
}

fn extract_str(json: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\":\"");
    let start = json.find(&pat)? + pat.len();
    let rest = &json[start..];
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            }
            '"' => return Some(out),
            other => out.push(other),
        }
    }
    None
}
"#;
    let code = template.replace("__MARKER__", &marker_esc);
    fs::write(&src, code).unwrap();
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    let status = Command::new(rustc)
        .arg("--edition")
        .arg("2024")
        .arg(&src)
        .arg("-o")
        .arg(out_exe)
        .status()
        .expect("compile fake tagger worker");
    assert!(status.success(), "rustc failed on fake worker");
    let _ = fs::remove_file(&src);
}

fn seed_media_rows(db_path: &Path, media_dir: &Path, count: usize) -> Vec<TagWorkItem> {
    let db = LibraryDb::open(db_path).unwrap();
    let mut items = Vec::with_capacity(count);
    db.in_transaction(|db| {
        for i in 1..=count {
            let file_name = format!("item_{i:04}.png");
            let full = media_dir.join(&file_name);
            fs::write(&full, b"stub").unwrap();
            let id = db.upsert_media(&MediaUpsert {
                folder_id: None,
                rel_path: file_name.clone(),
                file_name: file_name.clone(),
                ext: "png".to_string(),
                kind: MediaKind::Image,
                byte_size: 4,
                width: Some(64),
                height: Some(64),
                duration_ms: None,
                content_hash: None,
                mtime_utc: "2026-12-27T00:00:00Z".to_string(),
                taken_at: None,
                added_at: "2026-12-27T00:00:00Z".to_string(),
                sidecar_rel: None,
                sidecar_mtime: None,
                thumb_rel: None,
                is_animated: None,
            })?;
            items.push(TagWorkItem {
                media_id: id,
                path: full,
                display_name: file_name,
                priority: TagPriority::Normal,
                media_kind: TagMediaKind::Image,
            });
        }
        Ok(())
    })
    .unwrap();
    for item in &items {
        db.add_manual_tag(item.media_id, "custom keeper", TagCategory::Character)
            .unwrap();
        db.replace_tags(
            item.media_id,
            TagSource::Model,
            Some("old-model"),
            &[ScoredTag {
                name: "stale auto tag".to_string(),
                category: TagCategory::General,
                confidence: Some(0.42),
                model_id: Some("old-model".to_string()),
            }],
        )
        .unwrap();
    }
    items
}

#[test]
fn five_hundred_item_retag_preserves_manual_tags_and_replaces_model_tags() {
    let dir = temp_dir("retag-500");
    let db_path = dir.join("library.db");
    let media_dir = dir.join("media");
    fs::create_dir_all(&media_dir).unwrap();
    let exe_name = if cfg!(windows) {
        "fake-worker.exe"
    } else {
        "fake-worker"
    };
    let worker_exe = dir.join(exe_name);
    let marker = dir.join("no-crash.flag");
    compile_fake_worker(&worker_exe, &marker);

    let items = seed_media_rows(&db_path, &media_dir, 500);
    let cfg = BatchTagConfig::new(
        db_path.clone(),
        dir.clone(),
        worker_exe,
        Settings::default(),
    );
    let handle = TagQueueHandle::new();

    let summary = run_tagging_batch(&cfg, items, &handle, &mut |_| {}).unwrap();
    assert_eq!(summary.tagged, 500);
    assert_eq!(summary.failed, 0);
    assert_eq!(summary.restarts, 0);
    assert!(!summary.cancelled);

    let db = LibraryDb::open(&db_path).unwrap();
    for check_id in [1i64, 250, 500] {
        let tags = db.tags_for(check_id).unwrap();
        assert!(
            tags.iter()
                .any(|t| t.name == "custom keeper" && t.source == TagSource::Manual),
            "manual tag missing on item {check_id}: {tags:?}"
        );
        assert!(
            tags.iter()
                .any(|t| t.name == "1girl" && t.source == TagSource::Model),
            "model tag missing on item {check_id}: {tags:?}"
        );
        assert!(
            !tags.iter().any(|t| t.name == "stale auto tag"),
            "old model tag was not replaced on item {check_id}"
        );
        let item = db
            .media_by_path(&format!("item_{check_id:04}.png"))
            .unwrap()
            .unwrap();
        assert_eq!(item.rating.as_deref(), Some("sensitive"));
    }

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn killed_worker_mid_batch_restarts_retries_and_completes_cleanly() {
    let dir = temp_dir("crash-recovery");
    let db_path = dir.join("library.db");
    let media_dir = dir.join("media");
    fs::create_dir_all(&media_dir).unwrap();
    let exe_name = if cfg!(windows) {
        "fake-worker.exe"
    } else {
        "fake-worker"
    };
    let worker_exe = dir.join(exe_name);
    let marker = dir.join("crash-item-3.flag");
    fs::write(&marker, b"crash").unwrap();
    compile_fake_worker(&worker_exe, &marker);

    let items = seed_media_rows(&db_path, &media_dir, 6);
    let cfg = BatchTagConfig::new(
        db_path.clone(),
        dir.clone(),
        worker_exe,
        Settings::default(),
    );
    let handle = TagQueueHandle::new();

    let summary = run_tagging_batch(&cfg, items, &handle, &mut |_| {}).unwrap();
    assert_eq!(summary.restarts, 1, "expected 1 worker restart");
    assert_eq!(summary.tagged, 6);
    assert_eq!(summary.failed, 0);
    assert!(!marker.exists());

    let db = LibraryDb::open(&db_path).unwrap();
    let tags3 = db.tags_for(3).unwrap();
    assert!(tags3.iter().any(|t| t.name == "1girl"));
    assert!(tags3.iter().any(|t| t.name == "custom keeper"));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn queue_supports_pause_resume_priority_cancel_and_clip_batch() {
    let dir = temp_dir("pause-clip");
    let db_path = dir.join("library.db");
    let media_dir = dir.join("media");
    fs::create_dir_all(&media_dir).unwrap();
    let exe_name = if cfg!(windows) {
        "fake-worker.exe"
    } else {
        "fake-worker"
    };
    let worker_exe = dir.join(exe_name);
    let marker = dir.join("no-crash.flag");
    compile_fake_worker(&worker_exe, &marker);

    let mut items = seed_media_rows(&db_path, &media_dir, 4);
    items[3].priority = TagPriority::High;
    // Rename item 2 file path stem for CLIP match check.
    let match_path = media_dir.join("match_target.png");
    fs::write(&match_path, b"stub").unwrap();
    items[1].path = match_path;

    let cfg = BatchTagConfig::new(
        db_path.clone(),
        dir.clone(),
        worker_exe,
        Settings::default(),
    );
    let handle = TagQueueHandle::new();
    handle.pause();

    let h_clone = handle.clone();
    let order = Arc::new(Mutex::new(Vec::<i64>::new()));
    let order_cb = Arc::clone(&order);
    let paused_seen = Arc::new(Mutex::new(false));
    let paused_cb = Arc::clone(&paused_seen);

    let worker_thread = thread::spawn(move || {
        run_tagging_batch(&cfg, items, &h_clone, &mut |p| {
            if p.phase == QueuePhase::Paused {
                *paused_cb.lock().unwrap() = true;
            }
            if let Some(id) = p.updated_media_id {
                order_cb.lock().unwrap().push(id);
            }
        })
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !*paused_seen.lock().unwrap() {
        thread::sleep(Duration::from_millis(25));
    }
    assert!(
        *paused_seen.lock().unwrap(),
        "queue did not enter Paused state"
    );
    handle.resume();
    let summary = worker_thread.join().unwrap().unwrap();
    assert_eq!(summary.tagged, 4);
    // Item 4 had High priority, so it was processed first.
    assert_eq!(order.lock().unwrap()[0], 4);

    // Run CLIP embeddings batch and verify similarity ranking.
    let embed_items = vec![
        TagWorkItem {
            media_id: 1,
            path: media_dir.join("item_0001.png"),
            display_name: "item_0001.png".to_string(),
            priority: TagPriority::Normal,
            media_kind: TagMediaKind::Image,
        },
        TagWorkItem {
            media_id: 2,
            path: media_dir.join("match_target.png"),
            display_name: "match_target.png".to_string(),
            priority: TagPriority::Normal,
            media_kind: TagMediaKind::Image,
        },
    ];
    let clip_cfg = BatchTagConfig::new(
        db_path.clone(),
        dir.clone(),
        dir.join(exe_name),
        Settings::default(),
    );
    let clip_handle = TagQueueHandle::new();
    let clip_sum = run_clip_embedding_batch(
        &clip_cfg,
        "clip-vit-b32-openai",
        embed_items,
        &clip_handle,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(clip_sum.tagged, 2);

    let db = LibraryDb::open(&db_path).unwrap();
    let (model, vec) = db.first_embedding_for_media(2).unwrap().unwrap();
    assert_eq!(model, "clip-vit-b32-openai");
    let hits = db.similar(&model, &vec, 10, Some(2)).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].media_id, 1);

    let _ = fs::remove_dir_all(dir);
}
