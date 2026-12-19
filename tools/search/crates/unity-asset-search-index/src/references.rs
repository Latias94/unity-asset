use crate::{
    Location, ReferenceContext, ReferenceDirection, ReferenceHit, ReferenceObject,
    ReferencesResponse, SearchIndex, extract::Occurrence,
};
use anyhow::{Result, ensure};
use std::{collections::BTreeMap, collections::BTreeSet, path::Path, time::Instant};
use tantivy::{
    TantivyDocument, Term,
    collector::{Count, TopDocs},
    query::TermQuery,
    schema::Value as _,
};

impl SearchIndex {
    pub fn references(
        &self,
        guid: &str,
        file_id: Option<i64>,
        limit: usize,
    ) -> Result<ReferencesResponse> {
        self.lookup(
            guid,
            file_id,
            limit,
            None,
            ReferenceDirection::Incoming,
            false,
        )
    }

    pub fn references_enriched(
        &self,
        _project_root: &Path,
        guid: &str,
        file_id: Option<i64>,
        limit: usize,
    ) -> Result<ReferencesResponse> {
        self.lookup(
            guid,
            file_id,
            limit,
            None,
            ReferenceDirection::Incoming,
            true,
        )
    }

    pub fn references_enriched_paginated(
        &self,
        _project_root: &Path,
        guid: &str,
        file_id: Option<i64>,
        limit: usize,
        cursor: Option<&str>,
        direction: ReferenceDirection,
    ) -> Result<ReferencesResponse> {
        self.lookup(guid, file_id, limit, cursor, direction, true)
    }

    fn lookup(
        &self,
        raw_guid: &str,
        file_id: Option<i64>,
        limit: usize,
        cursor: Option<&str>,
        direction: ReferenceDirection,
        enrich: bool,
    ) -> Result<ReferencesResponse> {
        let guid = normalize_guid_string(raw_guid)?;
        let view = self.snapshot();
        let searcher = &view.refs;
        let inner = &self.inner;
        let start = Instant::now();
        let (field, term_text) = match direction {
            ReferenceDirection::Incoming => {
                if let Some(file_id) = file_id {
                    (
                        inner.refs_fields.ref_guid_fileid,
                        format!("{guid}:{file_id}"),
                    )
                } else {
                    (inner.refs_fields.ref_guid, guid.clone())
                }
            }
            ReferenceDirection::Outgoing => (inner.refs_fields.source_guid, guid.clone()),
        };
        let term = Term::from_field_text(field, &term_text);
        let query = TermQuery::new(term, tantivy::schema::IndexRecordOption::Basic);
        let fetch_limit = limit.clamp(1, 500).saturating_add(1024).min(10_000);
        let (raw_total, top_docs) =
            searcher.search(&query, &(Count, TopDocs::with_limit(fetch_limit)))?;
        let mut hits = Vec::with_capacity(top_docs.len());
        for (_score, address) in top_docs {
            let retrieved: TantivyDocument = searcher.doc(address)?;
            let source_path = retrieved
                .get_first(inner.refs_fields.source_path)
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_owned();
            let source_kind = retrieved
                .get_first(inner.refs_fields.source_kind)
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_owned();
            let source_guid = retrieved
                .get_first(inner.refs_fields.source_guid)
                .and_then(|value| value.as_str())
                .map(str::to_owned);
            let stable_id = stable_id_for(source_guid.as_deref(), &source_path, None);
            let mut contexts = Vec::new();
            let mut objects = Vec::new();
            if enrich {
                for value in retrieved.get_all(inner.refs_fields.occurrences) {
                    let item: Occurrence =
                        serde_json::from_str(value.as_str().unwrap_or_default())?;
                    let selected = match direction {
                        ReferenceDirection::Incoming => {
                            item.guid == guid && file_id.is_none_or(|id| item.id == id)
                        }
                        ReferenceDirection::Outgoing => file_id.is_none_or(|id| item.id == id),
                    };
                    if selected {
                        contexts.push(item.context);
                    }
                }
                (contexts, objects) = group_reference_contexts_and_objects(
                    contexts,
                    &source_path,
                    source_guid.as_deref(),
                );
                contexts.truncate(10);
                objects.truncate(10);
            }
            hits.push(ReferenceHit {
                location: Location {
                    bundle_file_index: None,
                    path: source_path.clone(),
                    guid: source_guid,
                    file_id: None,
                    class_id: None,
                },
                source_path,
                source_kind,
                stable_id,
                contexts,
                objects,
            });
        }
        hits.sort_by(|left, right| {
            (
                left.stable_id.as_str(),
                left.source_path.as_str(),
                left.source_kind.as_str(),
            )
                .cmp(&(
                    right.stable_id.as_str(),
                    right.source_path.as_str(),
                    right.source_kind.as_str(),
                ))
        });
        hits.dedup_by(|left, right| left.source_path == right.source_path);
        let capped = raw_total > fetch_limit;
        let total_hits = raw_total.max(hits.len());
        let cursor = cursor.unwrap_or_default();
        let mut page = Vec::with_capacity(limit.clamp(1, 500));
        let mut truncated = false;
        for hit in hits
            .into_iter()
            .filter(|hit| hit.stable_id.as_str() > cursor)
        {
            if page.len() >= limit.clamp(1, 500) {
                truncated = true;
                break;
            }
            page.push(hit);
        }
        let next_cursor = truncated
            .then(|| page.last().map(|hit| hit.stable_id.clone()))
            .flatten();
        let truncated = truncated || capped;
        Ok(ReferencesResponse {
            guid,
            file_id,
            took_ms: start.elapsed().as_millis(),
            total_hits,
            generation: view.state.generation,
            truncated,
            next_cursor,
            hits: page,
        })
    }
}

