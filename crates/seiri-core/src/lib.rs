//! Core domain types, canonical Danbooru tag helpers, `MediaQuery` AST,
//! and pure-Rust layout/sorting algorithms for Seiri for Windows.

/// Application version sourced directly from the root Cargo workspace.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Canonical Danbooru tag normalization (trim, lowercase, underscores to spaces,
/// collapse repeated whitespace).
#[must_use]
pub fn normalize_tag_name(raw: &str) -> String {
    let replaced = raw.trim().replace('_', " ");
    let mut out = String::with_capacity(replaced.len());
    for (idx, part) in replaced.split_whitespace().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        for ch in part.chars().flat_map(char::to_lowercase) {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_non_empty_semver() {
        assert!(!VERSION.is_empty());
        let core = VERSION.split('-').next().unwrap_or("");
        let parts: Vec<&str> = core.split('.').collect();
        assert_eq!(parts.len(), 3, "expected MAJOR.MINOR.PATCH in {VERSION}");
        for part in parts {
            assert!(
                part.parse::<u64>().is_ok(),
                "non-numeric version segment in {VERSION}"
            );
        }
    }

    #[test]
    fn normalize_tag_name_canonicalizes_danbooru_tags() {
        assert_eq!(normalize_tag_name("  Black_Shirt  "), "black shirt");
        assert_eq!(normalize_tag_name("finger___on   LIPS"), "finger on lips");
        assert_eq!(normalize_tag_name("1girl"), "1girl");
        assert_eq!(normalize_tag_name(""), "");
    }
}
