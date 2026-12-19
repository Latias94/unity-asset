use super::{Extracted, Hierarchy, Occurrence, SearchIndexOptions};
use crate::ExtractionLimits;
use anyhow::Result;
use std::{collections::HashMap, path::Path};
use unity_asset_binary::{
    AssetBundle, BundleContainer, SerializedFile, UnityAssetError, UnityFile, load_unity_file,
};
use unity_asset_core::{PPtr, UnityValue};

pub(super) fn extract(
    path: &Path,
    guid: Option<&str>,
    options: SearchIndexOptions,
    limits: ExtractionLimits,
    data: &mut Extracted,
) -> Result<()> {
    match load_unity_file(path)? {
        UnityFile::SerializedFile(file) => {
            data.source_kind = Some("SerializedFile");
            serialized(&file, None, guid, options, limits, data)?;
        }
        UnityFile::AssetBundle(bundle) => {
            data.source_kind = Some("AssetBundle");
            bundle_files(&bundle, guid, options, limits, data)?;
        }
        UnityFile::WebFile(_) => {}
    }
    Ok(())
}

fn bundle_files(
    bundle: &AssetBundle,
    guid: Option<&str>,
    options: SearchIndexOptions,
    limits: ExtractionLimits,
    data: &mut Extracted,
) -> Result<()> {
    for (i, node) in bundle
        .nodes()
        .iter()
        .enumerate()
        .take(limits.max_container_entries)
    {
        if node.is_serialized_file() {
            serialized(
                &bundle.serialized_file(i)?,
                Some(i.try_into()?),
                guid,
                options,
                limits,
                data,
            )?;
        }
    }
    Ok(())
}

fn pointer_fields(
    value: &UnityValue,
    path: String,
    depth: usize,
    limits: ExtractionLimits,
    refs_seen: &mut usize,
    out: &mut HashMap<PPtr, Vec<String>>,
) {
    if depth > limits.max_depth || *refs_seen >= limits.max_refs {
        return;
    }
    if let Some(ptr) = PPtr::from_unity_value(value) {
        if !ptr.is_null() {
            out.entry(ptr).or_default().push(path);
            *refs_seen = refs_seen.saturating_add(1);
        }
    } else if let Some(map) = value.as_object() {
        for (key, child) in map.iter().take(limits.max_container_entries) {
            pointer_fields(
                child,
                format!("{path}.{key}"),
                depth.saturating_add(1),
                limits,
                refs_seen,
                out,
            );
            if *refs_seen >= limits.max_refs {
                break;
            }
        }
    } else if let Some(array) = value.as_array() {
        for (i, child) in array.iter().enumerate().take(limits.max_container_entries) {
            pointer_fields(
                child,
                format!("{path}[{i}]"),
                depth.saturating_add(1),
                limits,
                refs_seen,
                out,
            );
            if *refs_seen >= limits.max_refs {
                break;
            }
        }
    }
}

fn serialized(
    file: &SerializedFile,
    bundle_file_index: Option<u32>,
    self_guid: Option<&str>,
    options: SearchIndexOptions,
    limits: ExtractionLimits,
    data: &mut Extracted,
) -> Result<()> {
    let mut tree = Hierarchy::default();
    let mut objects = Vec::new();
    for h in file.handles().take(limits.max_objects) {
        let info = h.info();
        let mut pointers = match h.scan_pptrs() {
            Ok(p) => p,
            // Opaque objects have no TypeTree and cannot contribute references.
            Err(UnityAssetError::NotFound(_)) => continue,
            Err(e) => return Err(e.into()),
        };
        pointers.retain(|p| !p.is_null());
        pointers.truncate(limits.max_refs);
        if info.class_id.0 == 1
            && let Some(name) = h.peek_name()?
        {
            tree.names.insert(
                info.path_id,
                super::bounded_string(name, limits.max_field_bytes),
            );
        }
        if pointers.is_empty() && info.class_id.0 != 142 {
            continue;
        }
        let class = h.read()?.class;
        let mut fields = HashMap::new();
        let mut refs_seen = 0usize;
        for (key, value) in class.properties() {
            pointer_fields(
                value,
                super::bounded_string(key, limits.max_field_bytes),
                0,
                limits,
                &mut refs_seen,
                &mut fields,
            );
            if refs_seen >= limits.max_refs {
                break;
            }
        }
        if let Some(go) = class
            .get("m_GameObject")
            .and_then(PPtr::from_unity_value)
            .filter(|p| p.is_internal())
        {
            tree.owners.insert(info.path_id, go.path_id);
            if matches!(info.class_id.0, 4 | 224) {
                tree.transforms.insert(go.path_id, info.path_id);
                if let Some(parent) = class
                    .get("m_Father")
                    .and_then(PPtr::from_unity_value)
                    .filter(|p| p.is_internal())
                {
                    tree.parents.insert(info.path_id, parent.path_id);
                }
            }
        }
        if info.class_id.0 == 142 {
            let container = BundleContainer::from_class(&class)?;
            pointers.extend(
                container
                    .preload_table
                    .into_iter()
                    .take(limits.max_container_entries),
            );
            for entry in container
                .entries
                .into_iter()
                .take(limits.max_container_entries)
            {
                pointers.push(entry.asset);
                if options.index_bundle_container_entries
                    && data.containers.len()
                        < options
                            .max_bundle_container_entries_per_bundle
                            .min(limits.max_container_entries)
                    && !entry.path.is_empty()
                {
                    data.containers.insert(entry.path);
                }
            }
        }
        pointers.sort_unstable();
        pointers.dedup();
        let mut targets = Vec::new();
        for ptr in pointers.into_iter().filter(|p| !p.is_null()) {
            let guid = if ptr.is_internal() {
                self_guid.map(str::to_owned)
            } else {
                usize::try_from(ptr.file_id)
                    .ok()
                    .and_then(|i| i.checked_sub(1))
                    .and_then(|i| file.externals().get(i))
                    .map(|e| e.guid.to_hex())
            };
            let Some(guid) = guid else { continue };
            let paths = fields.remove(&ptr).unwrap_or_default();
            if paths.iter().any(|p| p == "m_Script") {
                data.scripts.insert(guid.clone());
            }
            targets.push((guid, ptr.path_id.0, paths));
        }
        objects.push((info, class.name().map(str::to_owned), targets));
    }
    data.hierarchy.extend(
        tree.names
            .keys()
            .filter_map(|id| tree.path(*id, limits.max_depth))
            .map(|path| super::bounded_string(path, limits.max_field_bytes)),
    );
    let mut refs_seen = data.refs.len();
    for (info, name, targets) in objects {
        if refs_seen >= limits.max_refs {
            break;
        }
        let mut base = tree.context(info.path_id, info.class_id, name.as_deref(), limits);
        base.bundle_file_index = bundle_file_index;
        for (guid, id, paths) in targets {
            if refs_seen >= limits.max_refs {
                break;
            }
            let mut context = base.clone();
            if paths.is_empty() {
                data.refs.push(Occurrence { guid, id, context });
                refs_seen = refs_seen.saturating_add(1);
                continue;
            }
            for path in paths {
                if refs_seen >= limits.max_refs {
                    break;
                }
                context.field_hint = Some(super::bounded_string(path, limits.max_field_bytes));
                data.refs.push(Occurrence {
                    guid: guid.clone(),
                    id,
                    context: context.clone(),
                });
                refs_seen = refs_seen.saturating_add(1);
            }
        }
    }
    Ok(())
}
