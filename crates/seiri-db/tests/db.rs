use std::path::PathBuf;
use std::time::Instant;

use rusqlite::Connection;
use seiri_core::{MediaKind, MediaUpsert, QueryExpr, TagCategory, TagSource, parse_query};
use seiri_db::{LibraryDb, ScoredTag};

fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("seiri-db-{name}-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("library.db")
}

fn sample(rel: &str, kind: MediaKind) -> MediaUpsert {
    MediaUpsert {
        folder_id: None,
        rel_path: rel.to_string(),
        file_name: rel.to_string(),
        ext: "png".to_string(),
        kind,
        byte_size: 10,
        width: Some(100),
        height: Some(80),
        duration_ms: None,
        content_hash: None,
        mtime_utc: "2024-01-01T00:00:00Z".to_string(),
        taken_at: Some("2024-01-01T00:00:00Z".to_string()),
        added_at: "2024-01-02T00:00:00Z".to_string(),
        sidecar_rel: None,
        sidecar_mtime: None,
        thumb_rel: None,
        is_animated: None,
    }
}

fn tag(name: &str, category: TagCategory, confidence: Option<f32>) -> ScoredTag {
    ScoredTag {
        name: name.to_string(),
        category,
        confidence,
        model_id: None,
    }
}

#[test]
fn fresh_database_is_v7_wal() {
    let db = LibraryDb::open_in_memory().unwrap();
    assert_eq!(db.schema_version().unwrap(), 8);
    let mode: String = db
        .connection()
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert!(mode.eq_ignore_ascii_case("wal") || mode.eq_ignore_ascii_case("memory"));
    let fk: i64 = db
        .connection()
        .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
        .unwrap();
    assert_eq!(fk, 1);
}

#[test]
fn v5_fixture_migrates_without_losing_rows_and_writes_a_backup() {
    let path = scratch("v5");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(include_str!("fixtures/library_v5.sql"))
        .unwrap();
    drop(conn);

    let db = LibraryDb::open(&path).unwrap();
    assert_eq!(db.schema_version().unwrap(), 8);
    let backup = {
        let mut name = path.file_name().unwrap().to_os_string();
        name.push(".v5.bak");
        path.with_file_name(name)
    };
    assert!(backup.is_file(), "missing {}", backup.display());

    let hutao = db.media_by_path("hutao.png").unwrap().unwrap();
    assert!(hutao.is_favorite);
    assert_eq!(hutao.rating.as_deref(), Some("sensitive"));
    assert_eq!(hutao.color_bucket.as_deref(), Some("red"));
    assert_eq!(hutao.width, Some(800));
    assert_eq!(hutao.kind, MediaKind::Image);
    let links = db.tags_for(hutao.id).unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].name, "hatsune miku");
    assert_eq!(links[0].source, TagSource::Manual);

    let clip = db.media_by_path("clip.mp4").unwrap().unwrap();
    assert_eq!(clip.kind, MediaKind::Video);
    assert_eq!(clip.duration_ms, Some(1500));
    assert_eq!(clip.sidecar_rel.as_deref(), Some("clip.txt"));
    let clip_tags = db.tags_for(clip.id).unwrap();
    assert_eq!(clip_tags[0].source, TagSource::Sidecar);
    assert_eq!(clip_tags[0].name, "smile");

    let vector = db.embedding(hutao.id, "clip").unwrap().unwrap();
    assert_eq!(vector.len(), 2);
    assert!((vector[0] - 1.0).abs() < 1e-6);

    let aliases: i64 = db
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'tag_aliases'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(aliases, 1);
}

#[test]
fn model_retag_preserves_manual_tags() {
    let db = LibraryDb::open_in_memory().unwrap();
    let id = db.upsert_media(&sample("a.png", MediaKind::Image)).unwrap();
    db.replace_tags(
        id,
        TagSource::Manual,
        None,
        &[tag("hat", TagCategory::General, None)],
    )
    .unwrap();
    db.replace_tags(
        id,
        TagSource::Model,
        Some("wd-eva02"),
        &[
            tag("shirt", TagCategory::General, Some(0.9)),
            tag("skirt", TagCategory::General, Some(0.4)),
        ],
    )
    .unwrap();
    db.replace_tags(
        id,
        TagSource::Model,
        Some("wd-eva02"),
        &[tag("gloves", TagCategory::General, Some(0.8))],
    )
    .unwrap();
    let mut names: Vec<_> = db
        .tags_for(id)
        .unwrap()
        .into_iter()
        .map(|link| (link.name, link.source.as_str()))
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            ("gloves".to_string(), "model"),
            ("hat".to_string(), "manual"),
        ]
    );
    let media = db.media_by_id(id).unwrap().unwrap();
    assert_eq!(media.tag_count, 2);
}

#[test]
fn sidecar_replace_does_not_remove_manual_or_model_rows() {
    let db = LibraryDb::open_in_memory().unwrap();
    let id = db.upsert_media(&sample("b.png", MediaKind::Image)).unwrap();
    db.replace_tags(
        id,
        TagSource::Manual,
        None,
        &[tag("hat", TagCategory::General, None)],
    )
    .unwrap();
    db.replace_tags(
        id,
        TagSource::Model,
        Some("pixai"),
        &[tag("smile", TagCategory::General, Some(0.7))],
    )
    .unwrap();
    db.replace_tags(
        id,
        TagSource::Sidecar,
        None,
        &[tag("solo", TagCategory::General, None)],
    )
    .unwrap();
    db.replace_tags(id, TagSource::Sidecar, None, &[]).unwrap();
    let sources: Vec<_> = db
        .tags_for(id)
        .unwrap()
        .into_iter()
        .map(|link| link.source)
        .collect();
    assert!(sources.contains(&TagSource::Manual));
    assert!(sources.contains(&TagSource::Model));
    assert!(!sources.contains(&TagSource::Sidecar));
}

#[test]
fn upsert_keeps_favorite_and_updates_dimensions() {
    let db = LibraryDb::open_in_memory().unwrap();
    let id = db.upsert_media(&sample("c.png", MediaKind::Image)).unwrap();
    db.set_favorite(id, true).unwrap();
    let mut again = sample("c.png", MediaKind::Image);
    again.width = Some(640);
    again.height = None;
    again.byte_size = 99;
    let same = db.upsert_media(&again).unwrap();
    assert_eq!(same, id);
    let media = db.media_by_id(id).unwrap().unwrap();
    assert!(media.is_favorite);
    assert_eq!(media.width, Some(640));
    assert_eq!(media.height, Some(80));
    assert_eq!(media.byte_size, 99);
}

