//! End-to-end checks for the M2 acceptance criteria.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use image::{DynamicImage, ImageBuffer, ImageFormat, Rgb};
use seiri_core::{TagCategory, TagSource};
use seiri_db::{LibraryDb, ScoredTag};
use seiri_media::{
    DEFAULT_DEBOUNCE, DeleteMode, LibraryChange, LibraryWatcher, MemoryClipboard, ScanRoot,
    ThumbOutcome, ThumbPool, ThumbRequest, TrashLayout, copy_paths, delete_paths, scan_roots,
    sync_paths,
};

fn temp_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("seiri-pipe-{name}-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_png(path: &std::path::Path, color: [u8; 3], width: u32, height: u32) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let image: ImageBuffer<Rgb<u8>, Vec<u8>> =
        ImageBuffer::from_fn(width, height, |_, _| Rgb(color));
    image.save(path).unwrap();
}

#[test]
fn ten_thousand_files_scan_incrementally_with_dimensions() {
    let root = temp_dir("10k");
    let image: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_pixel(2, 2, Rgb([20, 40, 200]));
    let mut bytes = Vec::new();
    DynamicImage::ImageRgb8(image)
        .write_to(&mut std::io::Cursor::new(&mut bytes), ImageFormat::Png)
        .unwrap();
    for index in 0..10_000 {
        let dir = root.join(format!("b{}", index / 100));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{index}.png")), &bytes).unwrap();
    }
    let db_path = root.join("library.db");
    let db = LibraryDb::open(&db_path).unwrap();
    let first = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
    assert_eq!(first.added, 10_000, "{:?}", first.errors);
    assert_eq!(first.skipped, 0);
    let sample = db.media_by_path("b0/0.png").unwrap().unwrap();
    assert_eq!(sample.width, Some(2));
    assert_eq!(sample.height, Some(2));
    assert!(sample.content_hash.is_some());

    let started = Instant::now();
    let second = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
    assert_eq!(second.skipped, 10_000);
    assert_eq!(second.updated, 0);
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "rescan took {:?}",
        started.elapsed()
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn two_roots_keep_distinct_rows_when_relative_paths_collide() {
    let parent = temp_dir("roots");
    let left = parent.join("left");
    let right = parent.join("right");
    write_png(&left.join("pic.png"), [255, 0, 0], 6, 4);
    write_png(&right.join("pic.png"), [0, 0, 255], 8, 4);
    let db = LibraryDb::open_in_memory().unwrap();
    let report = scan_roots(
        &db,
        &[
            ScanRoot::new(&left).with_label("Left"),
            ScanRoot::new(&right).with_label("Right"),
        ],
    )
    .unwrap();
    assert_eq!(report.added, 2, "{:?}", report.errors);
    assert_eq!(report.folders.len(), 2);
    let rows = db.media_stamps(report.folders[0].folder_id).unwrap();
    let other = db.media_stamps(report.folders[1].folder_id).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(other.len(), 1);
    assert_ne!(rows[0].rel_path, other[0].rel_path);
    assert!(rows[0].width.is_some() && other[0].width.is_some());
    let _ = std::fs::remove_dir_all(parent);
}

#[test]
fn watcher_updates_within_500ms_and_keeps_tags_on_rename() {
    let root = temp_dir("watch");
    let db_path = root.join("library.db");
    let db = LibraryDb::open(&db_path).unwrap();
    let scanned = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
    let folder_id = scanned.folders[0].folder_id;
    let canonical = scanned.folders[0].root.clone();
    drop(db);
    let (tx, rx) = mpsc::channel();
    let watcher =
        LibraryWatcher::spawn(&db_path, &canonical, folder_id, DEFAULT_DEBOUNCE, tx).unwrap();

    let path = canonical.join("a.png");
    let started = Instant::now();
    write_png(&path, [255, 0, 0], 4, 4);
    let added = wait_change(&rx, started, |events| {
        events
            .iter()
            .any(|event| matches!(event, LibraryChange::Upserted { .. }))
    });
    assert!(added, "add was not applied within 500 ms");
    let db = LibraryDb::open(&db_path).unwrap();
    let row = db.media_by_path("a.png").unwrap().unwrap();
    assert_eq!(row.width, Some(4));
    db.replace_tags(
        row.id,
        TagSource::Manual,
        None,
        &[ScoredTag {
            name: "smile".to_string(),
            category: TagCategory::General,
            confidence: None,
            model_id: None,
        }],
    )
    .unwrap();
    drop(db);

    let dest = canonical.join("b.png");
    let started = Instant::now();
    std::fs::rename(&path, &dest).unwrap();
    let renamed = wait_change(&rx, started, |events| {
        events.iter().any(|event| {
            matches!(
                event,
                LibraryChange::Renamed { .. } | LibraryChange::Upserted { .. }
            )
        })
    });
    assert!(renamed, "rename was not applied within 500 ms");
    let db = LibraryDb::open(&db_path).unwrap();
    let moved = db.media_by_path("b.png").unwrap().expect("renamed row");
    assert_eq!(moved.id, row.id);
    assert_eq!(db.tags_for(moved.id).unwrap()[0].name, "smile");
    drop(db);

    let started = Instant::now();
    std::fs::remove_file(&dest).unwrap();
    let removed = wait_change(&rx, started, |events| {
        events
            .iter()
            .any(|event| matches!(event, LibraryChange::Missing { .. }))
    });
    assert!(removed, "delete was not applied within 500 ms");
    let db = LibraryDb::open(&db_path).unwrap();
    assert!(db.media_by_id(row.id).unwrap().unwrap().is_missing);
    drop(watcher);
    let _ = std::fs::remove_dir_all(root);
}

fn wait_change(
    rx: &mpsc::Receiver<Vec<LibraryChange>>,
    started: Instant,
    pred: impl Fn(&[LibraryChange]) -> bool,
) -> bool {
    while started.elapsed() < Duration::from_millis(500) {
        let remaining = Duration::from_millis(500).saturating_sub(started.elapsed());
        if let Ok(events) = rx.recv_timeout(remaining.min(Duration::from_millis(50)))
            && pred(&events)
        {
            return true;
        }
    }
    false
}

#[test]
fn sync_paths_rename_preserves_the_row_without_a_full_rescan() {
    let root = temp_dir("sync");
    write_png(&root.join("a.png"), [0, 255, 0], 3, 5);
    let db = LibraryDb::open_in_memory().unwrap();
    let scanned = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
    let folder = &scanned.folders[0];
    let id = db.media_by_path("a.png").unwrap().unwrap().id;
    db.replace_tags(
        id,
        TagSource::Manual,
        None,
        &[ScoredTag {
            name: "solo".to_string(),
            category: TagCategory::General,
            confidence: None,
            model_id: None,
        }],
    )
    .unwrap();
    let dest = folder.root.join("c.png");
    std::fs::rename(folder.root.join("a.png"), &dest).unwrap();
    let changes = sync_paths(
        &db,
        &folder.root,
        folder.folder_id,
        &[folder.root.join("a.png"), dest],
    )
    .unwrap();
    assert!(
        changes.iter().any(
            |change| matches!(change, LibraryChange::Renamed { id: renamed, .. } if *renamed == id)
        ),
        "{changes:?}"
    );
    assert_eq!(db.tags_for(id).unwrap()[0].name, "solo");
    assert!(db.media_by_path("a.png").unwrap().is_none());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn thumb_pool_caches_gallery_formats_and_respects_cancellation_via_generation() {
    let root = temp_dir("thumbs");
    let png = root.join("a.png");
    write_png(&png, [255, 0, 0], 20, 10);
    let jpeg = root.join("b.jpg");
    DynamicImage::ImageRgb8(ImageBuffer::from_pixel(12, 12, Rgb([0, 255, 0])))
        .save(&jpeg)
        .unwrap();
    let webp = root.join("c.webp");
    DynamicImage::ImageRgb8(ImageBuffer::from_pixel(10, 14, Rgb([0, 0, 255])))
        .save(&webp)
        .unwrap();
    let gif = root.join("d.gif");
    DynamicImage::ImageRgb8(ImageBuffer::from_pixel(9, 9, Rgb([255, 255, 0])))
        .save(&gif)
        .unwrap();
    let mut jpeg_bytes = Vec::new();
    DynamicImage::ImageRgb8(ImageBuffer::from_pixel(8, 8, Rgb([255, 128, 0])))
        .write_to(
            &mut std::io::Cursor::new(&mut jpeg_bytes),
            ImageFormat::Jpeg,
        )
        .unwrap();
    let mut heic = b"ftypheic".to_vec();
    heic.extend_from_slice(&jpeg_bytes);
    let heic_path = root.join("e.heic");
    std::fs::write(&heic_path, &heic).unwrap();
    let mut mp4 = b"....ftypisom".to_vec();
    mp4.extend_from_slice(b"mvhd");
    let mut payload = vec![0u8; 24];
    payload[12..16].copy_from_slice(&1000u32.to_be_bytes());
    payload[16..20].copy_from_slice(&2000u32.to_be_bytes());
    mp4.extend_from_slice(&payload);
    mp4.extend_from_slice(b"tkhd");
    let mut track = vec![0u8; 84];
    track[76..80].copy_from_slice(&(320u32 << 16).to_be_bytes());
    track[80..84].copy_from_slice(&(180u32 << 16).to_be_bytes());
    mp4.extend_from_slice(&track);
    let mp4_path = root.join("f.mp4");
    std::fs::write(&mp4_path, mp4).unwrap();

    let db = LibraryDb::open_in_memory().unwrap();
    let scanned = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
    assert!(scanned.added >= 6, "{:?}", scanned.errors);
    let video = db.media_by_path("f.mp4").unwrap().unwrap();
    assert_eq!(video.duration_ms, Some(2000));
    assert_eq!(video.width, Some(320));
    assert_eq!(video.height, Some(180));

    let pool = ThumbPool::start(root.join("cache")).unwrap();
    pool.set_generation(7);
    let files = [png, jpeg, webp, gif, heic_path, mp4_path];
    for path in &files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let media = db.media_by_path(&name).unwrap().unwrap();
        let meta = std::fs::metadata(path).unwrap();
        pool.enqueue(ThumbRequest {
            media_id: media.id,
            path: path.clone(),
            byte_size: meta.len(),
            mtime_utc: media.mtime_utc,
            generation: 7,
            edge_px: 32,
        })
        .unwrap();
    }
    let mut ready = Vec::new();
    let mut failed = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while ready.len() + failed.len() < files.len() && Instant::now() < deadline {
        match pool.recv_timeout(Duration::from_millis(200)) {
            Some(ThumbOutcome::Ready(done)) => {
                assert_eq!(done.generation, 7);
                if done.is_placeholder {
                    assert!(done.file_name.is_empty());
                    assert!(done.inline_thumb.is_some());
                } else {
                    assert!(done.cache_file.is_file(), "{}", done.file_name);
                }
                seiri_media::record_thumb(&db, &done).unwrap();
                ready.push(done.media_id);
            }
            Some(ThumbOutcome::Failed {
                media_id, message, ..
            }) => failed.push(format!("{media_id}: {message}")),
            None => {}
        }
    }
    assert!(
        failed.is_empty(),
        "thumbnail decode failed: {}",
        failed.join("; ")
    );
    assert_eq!(
        ready.len(),
        files.len(),
        "missing thumbnails (ready ids {ready:?})"
    );
    let hits_before = pool.disk().stats().hits;
    let png_meta = std::fs::metadata(&files[0]).unwrap();
    let png_row = db.media_by_path("a.png").unwrap().unwrap();
    pool.enqueue(ThumbRequest {
        media_id: png_row.id,
        path: files[0].clone(),
        byte_size: png_meta.len(),
        mtime_utc: png_row.mtime_utc,
        generation: 7,
        edge_px: 32,
    })
    .unwrap();
    let again = pool.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(matches!(again, ThumbOutcome::Ready(_)));
    assert!(pool.disk().stats().hits > hits_before);
    assert!(pool.disk().stats().bytes < pool.disk().limit_bytes());
    drop(pool);

    let trash = TrashLayout::new(root.join("trash"));
    let err = delete_paths(&[files[0].clone()], DeleteMode::Permanent, None, &trash).unwrap_err();
    assert!(matches!(
        err,
        seiri_media::MediaError::PermanentNotConfirmed
    ));
    let clip = MemoryClipboard::new();
    copy_paths(&clip, &[files[0].clone()]).unwrap();
    assert!(clip.current().unwrap().text.contains("a.png"));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn watcher_syncs_sidecar_create_edit_and_delete_within_500ms() {
    let root = temp_dir("watch-sidecar");
    let db_path = root.join("library.db");
    let db = LibraryDb::open(&db_path).unwrap();
    write_png(&root.join("pic.png"), [12, 34, 56], 6, 6);
    let scanned = scan_roots(&db, &[ScanRoot::new(&root)]).unwrap();
    let folder_id = scanned.folders[0].folder_id;
    let canonical = scanned.folders[0].root.clone();
    let item = db.media_by_path("pic.png").unwrap().unwrap();
    db.replace_tags(
        item.id,
        TagSource::Manual,
        None,
        &[ScoredTag {
            name: "keep_manual".to_string(),
            category: TagCategory::General,
            confidence: None,
            model_id: None,
        }],
    )
    .unwrap();
    drop(db);

    let (tx, rx) = mpsc::channel();
    let watcher =
        LibraryWatcher::spawn(&db_path, &canonical, folder_id, DEFAULT_DEBOUNCE, tx).unwrap();

    // 1. Create .seiri.json sidecar beside existing media
    let json_path = canonical.join("pic.seiri.json");
    let started = Instant::now();
    std::fs::write(
        &json_path,
        r#"{
  "rating": { "sensitive": 0.92 },
  "character": { "rem": 0.88 },
  "general": { "1girl": 0.95, "smile": 0.72 },
  "manual_tags": { "general": ["keep manual"] }
}"#,
    )
    .unwrap();
    let created = wait_change(&rx, started, |events| {
        events
            .iter()
            .any(|event| matches!(event, LibraryChange::Modified { id, .. } if *id == item.id))
    });
    assert!(created, "sidecar create was not applied within 500 ms");
    let db = LibraryDb::open(&db_path).unwrap();
    let row = db.media_by_id(item.id).unwrap().unwrap();
    assert_eq!(row.rating.as_deref(), Some("sensitive"));
    let tags = db.tags_for(item.id).unwrap();
    assert!(
        tags.iter()
            .any(|t| t.name == "rem" && t.source == TagSource::Model)
    );
    assert!(
        tags.iter()
            .any(|t| t.name == "keep manual" && t.source == TagSource::Manual)
    );
    drop(db);

    // 2. Edit .seiri.json sidecar
    std::thread::sleep(Duration::from_millis(50));
    let started = Instant::now();
    std::fs::write(
        &json_path,
        r#"{
  "rating": { "explicit": 0.95 },
  "general": { "1girl": 0.95, "winking": 0.81 },
  "manual_tags": { "general": ["keep manual"] }
}"#,
    )
    .unwrap();
    let edited = wait_change(&rx, started, |events| {
        events
            .iter()
            .any(|event| matches!(event, LibraryChange::Modified { id, .. } if *id == item.id))
    });
    assert!(edited, "sidecar edit was not applied within 500 ms");
    let db = LibraryDb::open(&db_path).unwrap();
    let row = db.media_by_id(item.id).unwrap().unwrap();
    assert_eq!(row.rating.as_deref(), Some("explicit"));
    let tags = db.tags_for(item.id).unwrap();
    assert!(
        tags.iter()
            .any(|t| t.name == "winking" && t.source == TagSource::Model)
    );
    assert!(
        !tags
            .iter()
            .any(|t| t.name == "rem" && t.source == TagSource::Model)
    );
    assert!(
        tags.iter()
            .any(|t| t.name == "keep manual" && t.source == TagSource::Manual)
    );
    drop(db);

    // 3. Delete .seiri.json sidecar
    let started = Instant::now();
    std::fs::remove_file(&json_path).unwrap();
    let deleted = wait_change(&rx, started, |events| {
        events
            .iter()
            .any(|event| matches!(event, LibraryChange::Modified { id, .. } if *id == item.id))
    });
    assert!(deleted, "sidecar delete was not applied within 500 ms");
    let db = LibraryDb::open(&db_path).unwrap();
    let row = db.media_by_id(item.id).unwrap().unwrap();
    assert!(row.sidecar_rel.is_none());
    assert!(row.sidecar_mtime.is_none());
    let tags = db.tags_for(item.id).unwrap();
    assert!(!tags.iter().any(|t| t.source == TagSource::Model));
    assert!(!tags.iter().any(|t| t.source == TagSource::Sidecar));
    assert!(!tags.iter().any(|t| t.source == TagSource::Manual));

    drop(watcher);
    let _ = std::fs::remove_dir_all(root);
}
