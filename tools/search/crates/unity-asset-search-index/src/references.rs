use crate::{
    Location, ReferenceContext, ReferenceHit, ReferenceObject, ReferencesResponse, SearchIndex,
    extract::Occurrence,
};
use anyhow::Result;
use std::{path::Path, time::Instant};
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
        self.lookup(guid, file_id, limit, false)
    }
    pub fn references_enriched(
        &self,
        _project_root: &Path,
        guid: &str,
        file_id: Option<i64>,
        limit: usize,
    ) -> Result<ReferencesResponse> {
        self.lookup(guid, file_id, limit, true)
    }
    fn lookup(
        &self,
        guid: &str,
        file_id: Option<i64>,
        limit: usize,
        enrich: bool,
    ) -> Result<ReferencesResponse> {
        let inner = &self.inner;
        let view = self.snapshot();
        let searcher = &view.refs;
        let start = Instant::now();
        let guid = normalize_guid_string(guid.trim());
        if guid.is_empty() {
            return Ok(ReferencesResponse {
                guid: String::new(),
                file_id,
                took_ms: 0,
                total_hits: 0,
                hits: Vec::new(),
            });
        }

        let (field, term_text) = if let Some(file_id) = file_id {
            (
                inner.refs_fields.ref_guid_fileid,
                format!("{guid}:{file_id}"),
            )
        } else {
            (inner.refs_fields.ref_guid, guid.clone())
        };

        let term = Term::from_field_text(field, &term_text);
        let query = TermQuery::new(term, tantivy::schema::IndexRecordOption::Basic);

        let (total_hits, top_docs) =
            searcher.search(&query, &(Count, TopDocs::with_limit(limit.clamp(1, 500))))?;
        let mut hits = Vec::with_capacity(top_docs.len());
        for (_score, address) in top_docs {
            let retrieved: TantivyDocument = searcher.doc(address)?;
            let source_path = retrieved
                .get_first(inner.refs_fields.source_path)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let source_kind = retrieved
                .get_first(inner.refs_fields.source_kind)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();

            let source_guid = retrieved
                .get_first(inner.refs_fields.source_guid)
                .and_then(|v| v.as_str())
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
        hits.truncate(limit);
        hits.sort_by(|a, b| {
            (a.source_path.as_str(), a.source_kind.as_str())
                .cmp(&(b.source_path.as_str(), b.source_kind.as_str()))
        });
        hits.dedup_by(|a, b| a.source_path == b.source_path);

        Ok(ReferencesResponse {
            guid,
            file_id,
            took_ms: start.elapsed().as_millis(),
            total_hits,
            hits,
        })
    }
}
fn normalize_guid_string(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_hexdigit())
        .flat_map(|c| c.to_lowercase())
        .collect::<String>()
}

fn stable_id_base(guid: Option<&str>, path: &str) -> String {
    if let Some(guid) = guid {
        let guid = normalize_guid_string(guid);
        if !guid.is_empty() {
            return format!("guid:{guid}");
        }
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
    use std::collections::{BTreeMap, BTreeSet};
    let mut grouped = BTreeMap::<ContextKey, BTreeSet<String>>::new();
    let mut locations = Vec::new();
    for ctx in contexts {
        let key = ContextKey {
            bundle_file_index: ctx.bundle_file_index,
            doc_file_id: ctx.doc_file_id,
            doc_class_id: ctx.doc_class_id,
            object_name: ctx.object_name.clone(),
            hierarchy_path: ctx.hierarchy_path.clone(),
        };

        let hints = grouped.entry(key).or_default();
        if let Some(hint) = ctx.field_hint.as_ref().filter(|s| !s.trim().is_empty()) {
            hints.insert(hint.clone());
        }
        // Keep each YAML field paired with its actual source line. Binary
        // pointers have no line information and share an object summary.
        if ctx.source_line.is_some() {
            locations.push(ctx);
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
