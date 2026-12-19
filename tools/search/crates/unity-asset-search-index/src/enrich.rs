//! Stored values belong to the same segment as the hit. No source reads or locks.
use tantivy::{
    TantivyDocument,
    schema::{Field, Value as _},
};
use unity_asset_search_core::to_terms;

pub(crate) fn matches(
    doc: &TantivyDocument,
    field: Field,
    tokens: &[&str],
    enabled: bool,
    limit: usize,
) -> Vec<String> {
    if !enabled || tokens.is_empty() {
        return Vec::new();
    }
    doc.get_all(field)
        .filter_map(|v| v.as_str())
        .filter(|s| {
            let terms = to_terms(s);
            tokens.iter().any(|t| terms.contains(t))
        })
        .take(limit)
        .map(str::to_owned)
        .collect()
}
