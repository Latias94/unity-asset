use super::{
    Location, SearchFields, SearchHit, SearchIndex, SearchResponse, Snapshot, SuggestResponse,
};
use crate::{enrich, references::stable_id_for};
use anyhow::Result;
use std::{cmp::Ordering, path::Path, time::Instant};
use tantivy::{
    TantivyDocument, Term,
    collector::{Count, TopDocs},
    query::{
        AllQuery, BooleanQuery, BoostQuery, Occur, PhrasePrefixQuery, Query, RegexQuery, TermQuery,
    },
    schema::{Field, Value as _},
};
use unity_asset_search_core::{
    CandidateFacts as CoreCandidateFacts, MatchKind, SearchPolicy, canonical_kinds,
    canonicalize_kind_filter, highlight_html, highlight_ranges, normalize_for_match,
};

struct Candidate {
    facts: CoreCandidateFacts,
    hit: SearchHit,
}

impl SearchIndex {
    pub fn search(&self, query: &str, limit: usize) -> Result<SearchResponse> {
        self.search_snapshot(&self.snapshot(), query, limit, false)
    }

    pub fn search_enriched(
        &self,
        _project_root: &Path,
        query: &str,
        limit: usize,
    ) -> Result<SearchResponse> {
        self.search_snapshot(&self.snapshot(), query, limit, true)
    }