#[test]
fn transaction_rollback_rebind_and_reconcile() {
    let db = LibraryDb::open_in_memory().unwrap();
    let folder = db.upsert_folder("/library", Some("Library")).unwrap();
    let err = db
        .in_transaction(|db| {
            let mut item = sample("gone.png", MediaKind::Image);
            item.folder_id = Some(folder);
            db.upsert_media(&item)?;
            Err::<(), _>(seiri_db::DbError::NotFound(1))
        })
        .unwrap_err();
    assert!(matches!(err, seiri_db::DbError::NotFound(1)));
    assert!(db.media_by_path("gone.png").unwrap().is_none());

    let mut item = sample("a.png", MediaKind::Image);
    item.folder_id = Some(folder);
    item.content_hash = Some("abc".to_string());
    let id = db.upsert_media(&item).unwrap();
    db.set_favorite(id, true).unwrap();
    db.replace_tags(
        id,
        TagSource::Manual,
        None,
        &[tag("smile", TagCategory::General, None)],
    )
    .unwrap();

    let mut moved = item.clone();
    moved.rel_path = "b.png".to_string();
    moved.file_name = "b.png".to_string();
    moved.byte_size = 12;
    db.rebind_media(id, &moved).unwrap();
    let row = db.media_by_id(id).unwrap().unwrap();
    assert_eq!(row.rel_path, "b.png");
    assert!(row.is_favorite);
    assert_eq!(db.tags_for(id).unwrap()[0].name, "smile");
    assert!(db.media_by_path("a.png").unwrap().is_none());
    assert!(matches!(
        db.rebind_media(404, &moved).unwrap_err(),
        seiri_db::DbError::NotFound(404)
    ));

    let mut other = sample("c.png", MediaKind::Image);
    other.folder_id = Some(folder);
    other.content_hash = Some("abc".to_string());
    db.upsert_media(&other).unwrap();
    let stamps = db.media_with_hash(folder, "abc").unwrap();
    assert_eq!(stamps.len(), 2);
    assert_eq!(stamps[0].id, id);

    let missing = db
        .reconcile_present(folder, &["b.png".to_string()])
        .unwrap();
    assert_eq!(missing, 1);
    assert!(!db.media_by_path("b.png").unwrap().unwrap().is_missing);
    assert!(db.media_by_path("c.png").unwrap().unwrap().is_missing);
    db.set_thumb_rel(id, Some("abc.jpg")).unwrap();
    assert_eq!(
        db.media_by_id(id).unwrap().unwrap().thumb_rel.as_deref(),
        Some("abc.jpg")
    );
}

#[test]
fn query_compiler_covers_and_or_not_alias_implication_and_confidence() {
    let db = LibraryDb::open_in_memory().unwrap();
    db.upsert_alias("miku", "hatsune miku").unwrap();
    db.upsert_implication("black shirt", "shirt").unwrap();
    db.upsert_implication("shirt", "clothing").unwrap();

    let with_alias = db
        .upsert_media(&sample("miku.png", MediaKind::Image))
        .unwrap();
    db.replace_tags(
        with_alias,
        TagSource::Manual,
        None,
        &[tag("hatsune miku", TagCategory::Character, None)],
    )
    .unwrap();
    db.set_favorite(with_alias, true).unwrap();
    db.set_rating(with_alias, Some("sensitive")).unwrap();

    let implied = db
        .upsert_media(&sample("shirt.png", MediaKind::Image))
        .unwrap();
    db.replace_tags(
        implied,
        TagSource::Model,
        Some("wd"),
        &[tag("black shirt", TagCategory::General, Some(0.2))],
    )
    .unwrap();

    let confident = db
        .upsert_media(&sample("ok.png", MediaKind::Video))
        .unwrap();
    db.replace_tags(
        confident,
        TagSource::Model,
        Some("wd"),
        &[tag("black shirt", TagCategory::General, Some(0.95))],
    )
    .unwrap();
    db.set_color_bucket(confident, Some("blue")).unwrap();

    let bare = db
        .upsert_media(&sample("plain.png", MediaKind::Image))
        .unwrap();
    db.set_rating(bare, Some("explicit")).unwrap();

    let mut anim_row = sample("loop.gif", MediaKind::Image);
    anim_row.ext = "gif".to_string();
    anim_row.is_animated = Some(true);
    let anim = db.upsert_media(&anim_row).unwrap();

    let ids = |expr: QueryExpr| -> Vec<i64> {
        let mut found: Vec<_> = db
            .search(&expr, 50, 0)
            .unwrap()
            .into_iter()
            .map(|item| item.id)
            .collect();
        found.sort_unstable();
        found
    };

    assert_eq!(ids(parse_query("miku")), vec![with_alias]);
    assert_eq!(ids(parse_query("shirt")), vec![implied, confident]);
    assert_eq!(ids(parse_query("clothing")), vec![implied, confident]);
    assert_eq!(ids(parse_query("black_shirt conf>=0.9")), vec![confident]);
    assert_eq!(
        ids(parse_query("shirt OR miku")),
        vec![with_alias, implied, confident]
    );
    assert_eq!(ids(parse_query("shirt -black_shirt")), Vec::<i64>::new());
    assert_eq!(ids(parse_query("is:fav")), vec![with_alias]);
    assert_eq!(ids(parse_query("is:untagged")), vec![bare, anim]);
    assert_eq!(
        ids(QueryExpr::Not(Box::new(QueryExpr::Untagged))),
        vec![with_alias, implied, confident]
    );
    assert_eq!(ids(parse_query("type:animated")), vec![anim]);
    assert_eq!(ids(parse_query("type:video")), vec![confident]);
    assert_eq!(ids(parse_query("rating:explicit")), vec![bare]);
    assert_eq!(ids(parse_query("color:blue")), vec![confident]);
    assert_eq!(ids(parse_query("folder:shirt.png")), vec![implied]);
    assert_eq!(ids(parse_query("file:miku")), vec![with_alias]);
    assert_eq!(ids(parse_query("* shirt")), vec![implied, confident]);
    assert!(ids(parse_query("black_shirt")).contains(&implied));
    assert!(!ids(parse_query("black_shirt")).contains(&with_alias));
}

#[test]
fn suggest_tags_is_a_prefix_search() {
    let db = LibraryDb::open_in_memory().unwrap();
    let id = db.upsert_media(&sample("d.png", MediaKind::Image)).unwrap();
    db.replace_tags(
        id,
        TagSource::Manual,
        None,
        &[
            tag("black shirt", TagCategory::General, None),
            tag("blue eyes", TagCategory::General, None),
            tag("blush", TagCategory::General, None),
        ],
    )
    .unwrap();
    let hits = db.suggest_tags("bl", 10).unwrap();
    let names: Vec<_> = hits.into_iter().map(|hit| hit.name).collect();
    assert_eq!(
        names,
        vec![
            "black shirt".to_string(),
            "blue eyes".to_string(),
            "blush".to_string()
        ]
    );
    let underscored = db.suggest_tags("black_", 5).unwrap();
    assert_eq!(underscored[0].name, "black shirt");
}

