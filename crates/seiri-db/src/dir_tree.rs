//! Per-root cached directory tree builder and subtree SQL filtering (`Polish #3`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use rusqlite::{params, params_from_iter, types::Value};

use crate::{DbError, LibraryDb};

/// One subdirectory node inside a watched library root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirTreeNode {
    pub folder_id: i64,
    /// Logical directory path relative to the root (e.g. `"2025"` or `"2025/summer"`).
    pub rel_dir: String,
    pub parent_dir: Option<String>,
    pub name: String,
    pub recursive_count: usize,
    pub has_children: bool,
    /// Raw `media.rel_path` prefixes matching this directory cleanly (normally `[rel_dir]`,
    /// or collision-prefixed variants stripped from `allocate_rel`).
    pub db_prefixes: Vec<String>,
}

/// Cached hierarchical directory tree for a single library folder.
#[derive(Debug, Clone, Default)]
pub struct FolderDirectoryTree {
    pub folder_id: i64,
    pub nodes: HashMap<String, DirTreeNode>,
    pub children: HashMap<Option<String>, Vec<String>>,
}

impl FolderDirectoryTree {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    #[must_use]
    pub fn children_of(&self, parent: Option<&str>) -> Vec<&DirTreeNode> {
        let key = parent.map(str::to_string);
        let Some(list) = self.children.get(&key) else {
            return Vec::new();
        };
        list.iter().filter_map(|k| self.nodes.get(k)).collect()
    }
}

fn is_hex8(s: &str) -> bool {
    s.len() == 8 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn split_collision_candidate<'a>(
    rel_path: &'a str,
    folder_name: &str,
) -> Option<(&'a str, &'a str, bool)> {
    let (first, rest) = rel_path.split_once('/')?;
    if folder_name.is_empty() || rest.is_empty() {
        return None;
    }
    if first == folder_name {
        return Some((first, rest, false));
    }
    if let Some(suffix) = first
        .strip_prefix(folder_name)
        .and_then(|s| s.strip_prefix('-'))
        && is_hex8(suffix)
    {
        return Some((first, rest, true));
    }
    None
}

fn escape_like_prefix(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '%' => out.push_str("\\%"),
            '_' => out.push_str("\\_"),
            other => out.push(other),
        }
    }
    out
}

impl LibraryDb {
    /// Build a hierarchical directory tree for `folder_id` using `ix_media_folder_missing_rel`.
    /// Strips any `allocate_rel` collision prefix (`<name>/` or `<name>-<hex8>/`) cleanly so no
    /// fake root child appears when multiple roots share relative names.
    ///
    /// # Errors
    ///
    /// Propagates SQLite query errors.
    pub fn folder_directory_tree(
        &self,
        folder_id: i64,
        root_path: &str,
    ) -> Result<FolderDirectoryTree, DbError> {
        let clean_root = seiri_core::strip_verbatim_str(root_path);
        let folder_name = Path::new(&clean_root)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();

        let mut stmt = self
            .conn
            .prepare("SELECT rel_path FROM media WHERE folder_id = ?1 AND is_missing = 0")?;
        let rows = stmt.query_map([folder_id], |row| row.get::<_, String>(0))?;

        let mut prefix_checks: HashMap<String, bool> = HashMap::new();
        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut prefixes_map: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut child_sets: HashMap<Option<String>, BTreeSet<String>> = HashMap::new();

        for row_res in rows {
            let rel_path = row_res?;
            let (stripped_prefix, logical_rel) = if let Some((prefix_seg, rest, is_hashed)) =
                split_collision_candidate(&rel_path, &folder_name)
            {
                let should_strip = if is_hashed {
                    true
                } else if let Some(&cached) = prefix_checks.get(prefix_seg) {
                    cached
                } else {
                    let exists_elsewhere: bool = self
                            .conn
                            .query_row(
                                "SELECT EXISTS(SELECT 1 FROM media WHERE rel_path = ?1 AND folder_id != ?2)",
                                params![rest, folder_id],
                                |r| r.get(0),
                            )
                            .unwrap_or(false);
                    prefix_checks.insert(prefix_seg.to_string(), exists_elsewhere);
                    exists_elsewhere
                };
                if should_strip {
                    (Some(prefix_seg), rest)
                } else {
                    (None, rel_path.as_str())
                }
            } else {
                (None, rel_path.as_str())
            };

            let mut parent: Option<String> = None;
            for (slash_idx, _) in logical_rel.match_indices('/') {
                let rel_dir = &logical_rel[..slash_idx];
                if rel_dir.is_empty() {
                    continue;
                }
                let dir_key = rel_dir.to_string();
                *counts.entry(dir_key.clone()).or_insert(0) += 1;
                let db_prefix = match stripped_prefix {
                    Some(col) => format!("{col}/{rel_dir}"),
                    None => dir_key.clone(),
                };
                prefixes_map
                    .entry(dir_key.clone())
                    .or_default()
                    .insert(db_prefix);
                child_sets
                    .entry(parent.clone())
                    .or_default()
                    .insert(dir_key.clone());
                parent = Some(dir_key);
            }
        }

        let has_children_set: HashSet<String> = child_sets.keys().flatten().cloned().collect();
        let mut nodes = HashMap::with_capacity(counts.len());
        for (rel_dir, recursive_count) in counts {
            let (parent_dir, name) = match rel_dir.rsplit_once('/') {
                Some((p, n)) => (Some(p.to_string()), n.to_string()),
                None => (None, rel_dir.clone()),
            };
            let db_prefixes = prefixes_map
                .remove(&rel_dir)
                .map(|s| s.into_iter().collect())
                .unwrap_or_else(|| vec![rel_dir.clone()]);
            let has_children = has_children_set.contains(&rel_dir);
            nodes.insert(
                rel_dir.clone(),
                DirTreeNode {
                    folder_id,
                    rel_dir,
                    parent_dir,
                    name,
                    recursive_count,
                    has_children,
                    db_prefixes,
                },
            );
        }

        let mut children = HashMap::with_capacity(child_sets.len());
        for (parent_key, child_set) in child_sets {
            let mut list: Vec<String> = child_set.into_iter().collect();
            list.sort_by(|a, b| {
                let na = nodes.get(a).map(|n| n.name.as_str()).unwrap_or(a);
                let nb = nodes.get(b).map(|n| n.name.as_str()).unwrap_or(b);
                seiri_core::natural_cmp(na, nb)
            });
            children.insert(parent_key, list);
        }

        Ok(FolderDirectoryTree {
            folder_id,
            nodes,
            children,
        })
    }

