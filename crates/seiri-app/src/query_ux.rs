//! Pure Danbooru search bar UX helpers: active-token extraction, suggestion
//! insertion, `MediaQuery` syntax validation, and recent-search history (`M4-T04`).

use seiri_core::{QueryExpr, TagCategory, normalize_tag_name, parse_query};

/// Polarity for a committed search tag chip (`Include`, `Exclude` `-`, `AnyOf` `~`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SearchChipPolarity {
    Include,
    Exclude,
    AnyOf,
}

impl SearchChipPolarity {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Include => "Include",
            Self::Exclude => "Exclude (-)",
            Self::AnyOf => "Any of (~)",
        }
    }
}

/// A real canonical tag committed as an interactive chip in the gallery search bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchTagChip {
    pub name: String,
    pub category: Option<TagCategory>,
    pub polarity: SearchChipPolarity,
}

impl SearchTagChip {
    #[must_use]
    pub fn display_label(&self) -> String {
        match self.polarity {
            SearchChipPolarity::Include => self.name.clone(),
            SearchChipPolarity::Exclude => format!("-{}", self.name),
            SearchChipPolarity::AnyOf => format!("~{}", self.name),
        }
    }
}

/// Parsed tag draft from the search bar (`-blush`, `~blue_eyes`, `character:mik`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagDraft {
    pub polarity: SearchChipPolarity,
    pub category: Option<TagCategory>,
    pub prefix: String,
}

/// Parse the user's current search input for tag-only autocomplete.
/// Returns `None` when the draft is blank, just a bare operator (`-` / `~`),
/// or carries an unrecognized `prefix:` qualifier.
#[must_use]
pub fn extract_tag_draft(input: &str) -> Option<TagDraft> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (polarity, rest) = if let Some(r) = trimmed.strip_prefix('-') {
        (SearchChipPolarity::Exclude, r.trim_start())
    } else if let Some(r) = trimmed.strip_prefix('~') {
        (SearchChipPolarity::AnyOf, r.trim_start())
    } else {
        (SearchChipPolarity::Include, trimmed)
    };
    if rest.is_empty() {
        return None;
    }
    let (category, body) = if let Some((cat_raw, body)) = rest.split_once(':') {
        let parsed = match cat_raw.to_ascii_lowercase().as_str() {
            "artist" => Some(TagCategory::Artist),
            "copyright" | "series" => Some(TagCategory::Copyright),
            "character" | "char" => Some(TagCategory::Character),
            "meta" => Some(TagCategory::Meta),
            "general" => Some(TagCategory::General),
            "rating" => Some(TagCategory::Rating),
            "tag" => None,
            _ => return None,
        };
        (parsed, body.trim())
    } else {
        (None, rest)
    };
    let prefix = normalize_tag_name(body);
    if prefix.is_empty() {
        return None;
    }
    Some(TagDraft {
        polarity,
        category,
        prefix,
    })
}

/// Insert or update a committed search tag chip without duplicates.
pub fn upsert_search_chip(chips: &mut Vec<SearchTagChip>, chip: SearchTagChip) {
    let canonical = normalize_tag_name(&chip.name);
    if canonical.is_empty() {
        return;
    }
    let normalized = SearchTagChip {
        name: canonical.clone(),
        category: chip.category,
        polarity: chip.polarity,
    };
    if let Some(existing) = chips
        .iter_mut()
        .find(|c| normalize_tag_name(&c.name) == canonical)
    {
        existing.polarity = normalized.polarity;
        if existing.category.is_none() {
            existing.category = normalized.category;
        }
    } else {
        chips.push(normalized);
    }
}

/// Switch a chip's polarity (`Include`, `Exclude`, `AnyOf`) by index.
pub fn set_search_chip_polarity(
    chips: &mut [SearchTagChip],
    index: usize,
    polarity: SearchChipPolarity,
) {
    if let Some(chip) = chips.get_mut(index) {
        chip.polarity = polarity;
    }
}

/// Remove a chip by index.
pub fn remove_search_chip(chips: &mut Vec<SearchTagChip>, index: usize) {
    if index < chips.len() {
        chips.remove(index);
    }
}

