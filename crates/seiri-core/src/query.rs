//! Structured media search. The text parser is separate from [`QueryExpr`] so a
//! future natural-language translator can emit the AST directly (PLAN.md §4.3).

use crate::tag::{TagCategory, normalize_tag_name};
use crate::{MediaKind, Rating};

/// One node of a media search. Compilation to SQL lives in `seiri-db`.
#[derive(Debug, Clone, PartialEq)]
pub enum QueryExpr {
    And(Vec<QueryExpr>),
    Or(Vec<QueryExpr>),
    Not(Box<QueryExpr>),
    Tag {
        name: String,
        category: Option<TagCategory>,
        min_confidence: Option<f32>,
        expand_implications: bool,
    },
    /// `min_confidence` is not in the PLAN.md sketch; it is set when `conf>=` follows a wildcard.
    TagWildcard {
        pattern: String,
        category: Option<TagCategory>,
        min_confidence: Option<f32>,
    },
    Rating(Rating),
    Kind(MediaKind),
    Animated,
    Favorite(bool),
    FolderPrefix(String),
    ColorBucket(String),
    Untagged,
    TextFilename(String),
}

/// Parse a search string. Malformed input is recovered: unclosed groups are closed,
/// dangling `OR` is dropped, and unknown tokens become tags instead of failing the search.
#[must_use]
pub fn parse_query(input: &str) -> QueryExpr {
    let tokens = tokenize(input);
    let mut parser = Parser { tokens, index: 0 };
    let expr = parser.parse_or();
    flatten(expr)
}

/// Render `expr` in the syntax [`parse_query`] accepts.
#[must_use]
pub fn pretty_query(expr: &QueryExpr) -> String {
    let mut out = String::new();
    write_expr(&mut out, expr);
    out
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    LParen,
    RParen,
    Or,
    Not,
    Conf(f32),
    Atom(String),
}

struct Parser {
    tokens: Vec<Tok>,
    index: usize,
}

impl Parser {
    fn parse_or(&mut self) -> QueryExpr {
        self.skip_closers();
        if self.done() {
            return QueryExpr::And(Vec::new());
        }
        let mut parts = vec![self.parse_and()];
        loop {
            self.skip_or_runs();
            if !self.eat(&Tok::Or) {
                break;
            }
            self.skip_or_runs();
            if self.done() || self.at_rparen() {
                break;
            }
            parts.push(self.parse_and());
        }
        join(true, parts)
    }

    fn parse_and(&mut self) -> QueryExpr {
        let mut parts = Vec::new();
        let mut pending_conf = None;
        loop {
            if self.done() || self.at_or() || self.at_rparen() {
                break;
            }
            if let Some(conf) = self.eat_conf() {
                if let Some(last) = parts.last_mut() {
                    attach_confidence(last, conf);
                } else {
                    pending_conf = Some(conf);
                }
                continue;
            }
            if self.eat(&Tok::Not) {
                let mut inner = self.parse_primary();
                if let Some(conf) = pending_conf.take() {
                    attach_confidence(&mut inner, conf);
                }
                parts.push(QueryExpr::Not(Box::new(inner)));
                continue;
            }
            let mut expr = self.parse_primary();
            if let Some(conf) = pending_conf.take() {
                attach_confidence(&mut expr, conf);
            }
            if !is_empty(&expr) {
                parts.push(expr);
            }
        }
        join(false, parts)
    }

    fn parse_primary(&mut self) -> QueryExpr {
        if self.eat(&Tok::LParen) {
            let inner = self.parse_or();
            let _ = self.eat(&Tok::RParen);
            return inner;
        }
        if let Some(atom) = self.eat_atom() {
            return atom_expr(&atom);
        }
        QueryExpr::And(Vec::new())
    }

    fn eat_conf(&mut self) -> Option<f32> {
        match self.tokens.get(self.index) {
            Some(Tok::Conf(value)) => {
                let value = *value;
                self.index += 1;
                Some(value)
            }
            _ => None,
        }
    }

    fn eat_atom(&mut self) -> Option<String> {
        match self.tokens.get(self.index) {
            Some(Tok::Atom(text)) => {
                let text = text.clone();
                self.index += 1;
                Some(text)
            }
            _ => None,
        }
    }

    fn eat(&mut self, expected: &Tok) -> bool {
        match self.tokens.get(self.index) {
            Some(tok) if tok_eq(tok, expected) => {
                self.index += 1;
                true
            }
            _ => false,
        }
    }