#[test]
fn cosine_ranks_the_closer_vector_first() {
    let db = LibraryDb::open_in_memory().unwrap();
    let near = db
        .upsert_media(&sample("near.png", MediaKind::Image))
        .unwrap();
    let far = db
        .upsert_media(&sample("far.png", MediaKind::Image))
        .unwrap();
    let query = [1.0f32, 0.0, 0.0];
    db.upsert_embedding(near, "clip", &[0.9, 0.1, 0.0]).unwrap();
    db.upsert_embedding(far, "clip", &[0.0, 1.0, 0.0]).unwrap();
    let hits = db.similar("clip", &query, 2, None).unwrap();
    assert_eq!(hits[0].media_id, near);
    assert!(hits[0].score > hits[1].score);
    assert_eq!(hits[1].media_id, far);
    let excluded = db.similar("clip", &query, 2, Some(near)).unwrap();
    assert_eq!(excluded.len(), 1);
    assert_eq!(excluded[0].media_id, far);
}

#[test]
fn tag_query_on_50k_rows_stays_within_budget() {
    let db = LibraryDb::open_in_memory().unwrap();
    let tx = db.connection().unchecked_transaction().unwrap();
    tx.execute(
        "INSERT INTO tags (name, category, use_count) VALUES ('solo', 'general', 0)",
        [],
    )
    .unwrap();
    let tag_id: i64 = tx
        .query_row("SELECT id FROM tags WHERE name = 'solo'", [], |row| {
            row.get(0)
        })
        .unwrap();
    {
        let mut insert = tx
            .prepare(
                "INSERT INTO media (rel_path, file_name, ext, kind, byte_size, mtime_utc, added_at, is_missing)
                 VALUES (?1, ?1, 'png', 'image', 1, '2024-01-01T00:00:00Z', '2024-01-01T00:00:00Z', 0)",
            )
            .unwrap();
        let mut link = tx
            .prepare("INSERT INTO media_tags (media_id, tag_id, source) VALUES (?1, ?2, 'manual')")
            .unwrap();
        for index in 0..50_000 {
            insert
                .execute(rusqlite::params![format!("f{index}.png")])
                .unwrap();
            if index % 2 == 0 {
                let id = tx.last_insert_rowid();
                link.execute(rusqlite::params![id, tag_id]).unwrap();
            }
        }
    }
    tx.execute(
        "UPDATE tags SET use_count = (SELECT COUNT(DISTINCT media_id) FROM media_tags WHERE tag_id = ?1) WHERE id = ?1",
        [tag_id],
    )
    .unwrap();
    tx.execute(
        "UPDATE media SET tag_count = (SELECT COUNT(DISTINCT tag_id) FROM media_tags WHERE media_id = media.id)",
        [],
    )
    .unwrap();
    tx.commit().unwrap();

    let started = Instant::now();
    let found = db.search(&parse_query("solo"), 20, 0).unwrap();
    let elapsed = started.elapsed();
    assert_eq!(found.len(), 20);
    let budget_ms: u128 = if cfg!(debug_assertions) { 200 } else { 100 };
    assert!(elapsed.as_millis() < budget_ms, "query took {elapsed:?}");
}

#[test]
fn rich_autocomplete_browse_tags_and_complex_query_speed() {
    let db = LibraryDb::open_in_memory().unwrap();
    db.upsert_alias("miku", "hatsune miku").unwrap();
    db.upsert_implication("black shirt", "shirt").unwrap();

    let id = db
        .upsert_media(&sample("miku.png", MediaKind::Image))
        .unwrap();
    db.replace_tags(
        id,
        TagSource::Manual,
        None,
        &[
            tag("hatsune miku", TagCategory::Character, None),
            tag("black shirt", TagCategory::General, None),
        ],
    )
    .unwrap();
    db.set_rating(id, Some("general")).unwrap();

    let sug = db.suggest_tags_rich("miku", None, 10).unwrap();
    assert_eq!(sug.len(), 1);
    assert_eq!(sug[0].name, "hatsune miku");
    assert_eq!(sug[0].alias_match.as_deref(), Some("miku"));

    let expl = db.browse_tags("", None, 100).unwrap();
    let miku_row = expl.iter().find(|r| r.name == "hatsune miku").unwrap();
    assert_eq!(miku_row.alias_count, 1);

    let complex = parse_query("character:miku (black_shirt OR white_shirt) -rating:explicit");
    let started = Instant::now();
    let hits = db.search(&complex, 100, 0).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(started.elapsed().as_millis() < 50);
}

#[test]
fn manual_tag_add_remove_batch_rating_survive_model_retag() {
    let db = LibraryDb::open_in_memory().unwrap();
    let id1 = db.upsert_media(&sample("a.png", MediaKind::Image)).unwrap();
    let id2 = db.upsert_media(&sample("b.png", MediaKind::Image)).unwrap();

    db.replace_tags(
        id1,
        TagSource::Model,
        Some("wd"),
        &[tag("1girl", TagCategory::General, Some(0.9))],
    )
    .unwrap();
    db.batch_add_manual_tag(&[id1, id2], "hatsune miku", TagCategory::Character)
        .unwrap();
    db.batch_set_rating(&[id1, id2], Some("sensitive")).unwrap();

    db.replace_tags(
        id1,
        TagSource::Model,
        Some("wd"),
        &[tag("solo", TagCategory::General, Some(0.8))],
    )
    .unwrap();

    let tags1 = db.tags_for(id1).unwrap();
    assert!(
        tags1
            .iter()
            .any(|t| t.name == "hatsune miku" && t.source == TagSource::Manual)
    );
    assert!(
        tags1
            .iter()
            .any(|t| t.name == "solo" && t.source == TagSource::Model)
    );
    assert!(!tags1.iter().any(|t| t.name == "1girl"));
    assert_eq!(
        db.media_by_id(id2).unwrap().unwrap().rating.as_deref(),
        Some("sensitive")
    );

    assert_eq!(
        db.batch_remove_manual_tag(&[id1, id2], "hatsune miku")
            .unwrap(),
        2
    );
    assert_eq!(db.media_by_id(id2).unwrap().unwrap().tag_count, 0);
}

#[test]
fn clip_cosine_similarity_ranks_5k_512d_vectors_under_100ms() {
    let db = LibraryDb::open_in_memory().unwrap();
    let mut query_vec = vec![0.0f32; 512];
    query_vec[0] = 1.0;

    let mut target_id = 0i64;
    db.in_transaction(|db| {
        for i in 0..5_000 {
            let mut item = sample(&format!("clip_{i}.png"), MediaKind::Image);
            item.rel_path = format!("clip_{i}.png");
            let id = db.upsert_media(&item)?;
            let mut vec = vec![0.0f32; 512];
            if i == 3_333 {
                vec[0] = 0.99;
                vec[1] = 0.14;
                target_id = id;
            } else {
                vec[1 + (i % 510)] = 1.0;
            }
            db.upsert_embedding(id, "clip-vit-b32-openai", &vec)?;
        }
        Ok(())
    })
    .unwrap();

    let started = Instant::now();
    let hits = db
        .similar("clip-vit-b32-openai", &query_vec, 25, None)
        .unwrap();
    let elapsed_ms = started.elapsed().as_millis();
    assert!(!hits.is_empty());
    assert_eq!(hits[0].media_id, target_id);
    let budget_ms: u128 = if cfg!(debug_assertions) { 500 } else { 100 };
    assert!(
        elapsed_ms < budget_ms,
        "CLIP similarity across 5k vectors took {elapsed_ms} ms (expected < {budget_ms} ms)"
    );
}

