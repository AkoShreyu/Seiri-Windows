//! Pure Danbooru search bar UX helpers: active-token extraction, suggestion
//! insertion, `MediaQuery` syntax validation, and recent-search history (`M4-T04`).

use seiri_core::{QueryExpr, TagCategory, parse_query};

/// Extracted trailing token currently being edited in the search input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveToken {
    /// Byte index in the input string where the replaceable token begins.
    pub replace_start: usize,
    pub negated: bool,
    pub category: Option<TagCategory>,
    pub raw_category_prefix: Option<String>,
    pub prefix: String,
}

/// Live validation state of the user's `MediaQuery` string.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryValidation {
    pub valid: bool,
    pub summary: String,
    pub warnings: Vec<String>,
    pub expr: QueryExpr,
}

/// Extract the trailing Danbooru token eligible for autocomplete.
/// Returns `None` if the input ends with whitespace, `(`, `)`, or boolean operators.
#[must_use]
pub fn extract_active_token(input: &str) -> Option<ActiveToken> {
    if input.is_empty() || input.ends_with(char::is_whitespace) {
        return None;
    }
    let last_ws = input.rfind(char::is_whitespace).map_or(0, |idx| idx + 1);
    let slice = &input[last_ws..];
    if slice.is_empty() {
        return None;
    }
    let mut inner_start = last_ws;
    for ch in slice.chars() {
        if ch == '(' {
            inner_start += ch.len_utf8();
        } else {
            break;
        }
    }
    let token = &input[inner_start..];
    if token.is_empty() || token == "-" || token == "~" || token.eq_ignore_ascii_case("OR") {
        return None;
    }
    if token.contains('"') || token.ends_with(')') {
        return None;
    }

    let (negated, rest) = match token.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, token),
    };
    if rest.is_empty() {
        return None;
    }

    let (category, raw_category_prefix, prefix) =
        if let Some((cat_raw, body)) = rest.split_once(':') {
            let cat_lower = cat_raw.to_ascii_lowercase();
            let parsed = match cat_lower.as_str() {
                "artist" => Some(TagCategory::Artist),
                "copyright" | "series" => Some(TagCategory::Copyright),
                "character" | "char" => Some(TagCategory::Character),
                "meta" => Some(TagCategory::Meta),
                "general" => Some(TagCategory::General),
                "rating" => Some(TagCategory::Rating),
                "tag" => None,
                _ => return None,
            };
            (parsed, Some(format!("{cat_raw}:")), body.to_string())
        } else {
            (None, None, rest.to_string())
        };

    if prefix.is_empty() || prefix.starts_with("conf>=") {
        return None;
    }

    Some(ActiveToken {
        replace_start: inner_start,
        negated,
        category,
        raw_category_prefix,
        prefix,
    })
}

/// Format a Danbooru tag suggestion into query syntax (e.g. `character:hatsune_miku`).
#[must_use]
pub fn format_tag_token(tag_name: &str, negated: bool, cat_prefix: Option<&str>) -> String {
    let mut out = String::new();
    if negated {
        out.push('-');
    }
    if let Some(prefix) = cat_prefix {
        out.push_str(prefix);
    }
    if tag_name.contains(['(', ')', '"', ':']) {
        out.push('"');
        out.push_str(tag_name);
        out.push('"');
    } else {
        out.push_str(&tag_name.replace(' ', "_"));
    }
    out
}

/// Apply an accepted autocomplete suggestion back into the full search string,
/// appending a trailing space so the user can continue typing terms.
#[must_use]
pub fn apply_suggestion(input: &str, active: &ActiveToken, canonical_name: &str) -> String {
    let mut out = String::from(&input[..active.replace_start]);
    out.push_str(&format_tag_token(
        canonical_name,
        active.negated,
        active.raw_category_prefix.as_deref(),
    ));
    out.push(' ');
    out
}

/// Append or remove a tag term cleanly in a query string (used by Tags Explorer).
#[must_use]
pub fn append_query_term(current: &str, tag_name: &str, negated: bool) -> String {
    let term = format_tag_token(tag_name, negated, None);
    let trimmed = current.trim();
    if trimmed.is_empty() {
        term
    } else {
        format!("{trimmed} {term}")
    }
}

