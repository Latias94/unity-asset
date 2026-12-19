use super::{Extracted, Hierarchy, Occurrence, bounded_string};
use crate::ExtractionLimits;
use anyhow::Result;
use unity_asset_yaml::YamlScanner;

pub(crate) fn scan(
    source: &str,
    self_guid: Option<&str>,
    limits: ExtractionLimits,
) -> Result<Extracted> {
    let entries: Vec<_> = YamlScanner::scan(source)?
        .into_iter()
        .take(limits.max_objects)
        .collect();
    let mut data = Extracted::default();
    let mut tree = Hierarchy::default();
    for e in &entries {
        if let Some(name) = e.name.as_ref().filter(|s| !s.trim().is_empty()) {
            let name = bounded_string(name, limits.max_field_bytes);
            data.primary_name.get_or_insert_with(|| name.clone());
            data.content.push(name.clone());
            if e.class_id.0 == 1 {
                tree.names.insert(e.file_id, name);
            }
        }
        data.content.extend(
            e.tag
                .iter()
                .map(|tag| bounded_string(tag, limits.max_field_bytes)),
        );
        for &component in &e.components {
            if !component.is_null() {
                tree.owners.entry(component).or_insert(e.file_id);
            }
        }
        if let Some(go) = e.game_object.filter(|id| !id.is_null()) {
            tree.owners.insert(e.file_id, go);
        }
        if matches!(e.class_id.0, 4 | 224) {
            if let Some(parent) = e.father {
                tree.parents.insert(e.file_id, parent);
            }
            for &child in &e.children {
                tree.parents.entry(child).or_insert(e.file_id);
            }
        }
    }
    for e in entries.iter().filter(|e| matches!(e.class_id.0, 4 | 224)) {
        if let Some(go) = tree.owners.get(&e.file_id) {
            tree.transforms.insert(*go, e.file_id);
        }
    }
    data.hierarchy.extend(
        tree.names
            .keys()
            .filter_map(|go| tree.path(*go, limits.max_depth))
            .map(|path| bounded_string(path, limits.max_field_bytes)),
    );
    let mut refs_seen = 0usize;
    for e in entries {
        let base = tree.context(e.file_id, e.class_id, e.name.as_deref(), limits);
        for item in e.references {
            if refs_seen >= limits.max_refs {
                break;
            }
            let r = item.reference;
            if r.file_id.is_null() {
                continue;
            }
            data.content.push(bounded_string(
                r.file_id.to_string(),
                limits.max_field_bytes,
            ));
            let Some(guid) = r
                .guid
                .map(|id| id.to_hex())
                .or_else(|| self_guid.map(str::to_owned))
            else {
                continue;
            };
            if r.guid.is_some() {
                data.content
                    .push(bounded_string(&guid, limits.max_field_bytes));
            }
            if item.path == "m_Script" && r.guid.is_some() {
                data.scripts.insert(guid.clone());
            }
            let mut context = base.clone();
            context.field_hint = Some(bounded_string(item.path, limits.max_field_bytes));
            context.source_line = item.line.try_into().ok();
            data.refs.push(Occurrence {
                guid,
                id: r.file_id.0,
                context,
            });
            refs_seen = refs_seen.saturating_add(1);
        }
    }
    Ok(data)
}
