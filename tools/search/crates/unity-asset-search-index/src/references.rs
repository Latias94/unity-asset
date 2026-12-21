use crate::{
    Location, ReferenceContext, ReferenceDirection, ReferenceHit, ReferenceObject,
    ReferencesResponse, SearchIndex, extract::Occurrence,
};
use anyhow::{Result, ensure};
use std::{collections::BTreeMap, collections::BTreeSet, path::Path, time::Instant};
use tantivy::{
    TantivyDocument, Term,
    collector::{Count, DocSetCollector, TopDocs},
    query::{BooleanQuery, Occur, Query, TermQuery},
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
            None,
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
            None,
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
        self.lookup(guid, file_id, limit, cursor, direction, true, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn references_enriched_paginated_with_self(
        &self,
        _project_root: &Path,
        guid: &str,
        file_id: Option<i64>,
        limit: usize,
        cursor: Option<&str>,
        direction: ReferenceDirection,
        include_self: Option<bool>,
    ) -> Result<ReferencesResponse> {
        self.lookup(guid, file_id, limit, cursor, direction, true, include_self)
    }

    #[allow(clippy::too_many_arguments)]
    fn lookup(
        &self,
        raw_guid: &str,
        file_id: Option<i64>,
        limit: usize,
        cursor: Option<&str>,
        direction: ReferenceDirection,
        enrich: bool,
        include_self: Option<bool>,
    ) -> Result<ReferencesResponse> {
        let guid = normalize_guid_string(raw_guid)?;
        let view = self.snapshot();
        let searcher = &view.refs;
        let start = Instant::now();
        let limit = limit.clamp(1, 500);
        let cursor = cursor.unwrap_or_default();
        // Exclude intra-file {fileID} self-references by default for file-level incoming
        // and all outgoing queries; keep them by default when querying a specific incoming
        // sub-object (`path#file_id`) so scene/bundle internal object callers remain visible.
        let include_self =
            include_self.unwrap_or(direction == ReferenceDirection::Incoming && file_id.is_some());
        let (mut hits, total_hits, capped) = match direction {
            ReferenceDirection::Incoming => {
                self.incoming(searcher, &guid, file_id, enrich, include_self, limit)?
            }
            ReferenceDirection::Outgoing => {
                self.outgoing(&view, &guid, file_id, cursor, include_self, limit)?
            }
        };
        hits.sort_by(|left, right| {
            (&left.stable_id, &left.source_path, &left.source_kind).cmp(&(
                &right.stable_id,
                &right.source_path,
                &right.source_kind,
            ))
        });
        hits.dedup_by(|left, right| {
            left.stable_id == right.stable_id && left.source_path == right.source_path
        });
        hits.retain(|hit| hit.stable_id.as_str() > cursor);
        let more = hits.len() > limit;
        hits.truncate(limit);
        let next_cursor = hits
            .last()
            .filter(|_| more)
            .map(|hit| hit.stable_id.clone());
        Ok(ReferencesResponse {
            guid,
            file_id,
            direction: Some(direction),
            took_ms: start.elapsed().as_millis(),
            total_hits,
            generation: view.state.generation,
            truncated: more || capped,
            next_cursor,
            hits,
        })
    }

    fn incoming(
        &self,
        searcher: &tantivy::Searcher,
        guid: &str,
        file_id: Option<i64>,
        enrich: bool,
        include_self: bool,
        limit: usize,
    ) -> Result<(Vec<ReferenceHit>, usize, bool)> {
        let inner = &self.inner;
        let term = match file_id {
            Some(id) => {
                Term::from_field_text(inner.refs_fields.ref_guid_fileid, &format!("{guid}:{id}"))
            }
            None => Term::from_field_text(inner.refs_fields.ref_guid, guid),
        };
        let base_query = TermQuery::new(term, tantivy::schema::IndexRecordOption::Basic);
        let query: Box<dyn Query> = if include_self {
            Box::new(base_query)
        } else {
            let self_query = TermQuery::new(
                Term::from_field_text(inner.refs_fields.source_guid, guid),
                tantivy::schema::IndexRecordOption::Basic,
            );
            Box::new(BooleanQuery::new(vec![
                (Occur::Must, Box::new(base_query)),
                (Occur::MustNot, Box::new(self_query)),
            ]))
        };
        let fetch_limit = limit + 1024;
        let (raw_total, top_docs) = searcher.search(
            query.as_ref(),
            &(Count, TopDocs::with_limit(fetch_limit).order_by_score()),
        )?;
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
                    if item.guid == guid && file_id.is_none_or(|id| item.id == id) {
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
        Ok((hits, raw_total, raw_total > fetch_limit))
    }

    fn outgoing(
        &self,
        view: &crate::Snapshot,
        guid: &str,
        file_id: Option<i64>,
        cursor: &str,
        include_self: bool,
        limit: usize,
    ) -> Result<(Vec<ReferenceHit>, usize, bool)> {
        let fields = &self.inner.refs_fields;
        let query = TermQuery::new(
            Term::from_field_text(fields.source_guid, guid),
            tantivy::schema::IndexRecordOption::Basic,
        );
        let mut targets = BTreeMap::<String, BTreeMap<String, Vec<ReferenceContext>>>::new();
        for address in view.refs.search(&query, &DocSetCollector)? {
            let source: TantivyDocument = view.refs.doc(address)?;
            let path = source
                .get_first(fields.source_path)
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            for value in source.get_all(fields.occurrences) {
                let mut item: Occurrence =
                    serde_json::from_str(value.as_str().unwrap_or_default())?;
                if !include_self && item.guid.eq_ignore_ascii_case(guid) {
                    continue;
                }
                if file_id.is_some_and(|id| id != item.id) {
                    continue;
                }
                item.context.target_file_id = (item.id != 0).then_some(item.id);
                targets
                    .entry(item.guid)
                    .or_default()
                    .entry(path.to_owned())
                    .or_default()
                    .push(item.context);
            }
        }
        // GUID order is stable ID order. Resolve only this page and one lookahead.
        let total = targets.len();
        let mut hits = Vec::new();
        for (target, sources) in targets {
            let stable_id = format!("guid:{target}");
            if stable_id.as_str() <= cursor {
                continue;
            }
            let (path, kind) = resolve_target(&view.main, &self.inner.fields, &target)?;
            let mut contexts = Vec::new();
            let mut objects = Vec::new();
            for (source_path, items) in sources {
                contexts.extend(items.iter().take(10 - contexts.len()).cloned());
                let (_, grouped) =
                    group_reference_contexts_and_objects(items, &source_path, Some(guid));
                objects.extend(grouped.into_iter().take(10 - objects.len()));
            }
            hits.push(ReferenceHit {
                source_path: path.clone(),
                source_kind: kind,
                stable_id,
                location: Location {
                    bundle_file_index: None,
                    path,
                    guid: Some(target),
                    file_id: None,
                    class_id: None,
                },
                contexts,
                objects,
            });
            if hits.len() > limit {
                break;
            }
        }
        Ok((hits, total, false))
    }
}

fn resolve_target(
    searcher: &tantivy::Searcher,
    fields: &crate::SearchFields,
    guid: &str,
) -> Result<(String, String)> {
    let query = TermQuery::new(
        Term::from_field_text(fields.guid, guid),
        tantivy::schema::IndexRecordOption::Basic,
    );
    let mut best = None;
    for address in searcher.search(&query, &DocSetCollector)? {
        let doc: TantivyDocument = searcher.doc(address)?;
        let text = |field| {
            doc.get_first(field)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_owned()
        };
        let candidate = (text(fields.path), text(fields.kind));
        if best.as_ref().is_none_or(|old| &candidate < old) {
            best = Some(candidate);
        }
    }
    Ok(best.unwrap_or_else(|| (format!("guid:{guid}"), "External".to_owned())))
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
                target_file_id: None,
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
