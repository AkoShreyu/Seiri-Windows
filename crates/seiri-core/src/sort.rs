//! Natural sort with a precomputed key, and stable grouping.
//!
//! The key matches an Explorer-like order: case-insensitive, digit runs compared
//! as numbers (`file2` < `file10`), punctuation before digits. Ranks are computed
//! once per name so a 100k sort does not re-walk the strings at every comparison.
//! Platform locale collation is intentionally not included; this crate stays pure Rust.

use std::cmp::Ordering;

/// Precomputed natural-sort key. Compare keys instead of re-parsing names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NaturalKey {
    atoms: Vec<Atom>,
    tie: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Atom {
    Rank(u32),
    Digits { sig: Vec<u8>, raw_len: u32 },
}

impl PartialOrd for NaturalKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for NaturalKey {
    fn cmp(&self, other: &Self) -> Ordering {
        let n = self.atoms.len().min(other.atoms.len());
        for index in 0..n {
            let order = cmp_atom(&self.atoms[index], &other.atoms[index]);
            if order != Ordering::Equal {
                return order;
            }
        }
        self.atoms
            .len()
            .cmp(&other.atoms.len())
            .then_with(|| self.tie.cmp(&other.tie))
    }
}

fn cmp_atom(a: &Atom, b: &Atom) -> Ordering {
    match (a, b) {
        (Atom::Rank(left), Atom::Rank(right)) => left.cmp(right),
        (
            Atom::Digits {
                sig: left,
                raw_len: left_len,
            },
            Atom::Digits {
                sig: right,
                raw_len: right_len,
            },
        ) => left
            .len()
            .cmp(&right.len())
            .then_with(|| left.cmp(right))
            .then_with(|| left_len.cmp(right_len)),
        (Atom::Rank(rank), Atom::Digits { sig, .. }) => rank.cmp(&digit_rank(sig)),
        (Atom::Digits { sig, .. }, Atom::Rank(rank)) => digit_rank(sig).cmp(rank),
    }
}

fn digit_rank(sig: &[u8]) -> u32 {
    const DIGITS: u32 = 0x100;
    DIGITS + u32::from(sig.first().copied().unwrap_or(b'0'))
}

#[must_use]
pub fn natural_key(text: &str) -> NaturalKey {
    let mut atoms = Vec::new();
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index].is_ascii_digit() {
            let start = index;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            let raw = &bytes[start..index];
            let zeros = raw.iter().take_while(|byte| **byte == b'0').count();
            atoms.push(Atom::Digits {
                sig: raw[zeros..].to_vec(),
                raw_len: u32::try_from(raw.len()).unwrap_or(u32::MAX),
            });
        } else {
            let ch = text[index..].chars().next().unwrap_or('\u{FFFD}');
            atoms.push(Atom::Rank(rank(ch)));
            index += ch.len_utf8();
        }
    }
    NaturalKey {
        atoms,
        tie: text.to_string(),
    }
}

#[must_use]
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    natural_key(a).cmp(&natural_key(b))
}

/// Stable sort by precomputed natural keys of `name`.
///
/// Keys are built once. Equal keys keep their original order (`slice::sort_by` is stable).
pub fn sort_natural<T>(items: &mut Vec<T>, name: impl Fn(&T) -> &str) {
    let mut owned = std::mem::take(items);
    let mut keyed: Vec<(NaturalKey, T)> = owned
        .drain(..)
        .map(|item| {
            let key = natural_key(name(&item));
            (key, item)
        })
        .collect();
    keyed.sort_by(|left, right| left.0.cmp(&right.0));
    items.extend(keyed.into_iter().map(|(_, item)| item));
}

/// Which field a gallery group is built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupField {
    Year,
    Month,
    Day,
    Folder,
    Rating,
    Kind,
    Color,
}

/// The fields grouping reads. Absent dates, ratings, and colors become an empty key
/// that sorts after real keys.
#[derive(Debug, Clone, Copy)]
pub struct GroupInput<'a> {
    pub taken_at: Option<&'a str>,
    pub folder: &'a str,
    pub rating: Option<&'a str>,
    pub kind: &'a str,
    pub color: Option<&'a str>,
}

