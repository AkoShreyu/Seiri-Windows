//! Danbooru CSV (`selected_tags.csv`) & HuggingFace `config.json` parsers plus
//! multi-model Union-Max tag merging (`M6-T01`, `M6-T03`).

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use seiri_core::{TagCategory, normalize_tag_name};
use seiri_db::ScoredTag;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::TaggerError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelTag {
    pub index: usize,
    pub tag_id: i64,
    pub name: String,
    pub category: TagCategory,
    pub count: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TagThresholdConfig {
    pub general: f32,
    pub character: f32,
    pub franchise: f32,
    pub artist: f32,
    pub meta: f32,
    pub max_tags: usize,
}

impl Default for TagThresholdConfig {
    fn default() -> Self {
        Self {
            general: 0.35,
            character: 0.85,
            franchise: 0.35,
            artist: 0.35,
            meta: 0.35,
            max_tags: 0,
        }
    }
}

impl TagThresholdConfig {
    #[must_use]
    pub fn threshold_for(self, category: TagCategory) -> f32 {
        match category {
            TagCategory::General => self.general,
            TagCategory::Character => self.character,
            TagCategory::Franchise => self.franchise,
            TagCategory::Artist => self.artist,
            TagCategory::Meta => self.meta,
            TagCategory::Rating => 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RatingScore {
    pub name: String,
    pub score: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TagResult {
    pub model_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating: Option<RatingScore>,
    pub tags: Vec<ModelScoredTag>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelScoredTag {
    pub name: String,
    pub category: TagCategory,
    pub score: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
}

impl From<&ModelScoredTag> for ScoredTag {
    fn from(value: &ModelScoredTag) -> Self {
        Self {
            name: value.name.clone(),
            category: value.category,
            confidence: Some(value.score),
            model_id: value.model_id.clone(),
        }
    }
}

/// Map Danbooru numeric CSV category code (`0,1,3,4,5,9`) to [`TagCategory`].
/// Models emit code `3` ("copyright"), which Seiri stores and displays as [`TagCategory::Franchise`].
#[must_use]
pub fn danbooru_code_to_category(code: i64) -> TagCategory {
    match code {
        1 => TagCategory::Artist,
        3 => TagCategory::Franchise,
        4 => TagCategory::Character,
        5 => TagCategory::Meta,
        9 => TagCategory::Rating,
        _ => TagCategory::General,
    }
}

/// Load a model's vocabulary from either `selected_tags.csv` or `config.json`.
///
/// # Errors
///
/// Returns [`TaggerError`] if the file cannot be read or fails validation.
pub fn load_model_tags(path: &Path) -> Result<Vec<ModelTag>, TaggerError> {
    parse_labels_file(path)
}

pub(crate) fn parse_labels_file(path: &Path) -> Result<Vec<ModelTag>, TaggerError> {
    let text = fs::read_to_string(path)?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "json" => parse_config_json_tags(&text),
        "txt" => parse_top_tags_txt(&text),
        _ => parse_selected_tags_csv(&text),
    }
}

/// Parse JoyTag `top_tags.txt` (one Danbooru tag name per line).
///
/// # Errors
///
/// Returns [`TaggerError::InvalidLabels`] when the file contains zero tags.
pub fn parse_top_tags_txt(text: &str) -> Result<Vec<ModelTag>, TaggerError> {
    let normalized = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = Vec::new();
    for line in normalized.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let idx = out.len();
        let lower = trimmed.to_ascii_lowercase();
        let (category, name) = if lower.starts_with("rating:") {
            (TagCategory::Rating, normalize_rating_name(trimmed))
        } else {
            (TagCategory::General, normalize_tag_name(trimmed))
        };
        out.push(ModelTag {
            index: idx,
            tag_id: idx as i64,
            name,
            category,
            count: 0,
        });
    }
    if out.is_empty() {
        return Err(TaggerError::InvalidLabels(
            "top_tags.txt contains no tags".to_string(),
        ));
    }
    Ok(out)
}

/// Parse WD v3 / PixAI v0.9 `selected_tags.csv` (matching Legacy `TagCsvParser.cs`).
///
/// # Errors
///
/// Returns [`TaggerError::InvalidLabels`] when the header lacks a `name` column.
pub fn parse_selected_tags_csv(csv: &str) -> Result<Vec<ModelTag>, TaggerError> {
    let normalized = csv.strip_prefix('\u{feff}').unwrap_or(csv);
    let mut lines = normalized.lines();
    let Some(header) = lines.next() else {
        return Ok(Vec::new());
    };
    let cols = split_csv_line(header);
    let col_idx = |wanted: &str| cols.iter().position(|c| c.eq_ignore_ascii_case(wanted));
    let name_idx = col_idx("name").ok_or_else(|| {
        TaggerError::InvalidLabels("selected_tags.csv is missing a name column".to_string())
    })?;
    let cat_idx = col_idx("category");
    let count_idx = col_idx("count");
    let tag_id_idx = col_idx("tag_id");

    let mut out = Vec::new();
    let mut index = 0usize;
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let parts = split_csv_line(line);
        let raw_name = parts.get(name_idx).map(String::as_str).unwrap_or("");
        if raw_name.trim().is_empty() {
            index += 1;
            continue;
        }
        let category = cat_idx
            .and_then(|i| parts.get(i))
            .and_then(|s| s.parse::<i64>().ok())
            .map_or(TagCategory::General, danbooru_code_to_category);
        let tag_id = tag_id_idx
            .and_then(|i| parts.get(i))
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(index as i64);
        let count = count_idx
            .and_then(|i| parts.get(i))
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        out.push(ModelTag {
            index,
            tag_id,
            name: normalize_tag_name(raw_name),
            category,
            count,
        });
        index += 1;
    }
    Ok(out)
}

/// Parse PixAI v1.0 HuggingFace `config.json` (`tags` + `tags_split`, matching `TagConfigParser.cs`).
///
/// # Errors
///
/// Returns [`TaggerError::InvalidLabels`] on missing/mismatched `tags` or `tags_split`.
pub fn parse_config_json_tags(json: &str) -> Result<Vec<ModelTag>, TaggerError> {
    if json.trim().is_empty() {
        return Err(TaggerError::InvalidLabels(
            "config.json is empty".to_string(),
        ));
    }
    let root: Value = serde_json::from_str(json)?;
    let raw_tags = root
        .get("tags")
        .and_then(Value::as_array)
        .ok_or_else(|| TaggerError::InvalidLabels("config.json is missing tags".to_string()))?;
    let splits = root
        .get("tags_split")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            TaggerError::InvalidLabels("config.json is missing tags_split".to_string())
        })?;
    if raw_tags.is_empty() {
        return Err(TaggerError::InvalidLabels(
            "config.json has no tags".to_string(),
        ));
    }

    let mut parsed_splits = Vec::with_capacity(splits.len());
    let mut total = 0usize;
    for pair in splits {
        let arr = pair
            .as_array()
            .ok_or_else(|| TaggerError::InvalidLabels("malformed tags_split entry".to_string()))?;
        if arr.len() < 2 {
            return Err(TaggerError::InvalidLabels(
                "tags_split entry must have [category, count]".to_string(),
            ));
        }
        let cat_name = arr[0].as_str().unwrap_or("");
        let count_i64 = arr[1].as_i64().ok_or_else(|| {
            TaggerError::InvalidLabels("tags_split count is not an integer".to_string())
        })?;
        if count_i64 < 0 {
            return Err(TaggerError::InvalidLabels(format!(
                "negative tags_split count for '{cat_name}'"
            )));
        }
        let count = usize::try_from(count_i64).unwrap_or(0);
        total += count;
        parsed_splits.push((map_config_category(cat_name), count));
    }
    if total != raw_tags.len() {
        return Err(TaggerError::InvalidLabels(format!(
            "tags_split sum ({total}) does not match tags length ({})",
            raw_tags.len()
        )));
    }

    let mut out = Vec::with_capacity(raw_tags.len());
    let mut idx = 0usize;
    for (category, count) in parsed_splits {
        for _ in 0..count {
            let raw = raw_tags[idx].as_str().unwrap_or("");
            let name = if category == TagCategory::Rating {
                normalize_rating_name(raw)
            } else {
                normalize_tag_name(raw)
            };
            out.push(ModelTag {
                index: idx,
                tag_id: idx as i64,
                name,
                category,
                count: 0,
            });
            idx += 1;
        }
    }
    Ok(out)
}

fn map_config_category(raw: &str) -> TagCategory {
    match raw.trim().to_ascii_lowercase().as_str() {
        "character" => TagCategory::Character,
        // Models call it "copyright"; Seiri stores and displays it as Franchise.
        "copyright" | "franchise" => TagCategory::Franchise,
        // PixAI v1.0 emits 4,917 style tags under "style"; always map them to Artist.
        "artist" | "style" => TagCategory::Artist,
        "meta" => TagCategory::Meta,
        "rating" => TagCategory::Rating,
        _ => TagCategory::General,
    }
}

fn normalize_rating_name(raw: &str) -> String {
    let low = raw.trim().to_ascii_lowercase();
    match low.as_str() {
        "rating:g" | "general" => "general".to_string(),
        "rating:s" | "sensitive" => "sensitive".to_string(),
        "rating:q" | "questionable" => "questionable".to_string(),
        "rating:e" | "explicit" => "explicit".to_string(),
        other => normalize_tag_name(other.strip_prefix("rating:").unwrap_or(other)),
    }
}

/// Convert raw model logits/probabilities into scored tags filtered by category thresholds.
#[must_use]
pub fn scores_to_tag_result(
    model_id: &str,
    scores: &[f32],
    vocabulary: &[ModelTag],
    thresholds: TagThresholdConfig,
) -> TagResult {
    scores_to_tag_result_with_cap(model_id, scores, vocabulary, thresholds, usize::MAX)
}

/// Like [`scores_to_tag_result`], but allows a higher hard cap (e.g. Testing Lab sweeps up to `512`).
#[must_use]
pub fn scores_to_tag_result_with_cap(
    model_id: &str,
    scores: &[f32],
    vocabulary: &[ModelTag],
    thresholds: TagThresholdConfig,
    hard_cap: usize,
) -> TagResult {
    let mut rating: Option<RatingScore> = None;
    let mut kept = Vec::new();
    for tag in vocabulary {
        let Some(&score) = scores.get(tag.index) else {
            continue;
        };
        if tag.category == TagCategory::Rating {
            if rating.as_ref().is_none_or(|r| score > r.score) {
                rating = Some(RatingScore {
                    name: normalize_rating_name(&tag.name),
                    score,
                    model_id: Some(model_id.to_string()),
                });
            }
            continue;
        }
        let thresh = thresholds.threshold_for(tag.category);
        if score < thresh || tag.name.is_empty() {
            continue;
        }
        kept.push(ModelScoredTag {
            name: tag.name.clone(),
            category: tag.category,
            score,
            model_id: Some(model_id.to_string()),
        });
    }
    cap_tag_result_with_cap(
        TagResult {
            model_id: model_id.to_string(),
            rating,
            tags: kept,
        },
        thresholds.max_tags,
        hard_cap,
    )
}

/// Ordered Danbooru rating severity (`explicit` > `questionable` > `sensitive` > `general`).
#[must_use]
pub fn rating_severity(name: &str) -> u8 {
    match normalize_rating_name(name).as_str() {
        "explicit" => 3,
        "questionable" => 2,
        "sensitive" => 1,
        _ => 0,
    }
}

/// Pick the more explicit rating (`explicit > questionable > sensitive > general`), breaking
/// ties by higher confidence score.
fn is_rating_more_explicit(candidate: &RatingScore, current: &RatingScore) -> bool {
    let cand_sev = rating_severity(&candidate.name);
    let cur_sev = rating_severity(&current.name);
    cand_sev > cur_sev || (cand_sev == cur_sev && candidate.score > current.score)
}

/// Apply sigmoid `1 / (1 + e^-x)` in place for raw-logit models such as JoyTag.
pub fn apply_sigmoid_in_place(scores: &mut [f32]) {
    for v in scores {
        *v = 1.0 / (1.0 + (-*v).exp());
    }
}

/// Combine multiple model outputs for a single frame using **Union-Max** (`M6-T03`).
/// When models disagree on rating, the most explicit rating wins (`explicit > questionable > sensitive > general`).
#[must_use]
pub fn union_max_tag_results(results: &[TagResult], max_tags: usize) -> TagResult {
    if results.is_empty() {
        return TagResult {
            model_id: "merge".to_string(),
            rating: None,
            tags: Vec::new(),
        };
    }
    if results.len() == 1 {
        return cap_tag_result_with_cap(results[0].clone(), max_tags, usize::MAX);
    }

    let mut best_rating: Option<RatingScore> = None;
    let mut by_name: HashMap<String, ModelScoredTag> = HashMap::new();
    let mut model_ids = Vec::with_capacity(results.len());

    for res in results {
        if !res.model_id.is_empty() && !model_ids.contains(&res.model_id) {
            model_ids.push(res.model_id.clone());
        }
        if let Some(ref r) = res.rating
            && best_rating
                .as_ref()
                .is_none_or(|cur| is_rating_more_explicit(r, cur))
        {
            best_rating = Some(r.clone());
        }
        for tag in &res.tags {
            if tag.category == TagCategory::Rating {
                continue;
            }
            let key = tag.name.to_ascii_lowercase();
            match by_name.get_mut(&key) {
                Some(existing) => {
                    if tag.score > existing.score {
                        *existing = tag.clone();
                    }
                }
                None => {
                    by_name.insert(key, tag.clone());
                }
            }
        }
    }

    cap_tag_result_with_cap(
        TagResult {
            model_id: model_ids.join("+"),
            rating: best_rating,
            tags: by_name.into_values().collect(),
        },
        max_tags,
        usize::MAX,
    )
}

/// Merge per-frame video tagging results (`Phase D`):
/// - Keeps tags seen in at least `min_frames` (`>= 2` when `frames >= 4`, `>= 1` otherwise) using their peak confidence.
/// - Escalates rating to the **most explicit** rating seen on any frame (`explicit > questionable > sensitive > general`).
#[must_use]
pub fn merge_video_frame_results(frame_results: &[TagResult], max_tags: usize) -> TagResult {
    let n = frame_results.len();
    if n <= 1 {
        return union_max_tag_results(frame_results, max_tags);
    }
    let min_frames = if n >= 4 { 2 } else { 1 };

    let mut best_rating: Option<RatingScore> = None;
    let mut by_name: HashMap<String, (usize, ModelScoredTag)> = HashMap::new();
    let mut model_ids = Vec::new();

    for frame in frame_results {
        if !frame.model_id.is_empty() && !model_ids.contains(&frame.model_id) {
            model_ids.push(frame.model_id.clone());
        }
        if let Some(ref r) = frame.rating
            && best_rating
                .as_ref()
                .is_none_or(|cur| is_rating_more_explicit(r, cur))
        {
            best_rating = Some(r.clone());
        }
        for tag in &frame.tags {
            if tag.category == TagCategory::Rating {
                continue;
            }
            let key = tag.name.to_ascii_lowercase();
            match by_name.get_mut(&key) {
                Some((count, existing)) => {
                    *count += 1;
                    if tag.score > existing.score {
                        *existing = tag.clone();
                    }
                }
                None => {
                    by_name.insert(key, (1, tag.clone()));
                }
            }
        }
    }

    let tags = by_name
        .into_values()
        .filter_map(|(count, tag)| (count >= min_frames).then_some(tag))
        .collect();

    cap_tag_result_with_cap(
        TagResult {
            model_id: model_ids.join("+"),
            rating: best_rating,
            tags,
        },
        max_tags,
        usize::MAX,
    )
}

/// Sort tags descending by score (breaking ties deterministically by name).
/// `max_tags == 0` keeps every tag above threshold (uncapped).
#[must_use]
pub fn cap_tag_result(result: TagResult, max_tags: usize) -> TagResult {
    cap_tag_result_with_cap(result, max_tags, usize::MAX)
}

/// Sort tags descending by score (breaking ties deterministically by name).
/// `max_tags == 0` keeps every tag above threshold (uncapped); otherwise truncates to `[1, hard_cap]`.
#[must_use]
pub fn cap_tag_result_with_cap(
    mut result: TagResult,
    max_tags: usize,
    hard_cap: usize,
) -> TagResult {
    result.tags.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.name.cmp(&b.name))
    });
    if max_tags > 0 {
        let cap = max_tags.clamp(1, hard_cap.max(1));
        result.tags.truncate(cap);
    }
    result
}

