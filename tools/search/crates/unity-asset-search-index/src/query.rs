use super::{
    IndexState, Location, SearchFields, SearchHit, SearchIndex, SearchResponse, Snapshot,
    SuggestResponse,
};
use crate::{enrich, references::stable_id_for};
use anyhow::Result;
use std::{path::Path, time::Instant};
use tantivy::{
    TantivyDocument, Term,
    collector::{Count, TopDocs},
    query::{
        AllQuery, BooleanQuery, BoostQuery, Occur, PhrasePrefixQuery, Query, RegexQuery, TermQuery,
    },
    schema::{Field, Value as _},
};
use unity_asset_search_core::{
    highlight_html, highlight_ranges, normalize_for_match, parse_query, rank_match, to_terms,
};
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
        let query = query.trim();
        let spec = parse_query(query);
        if spec.raw.trim().is_empty() {
            return Ok(SearchResponse {
                query: String::new(),
                took_ms: 0,
                total_hits: 0,
                hits: Vec::new(),
            });
        }

        let terms = to_terms(&spec.free_text);
        let tokens: Vec<&str> = terms.split_whitespace().collect();
        let mut base_query: Box<dyn Query> = build_retrieval_query(&inner.fields, &tokens);

        if let Some(kind) = spec
            .type_filter
            .as_deref()
            .and_then(canonicalize_kind_filter)
        {
            let term = Term::from_field_text(inner.fields.kind, &kind);
            let term_query = TermQuery::new(term, tantivy::schema::IndexRecordOption::Basic);
            base_query = Box::new(BooleanQuery::intersection(vec![
                base_query,
                Box::new(term_query),
            ]));
        }

        if let Some(prefix) = spec.path_prefix.as_deref() {
            let pattern = format!("{}.*", regex::escape(&normalize_for_match(prefix)));
            let filter = RegexQuery::from_pattern(&pattern, inner.fields.normalized_path)?;
            base_query = Box::new(BooleanQuery::intersection(vec![
                base_query,
                Box::new(filter),
            ]));
        }
        let fetch_limit = limit
            .saturating_mul(5)
            .min(searcher.num_docs() as usize)
            .max(1);
        let (total_hits, top_docs) =
            searcher.search(&base_query, &(Count, TopDocs::with_limit(fetch_limit)))?;

        let mut hits = Vec::with_capacity(top_docs.len());
        for (bm25, address) in top_docs {
            let retrieved: TantivyDocument = searcher.doc(address)?;

            let guid = retrieved
                .get_first(inner.fields.guid)
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            let path = retrieved
                .get_first(inner.fields.path)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();

            let name = retrieved
                .get_first(inner.fields.name)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();

            let kind = retrieved
                .get_first(inner.fields.kind)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();

            let container_source_path = retrieved
                .get_first(inner.fields.container_source_path)
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            let rank_query = if spec.free_text.is_empty() {
                spec.raw.as_str()
            } else {
                spec.free_text.as_str()
            };
            let rank = rank_match(rank_query, &name, &path);
            let stable_id = if let Some(src) = container_source_path.as_deref() {
                stable_id_for(None, &format!("container:{src}|{path}"), None)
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

            hits.push(SearchHit {
                guid,
                path,
                name,
                kind,
                stable_id,
                location,
                score: bm25,
                match_kind: rank.kind,
                matched_hierarchy_paths: enrich::matches(
                    &retrieved,
                    inner.fields.hierarchy,
                    &tokens,
                    enriched,
                    6,
                ),
                matched_script_symbols: enrich::matches(
                    &retrieved,
                    inner.fields.symbols,
                    &tokens,
                    enriched,
                    12,
                ),
                highlight_path_ranges: Vec::new(),
                highlight_name_ranges: Vec::new(),
                highlight_path: None,
                highlight_name: None,
                rank_fuzzy_score: rank.fuzzy_score,
            });
        }

        hits.sort_by(|a, b| {
            (a.match_kind as u8, -a.rank_fuzzy_score, -a.score)
                .partial_cmp(&(b.match_kind as u8, -b.rank_fuzzy_score, -b.score))
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        hits.truncate(limit);

        let tokens = spec.tokens.clone();
        for hit in &mut hits {
            hit.highlight_path_ranges = highlight_ranges(&hit.path, &tokens);
            hit.highlight_name_ranges = highlight_ranges(&hit.name, &tokens);
            hit.highlight_path = highlight_html(&hit.path, &tokens);
            hit.highlight_name = highlight_html(&hit.name, &tokens);
        }

        Ok(SearchResponse {
            query: query.to_string(),
            took_ms: start.elapsed().as_millis(),
            total_hits,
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
            for kind in [
                "Prefab", "Scene", "Material", "Script", "Asset", "Shader", "Texture", "Audio",
                "File",
            ] {
                if kind.to_lowercase().starts_with(&lower) {
                    out.push(format!("t:{kind}"));
                    if out.len() >= limit {
                        return Ok(SuggestResponse {
                            prefix: prefix.to_string(),
                            took_ms: start.elapsed().as_millis(),
                            suggestions: out,
                        });
                    }
                }
            }
        }

        if want_path {
            out.extend(suggest_in_paths(&inner.state, rest, limit - out.len()));
        }

        Ok(SuggestResponse {
            prefix: prefix.to_string(),
            took_ms: start.elapsed().as_millis(),
            suggestions: out,
        })
    }
}
fn canonicalize_kind_filter(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let raw = raw.to_lowercase();
    let out = match raw.as_str() {
        "prefab" => "Prefab",
        "scene" => "Scene",
        "material" | "mat" => "Material",
        "script" | "cs" => "Script",
        "asset" => "Asset",
        "animationclip" => "AnimationClip",
        "animatorcontroller" => "AnimatorController",
        "shader" => "Shader",
        "texture" | "tex" => "Texture",
        "audio" => "Audio",
        "bundlecontainer" | "container" | "bundle-container" => "BundleContainer",
        "file" => "File",
        _ => return Some(raw),
    };
    Some(out.to_string())
}

fn build_retrieval_query(fields: &SearchFields, tokens: &[&str]) -> Box<dyn Query> {
    if tokens.is_empty() {
        return Box::new(AllQuery);
    }

    let mut must = Vec::new();
    for token in tokens {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        must.push((Occur::Must, per_token_query(fields, token)));
    }

    if must.is_empty() {
        Box::new(AllQuery)
    } else {
        Box::new(BooleanQuery::new(must))
    }
}

fn per_token_query(fields: &SearchFields, token: &str) -> Box<dyn Query> {
    let should = vec![
        (
            Occur::Should,
            boosted_text_queries(fields.name_terms, token, 3.0, 2.0),
        ),
        (
            Occur::Should,
            boosted_text_queries(fields.path_terms, token, 2.0, 1.5),
        ),
        (
            Occur::Should,
            boosted_text_queries(fields.kind_terms, token, 1.0, 1.0),
        ),
        (
            Occur::Should,
            boosted_text_queries(fields.content_terms, token, 1.2, 1.0),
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
    let mut should = Vec::new();

    let term = Term::from_field_text(field, token);
    let exact = TermQuery::new(term.clone(), tantivy::schema::IndexRecordOption::Basic);
    let mut prefix = PhrasePrefixQuery::new(vec![term]);
    prefix.set_max_expansions(u32::MAX);

    should.push((
        Occur::Should,
        Box::new(BoostQuery::new(Box::new(exact), exact_boost)) as Box<dyn Query>,
    ));
    should.push((
        Occur::Should,
        Box::new(BoostQuery::new(Box::new(prefix), prefix_boost)) as Box<dyn Query>,
    ));

    Box::new(BooleanQuery::new(should))
}

fn suggest_in_paths(state: &IndexState, raw_prefix: &str, limit: usize) -> Vec<String> {
    if limit == 0 {
        return Vec::new();
    }

    let mut out = std::collections::BTreeSet::new();
    let prefix = raw_prefix.trim();

    if prefix.is_empty() {
        for path in state.files.keys().take(2000) {
            if let Some(seg) = path.split('/').next() {
                out.insert(format!("in:{seg}/"));
            }
            if out.len() >= limit {
                break;
            }
        }
        return out.into_iter().take(limit).collect();
    }

    let start_key = prefix.to_string();
    for (path, _) in state.files.range(start_key..).take(2000) {
        if !path.starts_with(prefix) {
            break;
        }

        let suffix = &path[prefix.len()..];
        if let Some(pos) = suffix.find('/') {
            out.insert(format!("in:{}{}", prefix, &suffix[..=pos]));
        } else if let Some(pos) = path.rfind('/') {
            out.insert(format!("in:{}/", &path[..pos]));
        } else {
            out.insert(format!("in:{path}"));
        }

        if out.len() >= limit {
            break;
        }
    }

    out.into_iter().take(limit).collect()
}