#[test]
fn multi_source_tag_use_counts_stay_exact_under_delta_updates_and_recompute() {
    let db = LibraryDb::open_in_memory().unwrap();
    let id1 = db.upsert_media(&sample("a.png", MediaKind::Image)).unwrap();
    let id2 = db.upsert_media(&sample("b.png", MediaKind::Image)).unwrap();

    // Attach '1girl' on id1 from BOTH sidecar and manual, and 'solo' only from sidecar.
    db.replace_tags(
        id1,
        TagSource::Sidecar,
        None,
        &[
            tag("1girl", TagCategory::General, Some(1.0)),
            tag("solo", TagCategory::General, Some(1.0)),
        ],
    )
    .unwrap();
    db.add_manual_tag(id1, "1girl", TagCategory::General)
        .unwrap();
    db.add_manual_tag(id2, "1girl", TagCategory::General)
        .unwrap();

    let count_for = |name: &str| -> i64 {
        db.browse_tags(name, None, 10)
            .unwrap()
            .into_iter()
            .find(|r| r.name == name)
            .map_or(0, |r| r.use_count)
    };
    assert_eq!(count_for("1girl"), 2);
    assert_eq!(count_for("solo"), 1);
    assert_eq!(db.media_by_id(id1).unwrap().unwrap().tag_count, 2);

    // Clearing 'sidecar' on id1 removes 'solo' (use_count -> 0) but keeps '1girl' via manual (use_count == 2).
    db.replace_tags(id1, TagSource::Sidecar, None, &[]).unwrap();
    assert_eq!(count_for("1girl"), 2);
    assert_eq!(count_for("solo"), 0);
    assert_eq!(db.media_by_id(id1).unwrap().unwrap().tag_count, 1);

    // Removing the remaining 'manual' '1girl' from id1 drops use_count to 1 and tag_count to 0.
    assert!(
        db.remove_media_tag(id1, "1girl", Some(TagSource::Manual))
            .unwrap()
    );
    assert_eq!(count_for("1girl"), 1);
    assert_eq!(db.media_by_id(id1).unwrap().unwrap().tag_count, 0);

    // Simulate stale drift and verify recompute_all_use_counts fixes it cleanly.
    db.connection()
        .execute("UPDATE tags SET use_count = 999 WHERE name = '1girl'", [])
        .unwrap();
    db.recompute_all_use_counts().unwrap();
    assert_eq!(count_for("1girl"), 1);
    assert_eq!(count_for("solo"), 0);

    // Deleting media decrements tag use_count cleanly.
    db.delete_media(id2).unwrap();
    assert_eq!(count_for("1girl"), 0);
}

#[test]
fn bulk_tag_import_2500_items_with_shared_tags_is_fast() {
    let db = LibraryDb::open_in_memory().unwrap();
    const ITEMS: usize = 2_500;
    const PER_IMAGE_TAGS: usize = 28;

    let mut media_ids = Vec::with_capacity(ITEMS);
    db.in_transaction(|db| {
        for i in 0..ITEMS {
            let id = db.upsert_media(&sample(&format!("bulk_{i:04}.png"), MediaKind::Image))?;
            media_ids.push(id);
        }
        Ok(())
    })
    .unwrap();

    let mut shared = vec![
        tag("1girl", TagCategory::General, Some(1.0)),
        tag("solo", TagCategory::General, Some(1.0)),
        tag("long hair", TagCategory::General, Some(1.0)),
    ];
    for t in 3..PER_IMAGE_TAGS {
        shared.push(tag(
            &format!("common_tag_{t:02}"),
            TagCategory::General,
            Some(1.0),
        ));
    }

    let started = Instant::now();
    db.in_transaction(|db| {
        for id in media_ids {
            db.replace_tags(id, TagSource::Sidecar, None, &shared)?;
        }
        Ok(())
    })
    .unwrap();
    let elapsed_ms = started.elapsed().as_millis();

    let rows = db.browse_tags("1girl", None, 10).unwrap();
    let row = rows.into_iter().find(|r| r.name == "1girl").unwrap();
    assert_eq!(row.use_count, ITEMS as i64);

    let budget_ms = if cfg!(debug_assertions) { 5_000 } else { 3_000 };
    assert!(
        elapsed_ms < budget_ms,
        "2,500x{PER_IMAGE_TAGS} bulk replace_tags took {elapsed_ms} ms (budget {budget_ms} ms)"
    );
}

#[test]
fn common_tags_and_batch_remove_work_across_selection() {
    let db = LibraryDb::open_in_memory().unwrap();
    let a = db.upsert_media(&sample("a.png", MediaKind::Image)).unwrap();
    let b = db.upsert_media(&sample("b.png", MediaKind::Image)).unwrap();
    db.replace_tags(
        a,
        TagSource::Sidecar,
        None,
        &[
            tag("1girl", TagCategory::General, None),
            tag("hatsune miku", TagCategory::Character, None),
        ],
    )
    .unwrap();
    db.replace_tags(
        b,
        TagSource::Manual,
        None,
        &[
            tag("1girl", TagCategory::General, None),
            tag("solo", TagCategory::General, None),
        ],
    )
    .unwrap();
    let common = db.common_tags_for(&[a, b]).unwrap();
    let names: Vec<_> = common.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, vec!["1girl"]);

    let removed = db.batch_remove_tag(&[a, b], "1girl").unwrap();
    assert_eq!(removed, 2);
    assert!(db.common_tags_for(&[a, b]).unwrap().is_empty());
}