    fn at_or(&self) -> bool {
        matches!(self.tokens.get(self.index), Some(Tok::Or))
    }

    fn at_rparen(&self) -> bool {
        matches!(self.tokens.get(self.index), Some(Tok::RParen))
    }

    fn done(&self) -> bool {
        self.index >= self.tokens.len()
    }

    fn skip_closers(&mut self) {
        while self.at_rparen() {
            self.index += 1;
        }
    }

    fn skip_or_runs(&mut self) {
        // A second OR in `a OR OR b` is noise. The caller eats one real OR.
    }
}

fn tok_eq(tok: &Tok, expected: &Tok) -> bool {
    matches!(
        (tok, expected),
        (Tok::LParen, Tok::LParen)
            | (Tok::RParen, Tok::RParen)
            | (Tok::Or, Tok::Or)
            | (Tok::Not, Tok::Not)
    )
}

fn join(or: bool, mut parts: Vec<QueryExpr>) -> QueryExpr {
    parts.retain(|part| !is_empty(part));
    match parts.len() {
        0 => QueryExpr::And(Vec::new()),
        1 => parts.pop().unwrap_or(QueryExpr::And(Vec::new())),
        _ if or => QueryExpr::Or(parts),
        _ => QueryExpr::And(parts),
    }
}

fn is_empty(expr: &QueryExpr) -> bool {
    match expr {
        QueryExpr::And(parts) | QueryExpr::Or(parts) => parts.is_empty(),
        _ => false,
    }
}

fn flatten(expr: QueryExpr) -> QueryExpr {
    match expr {
        QueryExpr::And(parts) => join(false, parts.into_iter().map(flatten).collect()),
        QueryExpr::Or(parts) => join(true, parts.into_iter().map(flatten).collect()),
        QueryExpr::Not(inner) => QueryExpr::Not(Box::new(flatten(*inner))),
        other => other,
    }
}

fn attach_confidence(expr: &mut QueryExpr, conf: f32) {
    match expr {
        QueryExpr::Tag { min_confidence, .. } | QueryExpr::TagWildcard { min_confidence, .. } => {
            *min_confidence = Some(conf);
        }
        QueryExpr::Not(inner) => attach_confidence(inner, conf),
        QueryExpr::And(parts) | QueryExpr::Or(parts) => {
            if let Some(last) = parts.last_mut() {
                attach_confidence(last, conf);
            }
        }
        _ => {}
    }
}

fn tokenize(input: &str) -> Vec<Tok> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if chars[index].is_whitespace() {
            index += 1;
            continue;
        }
        match chars[index] {
            '(' => {
                tokens.push(Tok::LParen);
                index += 1;
            }
            ')' => {
                tokens.push(Tok::RParen);
                index += 1;
            }
            _ => {
                let start = index;
                while index < chars.len()
                    && !chars[index].is_whitespace()
                    && chars[index] != '('
                    && chars[index] != ')'
                {
                    if chars[index] == '"' {
                        index += 1;
                        while index < chars.len() && chars[index] != '"' {
                            index += 1;
                        }
                        if index < chars.len() {
                            index += 1;
                        }
                    } else {
                        index += 1;
                    }
                }
                push_word(&mut tokens, &chars[start..index].iter().collect::<String>());
            }
        }
    }
    tokens
}

fn push_word(tokens: &mut Vec<Tok>, word: &str) {
    if word.is_empty() {
        return;
    }
    if word == "~" || word.eq_ignore_ascii_case("or") {
        tokens.push(Tok::Or);
        return;
    }
    if let Some(rest) = word.strip_prefix('-') {
        if rest.is_empty() {
            tokens.push(Tok::Not);
            return;
        }
        // `-is:fav` is Favorite(false), not Not(Favorite(true)), so it round-trips.
        if is_negative_favorite(rest) {
            tokens.push(Tok::Atom("is:unfav".to_string()));
            return;
        }
        tokens.push(Tok::Not);
        push_word(tokens, rest);
        return;
    }
    if let Some(value) = confidence_token(word) {
        tokens.push(Tok::Conf(value));
        return;
    }
    tokens.push(Tok::Atom(word.to_string()));
}

fn is_negative_favorite(rest: &str) -> bool {
    let (prefix, value) = split_prefix(rest);
    prefix.as_deref() == Some("is")
        && matches!(
            normalize_tag_name(&value).as_str(),
            "fav" | "favorite" | "favourite"
        )
}