    pub(crate) fn search_snapshot(
        &self,
        view: &Snapshot,
        query: &str,
        limit: usize,
        enriched: bool,
    ) -> Result<SearchResponse> {
        let inner = &self.inner;
        let searcher = &view.main;
        let start = Instant::now();
        let policy = SearchPolicy::default();
        let prepared = policy.prepare(query.trim());
        if prepared.spec.raw.trim().is_empty() {
            return Ok(SearchResponse {
                query: String::new(),
                took_ms: 0,
                total_hits: 0,
                fallback_used: false,
                diagnostics: prepared.diagnostics,
                hits: Vec::new(),
            });
        }

        let tokens: Vec<&str> = prepared.terms.iter().map(String::as_str).collect();
        let mut diagnostics = prepared.diagnostics.clone();
        let mut filters: Vec<Box<dyn Query>> = Vec::new();

        if let Some(raw_kind) = prepared.spec.type_filter.as_deref()
            && let Some(kind) = canonicalize_kind_filter(raw_kind)
        {
            let term = Term::from_field_text(inner.fields.kind, &kind);
            let term_query = TermQuery::new(term, tantivy::schema::IndexRecordOption::Basic);
            filters.push(Box::new(term_query));
            if !canonical_kinds().contains(&kind.as_str()) {
                diagnostics
                    .filter_notes
                    .push(format!("unknown type filter: {raw_kind}"));
            }
        }

        if let Some(prefix) = prepared.spec.path_prefix.as_deref() {
            let normalized_prefix = normalize_for_match(prefix);
            if !normalized_prefix.is_empty() {
                let pattern = format!("{}.*", regex::escape(&normalized_prefix));
                let filter = RegexQuery::from_pattern(&pattern, inner.fields.normalized_path)?;
                filters.push(Box::new(filter));
            }
        }

        if !prepared.spec.guid_filters.is_empty() {
            let clauses = prepared
                .spec
                .guid_filters
                .iter()
                .map(|guid| {
                    let term = Term::from_field_text(inner.fields.guid, guid);
                    (
                        Occur::Should,
                        Box::new(TermQuery::new(
                            term,
                            tantivy::schema::IndexRecordOption::Basic,
                        )) as Box<dyn Query>,
                    )
                })
                .collect();
            filters.push(Box::new(BooleanQuery::new(clauses)));
        }

        let with_filters = |query: Box<dyn Query>| -> Box<dyn Query> {
            if filters.is_empty() {
                return query;
            }
            Box::new(BooleanQuery::intersection(
                std::iter::once(query)
                    .chain(filters.iter().map(|filter| filter.box_clone()))
                    .collect(),
            ))
        };
        let raw_tokens: Vec<&str> = prepared.spec.tokens.iter().map(String::as_str).collect();
        let strict_query = with_filters(build_retrieval_query(&inner.fields, &tokens, &raw_tokens));

        let strict_limit = policy
            .candidate_budget
            .min(searcher.num_docs() as usize)
            .max(1);
        let (strict_total, strict_docs) = searcher.search(
            &strict_query,
            &(Count, TopDocs::with_limit(strict_limit).order_by_score()),
        )?;
        diagnostics.candidate_budget_truncated = strict_total > strict_docs.len();

        let mut candidates = Vec::with_capacity(strict_docs.len() + policy.fuzzy_candidate_budget);
        for (bm25, address) in strict_docs {
            let retrieved: TantivyDocument = searcher.doc(address)?;
            candidates.push(candidate_from_document(
                &inner.fields,
                &retrieved,
                bm25,
                0,
                &tokens,
                &raw_tokens,
                enriched,
            ));
        }

        let strict_facts: Vec<_> = candidates
            .iter()
            .map(|candidate| candidate.facts.clone())
            .collect();
        let strict_execution = policy.execute(&prepared, &strict_facts);
        let strict_confident = strict_execution
            .scores
            .iter()
            .any(|score| score.match_kind as u8 <= MatchKind::Abbreviation as u8);
        let fallback_used = !tokens.is_empty() && !strict_confident;

        let execution = if fallback_used {
            let mut existing: std::collections::BTreeSet<_> = candidates
                .iter()
                .map(|candidate| candidate.facts.stable_id.clone())
                .collect();
            let fuzzy_limit = policy
                .fuzzy_candidate_budget
                .min(searcher.num_docs() as usize)
                .max(1);
            let fallback_query = with_filters(Box::new(AllQuery));
            let (fuzzy_total, fuzzy_docs) = searcher.search(
                &fallback_query,
                &(Count, TopDocs::with_limit(fuzzy_limit).order_by_score()),
            )?;
            diagnostics.fuzzy_budget_truncated = fuzzy_total > fuzzy_docs.len();
            for (bm25, address) in fuzzy_docs {
                let retrieved: TantivyDocument = searcher.doc(address)?;
                let candidate = candidate_from_document(
                    &inner.fields,
                    &retrieved,
                    bm25,
                    1,
                    &tokens,
                    &raw_tokens,
                    enriched,
                );
                if existing.insert(candidate.facts.stable_id.clone()) {
                    candidates.push(candidate);
                }
            }
            let facts: Vec<_> = candidates
                .iter()
                .map(|candidate| candidate.facts.clone())
                .collect();
            policy.execute(&prepared, &facts)
        } else {
            strict_execution
        };
        diagnostics.fuzzy_budget_truncated |= execution.fuzzy_budget_truncated;
        let mut hits = Vec::with_capacity(candidates.len());
        let mut fallback_added = 0usize;
        for score in execution.scores {
            let candidate = &mut candidates[score.candidate_index];
            if score.stage == 1 {
                if score.match_kind == MatchKind::None {
                    continue;
                }
                fallback_added += 1;
            }
            candidate.hit.match_kind = score.match_kind;
            candidate.hit.rank_fuzzy_score = score.fuzzy_score;
            candidate.hit.rank_field_boost = score.field_boost;
            candidate.hit.rank_stage = score.stage;
            candidate.hit.rank_bm25 = score.bm25;
            hits.push(candidate.hit.clone());
        }

        hits.sort_by(compare_hits);
        hits.truncate(limit);
        let highlight_tokens = prepared.spec.tokens.clone();
        for hit in &mut hits {
            hit.highlight_path_ranges = highlight_ranges(&hit.path, &highlight_tokens);
            hit.highlight_name_ranges = highlight_ranges(&hit.name, &highlight_tokens);
            hit.highlight_path = highlight_html(&hit.path, &highlight_tokens);
            hit.highlight_name = highlight_html(&hit.name, &highlight_tokens);
        }

        Ok(SearchResponse {
            query: query.trim().to_string(),
            took_ms: start.elapsed().as_millis(),
            total_hits: strict_total.saturating_add(fallback_added),
            fallback_used,
            diagnostics,
            hits,
        })
    }