#[test]
fn dashboard_queries_cover_folders_failures_older_models_and_top_tags() {
    use seiri_db::{TaggingItemStatus, TaggingListFilter};

    let db = LibraryDb::open_in_memory().unwrap();
    let f_reddit = db.upsert_folder("D:/Reddit", Some("Reddit")).unwrap();
    let f_pixiv = db.upsert_folder("D:/Pixiv", Some("Pixiv")).unwrap();

    let mut r1 = sample("reddit/a.png", MediaKind::Image);
    r1.folder_id = Some(f_reddit);
    let mut r2 = sample("reddit/b.png", MediaKind::Image);
    r2.folder_id = Some(f_reddit);
    let mut p1 = sample("pixiv/c.png", MediaKind::Image);
    p1.folder_id = Some(f_pixiv);
    let mut p_missing = sample("pixiv/missing.png", MediaKind::Image);
    p_missing.folder_id = Some(f_pixiv);

    let id_r1 = db.upsert_media(&r1).unwrap();
    let id_r2 = db.upsert_media(&r2).unwrap();
    let id_p1 = db.upsert_media(&p1).unwrap();
    let id_missing = db.upsert_media(&p_missing).unwrap();
    db.set_missing(id_missing, true).unwrap();

    // r1 tagged by current model, r2 untagged + failed, p1 tagged by older model
    db.replace_tags(
        id_r1,
        TagSource::Model,
        Some("pixai-tagger-v1.0"),
        &[
            ScoredTag {
                name: "1girl".to_string(),
                category: TagCategory::General,
                confidence: Some(0.95),
                model_id: Some("pixai-tagger-v1.0".to_string()),
            },
            ScoredTag {
                name: "hatsune miku".to_string(),
                category: TagCategory::Character,
                confidence: Some(0.91),
                model_id: Some("pixai-tagger-v1.0".to_string()),
            },
        ],
    )
    .unwrap();
    db.replace_tags(
        id_p1,
        TagSource::Model,
        Some("wd-swinv2-tagger-v3"),
        &[
            ScoredTag {
                name: "1girl".to_string(),
                category: TagCategory::General,
                confidence: Some(0.88),
                model_id: Some("wd-swinv2-tagger-v3".to_string()),
            },
            ScoredTag {
                name: "kagamine rin".to_string(),
                category: TagCategory::Character,
                confidence: Some(0.82),
                model_id: Some("wd-swinv2-tagger-v3".to_string()),
            },
        ],
    )
    .unwrap();
    db.set_tag_error(id_r2, Some("ONNX decode timeout"))
        .unwrap();

    // 1. Per-root coverage (ignores missing items)
    let cov = db.folder_coverage().unwrap();
    assert_eq!(cov.len(), 2);
    let pixiv_cov = cov.iter().find(|c| c.folder_id == f_pixiv).unwrap();
    assert_eq!(
        (pixiv_cov.total, pixiv_cov.tagged, pixiv_cov.untagged),
        (1, 1, 0)
    );
    let reddit_cov = cov.iter().find(|c| c.folder_id == f_reddit).unwrap();
    assert_eq!(
        (reddit_cov.total, reddit_cov.tagged, reddit_cov.untagged),
        (2, 1, 1)
    );
    assert_eq!(
        db.untagged_media_ids(Some(f_reddit), 100).unwrap(),
        vec![id_r2]
    );

    // 2. Tag failures + clear-on-success
    assert_eq!(db.count_tag_failures().unwrap(), 1);
    let fails = db.list_tag_failures(10).unwrap();
    assert_eq!(fails.len(), 1);
    assert_eq!(fails[0].media_id, id_r2);
    assert_eq!(fails[0].reason, "ONNX decode timeout");
    assert!(!fails[0].failed_at.is_empty());

    // 3. Older model detection
    let enabled = vec!["pixai-tagger-v1.0".to_string()];
    assert_eq!(db.count_older_model_media(&enabled).unwrap(), 1);
    let older = db.list_older_model_media(&enabled, 10).unwrap();
    assert_eq!(older.len(), 1);
    assert_eq!(older[0].media_id, id_p1);
    assert_eq!(older[0].model_ids, vec!["wd-swinv2-tagger-v3".to_string()]);
    assert_eq!(db.older_model_media_ids(&enabled, 10).unwrap(), vec![id_p1]);
    assert_eq!(db.count_older_model_media(&[]).unwrap(), 0);

    // 4. Top tags by category
    let top_gen = db.top_tags_by_category(TagCategory::General, 15).unwrap();
    assert_eq!(top_gen.len(), 1);
    assert_eq!(top_gen[0].name, "1girl");
    assert_eq!(top_gen[0].use_count, 2);

    let top_char = db.top_tags_by_category(TagCategory::Character, 15).unwrap();
    assert_eq!(top_char.len(), 2);

    // 5. Unified filterable list
    let all = db
        .list_tagging_items(TaggingListFilter::All, &enabled, 50)
        .unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].media_id, id_r2);
    assert_eq!(all[0].status, TaggingItemStatus::Failed);
    let older_row = all.iter().find(|r| r.media_id == id_p1).unwrap();
    assert_eq!(older_row.status, TaggingItemStatus::OlderModel);
    let ok_row = all.iter().find(|r| r.media_id == id_r1).unwrap();
    assert_eq!(ok_row.status, TaggingItemStatus::Tagged);

    assert_eq!(
        db.list_tagging_items(TaggingListFilter::NeedsAttention, &enabled, 50)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        db.list_tagging_items(TaggingListFilter::OlderModel, &enabled, 50)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        db.list_tagging_items(TaggingListFilter::Untagged, &enabled, 50)
            .unwrap()
            .len(),
        1
    );

    // Retagging r2 with the active model clears its failure automatically
    db.replace_tags(
        id_r2,
        TagSource::Model,
        Some("pixai-tagger-v1.0"),
        &[ScoredTag {
            name: "solo".to_string(),
            category: TagCategory::General,
            confidence: Some(0.9),
            model_id: Some("pixai-tagger-v1.0".to_string()),
        }],
    )
    .unwrap();
    assert_eq!(db.count_tag_failures().unwrap(), 0);
    assert!(db.list_tag_failures(10).unwrap().is_empty());

    // Retagging p1 with active model (passing None clears all prior source='model' rows, matching persist_tag_output) drops older model count to 0
    db.replace_tags(
        id_p1,
        TagSource::Model,
        None,
        &[ScoredTag {
            name: "1girl".to_string(),
            category: TagCategory::General,
            confidence: Some(0.93),
            model_id: Some("pixai-tagger-v1.0".to_string()),
        }],
    )
    .unwrap();
    assert_eq!(db.count_older_model_media(&enabled).unwrap(), 0);
}

#[test]
fn dismissed_tag_failures_stay_excluded_until_undismissed_or_retried() {
    use seiri_db::{TaggingItemStatus, TaggingListFilter};

    let db = LibraryDb::open_in_memory().unwrap();
    let f_id = db.upsert_folder("D:/Broken", Some("Broken")).unwrap();

    let mut bad1 = sample("broken/corrupt1.jpg", MediaKind::Image);
    bad1.folder_id = Some(f_id);
    let mut bad2 = sample("broken/corrupt2.jpg", MediaKind::Image);
    bad2.folder_id = Some(f_id);
    let mut ok = sample("broken/good.png", MediaKind::Image);
    ok.folder_id = Some(f_id);

    let id_bad1 = db.upsert_media(&bad1).unwrap();
    let id_bad2 = db.upsert_media(&bad2).unwrap();
    let id_ok = db.upsert_media(&ok).unwrap();
    db.set_rating(id_ok, Some("sensitive")).unwrap();

    db.replace_tags(
        id_ok,
        TagSource::Model,
        Some("joytag"),
        &[ScoredTag {
            name: "solo".to_string(),
            category: TagCategory::General,
            confidence: Some(0.9),
            model_id: Some("joytag".to_string()),
        }],
    )
    .unwrap();
    db.set_tag_error(id_bad1, Some("corrupt jpeg")).unwrap();
    db.set_tag_error(id_bad2, Some("empty file")).unwrap();

    // Dismissing bad1 removes it from active failures AND untagged queueing
    db.dismiss_tag_failure(id_bad1).unwrap();
    assert_eq!(db.count_tag_failures().unwrap(), 1);
    let active_fails = db.list_tag_failures(10).unwrap();
    assert_eq!(active_fails.len(), 1);
    assert_eq!(active_fails[0].media_id, id_bad2);

    assert_eq!(db.untagged_media_ids(None, 100).unwrap(), vec![id_bad2]);
    assert_eq!(
        db.untagged_media_ids(Some(f_id), 100).unwrap(),
        vec![id_bad2]
    );

    let ignored_rows = db
        .list_tagging_items_filtered(TaggingListFilter::Ignored, &[], None, None, 50)
        .unwrap();
    assert_eq!(ignored_rows.len(), 1);
    assert_eq!(ignored_rows[0].media_id, id_bad1);
    assert_eq!(ignored_rows[0].status, TaggingItemStatus::Ignored);

    let queued_rows = db
        .list_tagging_items_filtered(TaggingListFilter::Queued, &[], None, None, 50)
        .unwrap();
    assert!(queued_rows.is_empty());

    // Dismiss all clears bad2 too
    assert_eq!(db.dismiss_all_tag_failures().unwrap(), 1);
    assert_eq!(db.count_tag_failures().unwrap(), 0);
    assert!(db.untagged_media_ids(None, 100).unwrap().is_empty());

    // Un-dismissing bad1 makes it eligible for Tag untagged again
    db.undismiss_tag_item(id_bad1).unwrap();
    assert_eq!(db.untagged_media_ids(None, 100).unwrap(), vec![id_bad1]);

    // Rating distribution accurately counts sensitive & unrated
    let dist = db.rating_distribution().unwrap();
    assert_eq!(dist.sensitive, 1);
    assert_eq!(dist.unrated, 2);
}