#[must_use]
pub fn group_label(field: GroupField, item: &GroupInput<'_>) -> String {
    match field {
        GroupField::Year => date_prefix(item.taken_at, 4),
        GroupField::Month => date_prefix(item.taken_at, 7),
        GroupField::Day => date_prefix(item.taken_at, 10),
        GroupField::Folder => item.folder.trim().to_string(),
        GroupField::Rating => item
            .rating
            .map(|value| value.trim().to_ascii_lowercase())
            .filter(|value| !value.is_empty())
            .unwrap_or_default(),
        GroupField::Kind => match item.kind.trim().to_ascii_lowercase().as_str() {
            "image" | "images" => "Images".to_string(),
            "video" | "videos" => "Videos".to_string(),
            other => other.to_string(),
        },
        GroupField::Color => item
            .color
            .map(|value| value.trim().to_ascii_lowercase())
            .filter(|value| !value.is_empty())
            .unwrap_or_default(),
    }
}

fn date_prefix(value: Option<&str>, len: usize) -> String {
    let Some(text) = value.map(str::trim).filter(|text| text.len() >= len) else {
        return String::new();
    };
    let prefix = &text[..len];
    let ok = match len {
        4 => prefix.bytes().all(|byte| byte.is_ascii_digit()),
        7 => is_year_month(prefix),
        _ => {
            prefix.len() >= 10
                && is_year_month(&prefix[..7])
                && prefix.as_bytes()[7] == b'-'
                && is_day(&prefix[8..10])
        }
    };
    if ok {
        prefix.to_string()
    } else {
        String::new()
    }
}

fn is_year_month(prefix: &str) -> bool {
    let bytes = prefix.as_bytes();
    bytes.len() == 7
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[5].is_ascii_digit()
        && bytes[6].is_ascii_digit()
}

fn is_day(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 2 && bytes.iter().all(u8::is_ascii_digit)
}

/// One stable group. `items` keeps the input order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group<T> {
    pub key: String,
    pub items: Vec<T>,
}

/// Stable counting-sort grouping. Groups come out in key order, with empty keys last.
/// Items inside a group keep the order they had in `items`.
pub fn group_stable<T>(items: Vec<T>, key_of: impl Fn(&T) -> String) -> Vec<Group<T>> {
    if items.is_empty() {
        return Vec::new();
    }
    let keys: Vec<String> = items.iter().map(&key_of).collect();
    let mut unique = keys.clone();
    unique.sort_by(|a, b| cmp_group_key(a, b));
    unique.dedup();
    let mut index_of = std::collections::HashMap::<&str, usize>::with_capacity(unique.len());
    for (index, key) in unique.iter().enumerate() {
        index_of.insert(key.as_str(), index);
    }
    let ranks: Vec<usize> = keys.iter().map(|key| index_of[key.as_str()]).collect();
    let mut counts = vec![0usize; unique.len()];
    for rank in &ranks {
        counts[*rank] += 1;
    }
    let mut cursor = Vec::with_capacity(unique.len());
    let mut sum = 0usize;
    for count in &counts {
        cursor.push(sum);
        sum += count;
    }
    let mut order = vec![0usize; items.len()];
    for (item_index, rank) in ranks.into_iter().enumerate() {
        let slot = cursor[rank];
        order[slot] = item_index;
        cursor[rank] = slot + 1;
    }
    let mut pending: Vec<Option<T>> = items.into_iter().map(Some).collect();
    let mut gathered: Vec<T> = order
        .into_iter()
        .map(|source| {
            pending[source]
                .take()
                .expect("each source index is used once")
        })
        .collect();
    let mut groups = Vec::with_capacity(unique.len());
    for (key, count) in unique.into_iter().zip(counts) {
        let items = gathered.drain(..count).collect();
        groups.push(Group { key, items });
    }
    groups
}

fn cmp_group_key(a: &str, b: &str) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        _ => a.cmp(b),
    }
}

