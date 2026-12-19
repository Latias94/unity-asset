mod binary;
pub(crate) mod csharp;
pub(crate) mod yaml;
use crate::{ExtractionLimits, ReferenceContext, SearchIndexOptions, scan::ScannedFile};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    io::Read,
};
use unity_asset_core::{ClassId, PathId};

#[derive(Serialize, Deserialize)]
pub(crate) struct Occurrence {
    pub guid: String,
    pub id: i64,
    pub context: ReferenceContext,
}
#[derive(Default)]
pub(crate) struct Extracted {
    pub primary_name: Option<String>,
    pub content: Vec<String>,
    pub hierarchy: BTreeSet<String>,
    pub symbols: BTreeSet<String>,
    pub scripts: BTreeSet<String>,
    pub refs: Vec<Occurrence>,
    pub source_kind: Option<&'static str>,
    pub containers: BTreeSet<String>,
}

const MAX_YAML_FILE_BYTES: u64 = 64 * 1024 * 1024;

pub(crate) fn extract(
    file: &ScannedFile,
    guid: Option<&str>,
    options: SearchIndexOptions,
) -> Result<Extracted> {
    let path = &file.abs_path;
    let mut prefix = [0; 256];
    let n = fs::File::open(path)?.read(&mut prefix)?;
    let prefix = &prefix[..n];
    let start = String::from_utf8_lossy(prefix);
    let start = start.trim_start_matches('\u{feff}').trim_start();
    if start.starts_with("%YAML") || start.starts_with("--- !u!") || start.starts_with("%TAG !u!") {
        if file.fingerprint.size > MAX_YAML_FILE_BYTES {
            return Ok(Extracted::default());
        }
        let source = String::from_utf8_lossy(&fs::read(path)?).into_owned();
        return yaml::scan(&source, guid, options.extraction_limits);
    }
    let mut data = Extracted::default();
    if matches!(
        path.extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase()
            .as_str(),
        "cs" | "shader"
            | "cginc"
            | "hlsl"
            | "compute"
            | "json"
            | "asmdef"
            | "asmref"
            | "uxml"
            | "uss"
            | "txt"
            | "md"
            | "yaml"
            | "yml"
    ) {
        let source = String::from_utf8_lossy(&read_bounded(
            path,
            options.extraction_limits.max_field_bytes,
        )?)
        .into_owned();
        data.content.push(bounded_string(
            &source,
            options.extraction_limits.max_field_bytes,
        ));
        if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("cs"))
        {
            data.symbols.extend(csharp::symbols(
                &source,
                options.extraction_limits.max_symbols,
                options.extraction_limits.max_field_bytes,
            ));
        }
    } else {
        use unity_asset_binary::{UnityFileKind, sniff_unity_file_kind_prefix};
        // The SDK's fast prefix sniff checks only the version word for a
        // SerializedFile. Unrelated binary resources can carry the same word.
        let is_binary = match sniff_unity_file_kind_prefix(prefix) {
            Some(UnityFileKind::AssetBundle) => true,
            Some(UnityFileKind::SerializedFile) => {
                let version = u32::from_be_bytes(prefix[8..12].try_into()?);
                let size = if version >= 22 {
                    prefix
                        .get(24..32)
                        .map(|bytes| u64::from_be_bytes(bytes.try_into().unwrap()))
                } else {
                    Some(u32::from_be_bytes(prefix[4..8].try_into()?) as u64)
                };
                size == Some(file.fingerprint.size)
            }
            _ => false,
        };
        if is_binary {
            binary::extract(path, guid, options, options.extraction_limits, &mut data)?;
        }
    }
    Ok(data)
}

pub(crate) fn read_bounded(path: &std::path::Path, max_bytes: usize) -> Result<Vec<u8>> {
    let mut reader = fs::File::open(path)?.take(max_bytes as u64);
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub(crate) fn bounded_string(value: impl AsRef<str>, max_bytes: usize) -> String {
    let value = value.as_ref();
    value[..value.floor_char_boundary(max_bytes)].to_owned()
}

#[derive(Default)]
struct Hierarchy {
    names: HashMap<PathId, String>,
    owners: HashMap<PathId, PathId>,
    transforms: HashMap<PathId, PathId>,
    parents: HashMap<PathId, PathId>,
}
impl Hierarchy {
    fn path(&self, go: PathId, max_depth: usize) -> Option<String> {
        let mut names = vec![self.names.get(&go)?.as_str()];
        let mut seen = HashSet::new();
        let mut current = self.transforms.get(&go);
        for _ in 0..max_depth {
            let Some(id) = current else { break };
            if !seen.insert(id) {
                break;
            }
            let Some(parent) = self.parents.get(id).filter(|p| !p.is_null()) else {
                break;
            };
            if seen.contains(parent) {
                break;
            }
            let owner = self.owners.get(parent);
            if let Some(name) = owner.and_then(|g| self.names.get(g)) {
                names.push(name);
            }
            current = Some(parent);
        }
        names.reverse();
        Some(names.join("/"))
    }
    fn context(
        &self,
        id: PathId,
        class: ClassId,
        name: Option<&str>,
        limits: ExtractionLimits,
    ) -> ReferenceContext {
        let go = self.owners.get(&id).copied().unwrap_or(id);
        ReferenceContext {
            bundle_file_index: None,
            doc_file_id: (!id.is_null()).then_some(id.0),
            doc_class_id: class.0.try_into().ok(),
            object_name: self
                .names
                .get(&go)
                .map(|value| bounded_string(value, limits.max_field_bytes))
                .or_else(|| {
                    name.filter(|s| !s.is_empty())
                        .map(|value| bounded_string(value, limits.max_field_bytes))
                }),
            hierarchy_path: self
                .path(go, limits.max_depth)
                .map(|value| bounded_string(value, limits.max_field_bytes)),
            field_hint: None,
            source_line: None,
            source_column: None,
        }
    }
}
