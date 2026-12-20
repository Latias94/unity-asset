//! Publish and retire project endpoint metadata.
use std::{io, path::Path, time::SystemTime};
use unity_asset_search_core::{
    EndpointRegistry, EndpointRegistryEntry,
    registry::{normalize_path, update},
};

fn edit_entries(edit: impl FnOnce(&mut Vec<EndpointRegistryEntry>)) -> io::Result<()> {
    update(|bytes| {
        let mut registry: EndpointRegistry = match bytes {
            Some(bytes) => serde_json::from_slice(bytes)?,
            None => EndpointRegistry {
                version: 1,
                entries: Vec::new(),
            },
        };
        if registry.version != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported endpoint registry version",
            ));
        }
        edit(&mut registry.entries);
        Ok(serde_json::to_vec_pretty(&registry)?)
    })
}

pub fn register_endpoint(project: &Path, index: &Path, listen_addr: String) -> io::Result<()> {
    let key = normalize_path(project);
    edit_entries(|entries| {
        entries.retain(|old| normalize_path(&old.project_root) != key);
        entries.push(EndpointRegistryEntry {
            project_root: project.to_owned(),
            index_dir: index.to_owned(),
            endpoint_path: index.join("endpoint.v1.json"),
            listen_addr,
            updated_unix_ms: SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        });
    })
}

pub fn remove_endpoint(project: &Path, endpoint: &Path) -> io::Result<()> {
    let key = normalize_path(project);
    let endpoint_key = normalize_path(endpoint);
    edit_entries(|entries| {
        entries.retain(|entry| {
            normalize_path(&entry.project_root) != key
                || normalize_path(&entry.endpoint_path) != endpoint_key
        })
    })
}
