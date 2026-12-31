//! M8-T02 Performance & Memory Audit on a synthetic 100k-item library.
//!
//! Measures:
//! 1. Cold SQLite open + initial gallery query time (100k items)
//! 2. River, Grid, and Masonry layout + sort/group latency (100k items)
//! 3. `BoundedImageLru` GPU memory ceiling enforcement (100k scroll)
//! 4. `ThumbDisk` 512 MiB default cap verification & bounded eviction
//! 5. `seiri-tagger` batch queue throughput over IPC + SQLite

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use seiri_app::gallery_layout::GalleryLayout;
use seiri_app::library::query_snapshot;
use seiri_app::state::{GroupMode, NavSection, SortDir, SortKey, TabState, sort_and_group_items};
use seiri_app::thumb_cache::{BoundedImageLru, ThumbCacheKey, budget_bytes_from_mb};
use seiri_core::{
    GalleryLayoutMode, MediaItem, MediaKind, MediaUpsert, Settings, TagCategory, TagSource,
    parse_query,
};
use seiri_db::{LibraryDb, ScoredTag};
use seiri_media::{RgbaThumb, ThumbDisk, ThumbKey};
use seiri_tagger::catalog::TagMediaKind;
use seiri_tagger::queue::{
    BatchTagConfig, QueuePhase, TagPriority, TagQueueHandle, TagWorkItem, run_tagging_batch,
};

fn scratch_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("seiri-perf-{label}-{nanos}"));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn synthetic_media_items(n: usize) -> Vec<MediaItem> {
    let ratings = [
        Some("general"),
        Some("sensitive"),
        Some("questionable"),
        Some("explicit"),
        None,
    ];
    (1..=n)
        .map(|i| {
            let year = 2020 + (i % 7);
            let month = 1 + (i % 12);
            let day = 1 + (i % 28);
            let ts = format!("{year:04}-{month:02}-{day:02}T12:00:00Z");
            let is_vid = i % 10 == 0;
            MediaItem {
                id: i as i64,
                folder_id: Some(1),
                rel_path: format!("sub/{year:04}/img_{i:06}.png"),
                file_name: format!("img_{i:06}.png"),
                ext: if is_vid { "mp4" } else { "png" }.to_string(),
                kind: if is_vid {
                    MediaKind::Video
                } else {
                    MediaKind::Image
                },
                byte_size: 100_000 + (i as i64 * 17) % 5_000_000,
                width: Some(800 + ((i * 37) % 1600) as i32),
                height: Some(600 + ((i * 53) % 1400) as i32),
                duration_ms: is_vid.then_some(12_000),
                content_hash: None,
                mtime_utc: ts.clone(),
                taken_at: Some(ts.clone()),
                added_at: ts,
                is_favorite: i % 8 == 0,
                is_missing: false,
                sidecar_rel: None,
                sidecar_mtime: None,
                tag_count: (i % 16) as i32,
                tagged_at: None,
                thumb_rel: None,
                rating: ratings[i % ratings.len()].map(str::to_string),
                tag_error: None,
                color_bucket: Some("blue".to_string()),
            }
        })
        .collect()
}

