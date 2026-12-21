use crate::{FuzzyScorer, MatchKind, RankedScore, rank_match_with_scorer, to_terms};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryTerm {
    pub raw: String,
    pub value: String,
    pub quoted: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchDiagnostic {
    #[serde(default)]
    pub unclosed_quotes: bool,
    #[serde(default)]
    pub filter_notes: Vec<String>,
    #[serde(default)]
    pub candidate_budget_truncated: bool,
    #[serde(default)]
    pub fuzzy_budget_truncated: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QuerySpec {
    pub raw: String,
    pub free_text: String,
    pub type_filter: Option<String>,
    pub path_prefix: Option<String>,
    #[serde(default)]
    pub guid_filters: Vec<String>,
    pub tokens: Vec<String>,
    #[serde(default)]
    pub terms: Vec<QueryTerm>,
    #[serde(default)]
    pub diagnostics: SearchDiagnostic,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreparedQuery {
    pub spec: QuerySpec,
    pub terms: Vec<String>,
    pub query_text: String,
    pub diagnostics: SearchDiagnostic,
}

#[derive(Debug, Clone)]
pub struct CandidateFacts {
    pub stable_id: String,
    pub path: String,
    pub name: String,
    pub kind: String,
    pub symbols: Vec<String>,
    pub content: String,
    pub field_boost: f32,
    pub stage: u8,
    pub bm25: f32,
}

#[derive(Debug, Clone)]
pub struct PolicyScore {
    pub candidate_index: usize,
    pub match_kind: MatchKind,
    pub field_boost: f32,
    pub fuzzy_score: i64,
    pub stage: u8,
    pub bm25: f32,
}

#[derive(Debug, Clone)]
pub struct PolicyExecution {
    pub scores: Vec<PolicyScore>,
    pub fuzzy_budget_truncated: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SearchPolicy {
    pub candidate_budget: usize,
    pub fuzzy_candidate_budget: usize,
    pub fuzzy_query_chars: usize,
    pub fuzzy_work_budget: usize,
}

impl Default for SearchPolicy {
    fn default() -> Self {
        Self {
            candidate_budget: 2048,
            fuzzy_candidate_budget: 1024,
            fuzzy_query_chars: 64,
            fuzzy_work_budget: 2_000_000,
        }
    }
}

impl SearchPolicy {
    pub fn prepare(&self, input: &str) -> PreparedQuery {
        let mut spec = parse_query(input);
        let mut diagnostics = spec.diagnostics.clone();
        if spec
            .type_filter
            .as_deref()
            .is_some_and(|value| canonicalize_kind_filter(value).is_none())
        {
            diagnostics
                .filter_notes
                .push("empty type filter ignored".to_string());
        }
        if spec
            .path_prefix
            .as_deref()
            .is_some_and(|value| value.trim().is_empty())
        {
            diagnostics
                .filter_notes
                .push("empty path filter ignored".to_string());
        }
        spec.diagnostics = diagnostics.clone();
        let terms = to_terms(&spec.free_text)
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let query_text = if !spec.tokens.is_empty() {
            spec.tokens.join(" ")
        } else if spec.free_text.is_empty() {
            spec.raw.trim().to_owned()
        } else {
            spec.free_text.clone()
        };
        PreparedQuery {
            spec,
            terms,
            query_text,
            diagnostics,
        }
    }

    pub fn execute(
        &self,
        prepared: &PreparedQuery,
        candidates: &[CandidateFacts],
    ) -> PolicyExecution {
        let mut scorer = FuzzyScorer::new(self.fuzzy_query_chars, self.fuzzy_work_budget);
        let mut scores = Vec::with_capacity(candidates.len());
        for (candidate_index, candidate) in candidates.iter().enumerate() {
            let rank = rank_candidate(prepared, candidate, &mut scorer);
            scores.push(PolicyScore {
                candidate_index,
                match_kind: rank.kind,
                field_boost: candidate.field_boost,
                fuzzy_score: rank.fuzzy_score,
                stage: candidate.stage,
                bm25: candidate.bm25,
            });
        }
        PolicyExecution {
            scores,
            fuzzy_budget_truncated: scorer.budget_exhausted(),
        }
    }
}

fn rank_candidate(
    prepared: &PreparedQuery,
    candidate: &CandidateFacts,
    scorer: &mut FuzzyScorer,
) -> RankedScore {
    let trimmed = prepared.query_text.trim();
    if trimmed.is_empty() {
        return RankedScore {
            kind: MatchKind::None,
            fuzzy_score: 0,
        };
    }
    if is_hex_guid(trimmed)
        && candidate
            .stable_id
            .strip_prefix("guid:")
            .is_some_and(|guid| guid.eq_ignore_ascii_case(trimmed))
    {
        return RankedScore {
            kind: MatchKind::Exact,
            fuzzy_score: i64::MAX,
        };
    }
    let mut best = rank_match_with_scorer(
        &prepared.query_text,
        &candidate.name,
        &candidate.path,
        scorer,
    );
    for symbol in &candidate.symbols {
        let rank = rank_match_with_scorer(&prepared.query_text, symbol, "", scorer);
        if (rank.kind as u8) < best.kind as u8
            || (rank.kind == best.kind && rank.fuzzy_score > best.fuzzy_score)
        {
            best = rank;
        }
    }
    best
}

pub fn canonical_kinds() -> &'static [&'static str] {
    &[
        "Prefab",
        "Scene",
        "Material",
        "Script",
        "AnimationClip",
        "AnimatorController",
        "Asset",
        "Shader",
        "Texture",
        "Audio",
        "BundleContainer",
        "File",
    ]
}

pub fn canonicalize_kind_filter(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let normalized = raw.to_lowercase();
    let value = match normalized.as_str() {
        "prefab" => "Prefab",
        "scene" => "Scene",
        "material" | "mat" => "Material",
        "script" | "cs" => "Script",
        "asset" => "Asset",
        "animationclip" | "animation" | "anim" => "AnimationClip",
        "animatorcontroller" | "controller" => "AnimatorController",
        "shader" => "Shader",
        "texture" | "tex" => "Texture",
        "audio" => "Audio",
        "bundlecontainer" | "container" | "bundle-container" => "BundleContainer",
        "file" => "File",
        _ => return Some(normalized),
    };
    Some(value.to_string())
}

fn parse_query_with_diagnostic(input: &str) -> (QuerySpec, SearchDiagnostic) {
    let raw = input.to_string();
    let mut terms = Vec::new();
    let mut value = String::new();
    let mut raw_term = String::new();
    let mut quoted = false;
    let mut in_quotes = false;

    let push_term = |terms: &mut Vec<QueryTerm>,
                     value: &mut String,
                     raw_term: &mut String,
                     quoted: &mut bool| {
        if !raw_term.is_empty() || !value.is_empty() {
            terms.push(QueryTerm {
                raw: std::mem::take(raw_term),
                value: std::mem::take(value),
                quoted: *quoted,
            });
        }
        *quoted = false;
    };

    for ch in input.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
            quoted = true;
            raw_term.push(ch);
            continue;
        }
        if ch.is_whitespace() && !in_quotes {
            push_term(&mut terms, &mut value, &mut raw_term, &mut quoted);
            continue;
        }
        value.push(ch);
        raw_term.push(ch);
    }
    push_term(&mut terms, &mut value, &mut raw_term, &mut quoted);

    let mut type_filter = None;
    let mut path_prefix = None;
    let mut guid_filters = Vec::new();
    let mut free_tokens = Vec::new();
    let mut highlight_tokens = Vec::new();
    let mut diagnostics = SearchDiagnostic {
        unclosed_quotes: in_quotes,
        ..Default::default()
    };

    for term in &terms {
        if let Some(filter) = term
            .value
            .strip_prefix("t:")
            .or_else(|| term.value.strip_prefix("type:"))
        {
            if filter.trim().is_empty() {
                diagnostics
                    .filter_notes
                    .push("empty type filter ignored".to_string());
            } else {
                type_filter = Some(filter.trim().to_string());
            }
            continue;
        }
        if let Some(prefix) = term.value.strip_prefix("in:") {
            if prefix.trim().is_empty() {
                diagnostics
                    .filter_notes
                    .push("empty path filter ignored".to_string());
            } else {
                path_prefix = Some(prefix.trim().to_string());
            }
            continue;
        }
        if let Some(raw_guids) = term
            .value
            .strip_prefix("guid:")
            .or_else(|| term.value.strip_prefix("GUID:"))
        {
            let raw_guids = raw_guids.trim();
            if raw_guids.is_empty() {
                diagnostics
                    .filter_notes
                    .push("empty guid filter ignored".to_string());
            } else {
                let mut added = false;
                for part in raw_guids.split(',') {
                    let trimmed = part.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let normalized = trimmed.to_ascii_lowercase();
                    if !is_hex_guid(&normalized) {
                        diagnostics
                            .filter_notes
                            .push(format!("invalid guid filter: {trimmed}"));
                    }
                    if !guid_filters.contains(&normalized) {
                        guid_filters.push(normalized);
                    }
                    added = true;
                }
                if !added {
                    diagnostics
                        .filter_notes
                        .push("empty guid filter ignored".to_string());
                }
            }
            continue;
        }

        if term.quoted {
            free_tokens.push(format!("\"{}\"", term.value));
        } else {
            free_tokens.push(term.value.clone());
        }
        if !term.value.is_empty() {
            highlight_tokens.push(term.value.clone());
        }
    }

    let spec = QuerySpec {
        raw,
        free_text: free_tokens.join(" ").trim().to_string(),
        type_filter,
        path_prefix,
        guid_filters,
        tokens: highlight_tokens,
        terms,
        diagnostics: diagnostics.clone(),
    };
    (spec, diagnostics)
}

fn is_hex_guid(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn parse_query(input: &str) -> QuerySpec {
    parse_query_with_diagnostic(input).0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_query_preserves_quoted_terms_and_reports_unclosed_quotes() {
        let query = parse_query(r#"t:prefab in:"Assets/UI" "Start Button""#);
        assert_eq!(query.type_filter.as_deref(), Some("prefab"));
        assert_eq!(query.path_prefix.as_deref(), Some("Assets/UI"));
        assert_eq!(query.free_text, "\"Start Button\"");
        assert!(query.terms.iter().any(|term| term.quoted));

        let unclosed = parse_query("\"Start Button");
        assert!(unclosed.diagnostics.unclosed_quotes);
    }

    #[test]
    fn policy_ranks_quoted_terms_without_literal_quotes() {
        let policy = SearchPolicy::default();
        let prepared = policy.prepare("t:Prefab \"Start Button\"");
        assert_eq!(prepared.query_text, "Start Button");
        let execution = policy.execute(
            &prepared,
            &[CandidateFacts {
                stable_id: "path:Assets/UI/Start Button.prefab".to_string(),
                path: "Assets/UI/Start Button.prefab".to_string(),
                name: "Start Button".to_string(),
                kind: "Prefab".to_string(),
                symbols: Vec::new(),
                content: String::new(),
                field_boost: 3.0,
                stage: 0,
                bm25: 1.0,
            }],
        );
        assert_eq!(execution.scores[0].match_kind, MatchKind::Exact);
    }

    #[test]
    fn policy_reports_empty_filters() {
        let prepared = SearchPolicy::default().prepare("type: in: guid:");
        assert!(prepared.diagnostics.filter_notes.len() >= 3);
    }

    #[test]
    fn parse_query_handles_guid_filters_and_exact_guid_ranking() {
        let g1 = "0123456789ABCDEF0123456789ABCDEF";
        let g2 = "fedcba9876543210fedcba9876543210";
        let query = parse_query(&format!("guid:{g1},{g2} guid:bad"));
        assert_eq!(
            query.guid_filters,
            vec![g1.to_ascii_lowercase(), g2.to_owned(), "bad".to_owned()]
        );
        assert!(query.free_text.is_empty());
        assert!(
            query
                .diagnostics
                .filter_notes
                .iter()
                .any(|note| note.contains("invalid guid filter: bad"))
        );

        let policy = SearchPolicy::default();
        let prepared = policy.prepare(g2);
        let execution = policy.execute(
            &prepared,
            &[
                CandidateFacts {
                    stable_id: "guid:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
                    path: "Assets/Scene.unity".to_string(),
                    name: "Scene".to_string(),
                    kind: "Scene".to_string(),
                    symbols: Vec::new(),
                    content: String::new(),
                    field_boost: 1.0,
                    stage: 0,
                    bm25: 5.0,
                },
                CandidateFacts {
                    stable_id: format!("guid:{g2}"),
                    path: "Assets/Bgm.mp3".to_string(),
                    name: "Bgm".to_string(),
                    kind: "Audio".to_string(),
                    symbols: Vec::new(),
                    content: String::new(),
                    field_boost: 10.0,
                    stage: 0,
                    bm25: 1.0,
                },
            ],
        );
        assert_eq!(execution.scores[0].match_kind, MatchKind::None);
        assert_eq!(execution.scores[1].match_kind, MatchKind::Exact);
        assert_eq!(execution.scores[1].fuzzy_score, i64::MAX);
    }

    #[test]
    fn policy_preserves_strict_matches_when_fuzzy_work_is_exhausted() {
        let policy = SearchPolicy {
            fuzzy_work_budget: 0,
            ..Default::default()
        };
        let prepared = policy.prepare("Button");
        let candidates: Vec<_> = ["Bottom", "Button", "Button2D", "MyButton"]
            .into_iter()
            .map(|name| CandidateFacts {
                stable_id: format!("path:{name}"),
                path: String::new(),
                name: name.to_owned(),
                kind: "Prefab".to_owned(),
                symbols: Vec::new(),
                content: String::new(),
                field_boost: 1.0,
                stage: 0,
                bm25: 0.0,
            })
            .collect();
        let result = policy.execute(&prepared, &candidates);
        assert!(result.fuzzy_budget_truncated);
        assert_eq!(
            result
                .scores
                .iter()
                .map(|score| score.match_kind)
                .collect::<Vec<_>>(),
            [
                MatchKind::None,
                MatchKind::Exact,
                MatchKind::Prefix,
                MatchKind::Substring
            ]
        );
        assert_eq!(result.scores[1].candidate_index, 1);
    }
}
