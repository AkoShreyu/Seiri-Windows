//! Danbooru `tag_aliases.json` / `tag_implications.json` download, cache & `seiri-db` graph sync (`M6-T01`).

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::Duration;

use seiri_core::normalize_tag_name;
use seiri_db::LibraryDb;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::TaggerError;
use crate::labels::split_csv_line;

pub const DANBOORU_ALIASES_URL: &str =
    "https://danbooru.donmai.us/tag_aliases.json?search[status]=active";
pub const DANBOORU_IMPLICATIONS_URL: &str =
    "https://danbooru.donmai.us/tag_implications.json?search[status]=active";
pub const TAGCOMPLETE_CSV_FALLBACK_URL: &str = "https://raw.githubusercontent.com/DominikDoom/a1111-sd-webui-tagcomplete/main/tags/danbooru.csv";

#[derive(Debug, Clone)]
pub struct DanbooruEndpoints {
    pub aliases_url: String,
    pub implications_url: String,
    pub fallback_csv_url: String,
    pub max_pages: u32,
}

impl Default for DanbooruEndpoints {
    fn default() -> Self {
        Self {
            aliases_url: DANBOORU_ALIASES_URL.to_string(),
            implications_url: DANBOORU_IMPLICATIONS_URL.to_string(),
            fallback_csv_url: TAGCOMPLETE_CSV_FALLBACK_URL.to_string(),
            max_pages: 40,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedDanbooruGraph {
    #[serde(default)]
    pub aliases: BTreeMap<String, String>,
    #[serde(default)]
    pub implications: Vec<(String, String)>,
    #[serde(default)]
    pub implication_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DanbooruSyncReport {
    pub aliases_upserted: usize,
    pub implications_upserted: usize,
    pub used_fallback_csv: bool,
}

#[must_use]
pub fn tag_aliases_cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join("tag-aliases.json")
}

/// Download active Danbooru aliases + implications (with tagcomplete CSV fallback),
/// cache to `data_dir/tag-aliases.json`, and persist both into `db`.
///
/// # Errors
///
/// Returns [`TaggerError`] if neither aliases endpoint nor CSV fallback succeeds, or DB write fails.
pub fn sync_danbooru_graph(
    db: &LibraryDb,
    data_dir: &Path,
    endpoints: &DanbooruEndpoints,
) -> Result<DanbooruSyncReport, TaggerError> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .into();

    let mut aliases: BTreeMap<String, String> = BTreeMap::new();
    let mut used_fallback_csv = false;

    match fetch_danbooru_pairs(&agent, &endpoints.aliases_url, endpoints.max_pages) {
        Ok(pairs) if !pairs.is_empty() => {
            for (ant, cons) in pairs {
                aliases.insert(ant, cons);
            }
        }
        Ok(_) | Err(_) => {
            let fallback = fetch_tagcomplete_csv_aliases(&agent, &endpoints.fallback_csv_url)?;
            if fallback.is_empty() {
                return Err(TaggerError::Http(
                    "could not fetch Danbooru aliases from primary API or CSV fallback".to_string(),
                ));
            }
            used_fallback_csv = true;
            for (ant, cons) in fallback {
                aliases.insert(ant, cons);
            }
        }
    }

    let implications =
        fetch_danbooru_pairs(&agent, &endpoints.implications_url, endpoints.max_pages)
            .unwrap_or_default();

    let cached = CachedDanbooruGraph {
        aliases: aliases.clone(),
        implications: implications.clone(),
        implication_count: implications.len(),
    };
    fs::create_dir_all(data_dir)?;
    let json_text = serde_json::to_string_pretty(&cached)?;
    fs::write(tag_aliases_cache_path(data_dir), json_text)?;

    let alias_pairs: Vec<(String, String)> = aliases.into_iter().collect();
    let (aliases_upserted, implications_upserted) =
        db.upsert_danbooru_graph(&alias_pairs, &implications)?;

    Ok(DanbooruSyncReport {
        aliases_upserted,
        implications_upserted,
        used_fallback_csv,
    })
}

/// Import an existing cached `tag-aliases.json` into `db` without network access.
///
/// # Errors
///
/// Returns [`TaggerError`] on read, JSON parse, or SQLite write failure.
pub fn import_cached_danbooru_json(
    db: &LibraryDb,
    json_path: &Path,
) -> Result<(usize, usize), TaggerError> {
    let text = fs::read_to_string(json_path)?;
    let cached: CachedDanbooruGraph = serde_json::from_str(&text)?;
    let alias_pairs: Vec<(String, String)> = cached.aliases.into_iter().collect();
    Ok(db.upsert_danbooru_graph(&alias_pairs, &cached.implications)?)
}

fn fetch_danbooru_pairs(
    agent: &ureq::Agent,
    base_url: &str,
    max_pages: u32,
) -> Result<Vec<(String, String)>, TaggerError> {
    let mut out = Vec::new();
    for page in 1..=max_pages.max(1) {
        let sep = if base_url.contains('?') { '&' } else { '?' };
        let url = format!("{base_url}{sep}limit=1000&page={page}");
        let mut resp = agent
            .get(&url)
            .header(
                "User-Agent",
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Seiri/1.0",
            )
            .header("Accept", "application/json")
            .call()
            .map_err(|e| TaggerError::Http(e.to_string()))?;
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| TaggerError::Http(e.to_string()))?;
        let rows: Vec<Value> = serde_json::from_str(&text)?;
        if rows.is_empty() {
            break;
        }
        let row_count = rows.len();
        for row in rows {
            let status = row
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("active");
            if !status.eq_ignore_ascii_case("active") {
                continue;
            }
            let Some(ant) = row.get("antecedent_name").and_then(Value::as_str) else {
                continue;
            };
            let Some(cons) = row.get("consequent_name").and_then(Value::as_str) else {
                continue;
            };
            let a = normalize_tag_name(ant);
            let c = normalize_tag_name(cons);
            if !a.is_empty() && !c.is_empty() && a != c {
                out.push((a, c));
            }
        }
        if row_count < 1000 {
            break;
        }
    }
    Ok(out)
}

fn fetch_tagcomplete_csv_aliases(
    agent: &ureq::Agent,
    url: &str,
) -> Result<Vec<(String, String)>, TaggerError> {
    let mut resp = agent
        .get(url)
        .header(
            "User-Agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Seiri/1.0",
        )
        .call()
        .map_err(|e| TaggerError::Http(e.to_string()))?;
    let reader = BufReader::new(resp.body_mut().as_reader());
    let mut out = Vec::new();
    for (idx, line_res) in reader.lines().enumerate() {
        let line = line_res?;
        if idx == 0 || line.trim().is_empty() {
            continue;
        }
        let parts = split_csv_line(&line);
        if parts.len() < 4 {
            continue;
        }
        let canonical = normalize_tag_name(&parts[0]);
        if canonical.is_empty() {
            continue;
        }
        for alias_col in &parts[3..] {
            for alias in alias_col.split(',') {
                let norm = normalize_tag_name(alias);
                if !norm.is_empty() && norm != canonical {
                    out.push((norm, canonical.clone()));
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiri_core::{MediaKind, MediaUpsert, TagCategory, TagSource, parse_query};
    use seiri_db::ScoredTag;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("seiri-danbooru-{label}-{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn danbooru_sync_populates_aliases_and_implications_in_sqlite_and_json_cache() {
        let aliases_json = r#"[
          {"antecedent_name": "miku", "consequent_name": "hatsune_miku", "status": "active"},
          {"antecedent_name": "old_tag", "consequent_name": "retired_tag", "status": "deleted"}
        ]"#;
        let impls_json = r#"[
          {"antecedent_name": "hatsune_miku", "consequent_name": "vocaloid", "status": "active"}
        ]"#;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let a_body = aliases_json.as_bytes().to_vec();
        let i_body = impls_json.as_bytes().to_vec();
        let srv = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut req = [0u8; 2048];
                let n = stream.read(&mut req).unwrap_or(0);
                let txt = String::from_utf8_lossy(&req[..n]);
                let path = txt
                    .lines()
                    .next()
                    .unwrap_or("")
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/");
                let body = if path.starts_with("/tag_aliases") {
                    &a_body
                } else {
                    &i_body
                };
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(hdr.as_bytes()).unwrap();
                stream.write_all(body).unwrap();
                stream.flush().unwrap();
            }
        });

        let dir = temp_dir("sync");
        let db = LibraryDb::open_in_memory().unwrap();
        let media_id = db
            .upsert_media(&MediaUpsert {
                folder_id: None,
                rel_path: "test.png".to_string(),
                file_name: "test.png".to_string(),
                ext: "png".to_string(),
                kind: MediaKind::Image,
                byte_size: 42,
                width: Some(10),
                height: Some(10),
                duration_ms: None,
                content_hash: None,
                mtime_utc: "2026-12-27T00:00:00Z".to_string(),
                taken_at: None,
                added_at: "2026-12-27T00:00:00Z".to_string(),
                sidecar_rel: None,
                sidecar_mtime: None,
                thumb_rel: None,
                is_animated: None,
            })
            .unwrap();
        db.replace_tags(
            media_id,
            TagSource::Model,
            Some("wd"),
            &[ScoredTag {
                name: "hatsune miku".to_string(),
                category: TagCategory::Character,
                confidence: Some(0.95),
                model_id: Some("wd".to_string()),
            }],
        )
        .unwrap();

        let report = sync_danbooru_graph(
            &db,
            &dir,
            &DanbooruEndpoints {
                aliases_url: format!("{base}/tag_aliases.json"),
                implications_url: format!("{base}/tag_implications.json"),
                fallback_csv_url: format!("{base}/fallback.csv"),
                max_pages: 2,
            },
        )
        .unwrap();
        srv.join().unwrap();

        assert_eq!(report.aliases_upserted, 1);
        assert_eq!(report.implications_upserted, 1);
        assert!(!report.used_fallback_csv);
        assert!(tag_aliases_cache_path(&dir).is_file());

        // Alias search `miku` and implication parent search `vocaloid` both resolve `hatsune miku`.
        assert_eq!(db.search(&parse_query("miku"), 10, 0).unwrap().len(), 1);
        assert_eq!(db.search(&parse_query("vocaloid"), 10, 0).unwrap().len(), 1);

        let _ = fs::remove_dir_all(dir);
    }
}
