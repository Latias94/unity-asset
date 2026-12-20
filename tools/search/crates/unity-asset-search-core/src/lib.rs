mod policy;
pub mod registry;
mod text;

pub use policy::*;
pub use text::*;

/// Token-free discovery metadata shared by HTTP clients and the daemon.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct EndpointRegistry {
    pub version: u32,
    pub entries: Vec<EndpointRegistryEntry>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct EndpointRegistryEntry {
    pub project_root: std::path::PathBuf,
    pub index_dir: std::path::PathBuf,
    pub endpoint_path: std::path::PathBuf,
    pub listen_addr: String,
    pub updated_unix_ms: u64,
}

impl EndpointRegistry {
    pub fn for_project(&self, project: &std::path::Path) -> Option<&EndpointRegistryEntry> {
        let key = registry::normalize_path(project);
        self.entries
            .iter()
            .rev()
            .find(|entry| registry::normalize_path(&entry.project_root) == key)
    }
}