fn confidence_token(word: &str) -> Option<f32> {
    let lower = word.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("conf>=")
        .or_else(|| lower.strip_prefix("confidence>="))?;
    let value: f32 = rest.parse().ok()?;
    if value.is_finite() {
        Some(value.clamp(0.0, 1.0))
    } else {
        None
    }
}

fn atom_expr(raw: &str) -> QueryExpr {
    let (prefix, value) = split_prefix(raw);
    let normalized = normalize_tag_name(&value);
    match prefix.as_deref() {
        Some("type") => match normalized.as_str() {
            "animated" | "anim" => QueryExpr::Animated,
            _ => match MediaKind::parse(&normalized) {
                Some(kind) => QueryExpr::Kind(kind),
                None => tag_expr(&normalize_tag_name(raw), None),
            },
        },
        Some("rating") => match Rating::parse(&normalized) {
            Some(rating) => QueryExpr::Rating(rating),
            None if !normalized.is_empty() => tag_expr(&normalized, Some(TagCategory::Rating)),
            None => QueryExpr::And(Vec::new()),
        },
        Some("is") => match normalized.as_str() {
            "fav" | "favorite" | "favourite" => QueryExpr::Favorite(true),
            "unfav" | "unfavorite" => QueryExpr::Favorite(false),
            "untagged" => QueryExpr::Untagged,
            "animated" | "anim" => QueryExpr::Animated,
            _ => tag_expr(&normalize_tag_name(raw), None),
        },
        Some("folder") | Some("path") => {
            let folder = value.trim().to_string();
            if folder.is_empty() {
                QueryExpr::And(Vec::new())
            } else {
                QueryExpr::FolderPrefix(folder)
            }
        }
        Some("color") | Some("colour") => {
            if normalized.is_empty() {
                QueryExpr::And(Vec::new())
            } else {
                QueryExpr::ColorBucket(normalized)
            }
        }
        Some("file") | Some("filename") | Some("name") => {
            let text = value.trim().to_string();
            if text.is_empty() {
                QueryExpr::And(Vec::new())
            } else {
                QueryExpr::TextFilename(text)
            }
        }
        Some("fav") | Some("favorite") | Some("favourite") => match normalized.as_str() {
            "" | "true" | "1" | "yes" | "y" => QueryExpr::Favorite(true),
            "false" | "0" | "no" | "n" => QueryExpr::Favorite(false),
            _ => tag_expr(&normalize_tag_name(raw), None),
        },
        Some("character") | Some("char") => tag_expr(&normalized, Some(TagCategory::Character)),
        Some("artist") => tag_expr(&normalized, Some(TagCategory::Artist)),
        Some("copyright") | Some("series") => tag_expr(&normalized, Some(TagCategory::Copyright)),
        Some("meta") => tag_expr(&normalized, Some(TagCategory::Meta)),
        Some("general") => tag_expr(&normalized, Some(TagCategory::General)),
        Some("tag") => tag_expr(&normalized, None),
        Some(_) => tag_expr(&normalize_tag_name(raw), None),
        None => tag_expr(&normalized, None),
    }
}

fn split_prefix(raw: &str) -> (Option<String>, String) {
    let Some(idx) = raw.find(':') else {
        return (None, unquote(raw));
    };
    let prefix = &raw[..idx];
    if prefix.is_empty() || !prefix.chars().all(|ch| ch.is_ascii_alphabetic()) {
        return (None, unquote(raw));
    }
    (Some(prefix.to_ascii_lowercase()), unquote(&raw[idx + 1..]))
}