#[test]
fn exact_duplicates_best_pick_ranking_and_near_duplicate_clustering() {
    use seiri_db::{DuplicateItem, compare_best_pick, phash_distance, similarity_percent};

    let db = LibraryDb::open_in_memory().unwrap();

    // 1. Exact duplicate group (same content_hash): tagged + shorter path wins best pick
    let mut dup_a = sample("folder/sub/long_copy.png", MediaKind::Image);
    dup_a.content_hash = Some("hash_exact_1".to_string());
    dup_a.byte_size = 500_000;
    dup_a.width = Some(1920);
    dup_a.height = Some(1080);

    let mut dup_b = sample("short.png", MediaKind::Image);
    dup_b.content_hash = Some("hash_exact_1".to_string());
    dup_b.byte_size = 500_000;
    dup_b.width = Some(1920);
    dup_b.height = Some(1080);

    let mut dup_c = sample("missing_dup.png", MediaKind::Image);
    dup_c.content_hash = Some("hash_exact_1".to_string());
    dup_c.byte_size = 500_000;

    let id_a = db.upsert_media(&dup_a).unwrap();
    let id_b = db.upsert_media(&dup_b).unwrap();
    let id_c = db.upsert_media(&dup_c).unwrap();
    db.set_missing(id_c, true).unwrap();
    db.add_manual_tag(id_a, "1girl", TagCategory::General)
        .unwrap();

    let exact = db.exact_duplicate_groups().unwrap();
    assert_eq!(exact.len(), 1);
    assert_eq!(exact[0].items.len(), 2);
    // id_a has a manual tag so it beats id_b despite longer path
    assert_eq!(exact[0].best_media_id, id_a);
    assert_eq!(exact[0].reclaimable_bytes, 500_000);

    // 2. Best-pick ranking deterministic checks:
    //    resolution > byte_size > lossless ext tie-break > manual/tag count > shortest path
    let make_cand = |id, rel: &str, ext: &str, bytes, w, h, tags, manual| DuplicateItem {
        media_id: id,
        folder_id: None,
        rel_path: rel.to_string(),
        file_name: rel.to_string(),
        ext: ext.to_string(),
        kind: MediaKind::Image,
        byte_size: bytes,
        width: Some(w),
        height: Some(h),
        content_hash: None,
        perceptual_hash: None,
        tag_count: tags,
        manual_tag_count: manual,
        is_favorite: false,
        rating: None,
        mtime_utc: "2024-01-01T00:00:00Z".to_string(),
    };
    let hi_res = make_cand(1, "z.jpg", "jpg", 100, 2000, 1000, 0, 0);
    let lo_res = make_cand(2, "a.png", "png", 99999, 1000, 1000, 10, 5);
    assert_eq!(
        compare_best_pick(&hi_res, &lo_res),
        std::cmp::Ordering::Less
    );

    let same_res_png = make_cand(3, "a.png", "png", 1000, 1000, 1000, 0, 0);
    let same_res_jpg = make_cand(4, "b.jpg", "jpg", 1000, 1000, 1000, 5, 5);
    assert_eq!(
        compare_best_pick(&same_res_png, &same_res_jpg),
        std::cmp::Ordering::Less
    );

    // 3. Perceptual hash coverage, clustering (including 12-bit distance across bit 63), & ignore
    let mut near_hi = sample("near_hi.png", MediaKind::Image);
    near_hi.content_hash = Some("hash_near_hi".to_string());
    near_hi.byte_size = 900_000;
    near_hi.width = Some(2000);
    near_hi.height = Some(2000);

    let mut near_lo = sample("near_lo.jpg", MediaKind::Image);
    near_lo.content_hash = Some("hash_near_lo".to_string());
    near_lo.byte_size = 200_000;
    near_lo.width = Some(1000);
    near_lo.height = Some(1000);

    let id_nh = db.upsert_media(&near_hi).unwrap();
    let id_nl = db.upsert_media(&near_lo).unwrap();

    let (hashed, total) = db.count_phash_coverage().unwrap();
    assert_eq!((hashed, total), (0, 4));
    assert_eq!(db.media_needing_phash(100).unwrap().len(), 4);

    let base_hash: u64 = 0x0123_4567_89AB_CDEF;
    // Flip 4 bits for near_lo, and keep exact duplicates at identical hash
    let near_4_bits = base_hash ^ 0x000F;
    // Flip 12 bits (including bit 63) for another pair test
    let far_12_bits = base_hash ^ ((1u64 << 63) | 0x07FF);
    assert_eq!(phash_distance(base_hash as i64, near_4_bits as i64), 4);
    assert_eq!(phash_distance(base_hash as i64, far_12_bits as i64), 12);
    assert_eq!(similarity_percent(0), 100);

    db.set_perceptual_hashes(&[
        (id_a, base_hash as i64),
        (id_b, base_hash as i64),
        (id_nh, far_12_bits as i64),
        (id_nl, near_4_bits as i64),
    ])
    .unwrap();

    let (hashed2, total2) = db.count_phash_coverage().unwrap();
    assert_eq!((hashed2, total2), (4, 4));

    // Threshold 6: id_a/id_b (base) + id_nl (4 bits from base) cluster together;
    // id_nh (12 bits from base, 14 from near_4) is excluded at threshold 6.
    let near6 = db.near_duplicate_groups(6).unwrap();
    assert_eq!(near6.len(), 1);
    assert!(near6[0].items.iter().any(|i| i.media_id == id_nl));

    // Threshold 12: id_nh (12 bits from base) joins via base_hash even with bit 63 flipped!
    let near12 = db.near_duplicate_groups(12).unwrap();
    assert_eq!(near12.len(), 1);
    assert_eq!(near12[0].items.len(), 4);
    assert_eq!(near12[0].best_media_id, id_nh);

    // Ignoring the group hides it permanently from near_duplicate_groups
    let ids: Vec<i64> = near12[0].items.iter().map(|i| i.media_id).collect();
    db.ignore_duplicate_group(&ids).unwrap();
    assert!(db.near_duplicate_groups(12).unwrap().is_empty());
}