/// Serialize committed chips into readable `MediaQuery` text for display / recent searches.
#[must_use]
pub fn serialize_search_chips(chips: &[SearchTagChip]) -> String {
    let mut parts = Vec::new();
    let mut any_of = Vec::new();
    for chip in chips {
        match chip.polarity {
            SearchChipPolarity::Include => parts.push(format_tag_token(&chip.name, false, None)),
            SearchChipPolarity::Exclude => parts.push(format_tag_token(&chip.name, true, None)),
            SearchChipPolarity::AnyOf => any_of.push(format_tag_token(&chip.name, false, None)),
        }
    }
    if any_of.len() == 1 {
        parts.push(any_of.remove(0));
    } else if any_of.len() > 1 {
        parts.push(format!("({})", any_of.join(" OR ")));
    }
    parts.join(" ")
}

/// Compile committed [`SearchTagChip`]s into structured [`QueryExpr`] clauses (`AND`, `NOT`, `OR`).
#[must_use]
pub fn compile_search_chips(chips: &[SearchTagChip]) -> Vec<QueryExpr> {
    let mut clauses = Vec::new();
    let mut any_of = Vec::new();
    for chip in chips {
        let tag_expr = QueryExpr::Tag {
            name: normalize_tag_name(&chip.name),
            category: None,
            min_confidence: None,
            expand_implications: true,
        };
        match chip.polarity {
            SearchChipPolarity::Include => clauses.push(tag_expr),
            SearchChipPolarity::Exclude => clauses.push(QueryExpr::Not(Box::new(tag_expr))),
            SearchChipPolarity::AnyOf => any_of.push(tag_expr),
        }
    }
    match any_of.len() {
        0 => {}
        1 => clauses.push(any_of.remove(0)),
        _ => clauses.push(QueryExpr::Or(any_of)),
    }
    clauses
}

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

    #[test]
    fn strict_tag_draft_handles_exclude_anyof_and_category_prefixes() {
        assert_eq!(extract_tag_draft("   "), None);
        assert_eq!(extract_tag_draft("-"), None);
        assert_eq!(extract_tag_draft("~"), None);
        assert_eq!(extract_tag_draft("unknown:foo"), None);

        let inc = extract_tag_draft("bre").unwrap();
        assert_eq!(inc.polarity, SearchChipPolarity::Include);
        assert_eq!(inc.category, None);
        assert_eq!(inc.prefix, "bre");

        let exc = extract_tag_draft("-blush").unwrap();
        assert_eq!(exc.polarity, SearchChipPolarity::Exclude);
        assert_eq!(exc.prefix, "blush");

        let any = extract_tag_draft("~char:hatsune_miku").unwrap();
        assert_eq!(any.polarity, SearchChipPolarity::AnyOf);
        assert_eq!(any.category, Some(TagCategory::Character));
        assert_eq!(any.prefix, "hatsune miku");
    }

    #[test]
    fn chip_management_and_compilation_preserve_and_or_not_semantics() {
        let mut chips = Vec::new();
        upsert_search_chip(
            &mut chips,
            SearchTagChip {
                name: "1girl".to_string(),
                category: Some(TagCategory::General),
                polarity: SearchChipPolarity::Include,
            },
        );
        upsert_search_chip(
            &mut chips,
            SearchTagChip {
                name: "blush".to_string(),
                category: Some(TagCategory::General),
                polarity: SearchChipPolarity::Exclude,
            },
        );
        upsert_search_chip(
            &mut chips,
            SearchTagChip {
                name: "blue_eyes".to_string(),
                category: Some(TagCategory::General),
                polarity: SearchChipPolarity::AnyOf,
            },
        );
        upsert_search_chip(
            &mut chips,
            SearchTagChip {
                name: "red eyes".to_string(),
                category: Some(TagCategory::General),
                polarity: SearchChipPolarity::AnyOf,
            },
        );
        assert_eq!(chips.len(), 4);
        assert_eq!(
            serialize_search_chips(&chips),
            "1girl -blush (blue_eyes OR red_eyes)"
        );
        let exprs = compile_search_chips(&chips);
        assert_eq!(exprs.len(), 3);
        assert!(matches!(exprs[1], QueryExpr::Not(_)));
        assert!(matches!(exprs[2], QueryExpr::Or(ref v) if v.len() == 2));

        set_search_chip_polarity(&mut chips, 1, SearchChipPolarity::Include);
        assert_eq!(chips[1].polarity, SearchChipPolarity::Include);
        remove_search_chip(&mut chips, 0);
        assert_eq!(chips.len(), 3);
    }
}
