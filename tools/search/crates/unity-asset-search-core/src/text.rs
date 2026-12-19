use fuzzy_matcher::FuzzyMatcher;
use fuzzy_matcher::skim::SkimMatcherV2;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HighlightRange {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MatchKind {
    Exact = 0,
    Prefix = 1,
    Substring = 2,
    Abbreviation = 3,
    Fuzzy = 4,
    None = 5,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RankedScore {
    pub kind: MatchKind,
    pub fuzzy_score: i64,
}

pub struct FuzzyScorer {
    matcher: SkimMatcherV2,
    max_query_chars: usize,
    remaining_work: usize,
    budget_exhausted: bool,
}

impl FuzzyScorer {
    pub fn new(max_query_chars: usize, work_budget: usize) -> Self {
        Self {
            matcher: SkimMatcherV2::default(),
            max_query_chars: max_query_chars.max(1),
            remaining_work: work_budget,
            budget_exhausted: false,
        }
    }

    pub fn budget_exhausted(&self) -> bool {
        self.budget_exhausted
    }

    pub fn score(&mut self, query: &str, text: &str) -> i64 {
        let query = normalized_prefix(query, self.max_query_chars);
        let text = normalized_prefix(text, 4096);
        if query.is_empty() || text.is_empty() {
            return 0;
        }
        let work = query.chars().count().saturating_mul(text.chars().count());
        if work > self.remaining_work {
            self.budget_exhausted = true;
            return 0;
        }
        self.remaining_work = self.remaining_work.saturating_sub(work);
        self.matcher.fuzzy_match(&text, &query).unwrap_or(0)
    }

    pub fn score_many<'a>(&mut self, query: &str, texts: impl IntoIterator<Item = &'a str>) -> i64 {
        texts
            .into_iter()
            .map(|text| self.score(query, text))
            .max()
            .unwrap_or(0)
    }
}

fn normalized_prefix(input: &str, max_chars: usize) -> String {
    let end = input
        .char_indices()
        .nth(max_chars)
        .map_or(input.len(), |(end, _)| end);
    let mut normalized = normalize_for_match(&input[..end]);
    if let Some((end, _)) = normalized.char_indices().nth(max_chars) {
        normalized.truncate(end);
    }
    normalized
}

pub fn normalize_for_match(input: &str) -> String {
    input.nfkc().collect::<String>().to_lowercase()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharacterKind {
    Upper,
    Lower,
    Digit,
    Other,
}

fn character_kind(ch: char) -> CharacterKind {
    if ch.is_numeric() {
        CharacterKind::Digit
    } else if ch.is_uppercase() {
        CharacterKind::Upper
    } else if ch.is_lowercase() {
        CharacterKind::Lower
    } else {
        CharacterKind::Other
    }
}

fn is_combining_mark(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0300..=0x036f
            | 0x1ab0..=0x1aff
            | 0x1dc0..=0x1dff
            | 0x20d0..=0x20ff
            | 0xfe20..=0xfe2f
    )
}

fn is_separator(ch: char) -> bool {
    ch.is_whitespace() || (!ch.is_alphanumeric() && !is_combining_mark(ch))
}

fn next_significant(chars: &[char], index: usize) -> Option<char> {
    chars
        .iter()
        .skip(index + 1)
        .copied()
        .find(|ch| !is_combining_mark(*ch))
}

pub fn to_terms(input: &str) -> String {
    let normalized = input.nfkc().collect::<String>();
    let chars: Vec<char> = normalized.chars().collect();
    let mut out = String::with_capacity(normalized.len());
    let mut previous = None;

    for (index, ch) in chars.iter().copied().enumerate() {
        if is_separator(ch) {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            previous = None;
            continue;
        }

        if is_combining_mark(ch) {
            out.extend(ch.to_lowercase());
            continue;
        }

        let current = character_kind(ch);
        let split_before = match previous {
            Some(previous_kind) => {
                let acronym_to_word = previous_kind == CharacterKind::Upper
                    && current == CharacterKind::Upper
                    && next_significant(&chars, index)
                        .is_some_and(|next| character_kind(next) == CharacterKind::Lower);
                let case_boundary =
                    previous_kind == CharacterKind::Lower && current == CharacterKind::Upper;
                let digit_boundary =
                    (previous_kind == CharacterKind::Digit) != (current == CharacterKind::Digit);
                acronym_to_word || case_boundary || digit_boundary
            }
            None => false,
        };
        if split_before && !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
        out.extend(ch.to_lowercase());
        previous = Some(current);
    }

    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn rank_match(query: &str, name: &str, path: &str) -> RankedScore {
    let mut scorer = FuzzyScorer::new(128, usize::MAX);
    rank_match_with_scorer(query, name, path, &mut scorer)
}

pub fn rank_match_with_scorer(
    query: &str,
    name: &str,
    path: &str,
    scorer: &mut FuzzyScorer,
) -> RankedScore {
    let query_norm = normalize_for_match(query).trim().to_string();
    if query_norm.is_empty() {
        return RankedScore {
            kind: MatchKind::None,
            fuzzy_score: 0,
        };
    }

    let name_norm = normalize_for_match(name);
    let path_norm = normalize_for_match(path);

    if query_norm == name_norm || query_norm == path_norm {
        return RankedScore {
            kind: MatchKind::Exact,
            fuzzy_score: i64::MAX,
        };
    }

    if name_norm.starts_with(&query_norm) || path_norm.starts_with(&query_norm) {
        return RankedScore {
            kind: MatchKind::Prefix,
            fuzzy_score: i64::MAX / 2,
        };
    }

    if name_norm.contains(&query_norm) || path_norm.contains(&query_norm) {
        return RankedScore {
            kind: MatchKind::Substring,
            fuzzy_score: i64::MAX / 4,
        };
    }

    if is_abbreviation_match(&query_norm, name) || is_abbreviation_match(&query_norm, path) {
        return RankedScore {
            kind: MatchKind::Abbreviation,
            fuzzy_score: i64::MAX / 8,
        };
    }

    let fuzzy_score = scorer.score_many(&query_norm, [name, path]);
    RankedScore {
        kind: if fuzzy_score > 0 {
            MatchKind::Fuzzy
        } else {
            MatchKind::None
        },
        fuzzy_score,
    }
}

pub fn highlight_html(text: &str, query_tokens: &[String]) -> Option<String> {
    let ranges = highlight_ranges(text, query_tokens);
    if ranges.is_empty() {
        return None;
    }
    if ranges
        .iter()
        .any(|r| !text.is_char_boundary(r.start) || !text.is_char_boundary(r.end))
    {
        return None;
    }

    let mut out = String::with_capacity(text.len() + ranges.len() * 9);
    let mut cursor = 0usize;
    for HighlightRange { start, end } in ranges {
        if let Some(prefix) = text.get(cursor..start) {
            out.push_str(prefix);
        }
        out.push_str("<em>");
        if let Some(mid) = text.get(start..end) {
            out.push_str(mid);
        }
        out.push_str("</em>");
        cursor = end;
    }
    if let Some(rest) = text.get(cursor..) {
        out.push_str(rest);
    }
    Some(out)
}

pub fn highlight_ranges(text: &str, query_tokens: &[String]) -> Vec<HighlightRange> {
    let mut folded = String::new();
    let mut offsets = Vec::new();
    for (start, ch) in text.char_indices() {
        folded.extend(ch.to_lowercase());
        offsets.resize(folded.len(), (start, start + ch.len_utf8()));
    }
    let mut ranges = Vec::<HighlightRange>::new();
    for token in query_tokens.iter().filter(|s| !s.is_empty()) {
        let needle = token.to_lowercase();
        if let Some(pos) = folded.find(&needle) {
            let start = offsets[pos].0;
            let end = offsets[pos + needle.len() - 1].1;
            if ranges.iter().all(|r| end <= r.start || start >= r.end) {
                ranges.push(HighlightRange { start, end });
            }
        }
    }
    ranges.sort_by_key(|r| r.start);
    ranges
}

fn is_abbreviation_match(query_norm: &str, text: &str) -> bool {
    if query_norm.is_empty() {
        return false;
    }

    let terms = to_terms(text);
    let initials = terms
        .split_whitespace()
        .filter_map(|term| term.chars().next())
        .collect::<String>();

    initials.contains(query_norm)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_split_paths_and_windows_paths() {
        assert_eq!(
            to_terms("Assets/UI/MainMenu/Button.prefab"),
            "assets ui main menu button prefab"
        );
        assert_eq!(
            to_terms(r"Assets\UI\MainMenu\Button.prefab"),
            "assets ui main menu button prefab"
        );
    }

    #[test]
    fn terms_split_acronyms_and_digits_bidirectionally() {
        assert_eq!(to_terms("XMLHttpRequest42D"), "xml http request 42 d");
        assert_eq!(to_terms("Button2D"), "button 2 d");
        assert_eq!(to_terms("JSON2XML99Bottles"), "json 2 xml 99 bottles");
    }

    #[test]
    fn terms_normalize_nfkc_and_keep_combining_marks() {
        assert_eq!(
            to_terms("Ｆｏｏ\u{0301}/Cafe\u{0301}/x\u{0301}"),
            "foó café x\u{0301}"
        );
    }

    #[test]
    fn ranking_prefers_prefix() {
        let a = rank_match("but", "button", "assets/ui/button.prefab");
        assert_eq!(a.kind, MatchKind::Prefix);
    }

    #[test]
    fn abbreviation_matches_camel_case_terms() {
        let a = rank_match("mm", "MainMenu", "Assets/UI/MainMenu.prefab");
        assert_eq!(a.kind, MatchKind::Abbreviation);
    }

    #[test]
    fn fuzzy_scorer_is_bounded() {
        let mut scorer = FuzzyScorer::new(3, 1);
        assert_eq!(scorer.score("button", "button"), 0);
        assert!(scorer.budget_exhausted());
    }

    #[test]
    fn fuzzy_budget_counts_normalized_length_without_charging_strict_matches() {
        let mut scorer = FuzzyScorer::new(64, 2);
        assert_eq!(
            rank_match_with_scorer("ffi", "ﬃ", "", &mut scorer).kind,
            MatchKind::Exact
        );
        assert!(!scorer.budget_exhausted());
        assert_eq!(scorer.score("f", "ﬃ"), 0);
        assert!(scorer.budget_exhausted());
    }

    #[test]
    fn fuzzy_scorer_caps_query_and_candidate_lengths() {
        let mut scorer = FuzzyScorer::new(2, 4);
        assert!(scorer.score("az", "az") > 0);
        assert_eq!(scorer.score("az", "az"), 0);
        assert!(scorer.budget_exhausted());

        let mut scorer = FuzzyScorer::new(2, 100);
        assert!(scorer.score("az_suffix", "az") > 0);
        let mut scorer = FuzzyScorer::new(64, usize::MAX);
        assert_eq!(scorer.score("z", &format!("{}z", "a".repeat(4096))), 0);
    }

    #[test]
    fn highlights_utf8_byte_ranges() {
        let name = "🧭İ角色.prefab";
        let tokens = ["角色".into(), "i".into()];
        let ranges = highlight_ranges(name, &tokens);
        assert_eq!(&name[ranges[1].start..ranges[1].end], "角色");
        assert_eq!(
            highlight_html(name, &tokens).as_deref(),
            Some("🧭<em>İ</em><em>角色</em>.prefab")
        );
    }

    #[test]
    fn highlight_html_wraps_tokens() {
        let out = highlight_html("Assets/UI/Button.prefab", &[String::from("ui")]).unwrap();
        assert!(out.contains("<em>UI</em>") || out.contains("<em>ui</em>"));
    }
}