fn unquote(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

fn tag_expr(name: &str, category: Option<TagCategory>) -> QueryExpr {
    if name.is_empty() {
        return QueryExpr::And(Vec::new());
    }
    if name.contains('*') || name.contains('?') {
        QueryExpr::TagWildcard {
            pattern: name.to_string(),
            category,
            min_confidence: None,
        }
    } else {
        QueryExpr::Tag {
            name: name.to_string(),
            category,
            min_confidence: None,
            expand_implications: true,
        }
    }
}

fn write_expr(out: &mut String, expr: &QueryExpr) {
    match expr {
        QueryExpr::And(parts) => write_joined(out, parts, " "),
        QueryExpr::Or(parts) => {
            out.push('(');
            write_joined(out, parts, " OR ");
            out.push(')');
        }
        QueryExpr::Not(inner) => match inner.as_ref() {
            QueryExpr::Tag { .. }
            | QueryExpr::TagWildcard { .. }
            | QueryExpr::Rating(_)
            | QueryExpr::Kind(_)
            | QueryExpr::Animated
            | QueryExpr::Untagged
            | QueryExpr::Favorite(true) => {
                out.push('-');
                write_expr(out, inner);
            }
            other => {
                out.push_str("-(");
                write_expr(out, other);
                out.push(')');
            }
        },
        QueryExpr::Tag {
            name,
            category,
            min_confidence,
            ..
        } => {
            write_name(out, category.as_ref(), name);
            write_conf(out, *min_confidence);
        }
        QueryExpr::TagWildcard {
            pattern,
            category,
            min_confidence,
        } => {
            write_name(out, category.as_ref(), pattern);
            write_conf(out, *min_confidence);
        }
        QueryExpr::Rating(rating) => {
            out.push_str("rating:");
            out.push_str(rating.as_str());
        }
        QueryExpr::Kind(kind) => {
            out.push_str("type:");
            out.push_str(kind.as_str());
        }
        QueryExpr::Animated => out.push_str("type:animated"),
        QueryExpr::Favorite(true) => out.push_str("is:fav"),
        QueryExpr::Favorite(false) => out.push_str("-is:fav"),
        QueryExpr::FolderPrefix(prefix) => write_named(out, "folder", prefix),
        QueryExpr::ColorBucket(bucket) => {
            out.push_str("color:");
            out.push_str(bucket);
        }
        QueryExpr::Untagged => out.push_str("is:untagged"),
        QueryExpr::TextFilename(text) => write_named(out, "file", text),
    }
}

fn write_joined(out: &mut String, parts: &[QueryExpr], sep: &str) {
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            out.push_str(sep);
        }
        let needs_paren =
            matches!(part, QueryExpr::And(items) if items.len() > 1) && sep.contains("OR");
        if needs_paren {
            out.push('(');
            write_expr(out, part);
            out.push(')');
        } else {
            write_expr(out, part);
        }
    }
}

fn write_name(out: &mut String, category: Option<&TagCategory>, name: &str) {
    if let Some(category) = category.filter(|category| **category != TagCategory::General) {
        out.push_str(category.as_str());
        out.push(':');
    }
    push_token(out, name);
}

fn write_named(out: &mut String, prefix: &str, value: &str) {
    out.push_str(prefix);
    out.push(':');
    push_token(out, value);
}

fn push_token(out: &mut String, value: &str) {
    if value.is_empty()
        || value.contains(char::is_whitespace)
        || value.contains(':')
        || value.contains('(')
        || value.contains(')')
    {
        out.push('"');
        out.push_str(&value.replace('"', ""));
        out.push('"');
    } else {
        out.push_str(value);
    }
}

impl std::fmt::Display for QueryExpr {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&pretty_query(self))
    }
}

