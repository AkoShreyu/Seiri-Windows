-- Legacy Seiri v5 library. media_tags primary key is (media_id, tag_id), not (media_id, tag_id, source).
PRAGMA foreign_keys = OFF;
CREATE TABLE library_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
INSERT INTO library_meta (key, value) VALUES ('schema_version', '5');
CREATE TABLE media (
    id INTEGER PRIMARY KEY,
    rel_path TEXT NOT NULL UNIQUE,
    file_name TEXT NOT NULL,
    ext TEXT NOT NULL,
    kind TEXT NOT NULL,
    byte_size INTEGER NOT NULL,
    width INTEGER,
    height INTEGER,
    duration_ms INTEGER,
    content_hash TEXT,
    mtime_utc TEXT NOT NULL,
    taken_at TEXT,
    added_at TEXT NOT NULL,
    is_favorite INTEGER NOT NULL DEFAULT 0,
    is_missing INTEGER NOT NULL DEFAULT 0,
    sidecar_rel TEXT,
    sidecar_mtime TEXT,
    tag_count INTEGER NOT NULL DEFAULT 0,
    tagged_at TEXT,
    thumb_rel TEXT,
    rating TEXT,
    tag_error TEXT,
    color_bucket TEXT
);
INSERT INTO media (
    id, rel_path, file_name, ext, kind, byte_size, width, height, duration_ms, content_hash,
    mtime_utc, taken_at, added_at, is_favorite, is_missing, sidecar_rel, sidecar_mtime,
    tag_count, tagged_at, thumb_rel, rating, tag_error, color_bucket
) VALUES
    (1, 'hutao.png', 'hutao.png', 'png', 'image', 1200, 800, 1200, NULL, 'hash-hutao',
     '2024-01-02T00:00:00Z', '2024-01-01T00:00:00Z', '2024-01-02T00:00:00Z', 1, 0, NULL, NULL,
     1, '2024-01-03T00:00:00Z', 'thumbs/hutao.jpg', 'sensitive', NULL, 'red'),
    (2, 'clip.mp4', 'clip.mp4', 'mp4', 'video', 4096, 1920, 1080, 1500, 'hash-clip',
     '2024-06-01T00:00:00Z', '2024-05-01T00:00:00Z', '2024-06-02T00:00:00Z', 0, 0, 'clip.txt', '2024-06-02T00:00:00Z',
     1, '2024-06-02T00:00:00Z', NULL, 'general', NULL, NULL);
CREATE TABLE tags (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    category TEXT NOT NULL DEFAULT 'general',
    use_count INTEGER NOT NULL DEFAULT 0
);
INSERT INTO tags (id, name, category, use_count) VALUES
    (1, 'hatsune miku', 'character', 1),
    (2, 'smile', 'general', 1);
CREATE TABLE media_tags (
    media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
    tag_id INTEGER NOT NULL REFERENCES tags(id),
    source TEXT NOT NULL,
    model_id TEXT,
    confidence REAL,
    PRIMARY KEY (media_id, tag_id)
);
-- No sidecar file: Legacy stored some manual edits as source 'sidecar'. v6 maps those to 'manual'.
INSERT INTO media_tags (media_id, tag_id, source, model_id, confidence) VALUES
    (1, 1, 'sidecar', NULL, NULL),
    (2, 2, 'sidecar', NULL, NULL);
CREATE TABLE embeddings (
    media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
    model_id TEXT NOT NULL,
    dim INTEGER NOT NULL,
    vector BLOB NOT NULL,
    PRIMARY KEY (media_id, model_id)
);
INSERT INTO embeddings (media_id, model_id, dim, vector) VALUES
    (1, 'clip', 2, X'0000803f00000000');