fn normalize_guid_string(raw: &str) -> Result<String> {
    ensure!(
        raw.len() == 32 && raw.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "guid must be exactly 32 hexadecimal characters"
    );
    Ok(raw.to_ascii_lowercase())
}

fn stable_id_base(guid: Option<&str>, path: &str) -> String {
    if let Some(guid) = guid.filter(|guid| !guid.is_empty()) {
        return format!("guid:{}", guid.to_ascii_lowercase());
    }
    format!("path:{path}")
}

pub(crate) fn stable_id_for(guid: Option<&str>, path: &str, file_id: Option<i64>) -> String {
    let mut out = stable_id_base(guid, path);
    if let Some(file_id) = file_id {
        out.push('#');
        out.push_str(&file_id.to_string());
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ContextKey {
    bundle_file_index: Option<u32>,
    doc_file_id: Option<i64>,
    doc_class_id: Option<u32>,
    object_name: Option<String>,
    hierarchy_path: Option<String>,
}

pub(crate) fn group_reference_contexts_and_objects(
    contexts: Vec<ReferenceContext>,
    source_path: &str,
    source_guid: Option<&str>,
) -> (Vec<ReferenceContext>, Vec<ReferenceObject>) {
    let mut grouped = BTreeMap::<ContextKey, BTreeSet<String>>::new();
    let mut locations = Vec::new();
    for context in contexts {
        let key = ContextKey {
            bundle_file_index: context.bundle_file_index,
            doc_file_id: context.doc_file_id,
            doc_class_id: context.doc_class_id,
            object_name: context.object_name.clone(),
            hierarchy_path: context.hierarchy_path.clone(),
        };
        let hints = grouped.entry(key).or_default();
        if let Some(hint) = context
            .field_hint
            .as_ref()
            .filter(|value| !value.trim().is_empty())
        {
            hints.insert(hint.clone());
        }
        if context.source_line.is_some() {
            locations.push(context);
        }
    }
    let binary = locations.is_empty();
    let mut objects = Vec::with_capacity(grouped.len());
    for (base, hints) in grouped {
        let field_hints: Vec<_> = hints.into_iter().collect();
        let file_id = base.doc_file_id;
        if binary {
            locations.push(ReferenceContext {
                bundle_file_index: base.bundle_file_index,
                doc_file_id: file_id,
                doc_class_id: base.doc_class_id,
                object_name: base.object_name.clone(),
                hierarchy_path: base.hierarchy_path.clone(),
                field_hint: (!field_hints.is_empty()).then(|| field_hints.join(", ")),
                source_line: None,
                source_column: None,
            });
        }
        let mut stable_id = stable_id_for(source_guid, source_path, file_id);
        if let Some(node) = base.bundle_file_index {
            stable_id.push_str(&format!("@bundle:{node}"));
        }
        objects.push(ReferenceObject {
            bundle_file_index: base.bundle_file_index,
            doc_file_id: file_id,
            doc_class_id: base.doc_class_id,
            stable_id,
            location: Location {
                bundle_file_index: base.bundle_file_index,
                path: source_path.to_owned(),
                guid: source_guid.map(str::to_owned),
                file_id,
                class_id: base.doc_class_id,
            },
            object_name: base.object_name,
            hierarchy_path: base.hierarchy_path,
            field_hints,
        });
    }
    (locations, objects)
}