    pub fn suggest(&self, prefix: &str, limit: usize) -> Result<SuggestResponse> {
        let start = Instant::now();
        let prefix = prefix.trim();
        if prefix.is_empty() || limit == 0 {
            return Ok(SuggestResponse {
                prefix: String::new(),
                took_ms: 0,
                suggestions: Vec::new(),
            });
        }

        let inner = self.snapshot();
        let mut out = Vec::new();
        let (want_kind, want_path, rest) = if let Some(rest) = prefix.strip_prefix("t:") {
            (true, false, rest)
        } else if let Some(rest) = prefix.strip_prefix("type:") {
            (true, false, rest)
        } else if let Some(rest) = prefix.strip_prefix("in:") {
            (false, true, rest)
        } else {
            (true, true, prefix)
        };

        if want_kind {
            let lower = rest.to_lowercase();
            for kind in canonical_kinds() {
                if kind.to_lowercase().starts_with(&lower) {
                    out.push(format!("t:{kind}"));
                    if out.len() >= limit {
                        break;
                    }
                }
            }
        }
        if out.len() < limit && want_path {
            out.extend(suggest_in_paths(
                &inner.directories,
                rest,
                limit - out.len(),
            ));
        }

        Ok(SuggestResponse {
            prefix: prefix.to_string(),
            took_ms: start.elapsed().as_millis(),
            suggestions: out,
        })
    }
}

fn candidate_from_document(
    fields: &SearchFields,
    retrieved: &TantivyDocument,
    bm25: f32,
    stage: u8,
    tokens: &[&str],
    raw_tokens: &[&str],
    enriched: bool,
) -> Candidate {
    let guid = retrieved
        .get_first(fields.guid)
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let path = retrieved
        .get_first(fields.path)
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_owned();
    let name = retrieved
        .get_first(fields.name)
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_owned();
    let kind = retrieved
        .get_first(fields.kind)
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_owned();
    let container_source_path = retrieved
        .get_first(fields.container_source_path)
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let symbols = retrieved
        .get_all(fields.symbols)
        .filter_map(|value| value.as_str())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let stable_id = if let Some(source) = container_source_path.as_deref() {
        stable_id_for(None, &format!("container:{source}|{path}"), None)
    } else {
        stable_id_for(guid.as_deref(), &path, None)
    };
    let location = Location {
        bundle_file_index: None,
        path: container_source_path.unwrap_or_else(|| path.clone()),
        guid: guid.clone(),
        file_id: None,
        class_id: None,
    };
    let field_boost = field_boost(
        &name,
        &path,
        &kind,
        guid.as_deref(),
        &symbols,
        tokens,
        raw_tokens,
    );
    Candidate {
        facts: CoreCandidateFacts {
            stable_id: stable_id.clone(),
            path: path.clone(),
            name: name.clone(),
            kind: kind.clone(),
            symbols: symbols.clone(),
            content: String::new(),
            field_boost,
            stage,
            bm25,
        },
        hit: SearchHit {
            guid,
            path: path.clone(),
            name: name.clone(),
            kind,
            stable_id,
            location,
            score: bm25,
            match_kind: MatchKind::None,
            matched_hierarchy_paths: enrich::matches(
                retrieved,
                fields.hierarchy,
                tokens,
                enriched,
                6,
            ),
            matched_script_symbols: enrich::matches(
                retrieved,
                fields.symbols,
                tokens,
                enriched,
                12,
            ),
            highlight_path_ranges: Vec::new(),
            highlight_name_ranges: Vec::new(),
            highlight_path: None,
            highlight_name: None,
            rank_fuzzy_score: 0,
            rank_field_boost: field_boost,
            rank_stage: stage,
            rank_bm25: bm25,
            rank_normalized_path: normalize_for_match(&path),
            rank_normalized_name: normalize_for_match(&name),
        },
    }
}

fn field_boost(
    name: &str,
    path: &str,
    kind: &str,
    guid: Option<&str>,
    symbols: &[String],
    tokens: &[&str],
    raw_tokens: &[&str],
) -> f32 {
    let mut boost: f32 = 0.0;
    if let Some(asset_guid) = guid
        && raw_tokens
            .iter()
            .any(|token| is_hex_guid(token) && asset_guid.eq_ignore_ascii_case(token))
    {
        boost = boost.max(10.0);
    }
    for token in tokens {
        if normalize_for_match(name).contains(token) {
            boost = boost.max(4.0);
        }
        if normalize_for_match(path).contains(token) {
            boost = boost.max(3.0);
        }
        if normalize_for_match(kind).contains(token) {
            boost = boost.max(2.0);
        }
        if symbols
            .iter()
            .any(|symbol| normalize_for_match(symbol).contains(token))
        {
            boost = boost.max(2.5);
        }
    }
    boost.max(1.0)
}