pub(crate) fn split_csv_line(line: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if in_quotes => {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            }
            '"' if cur.trim().is_empty() => {
                cur.clear();
                in_quotes = true;
            }
            ',' if !in_quotes => {
                parts.push(cur.trim().to_string());
                cur.clear();
            }
            other => cur.push(other),
        }
    }
    parts.push(cur.trim().to_string());
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_and_config_parsers_map_categories_and_ratings() {
        let csv = "tag_id,name,category,count\n\
                   999,rating:sensitive,9,10\n\
                   100,hatsune_miku,4,500\n\
                   200,1girl,0,1000\n\
                   300,vocaloid,3,800\n";
        let parsed = parse_selected_tags_csv(csv).unwrap();
        assert_eq!(parsed.len(), 4);
        assert_eq!(parsed[0].category, TagCategory::Rating);
        assert_eq!(parsed[1].name, "hatsune miku");
        assert_eq!(parsed[1].category, TagCategory::Character);
        assert_eq!(parsed[3].category, TagCategory::Franchise);

        let cfg = r#"{
          "tags": ["rating:e", "rem_(re:zero)", "blue_hair", "watercolor_style", "highres"],
          "tags_split": [["rating", 1], ["character", 1], ["general", 1], ["style", 1], ["meta", 1]]
        }"#;
        let cfg_tags = parse_config_json_tags(cfg).unwrap();
        assert_eq!(cfg_tags[0].name, "explicit");
        assert_eq!(cfg_tags[0].category, TagCategory::Rating);
        assert_eq!(cfg_tags[1].category, TagCategory::Character);
        assert_eq!(cfg_tags[2].name, "blue hair");
        assert_eq!(cfg_tags[3].category, TagCategory::Artist);
        assert_eq!(cfg_tags[4].category, TagCategory::Meta);
    }

    #[test]
    fn union_max_keeps_highest_score_and_preserves_top_rating() {
        let r1 = TagResult {
            model_id: "m1".to_string(),
            rating: Some(RatingScore {
                name: "general".to_string(),
                score: 0.70,
                model_id: Some("m1".to_string()),
            }),
            tags: vec![
                ModelScoredTag {
                    name: "1girl".to_string(),
                    category: TagCategory::General,
                    score: 0.61,
                    model_id: Some("m1".to_string()),
                },
                ModelScoredTag {
                    name: "smile".to_string(),
                    category: TagCategory::General,
                    score: 0.80,
                    model_id: Some("m1".to_string()),
                },
            ],
        };
        let r2 = TagResult {
            model_id: "m2".to_string(),
            rating: Some(RatingScore {
                name: "sensitive".to_string(),
                score: 0.91,
                model_id: Some("m2".to_string()),
            }),
            tags: vec![ModelScoredTag {
                name: "1girl".to_string(),
                category: TagCategory::General,
                score: 0.93,
                model_id: Some("m2".to_string()),
            }],
        };
        let merged = union_max_tag_results(&[r1, r2], 128);
        assert_eq!(merged.rating.unwrap().name, "sensitive");
        let girl = merged.tags.iter().find(|t| t.name == "1girl").unwrap();
        assert!((girl.score - 0.93).abs() < 1e-6);
        assert_eq!(girl.model_id.as_deref(), Some("m2"));
    }

    #[test]
    fn top_tags_txt_and_video_consensus_and_explicit_escalation() {
        let txt = "1girl\nlong_hair\nrating:explicit\n";
        let tags = parse_top_tags_txt(txt).unwrap();
        assert_eq!(tags.len(), 3);
        assert_eq!(tags[0].name, "1girl");
        assert_eq!(tags[1].name, "long hair");
        assert_eq!(tags[2].category, TagCategory::Rating);
        assert_eq!(tags[2].name, "explicit");

        let mk_frame = |rating: &str, score: f32, tag_names: &[&str]| TagResult {
            model_id: "joytag+nudenet-v3-320n".to_string(),
            rating: Some(RatingScore {
                name: rating.to_string(),
                score,
                model_id: Some("nudenet-v3-320n".to_string()),
            }),
            tags: tag_names
                .iter()
                .map(|n| ModelScoredTag {
                    name: (*n).to_string(),
                    category: TagCategory::General,
                    score: 0.75,
                    model_id: Some("joytag".to_string()),
                })
                .collect(),
        };

        // 4 frames: tag in only 1 frame is dropped as motion-blur noise; 1 explicit frame wins rating.
        let merged = merge_video_frame_results(
            &[
                mk_frame("general", 0.95, &["1girl", "blurry_noise"]),
                mk_frame("sensitive", 0.70, &["1girl"]),
                mk_frame("explicit", 0.62, &["solo"]),
                mk_frame("general", 0.90, &["solo"]),
            ],
            128,
        );
        assert_eq!(merged.rating.unwrap().name, "explicit");
        let names: Vec<&str> = merged.tags.iter().map(|t| t.name.as_str()).collect();
        assert!(names.contains(&"1girl"));
        assert!(names.contains(&"solo"));
        assert!(!names.contains(&"blurry_noise"));
    }

    #[test]
    fn max_tags_zero_is_uncapped_and_values_above_128_are_preserved() {
        let tags: Vec<ModelScoredTag> = (0..220)
            .map(|i| ModelScoredTag {
                name: format!("tag_{i:03}"),
                category: TagCategory::General,
                score: 0.99 - (i as f32) * 0.001,
                model_id: Some("wd".to_string()),
            })
            .collect();
        let res = TagResult {
            model_id: "wd".to_string(),
            rating: None,
            tags,
        };
        assert_eq!(cap_tag_result(res.clone(), 0).tags.len(), 220);
        assert_eq!(cap_tag_result(res.clone(), 180).tags.len(), 180);
        assert_eq!(cap_tag_result(res, 64).tags.len(), 64);
    }
}