#[test]
fn clip_similar_image_clustering_and_exclusions() {
    let db = LibraryDb::open_in_memory().unwrap();
    let clip_id = "clip-vit-b32-openai";

    let mut a = sample("sim_a.png", MediaKind::Image);
    a.content_hash = Some("hash_sim_a".to_string());
    a.width = Some(2000);
    a.height = Some(2000);
    a.byte_size = 1_200_000;

    let mut b = sample("sim_b.jpg", MediaKind::Image);
    b.content_hash = Some("hash_sim_b".to_string());
    b.width = Some(1000);
    b.height = Some(1000);
    b.byte_size = 300_000;

    // Exact duplicate of a (same content_hash): excluded from pairwise exact-dup edges
    let mut exact_dup = sample("sim_a_copy.png", MediaKind::Image);
    exact_dup.content_hash = Some("hash_sim_a".to_string());
    exact_dup.width = Some(2000);
    exact_dup.height = Some(2000);

    // Unrelated image
    let mut c = sample("other.png", MediaKind::Image);
    c.content_hash = Some("hash_sim_c".to_string());

    let id_a = db.upsert_media(&a).unwrap();
    let id_b = db.upsert_media(&b).unwrap();
    let id_dup = db.upsert_media(&exact_dup).unwrap();
    let id_c = db.upsert_media(&c).unwrap();

    // 64-d normalized-like vectors: a and b have cosine ~0.95, c is orthogonal
    let mut va = vec![0.0_f32; 64];
    va[0] = 1.0;
    let mut vb = vec![0.0_f32; 64];
    vb[0] = 0.95;
    vb[1] = (1.0_f32 - 0.95_f32 * 0.95_f32).sqrt();
    let mut vc = vec![0.0_f32; 64];
    vc[10] = 1.0;

    db.upsert_embedding(id_a, clip_id, &va).unwrap();
    db.upsert_embedding(id_b, clip_id, &vb).unwrap();
    db.upsert_embedding(id_dup, clip_id, &va).unwrap();
    db.upsert_embedding(id_c, clip_id, &vc).unwrap();

    let cov = db.count_embedding_coverage(clip_id).unwrap();
    assert_eq!((cov.indexed, cov.total_images), (4, 4));
    assert_eq!(
        db.active_embedding_model_id(clip_id).unwrap().as_deref(),
        Some(clip_id)
    );

    let groups_90 = db.similar_image_groups(clip_id, 0.90).unwrap();
    assert_eq!(groups_90.len(), 1);
    assert_eq!(groups_90[0].best_media_id, id_a);
    assert!(groups_90[0].items.iter().any(|it| it.media_id == id_b));
    assert!(!groups_90[0].items.iter().any(|it| it.media_id == id_c));
    assert!((groups_90[0].max_similarity - 0.95).abs() < 0.01);

    // At 0.98 threshold, a~b (0.95) no longer matches
    assert!(db.similar_image_groups(clip_id, 0.98).unwrap().is_empty());

    // Ignoring hides the cluster
    let ids: Vec<i64> = groups_90[0].items.iter().map(|i| i.media_id).collect();
    db.ignore_duplicate_group(&ids).unwrap();
    assert!(db.similar_image_groups(clip_id, 0.90).unwrap().is_empty());
}

#[test]
fn smart_albums_crud_and_live_summaries() {
    use seiri_core::Rating;
    use seiri_db::{SmartAlbumChip, SmartAlbumChipMode, SmartAlbumMediaType, SmartAlbumQuery};

    let db = LibraryDb::open_in_memory().unwrap();
    let mut m1 = sample("miku.png", MediaKind::Image);
    m1.taken_at = Some("2026-01-02T00:00:00Z".to_string());
    let mut m2 = sample("miku_bw.png", MediaKind::Image);
    m2.taken_at = Some("2026-01-01T00:00:00Z".to_string());
    let mut m3 = sample("video.mp4", MediaKind::Video);
    m3.taken_at = Some("2026-01-03T00:00:00Z".to_string());

    let id1 = db.upsert_media(&m1).unwrap();
    let id2 = db.upsert_media(&m2).unwrap();
    let id3 = db.upsert_media(&m3).unwrap();
    db.set_rating(id1, Some("general")).unwrap();
    db.set_rating(id2, Some("general")).unwrap();
    db.set_rating(id3, Some("sensitive")).unwrap();

    db.add_manual_tag(id1, "hatsune_miku", TagCategory::Character)
        .unwrap();
    db.add_manual_tag(id1, "1girl", TagCategory::General)
        .unwrap();
    db.add_manual_tag(id2, "hatsune_miku", TagCategory::Character)
        .unwrap();
    db.add_manual_tag(id2, "monochrome", TagCategory::General)
        .unwrap();
    db.add_manual_tag(id3, "hatsune_miku", TagCategory::Character)
        .unwrap();

    let query = SmartAlbumQuery {
        chips: vec![
            SmartAlbumChip {
                name: "hatsune_miku".to_string(),
                category: Some(TagCategory::Character),
                mode: SmartAlbumChipMode::Include,
            },
            SmartAlbumChip {
                name: "monochrome".to_string(),
                category: Some(TagCategory::General),
                mode: SmartAlbumChipMode::Exclude,
            },
        ],
        rating: Some(Rating::General),
        media_type: Some(SmartAlbumMediaType::Images),
        favorites_only: false,
    };

    assert_eq!(db.count_smart_album_matches(&query).unwrap(), 1);
    let created = db.create_smart_album("Miku Color", &query).unwrap();
    assert_eq!(created.name, "Miku Color");

    let summaries = db.list_smart_album_summaries().unwrap();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].item_count, 1);
    assert_eq!(summaries[0].preview.as_ref().map(|p| p.id), Some(id1));

    // Rename & delete
    db.rename_smart_album(created.id, "Miku General").unwrap();
    let list = db.list_smart_albums().unwrap();
    assert_eq!(list[0].name, "Miku General");

    assert!(db.create_smart_album("   ", &query).is_err());

    db.delete_smart_album(created.id).unwrap();
    assert!(db.list_smart_albums().unwrap().is_empty());
}