/// Case-insensitive sort weight. Digits sit above ASCII punctuation and below letters.
fn rank(ch: char) -> u32 {
    const LETTERS: u32 = 0x1000;
    const DIGITS: u32 = 0x100;
    const OTHER: u32 = 0x1_0000;
    let letter = |base: char| LETTERS + (u32::from(base) - u32::from('a')) * 4;
    let folded = match ch {
        'İ' => 'i',
        _ => {
            if ch.is_ascii() {
                ch.to_ascii_lowercase()
            } else {
                ch.to_lowercase().next().unwrap_or(ch)
            }
        }
    };
    match folded {
        'a'..='z' => letter(folded),
        '0'..='9' => DIGITS + u32::from(folded),
        'ç' => letter('c') + 2,
        'ğ' => letter('g') + 2,
        'ı' => letter('i') - 2,
        'ö' => letter('o') + 2,
        'ş' => letter('s') + 2,
        'ü' => letter('u') + 2,
        _ if folded.is_ascii() => u32::from(folded),
        _ => match latin_base(folded) {
            Some(base) => letter(base),
            None => OTHER + u32::from(folded),
        },
    }
}

fn latin_base(ch: char) -> Option<char> {
    match u32::from(ch) {
        0x1EA0..=0x1EB7 => Some('a'),
        0x1EB8..=0x1EC7 => Some('e'),
        0x1EC8..=0x1ECB => Some('i'),
        0x1ECC..=0x1EE3 => Some('o'),
        0x1EE4..=0x1EF1 => Some('u'),
        0x1EF2..=0x1EF9 => Some('y'),
        0x00E0..=0x00E5 | 0x0101 | 0x0103 | 0x0105 => Some('a'),
        0x0107 | 0x0109 | 0x010B | 0x010D => Some('c'),
        0x00F0 | 0x010F | 0x0111 => Some('d'),
        0x00E8..=0x00EB | 0x0113 | 0x0115 | 0x0117 | 0x0119 | 0x011B => Some('e'),
        0x011D | 0x0121 | 0x0123 => Some('g'),
        0x0125 | 0x0127 => Some('h'),
        0x00EC..=0x00EF | 0x0129 | 0x012B | 0x012D | 0x012F => Some('i'),
        0x0135 => Some('j'),
        0x0137 => Some('k'),
        0x013A | 0x013C | 0x013E | 0x0140 | 0x0142 => Some('l'),
        0x00F1 | 0x0144 | 0x0146 | 0x0148..=0x0149 => Some('n'),
        0x00F2..=0x00F5 | 0x00F8 | 0x014D | 0x014F | 0x0151 | 0x01A1 => Some('o'),
        0x0155 | 0x0157 | 0x0159 => Some('r'),
        0x015B | 0x015D | 0x0161 => Some('s'),
        0x0163 | 0x0165 | 0x0167 => Some('t'),
        0x00F9..=0x00FB | 0x0169 | 0x016B | 0x016D | 0x016F | 0x0171 | 0x0173 | 0x01B0 => Some('u'),
        0x0175 => Some('w'),
        0x00FD | 0x00FF | 0x0177 => Some('y'),
        0x017A | 0x017C | 0x017E => Some('z'),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_sort_numerically() {
        assert_eq!(natural_cmp("file2", "file10"), Ordering::Less);
        assert_eq!(natural_cmp("file10", "file2"), Ordering::Greater);
        assert_eq!(natural_cmp("file02", "file2"), Ordering::Greater);
    }

    #[test]
    fn natural_sort_is_case_insensitive_then_byte_tiebreak() {
        assert_eq!(natural_cmp("Alpha", "alpha"), Ordering::Less);
        assert_eq!(natural_cmp("b", "A"), Ordering::Greater);
    }

    #[test]
    fn punctuation_sorts_before_digits_and_letters() {
        assert_eq!(natural_cmp("_test", "1_test"), Ordering::Less);
        assert_eq!(natural_cmp("1_test", "a_test"), Ordering::Less);
    }

    #[test]
    fn precomputed_key_matches_direct_comparison() {
        let samples = [
            "", "a", "A", "file2", "file10", "é", "cafe", "ı", "İ", "n", "ñ",
        ];
        for left in samples {
            for right in samples {
                assert_eq!(
                    natural_key(left).cmp(&natural_key(right)),
                    natural_cmp(left, right)
                );
            }
        }
    }

    #[test]
    fn sort_natural_is_stable_for_equal_keys() {
        let mut items = vec![
            "b2".to_string(),
            "a".to_string(),
            "b10".to_string(),
            "B2".to_string(),
        ];
        let mut rows = vec![("a", 1), ("b", 1), ("a", 2), ("b", 2)];
        sort_natural(&mut rows, |row| row.0);
        assert_eq!(rows, vec![("a", 1), ("a", 2), ("b", 1), ("b", 2)]);
        sort_natural(&mut items, |item| item.as_str());
        assert_eq!(
            items,
            vec![
                "a".to_string(),
                "B2".to_string(),
                "b2".to_string(),
                "b10".to_string()
            ]
        );
    }

    #[test]
    fn accented_latin_sorts_with_its_base_letter() {
        assert_eq!(natural_cmp("école", "eddy"), Ordering::Less);
        assert_eq!(natural_cmp("école", "echo"), Ordering::Greater);
    }

    #[test]
    fn date_group_labels() {
        let item = GroupInput {
            taken_at: Some("2024-03-15T10:00:00Z"),
            folder: "Vacations",
            rating: Some("Explicit"),
            kind: "video",
            color: Some("Blue"),
        };
        assert_eq!(group_label(GroupField::Year, &item), "2024");
        assert_eq!(group_label(GroupField::Month, &item), "2024-03");
        assert_eq!(group_label(GroupField::Day, &item), "2024-03-15");
        assert_eq!(group_label(GroupField::Folder, &item), "Vacations");
        assert_eq!(group_label(GroupField::Rating, &item), "explicit");
        assert_eq!(group_label(GroupField::Kind, &item), "Videos");
        assert_eq!(group_label(GroupField::Color, &item), "blue");
    }

    #[test]
    fn missing_date_is_an_empty_group_key() {
        let item = GroupInput {
            taken_at: None,
            folder: "",
            rating: None,
            kind: "",
            color: None,
        };
        assert_eq!(group_label(GroupField::Month, &item), "");
        let bad = GroupInput {
            taken_at: Some("nope"),
            folder: "",
            rating: None,
            kind: "image",
            color: None,
        };
        assert_eq!(group_label(GroupField::Day, &bad), "");
        assert_eq!(group_label(GroupField::Kind, &bad), "Images");
    }

    #[test]
    fn grouping_is_stable_and_orders_keys_with_empty_last() {
        let items = vec!["a1", "b1", "a2", "", "b2", "a3"];
        let groups = group_stable(items, |item| {
            if item.is_empty() {
                String::new()
            } else {
                item[..1].to_string()
            }
        });
        let keys: Vec<&str> = groups.iter().map(|group| group.key.as_str()).collect();
        assert_eq!(keys, vec!["a", "b", ""]);
        assert_eq!(groups[0].items, vec!["a1", "a2", "a3"]);
        assert_eq!(groups[1].items, vec!["b1", "b2"]);
        assert_eq!(groups[2].items, vec![""]);
    }

    #[test]
    fn sort_then_group_keeps_natural_order_inside_a_month() {
        let mut items = vec![
            ("file10", "2024-01-02"),
            ("file2", "2024-01-02"),
            ("file1", "2023-12-01"),
        ];
        sort_natural(&mut items, |item| item.0);
        let groups = group_stable(items, |item| item.1[..7].to_string());
        assert_eq!(groups[0].key, "2023-12");
        assert_eq!(groups[0].items, vec![("file1", "2023-12-01")]);
        assert_eq!(
            groups[1].items,
            vec![("file2", "2024-01-02"), ("file10", "2024-01-02")]
        );
    }
}