/// Validate a `MediaQuery` string for inline syntax feedback in the command bar.
#[must_use]
pub fn validate_query(input: &str) -> QueryValidation {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return QueryValidation {
            valid: true,
            summary: String::new(),
            warnings: Vec::new(),
            expr: QueryExpr::And(Vec::new()),
        };
    }

    let mut warnings = Vec::new();
    let mut depth: i32 = 0;
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in trimmed.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if !in_quotes {
            if ch == '(' {
                depth += 1;
            } else if ch == ')' {
                depth -= 1;
                if depth < 0 {
                    warnings.push("Unmatched closing `)`".to_string());
                    depth = 0;
                }
            }
        }
    }
    if in_quotes {
        warnings.push("Unclosed quote `\"`".to_string());
    }
    if depth > 0 {
        warnings.push(format!("Unclosed `(` ({depth})"));
    }

    let upper_tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if matches!(
        upper_tokens.first().copied(),
        Some("OR" | "or" | "Or" | "oR" | "~")
    ) || matches!(
        upper_tokens.last().copied(),
        Some("OR" | "or" | "Or" | "oR" | "~")
    ) {
        warnings.push("Dangling OR operator".to_string());
    }

    for tok in &upper_tokens {
        let bare = tok
            .trim_start_matches('-')
            .trim_matches(|c| c == '(' || c == ')');
        if let Some(val) = bare.strip_prefix("conf>=") {
            if val.parse::<f32>().is_err() {
                warnings.push(format!("Invalid confidence `{val}`"));
            }
        } else if let Some(r) = bare.strip_prefix("rating:")
            && !r.is_empty()
            && seiri_core::Rating::parse(r).is_none()
        {
            warnings.push(format!("Unknown rating `{r}`"));
        } else if let Some(k) = bare.strip_prefix("type:")
            && !k.is_empty()
            && seiri_core::MediaKind::parse(k).is_none()
        {
            warnings.push(format!("Unknown type `{k}`"));
        } else if let Some(fv) = bare
            .strip_prefix("fav:")
            .or_else(|| bare.strip_prefix("favorite:"))
            .or_else(|| bare.strip_prefix("favourite:"))
            && !fv.is_empty()
            && !matches!(
                fv.to_ascii_lowercase().as_str(),
                "true" | "false" | "1" | "0" | "yes" | "no" | "y" | "n"
            )
        {
            warnings.push(format!("Unknown favorite value `{fv}`"));
        }
    }

    let expr = parse_query(trimmed);
    let summary = expr.to_string();
    QueryValidation {
        valid: warnings.is_empty(),
        summary,
        warnings,
        expr,
    }
}

/// Push a non-empty search query into a bounded MRU list of recent searches.
pub fn record_recent_search(history: &mut Vec<String>, query: &str, max_items: usize) {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return;
    }
    history.retain(|item| item != trimmed);
    history.insert(0, trimmed.to_string());
    history.truncate(max_items.max(1));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_token_handles_prefixes_and_negation() {
        let t = extract_active_token("character:mik").unwrap();
        assert_eq!(t.category, Some(TagCategory::Character));
        assert_eq!(t.prefix, "mik");
        assert!(!t.negated);
        assert_eq!(
            apply_suggestion("character:mik", &t, "hatsune miku"),
            "character:hatsune_miku "
        );

        let neg = extract_active_token("(black_shirt OR -rating:exp").unwrap();
        assert!(neg.negated);
        assert_eq!(neg.category, Some(TagCategory::Rating));
        assert_eq!(neg.prefix, "exp");
        assert_eq!(
            apply_suggestion("(black_shirt OR -rating:exp", &neg, "explicit"),
            "(black_shirt OR -rating:explicit "
        );
    }

    #[test]
    fn query_validator_flags_unbalanced_parens_quotes_and_accepts_complex_queries() {
        let ok = validate_query("character:miku (black_shirt OR white_shirt) -rating:explicit");
        assert!(ok.valid, "{:?}", ok.warnings);

        let bad_paren = validate_query("(black_shirt OR white_shirt");
        assert!(!bad_paren.valid);
        assert!(bad_paren.warnings.iter().any(|w| w.contains('(')));

        let bad_quote = validate_query("\"unclosed tag");
        assert!(!bad_quote.valid);

        let bad_conf = validate_query("miku conf>=abc");
        assert!(!bad_conf.valid);
    }

    #[test]
    fn recent_searches_dedupes_and_caps() {
        let mut hist = Vec::new();
        record_recent_search(&mut hist, "miku", 3);
        record_recent_search(&mut hist, "solo", 3);
        record_recent_search(&mut hist, "miku", 3);
        assert_eq!(hist, vec!["miku", "solo"]);
    }

    #[test]
    fn format_tag_token_quotes_colons_and_validator_accepts_fav_and_char() {
        assert_eq!(format_tag_token("c:c", false, None), "\"c:c\"");
        let ok = validate_query("char:miku series:vocaloid fav:true -favorite:false");
        assert!(ok.valid, "{:?}", ok.warnings);
        let bad_fav = validate_query("fav:maybe");
        assert!(!bad_fav.valid);
    }
}