fn compile_fast_mock_worker(out_exe: &Path) {
    let src = out_exe.with_extension("rs");
    let code = r#"use std::io::{self, BufRead, Write};
use std::path::Path;

fn main() {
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
                "{{\"op\":\"ready\",\"pid\":101,\"models\":[{{\"id\":\"wd-swinv2-tagger-v3\",\"provider\":\"CPU\"}}]}}"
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
        writeln!(
            stdout,
            "{{\"op\":\"ok\",\"id\":\"{id}\",\"file_name\":\"{name}\",\"rating\":{{\"name\":\"general\",\"score\":0.92,\"model_id\":\"wd-swinv2-tagger-v3\"}},\"tags\":[{{\"name\":\"1girl\",\"category\":\"general\",\"score\":0.95,\"model_id\":\"wd-swinv2-tagger-v3\"}},{{\"name\":\"solo\",\"category\":\"general\",\"score\":0.89,\"model_id\":\"wd-swinv2-tagger-v3\"}}]}}"
        )
        .unwrap();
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
    fs::write(&src, code).unwrap();
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    let status = Command::new(rustc)
        .arg("-O")
        .arg(&src)
        .arg("-o")
        .arg(out_exe)
        .status()
        .expect("compile mock worker");
    assert!(status.success(), "mock worker compile failed");
}

#[test]
fn audit_100k_db_sort_group_layouts_and_caches() {
    let dir = scratch_dir("100k");
    let db_path = dir.join("library.db");
    let root_dir = dir.join("photos");
    fs::create_dir_all(&root_dir).unwrap();
    let root_str = root_dir.display().to_string();

    const N: usize = 100_000;
    {
        let db = LibraryDb::open(&db_path).unwrap();
        db.in_transaction(|db| {
            let fid = db.upsert_folder(&root_str, Some("Photos"))?;
            let ratings = ["general", "sensitive", "questionable", "explicit"];
            let base_tags_a = [
                ScoredTag {
                    name: "1girl".to_string(),
                    category: TagCategory::General,
                    confidence: Some(0.95),
                    model_id: None,
                },
                ScoredTag {
                    name: "hatsune miku".to_string(),
                    category: TagCategory::Character,
                    confidence: Some(0.91),
                    model_id: None,
                },
                ScoredTag {
                    name: "black shirt".to_string(),
                    category: TagCategory::General,
                    confidence: Some(0.88),
                    model_id: None,
                },
            ];
            let base_tags_b = [
                ScoredTag {
                    name: "1girl".to_string(),
                    category: TagCategory::General,
                    confidence: Some(0.95),
                    model_id: None,
                },
                ScoredTag {
                    name: "white shirt".to_string(),
                    category: TagCategory::General,
                    confidence: Some(0.86),
                    model_id: None,
                },
            ];
            for i in 1..=N {
                let year = 2020 + (i % 7);
                let month = 1 + (i % 12);
                let day = 1 + (i % 28);
                let ts = format!("{year:04}-{month:02}-{day:02}T12:00:00Z");
                let is_vid = i % 10 == 0;
                let id = db.upsert_media(&MediaUpsert {
                    folder_id: Some(fid),
                    rel_path: format!("{year:04}/img_{i:06}.png"),
                    file_name: format!("img_{i:06}.png"),
                    ext: if is_vid { "mp4" } else { "png" }.to_string(),
                    kind: if is_vid {
                        MediaKind::Video
                    } else {
                        MediaKind::Image
                    },
                    byte_size: 100_000 + (i as i64 * 17) % 5_000_000,
                    width: Some(800 + ((i * 37) % 1600) as i32),
                    height: Some(600 + ((i * 53) % 1400) as i32),
                    duration_ms: is_vid.then_some(12_000),
                    content_hash: None,
                    mtime_utc: ts.clone(),
                    taken_at: Some(ts.clone()),
                    added_at: ts,
                    sidecar_rel: None,
                    sidecar_mtime: None,
                    thumb_rel: None,
                    is_animated: None,
                })?;
                if i % 5 != 0 {
                    db.set_rating(id, Some(ratings[i % ratings.len()]))?;
                }
                if i <= 2_500 {
                    let tags: &[ScoredTag] = if i % 2 == 0 {
                        &base_tags_a
                    } else {
                        &base_tags_b
                    };
                    db.replace_tags(id, TagSource::Sidecar, None, tags)?;
                }
            }
            Ok(())
        })
        .unwrap();
    }

    // 1. Cold DB open + initial 100k gallery query + complex MediaQuery search
    let t_open = Instant::now();
    let db = LibraryDb::open(&db_path).unwrap();
    let open_ms = t_open.elapsed().as_secs_f64() * 1000.0;

    let mut settings = Settings::default();
    settings.library.roots.push(root_str);
    let tab = TabState::new(1, NavSection::AllMedia, GalleryLayoutMode::River);

    let t_q = Instant::now();
    let snap = query_snapshot(&db_path, &settings, &tab).unwrap();
    let initial_query_ms = t_q.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(snap.total_matching, N);

    let t_complex = Instant::now();
    let expr = parse_query("character:hatsune_miku (black_shirt OR white_shirt) -rating:explicit");
    let complex_hits = db.search(&expr, 100_000, 0).unwrap();
    let complex_ms = t_complex.elapsed().as_secs_f64() * 1000.0;
    assert!(!complex_hits.is_empty());
    drop(db);

    // 2. Sort / Group / Layout latency (100k items)
    let items = synthetic_media_items(N);
    let folders = HashMap::from([(1_i64, "Photos".to_string())]);
    let t_sg = Instant::now();
    let grouped = sort_and_group_items(
        items,
        SortKey::Name,
        SortDir::Asc,
        GroupMode::Month,
        &folders,
    );
    let sort_group_ms = t_sg.elapsed().as_secs_f64() * 1000.0;

    let empty_collapsed = HashSet::new();
    let t_river = Instant::now();
    let river = GalleryLayout::build(
        &grouped,
        &empty_collapsed,
        GalleryLayoutMode::River,
        1280.0,
        180.0,
    );
    let river_ms = t_river.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(river.ordered_ids.len(), N);

    let t_grid = Instant::now();
    let grid = GalleryLayout::build(
        &grouped,
        &empty_collapsed,
        GalleryLayoutMode::Grid,
        1280.0,
        180.0,
    );
    let grid_ms = t_grid.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(grid.ordered_ids.len(), N);

    let t_masonry = Instant::now();
    let masonry = GalleryLayout::build(
        &grouped,
        &empty_collapsed,
        GalleryLayoutMode::Masonry,
        1280.0,
        180.0,
    );
    let masonry_ms = t_masonry.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(masonry.ordered_ids.len(), N);

    // 3. BoundedImageLru GPU memory ceiling enforcement (100k scroll @ 128 MiB budget)
    let budget = budget_bytes_from_mb(128);
    assert_eq!(budget, 128 * 1024 * 1024);
    let per_tex_bytes = 256 * 256 * 4; // 256 KiB (~512 textures max live)
    let mut lru: BoundedImageLru<usize> = BoundedImageLru::new(budget);
    let mut dropped = 0usize;
    let t_lru = Instant::now();
    for id in 1..=N as i64 {
        let key = ThumbCacheKey::new(id, 4096, 256);
        let ev = lru.insert_ready(key, id as usize, per_tex_bytes);
        dropped += ev.len();
    }
    let lru_ms = t_lru.elapsed().as_secs_f64() * 1000.0;
    let stats = lru.stats();
    assert!(stats.max_observed_bytes <= budget);
    assert_eq!(dropped + stats.ready_count, N);
    let remaining = lru.clear();
    assert_eq!(dropped + remaining.len(), N);

    // 4. ThumbDisk 512 MiB default cap & eviction behavior
    assert_eq!(ThumbDisk::DEFAULT_LIMIT_BYTES, 512 * 1024 * 1024);
    let disk_dir = dir.join("thumbs");
    let disk_cap = 32 * 1024;
    let disk = ThumbDisk::new(&disk_dir, disk_cap);
    let pixels = vec![128_u8; 64 * 64 * 4];
    let thumb = RgbaThumb {
        width: 64,
        height: 64,
        pixels,
    };
    let t_disk = Instant::now();
    for i in 0..80_u64 {
        let key = ThumbKey {
            path: format!("disk-{i}"),
            byte_size: i + 1,
            mtime_utc: "2026-01-01T00:00:00Z".to_string(),
            edge_px: 128,
        };
        let _ = disk.store(&key, &thumb).unwrap();
    }
    let disk_stats = disk.stats();
    let disk_ms = t_disk.elapsed().as_secs_f64() * 1000.0;
    assert!(disk_stats.bytes <= disk_cap);

    // 5. Tagger queue throughput (1,000 items via worker IPC + SQLite)
    let worker_name = if cfg!(windows) {
        "mock-worker-perf.exe"
    } else {
        "mock-worker-perf"
    };
    let worker_exe = dir.join(worker_name);
    compile_fast_mock_worker(&worker_exe);

    let queue_db_path = dir.join("queue.db");
    let q_items: Vec<TagWorkItem> = {
        let qdb = LibraryDb::open(&queue_db_path).unwrap();
        let mut list = Vec::with_capacity(1_000);
        qdb.in_transaction(|db| {
            let fid = db.upsert_folder(&dir.display().to_string(), None)?;
            for i in 0..1_000_usize {
                let rel = format!("q_{i:04}.png");
                let id = db.upsert_media(&MediaUpsert {
                    folder_id: Some(fid),
                    rel_path: rel.clone(),
                    file_name: rel.clone(),
                    ext: "png".to_string(),
                    kind: MediaKind::Image,
                    byte_size: 100,
                    width: Some(128),
                    height: Some(128),
                    duration_ms: None,
                    content_hash: None,
                    mtime_utc: "2026-01-01T00:00:00Z".to_string(),
                    taken_at: None,
                    added_at: "2026-01-01T00:00:00Z".to_string(),
                    sidecar_rel: None,
                    sidecar_mtime: None,
                    thumb_rel: None,
                    is_animated: None,
                })?;
                list.push(TagWorkItem {
                    media_id: id,
                    path: dir.join(&rel),
                    display_name: rel,
                    priority: TagPriority::Normal,
                    media_kind: TagMediaKind::Image,
                });
            }
            Ok(())
        })
        .unwrap();
        list
    };

    let handle = TagQueueHandle::new();
    let cfg = BatchTagConfig::new(queue_db_path, dir.clone(), worker_exe, Settings::default());
    let last_phase = Arc::new(Mutex::new(QueuePhase::Loading));
    let lp = Arc::clone(&last_phase);
    let t_tag = Instant::now();
    let summary = run_tagging_batch(&cfg, q_items, &handle, &mut |prog| {
        if let Ok(mut g) = lp.lock() {
            *g = prog.phase;
        }
    })
    .unwrap();
    let tag_ms = t_tag.elapsed().as_secs_f64() * 1000.0;
    let throughput = (summary.tagged as f64) / (tag_ms / 1000.0);
    assert_eq!(summary.tagged, 1_000);
    assert_eq!(summary.failed, 0);
    assert_eq!(*last_phase.lock().unwrap(), QueuePhase::Done);

    println!(
        "M8-T02_AUDIT mode={} N={N} cold_open_ms={open_ms:.2} initial_100k_query_ms={initial_query_ms:.2} \
         complex_query_ms={complex_ms:.2} sort_group_100k_ms={sort_group_ms:.2} river_100k_ms={river_ms:.2} \
         grid_100k_ms={grid_ms:.2} masonry_100k_ms={masonry_ms:.2} gpu_lru_100k_ms={lru_ms:.2} \
         gpu_max_mb={:.2} gpu_evictions={} disk_evict_ms={disk_ms:.2} disk_bytes={} \
         tagger_1k_ms={tag_ms:.2} tagger_items_per_sec={throughput:.1}",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        stats.max_observed_bytes as f64 / (1024.0 * 1024.0),
        stats.total_evictions,
        disk_stats.bytes,
    );

    let _ = fs::remove_dir_all(&dir);
}