fn compare_hits(left: &SearchHit, right: &SearchHit) -> Ordering {
    (left.match_kind as u8)
        .cmp(&(right.match_kind as u8))
        .then_with(|| right.rank_field_boost.total_cmp(&left.rank_field_boost))
        .then_with(|| right.rank_fuzzy_score.cmp(&left.rank_fuzzy_score))
        .then_with(|| left.rank_stage.cmp(&right.rank_stage))
        .then_with(|| right.rank_bm25.total_cmp(&left.rank_bm25))
        .then_with(|| left.rank_normalized_path.cmp(&right.rank_normalized_path))
        .then_with(|| left.rank_normalized_name.cmp(&right.rank_normalized_name))
        .then_with(|| left.stable_id.cmp(&right.stable_id))
}

fn is_hex_guid(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn build_retrieval_query(
    fields: &SearchFields,
    tokens: &[&str],
    raw_tokens: &[&str],
) -> Box<dyn Query> {
    if tokens.is_empty() {
        return Box::new(AllQuery);
    }

    let mut must = Vec::new();
    for token in tokens {
        let token = token.trim();
        if !token.is_empty() {
            must.push((Occur::Must, per_token_query(fields, token)));
        }
    }
    let text_query: Box<dyn Query> = if must.is_empty() {
        Box::new(AllQuery)
    } else {
        Box::new(BooleanQuery::new(must))
    };

    if raw_tokens.len() == 1 && is_hex_guid(raw_tokens[0]) {
        let term = Term::from_field_text(fields.guid, &raw_tokens[0].to_ascii_lowercase());
        let exact_guid = BoostQuery::new(
            Box::new(TermQuery::new(
                term,
                tantivy::schema::IndexRecordOption::Basic,
            )),
            10.0,
        );
        return Box::new(BooleanQuery::new(vec![
            (Occur::Should, Box::new(exact_guid)),
            (Occur::Should, text_query),
        ]));
    }

    text_query
}

fn per_token_query(fields: &SearchFields, token: &str) -> Box<dyn Query> {
    let should = vec![
        (
            Occur::Should,
            boosted_text_queries(fields.name_terms, token, 4.0, 2.5),
        ),
        (
            Occur::Should,
            boosted_text_queries(fields.path_terms, token, 3.0, 2.0),
        ),
        (
            Occur::Should,
            boosted_text_queries(fields.kind_terms, token, 2.0, 1.5),
        ),
        (
            Occur::Should,
            boosted_text_queries(fields.symbols, token, 2.5, 1.5),
        ),
        (
            Occur::Should,
            boosted_text_queries(fields.content_terms, token, 1.0, 0.75),
        ),
    ];
    Box::new(BooleanQuery::new(should))
}

fn boosted_text_queries(
    field: Field,
    token: &str,
    exact_boost: f32,
    prefix_boost: f32,
) -> Box<dyn Query> {
    let term = Term::from_field_text(field, token);
    let exact = TermQuery::new(term.clone(), tantivy::schema::IndexRecordOption::Basic);
    let mut prefix = PhrasePrefixQuery::new(vec![term]);
    prefix.set_max_expansions(512);
    Box::new(BooleanQuery::new(vec![
        (
            Occur::Should,
            Box::new(BoostQuery::new(Box::new(exact), exact_boost)) as Box<dyn Query>,
        ),
        (
            Occur::Should,
            Box::new(BoostQuery::new(Box::new(prefix), prefix_boost)) as Box<dyn Query>,
        ),
    ]))
}

fn suggest_in_paths(directories: &[String], raw_prefix: &str, limit: usize) -> Vec<String> {
    if limit == 0 {
        return Vec::new();
    }
    let prefix = raw_prefix.trim().replace('\\', "/");
    let start = directories.partition_point(|directory| directory.as_str() < prefix.as_str());
    directories[start..]
        .iter()
        .take_while(|directory| prefix.is_empty() || directory.starts_with(&prefix))
        .take(limit)
        .map(|directory| format!("in:{directory}"))
        .collect()
}
