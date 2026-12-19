use super::{Extracted, Hierarchy, Occurrence, SearchIndexOptions};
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
    data: &mut Extracted,
) -> Result<()> {
    match load_unity_file(path)? {
        UnityFile::SerializedFile(file) => {
            data.source_kind = Some("SerializedFile");
            serialized(&file, None, guid, options, data)?;
        }
        UnityFile::AssetBundle(bundle) => {
            data.source_kind = Some("AssetBundle");
            bundle_files(&bundle, guid, options, data)?;
        }
        UnityFile::WebFile(_) => {}
    }
    Ok(())
}

fn bundle_files(
    bundle: &AssetBundle,
    guid: Option<&str>,
    options: SearchIndexOptions,
    data: &mut Extracted,
) -> Result<()> {
    for (i, node) in bundle.nodes().iter().enumerate() {
        if node.is_serialized_file() {
            serialized(
                &bundle.serialized_file(i)?,
                Some(i.try_into()?),
                guid,
                options,
                data,
            )?;
        }
    }
    Ok(())
}

fn pointer_fields(value: &UnityValue, path: String, out: &mut HashMap<PPtr, Vec<String>>) {
    if let Some(ptr) = PPtr::from_unity_value(value) {
        if !ptr.is_null() {
            out.entry(ptr).or_default().push(path);
        }
    } else if let Some(map) = value.as_object() {
        for (key, child) in map {
            pointer_fields(child, format!("{path}.{key}"), out);
        }
    } else if let Some(array) = value.as_array() {
        for (i, child) in array.iter().enumerate() {
            pointer_fields(child, format!("{path}[{i}]"), out);
        }
    }
}

fn serialized(
    file: &SerializedFile,
    bundle_file_index: Option<u32>,
    self_guid: Option<&str>,
    options: SearchIndexOptions,
    data: &mut Extracted,
) -> Result<()> {
    let mut tree = Hierarchy::default();
    let mut objects = Vec::new();
    for h in file.handles() {
        let info = h.info();
        let mut pointers = match h.scan_pptrs() {
            Ok(p) => p,
            // Opaque objects have no TypeTree and cannot contribute references.
            Err(UnityAssetError::NotFound(_)) => continue,
            Err(e) => return Err(e.into()),
        };
        pointers.retain(|p| !p.is_null());
        if info.class_id.0 == 1
            && let Some(name) = h.peek_name()?
        {
            tree.names.insert(info.path_id, name);
        }
        if pointers.is_empty() && info.class_id.0 != 142 {
            continue;
        }
        let class = h.read()?.class;
        let mut fields = HashMap::new();
        for (key, value) in class.properties() {
            pointer_fields(value, key.clone(), &mut fields);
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
            pointers.extend(container.preload_table);
            for entry in container.entries {
                pointers.push(entry.asset);
                if options.index_bundle_container_entries
                    && data.containers.len() < options.max_bundle_container_entries_per_bundle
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
    data.hierarchy
        .extend(tree.names.keys().filter_map(|id| tree.path(*id)));
    for (info, name, targets) in objects {
        let mut base = tree.context(info.path_id, info.class_id, name.as_deref());
        base.bundle_file_index = bundle_file_index;
        for (guid, id, paths) in targets {
            let mut context = base.clone();
            if paths.is_empty() {
                data.refs.push(Occurrence { guid, id, context });
                continue;
            }
            for path in paths {
                context.field_hint = Some(path);
                data.refs.push(Occurrence {
                    guid: guid.clone(),
                    id,
                    context: context.clone(),
                });
            }
        }
    }
    Ok(())
}