fn write_conf(out: &mut String, conf: Option<f32>) {
    let Some(conf) = conf else {
        return;
    };
    out.push_str(" conf>=");
    let text = format!("{conf:.4}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() {
        out.push('0');
    } else {
        out.push_str(trimmed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(name: &str) -> QueryExpr {
        QueryExpr::Tag {
            name: name.to_string(),
            category: None,
            min_confidence: None,
            expand_implications: true,
        }
    }

    fn cat(name: &str, category: TagCategory) -> QueryExpr {
        QueryExpr::Tag {
            name: name.to_string(),
            category: Some(category),
            min_confidence: None,
            expand_implications: true,
        }
    }

    #[test]
    fn empty_input_is_an_empty_and() {
        assert_eq!(parse_query("   "), QueryExpr::And(Vec::new()));
    }

    #[test]
    fn spaces_are_and_and_underscores_become_spaces() {
        assert_eq!(
            parse_query("black_shirt 1girl"),
            QueryExpr::And(vec![tag("black shirt"), tag("1girl")])
        );
    }

    #[test]
    fn quoted_phrase_is_one_tag() {
        assert_eq!(parse_query("\"black shirt\""), tag("black shirt"));
    }

    #[test]
    fn or_keyword_builds_an_or_group() {
        assert_eq!(
            parse_query("a OR b"),
            QueryExpr::Or(vec![tag("a"), tag("b")])
        );
    }

    #[test]
    fn tilde_is_or() {
        assert_eq!(
            parse_query("a ~ b ~ c"),
            QueryExpr::Or(vec![tag("a"), tag("b"), tag("c")])
        );
    }

    #[test]
    fn parenthesized_or_inside_and() {
        assert_eq!(
            parse_query("character:miku (black_shirt OR white_shirt)"),
            QueryExpr::And(vec![
                cat("miku", TagCategory::Character),
                QueryExpr::Or(vec![tag("black shirt"), tag("white shirt")]),
            ])
        );
    }

    #[test]
    fn and_binds_tighter_than_or() {
        assert_eq!(
            parse_query("a b OR c d"),
            QueryExpr::Or(vec![
                QueryExpr::And(vec![tag("a"), tag("b")]),
                QueryExpr::And(vec![tag("c"), tag("d")]),
            ])
        );
    }

    #[test]
    fn minus_excludes_a_tag() {
        assert_eq!(
            parse_query("-rating:explicit"),
            QueryExpr::Not(Box::new(QueryExpr::Rating(Rating::Explicit)))
        );
    }

    #[test]
    fn minus_group_negates_the_group() {
        assert_eq!(
            parse_query("-(a OR b)"),
            QueryExpr::Not(Box::new(QueryExpr::Or(vec![tag("a"), tag("b")])))
        );
    }

    #[test]
    fn category_prefixes() {
        assert_eq!(parse_query("artist:wlop"), cat("wlop", TagCategory::Artist));
        assert_eq!(
            parse_query("copyright:vocaloid"),
            cat("vocaloid", TagCategory::Copyright)
        );
        assert_eq!(parse_query("meta:hires"), cat("hires", TagCategory::Meta));
        assert_eq!(
            parse_query("general:solo"),
            cat("solo", TagCategory::General)
        );
    }

    #[test]
    fn character_prefix_with_quoted_spaces() {
        assert_eq!(
            parse_query("character:\"hatsune miku\""),
            cat("hatsune miku", TagCategory::Character)
        );
    }

    #[test]
    fn rating_and_type_and_favorite_and_untagged() {
        assert_eq!(
            parse_query("rating:general"),
            QueryExpr::Rating(Rating::General)
        );
        assert_eq!(
            parse_query("rating:q"),
            QueryExpr::Rating(Rating::Questionable)
        );
        assert_eq!(parse_query("type:video"), QueryExpr::Kind(MediaKind::Video));
        assert_eq!(
            parse_query("type:photos"),
            QueryExpr::Kind(MediaKind::Image)
        );
        assert_eq!(parse_query("is:fav"), QueryExpr::Favorite(true));
        assert_eq!(parse_query("is:favorite"), QueryExpr::Favorite(true));
        assert_eq!(parse_query("-is:fav"), QueryExpr::Favorite(false));
        assert_eq!(parse_query("is:untagged"), QueryExpr::Untagged);
    }

    #[test]
    fn wildcard_and_folder_and_color_and_filename() {
        assert_eq!(
            parse_query("*_hair"),
            QueryExpr::TagWildcard {
                pattern: "* hair".to_string(),
                category: None,
                min_confidence: None,
            }
        );
        assert_eq!(
            parse_query("character:*miku*"),
            QueryExpr::TagWildcard {
                pattern: "*miku*".to_string(),
                category: Some(TagCategory::Character),
                min_confidence: None,
            }
        );
        assert_eq!(
            parse_query("folder:\"My Photos\""),
            QueryExpr::FolderPrefix("My Photos".to_string())
        );
        assert_eq!(
            parse_query("color:Blue"),
            QueryExpr::ColorBucket("blue".to_string())
        );
        assert_eq!(
            parse_query("file:hutao"),
            QueryExpr::TextFilename("hutao".to_string())
        );
    }

    #[test]
    fn confidence_attaches_to_the_previous_tag() {
        assert_eq!(
            parse_query("smile conf>=0.65"),
            QueryExpr::Tag {
                name: "smile".to_string(),
                category: None,
                min_confidence: Some(0.65),
                expand_implications: true,
            }
        );
    }

    #[test]
    fn confidence_before_a_tag_applies_to_it() {
        match parse_query("conf>=0.5 character:miku") {
            QueryExpr::Tag {
                name,
                category,
                min_confidence,
                ..
            } => {
                assert_eq!(name, "miku");
                assert_eq!(category, Some(TagCategory::Character));
                assert_eq!(min_confidence, Some(0.5));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn confidence_is_clamped() {
        match parse_query("smile conf>=2") {
            QueryExpr::Tag { min_confidence, .. } => assert_eq!(min_confidence, Some(1.0)),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn confidence_on_a_wildcard() {
        match parse_query("*_hair conf>=0.4") {
            QueryExpr::TagWildcard {
                pattern,
                min_confidence,
                ..
            } => {
                assert_eq!(pattern, "* hair");
                assert_eq!(min_confidence, Some(0.4));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn dangling_or_is_dropped() {
        assert_eq!(parse_query("a OR"), tag("a"));
        assert_eq!(parse_query("OR OR b"), tag("b"));
    }

    #[test]
    fn unclosed_paren_still_returns_the_inner_query() {
        assert_eq!(
            parse_query("(a OR b"),
            QueryExpr::Or(vec![tag("a"), tag("b")])
        );
    }

    #[test]
    fn extra_closing_parens_are_ignored() {
        assert_eq!(parse_query("a))"), tag("a"));
    }

    #[test]
    fn unknown_prefix_is_kept_as_a_tag() {
        assert_eq!(parse_query("madeup:value"), tag("madeup:value"));
    }

    #[test]
    fn unknown_type_does_not_drop_the_token() {
        assert_eq!(parse_query("type:nope"), tag("type:nope"));
    }

    #[test]
    fn empty_group_disappears_from_an_and() {
        assert_eq!(
            parse_query("a () b"),
            QueryExpr::And(vec![tag("a"), tag("b")])
        );
    }

    #[test]
    fn tag_prefix_does_not_force_a_category() {
        assert_eq!(parse_query("tag:solo"), tag("solo"));
    }

    #[test]
    fn nested_not_and_or() {
        let expr = parse_query("-(a OR -b)");
        assert_eq!(
            expr,
            QueryExpr::Not(Box::new(QueryExpr::Or(vec![
                tag("a"),
                QueryExpr::Not(Box::new(tag("b"))),
            ])))
        );
    }

    #[test]
    fn case_insensitive_or_keyword() {
        assert_eq!(
            parse_query("Red or BLUE"),
            QueryExpr::Or(vec![tag("red"), tag("blue")])
        );
    }

    #[test]
    fn pretty_printer_quotes_spaces_and_prints_prefixes() {
        let expr = parse_query(
            "character:\"hatsune miku\" (black_shirt OR white_shirt) -rating:explicit is:fav",
        );
        let text = pretty_query(&expr);
        assert_eq!(
            text,
            "character:\"hatsune miku\" (\"black shirt\" OR \"white shirt\") -rating:explicit is:fav"
        );
    }

    #[test]
    fn pretty_printer_emits_confidence_and_wildcards() {
        let text = pretty_query(&parse_query("*_hair conf>=0.40"));
        assert_eq!(text, "\"* hair\" conf>=0.4");
    }

    #[test]
    fn pretty_round_trips_a_mixed_query() {
        let original = parse_query(
            "type:video is:untagged folder:vacations color:red file:clip rating:s -solo (a OR b)",
        );
        let rendered = pretty_query(&original);
        assert_eq!(parse_query(&rendered), original);
    }

    #[test]
    fn pretty_of_not_favorite_is_minus_is_fav() {
        assert_eq!(pretty_query(&QueryExpr::Favorite(false)), "-is:fav");
        assert_eq!(parse_query("-is:fav"), QueryExpr::Favorite(false));
    }

    #[test]
    fn implications_default_to_expanded_on_exact_tags() {
        match parse_query("shirt") {
            QueryExpr::Tag {
                expand_implications,
                ..
            } => assert!(expand_implications),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn malformed_confidence_stays_a_tag() {
        assert_eq!(parse_query("conf>=nope"), tag("conf>=nope"));
    }

    #[test]
    fn multiple_filters_stay_in_one_and() {
        assert_eq!(
            parse_query("is:untagged type:image rating:sensitive"),
            QueryExpr::And(vec![
                QueryExpr::Untagged,
                QueryExpr::Kind(MediaKind::Image),
                QueryExpr::Rating(Rating::Sensitive),
            ])
        );
    }

    #[test]
    fn display_matches_pretty() {
        let expr = parse_query("a OR b");
        assert_eq!(expr.to_string(), pretty_query(&expr));
    }

    #[test]
    fn char_series_and_fav_qualifiers_resolve_cleanly() {
        assert_eq!(
            parse_query("char:miku"),
            cat("miku", TagCategory::Character)
        );
        assert_eq!(
            parse_query("series:vocaloid"),
            cat("vocaloid", TagCategory::Copyright)
        );
        assert_eq!(parse_query("fav:true"), QueryExpr::Favorite(true));
        assert_eq!(parse_query("favorite:1"), QueryExpr::Favorite(true));
        assert_eq!(parse_query("fav:false"), QueryExpr::Favorite(false));
        assert_eq!(parse_query("favorite:no"), QueryExpr::Favorite(false));
    }
}