#[test]
fn media_captions_crud_and_tag_only_search_isolation() {
    use seiri_db::{CaptionKind, MediaCaptionRecord};

    let db = LibraryDb::open_in_memory().unwrap();
    let folder_id = db.upsert_folder("D:/Art", Some("Art")).unwrap();
    let mut item = sample("art/portrait.png", MediaKind::Image);
    item.folder_id = Some(folder_id);
    let media_id = db.upsert_media(&item).unwrap();

    db.add_manual_tag(media_id, "hatsune miku", TagCategory::Character)
        .unwrap();

    db.upsert_media_caption(&MediaCaptionRecord {
        media_id,
        model_id: "toriigate-0.5".to_string(),
        kind: CaptionKind::Caption,
        text: "secretbanana glowing neon samurai katana".to_string(),
        lang: None,
        updated_at: "2026-12-28T00:00:00Z".to_string(),
    })
    .unwrap();
    db.upsert_media_caption(&MediaCaptionRecord {
        media_id,
        model_id: "whisper-large-v3-turbo-q5_0".to_string(),
        kind: CaptionKind::Transcript,
        text: "whisperonlyphrase spoken line".to_string(),
        lang: Some("en".to_string()),
        updated_at: "2026-12-28T00:01:00Z".to_string(),
    })
    .unwrap();

    let rows = db.list_media_captions(media_id).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].kind, CaptionKind::Caption);
    assert_eq!(rows[1].kind, CaptionKind::Transcript);
    assert_eq!(rows[1].lang.as_deref(), Some("en"));

    // Search MUST remain strictly tag-only: caption/transcript text never matches tag search!
    assert_eq!(
        db.search(&parse_query("secretbanana"), 10, 0)
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        db.search(&parse_query("whisperonlyphrase"), 10, 0)
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        db.search(&parse_query("hatsune_miku"), 10, 0)
            .unwrap()
            .len(),
        1
    );

    assert!(
        db.delete_media_caption(media_id, "toriigate-0.5", CaptionKind::Caption)
            .unwrap()
    );
    assert_eq!(db.list_media_captions(media_id).unwrap().len(), 1);
}

#[test]
fn folder_stats_all_aggregates_kinds_tags_bytes_and_rescan_timestamp() {
    let db = LibraryDb::open_in_memory().unwrap();
    let f1 = db.upsert_folder("D:/Photos", Some("Photos")).unwrap();
    let f2 = db.upsert_folder("D:/Empty", Some("Empty")).unwrap();

    let mut img1 = sample("photos/a.png", MediaKind::Image);
    img1.folder_id = Some(f1);
    img1.byte_size = 1500;
    let mut vid1 = sample("photos/b.mp4", MediaKind::Video);
    vid1.folder_id = Some(f1);
    vid1.byte_size = 4500;
    let mut missing = sample("photos/c.png", MediaKind::Image);
    missing.folder_id = Some(f1);
    missing.byte_size = 9999;

    let id_img1 = db.upsert_media(&img1).unwrap();
    let _id_vid1 = db.upsert_media(&vid1).unwrap();
    let id_missing = db.upsert_media(&missing).unwrap();
    db.set_missing(id_missing, true).unwrap();

    db.replace_tags(
        id_img1,
        TagSource::Manual,
        None,
        &[tag("1girl", TagCategory::General, None)],
    )
    .unwrap();
    db.set_folder_rescanned_at(f1, "2026-12-28T10:00:00Z")
        .unwrap();

    let stats = db.folder_stats_all().unwrap();
    let s1 = stats.iter().find(|s| s.folder_id == f1).unwrap();
    assert_eq!(s1.image_count, 1);
    assert_eq!(s1.video_count, 1);
    assert_eq!(s1.tagged_count, 1);
    assert_eq!(s1.total_bytes, 6000);
    assert_eq!(
        s1.last_rescanned_at.as_deref(),
        Some("2026-12-28T10:00:00Z")
    );

    let s2 = stats.iter().find(|s| s.folder_id == f2).unwrap();
    assert_eq!(s2.image_count, 0);
    assert_eq!(s2.video_count, 0);
    assert_eq!(s2.tagged_count, 0);
    assert_eq!(s2.total_bytes, 0);
    assert_eq!(s2.last_rescanned_at, None);
}

#[test]
fn dedup_tag_links_prefers_manual_then_model_then_sidecar() {
    let input = vec![
        seiri_db::TagLink {
            name: "1girl".to_string(),
            category: TagCategory::General,
            source: TagSource::Sidecar,
            model_id: None,
            confidence: Some(1.0),
        },
        seiri_db::TagLink {
            name: "1girl".to_string(),
            category: TagCategory::General,
            source: TagSource::Model,
            model_id: Some("wd-v3".to_string()),
            confidence: Some(0.92),
        },
        seiri_db::TagLink {
            name: "hatsune miku".to_string(),
            category: TagCategory::Character,
            source: TagSource::Sidecar,
            model_id: None,
            confidence: Some(1.0),
        },
        seiri_db::TagLink {
            name: "hatsune miku".to_string(),
            category: TagCategory::Character,
            source: TagSource::Manual,
            model_id: None,
            confidence: None,
        },
        seiri_db::TagLink {
            name: "hatsune miku".to_string(),
            category: TagCategory::Character,
            source: TagSource::Model,
            model_id: Some("wd-v3".to_string()),
            confidence: Some(0.88),
        },
        seiri_db::TagLink {
            name: "solo".to_string(),
            category: TagCategory::General,
            source: TagSource::Sidecar,
            model_id: None,
            confidence: Some(1.0),
        },
    ];
    let deduped = seiri_db::dedup_tag_links(input);
    assert_eq!(deduped.len(), 3);
    assert_eq!(deduped[0].name, "1girl");
    assert_eq!(deduped[0].source, TagSource::Model);
    assert_eq!(deduped[0].confidence, Some(0.92));
    assert_eq!(deduped[1].name, "hatsune miku");
    assert_eq!(deduped[1].source, TagSource::Manual);
    assert_eq!(deduped[2].name, "solo");
    assert_eq!(deduped[2].source, TagSource::Sidecar);
}

#[test]
fn animated_filter_uses_is_animated_column_not_extension() {
    let db = LibraryDb::open_in_memory().unwrap();
    let mut static_webp = sample("static.webp", MediaKind::Image);
    static_webp.ext = "webp".to_string();
    static_webp.is_animated = Some(false);
    let mut anim_webp = sample("anim.webp", MediaKind::Image);
    anim_webp.ext = "webp".to_string();
    anim_webp.is_animated = Some(true);
    let mut mislabeled_gif = sample("reddit.jpg", MediaKind::Image);
    mislabeled_gif.ext = "jpg".to_string();
    mislabeled_gif.is_animated = Some(true);

    let _ = db.upsert_media(&static_webp).unwrap();
    let anim_webp_id = db.upsert_media(&anim_webp).unwrap();
    let mislabeled_id = db.upsert_media(&mislabeled_gif).unwrap();

    let hits = db.search(&seiri_core::QueryExpr::Animated, 100, 0).unwrap();
    let mut ids: Vec<i64> = hits.into_iter().map(|m| m.id).collect();
    ids.sort_unstable();
    let mut expected = vec![anim_webp_id, mislabeled_id];
    expected.sort_unstable();
    assert_eq!(ids, expected);
}