    /// Return all present `media.id` rows under `folder_id` whose `rel_path` falls under
    /// any prefix in `db_prefixes` (`rel_path = p OR rel_path LIKE escaped_p || '/%'`).
    ///
    /// # Errors
    ///
    /// Propagates SQLite query errors.
    pub fn media_ids_in_subtree(
        &self,
        folder_id: i64,
        db_prefixes: &[String],
    ) -> Result<HashSet<i64>, DbError> {
        if db_prefixes.is_empty() {
            return Ok(HashSet::new());
        }
        let mut params: Vec<Value> = vec![Value::Integer(folder_id)];
        let mut parts = Vec::with_capacity(db_prefixes.len());
        for prefix in db_prefixes {
            let exact_idx = params.len() + 1;
            let like_idx = params.len() + 2;
            params.push(Value::Text(prefix.clone()));
            params.push(Value::Text(format!("{}/%", escape_like_prefix(prefix))));
            parts.push(format!(
                "(rel_path = ?{exact_idx} OR rel_path LIKE ?{like_idx} ESCAPE '\\')"
            ));
        }
        let sql = format!(
            "SELECT id FROM media WHERE folder_id = ?1 AND is_missing = 0 AND ({})",
            parts.join(" OR ")
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params.iter()), |row| row.get::<_, i64>(0))?;
        let mut out = HashSet::new();
        for row in rows {
            out.insert(row?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiri_core::{MediaKind, MediaUpsert};

    fn sample_upsert(folder_id: i64, rel_path: &str) -> MediaUpsert {
        MediaUpsert {
            folder_id: Some(folder_id),
            rel_path: rel_path.to_string(),
            file_name: rel_path.rsplit('/').next().unwrap_or(rel_path).to_string(),
            ext: "png".to_string(),
            kind: MediaKind::Image,
            byte_size: 100,
            width: Some(10),
            height: Some(10),
            duration_ms: None,
            content_hash: Some(format!("h-{folder_id}-{rel_path}")),
            mtime_utc: "2025-01-01T00:00:00Z".to_string(),
            taken_at: None,
            added_at: "2025-01-01T00:00:00Z".to_string(),
            sidecar_rel: None,
            sidecar_mtime: None,
            thumb_rel: None,
            is_animated: None,
        }
    }

    #[test]
    fn directory_tree_builds_recursive_counts_strips_collision_prefix_and_filters_wildcards() {
        let db = LibraryDb::open_in_memory().unwrap();
        let f1 = db.upsert_folder(r"C:\Lib\Dump", None).unwrap();
        let f2 = db.upsert_folder(r"D:\Other\Dump", None).unwrap();

        db.upsert_media(&sample_upsert(f1, "root.png")).unwrap();
        db.upsert_media(&sample_upsert(f1, "2025/a.png")).unwrap();
        db.upsert_media(&sample_upsert(f1, "2025/summer_100%/b.png"))
            .unwrap();

        // Simulate allocate_rel collision prefix (`Dump/` and `Dump-deadbeef/`) on f2.
        db.upsert_media(&sample_upsert(f2, "Dump/2025/a.png"))
            .unwrap();
        db.upsert_media(&sample_upsert(f2, "Dump-deadbeef/2025/sub/c.png"))
            .unwrap();

        let tree1 = db.folder_directory_tree(f1, r"\\?\C:\Lib\Dump").unwrap();
        let top1 = tree1.children_of(None);
        assert_eq!(top1.len(), 1);
        assert_eq!(top1[0].name, "2025");
        assert_eq!(top1[0].recursive_count, 2);
        assert!(top1[0].has_children);

        let sub1 = tree1.children_of(Some("2025"));
        assert_eq!(sub1.len(), 1);
        assert_eq!(sub1[0].name, "summer_100%");
        let wildcard_ids = db.media_ids_in_subtree(f1, &sub1[0].db_prefixes).unwrap();
        assert_eq!(wildcard_ids.len(), 1);

        let tree2 = db.folder_directory_tree(f2, r"D:\Other\Dump").unwrap();
        let top2 = tree2.children_of(None);
        assert_eq!(top2.len(), 1);
        assert_eq!(
            top2[0].name, "2025",
            "fake root Dump child must be stripped"
        );
        assert_eq!(top2[0].recursive_count, 2);
        let ids2 = db.media_ids_in_subtree(f2, &top2[0].db_prefixes).unwrap();
        assert_eq!(ids2.len(), 2);
    }
}
