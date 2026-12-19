use super::*;
use crate::{Error, Result};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Dump {
    version: String,
    classes: Vec<Class>,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Class {
    #[serde(rename = "TypeID")]
    type_id: i32,
    #[serde(deserialize_with = "required")]
    editor_root_node: Option<Node>,
    #[serde(deserialize_with = "required")]
    release_root_node: Option<Node>,
}
fn required<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<Node>, D::Error> {
    Option::deserialize(d)
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Node {
    type_name: String,
    name: String,
    level: u8,
    byte_size: i32,
    index: i32,
    version: u16,
    type_flags: u8,
    meta_flag: u32,
    sub_nodes: Vec<Node>,
}
type Classes = HashMap<(i32, SchemaMode), Arc<TypeTree>>;

#[derive(Debug, Clone, Copy)]
pub struct AssetRipperLimits {
    pub max_input_bytes: usize,
    pub max_nodes: usize,
    pub max_string_bytes: usize,
}

impl Default for AssetRipperLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: 128 << 20,
            max_nodes: 2_000_000,
            max_string_bytes: 64 << 20,
        }
    }
}

fn parse(mut reader: impl Read, limits: AssetRipperLimits) -> Result<(String, Classes)> {
    let mut input = Vec::new();
    reader
        .by_ref()
        .take(limits.max_input_bytes.saturating_add(1) as u64)
        .read_to_end(&mut input)?;
    if input.len() > limits.max_input_bytes {
        return Err(Error::limit_exceeded(
            "AssetRipper JSON input",
            input.len() as u64,
            limits.max_input_bytes as u64,
        ));
    }
    let dump: Dump = serde_json::from_slice(&input).map_err(|e| Error::format(e.to_string()))?;
    if dump.version.is_empty() || dump.version.contains('*') {
        return Err(Error::format("expected exact version"));
    }
    let mut string_bytes = dump.version.len();
    let mut node_count = 0usize;
    let mut type_ids = HashSet::new();
    let mut classes = Classes::new();
    for c in dump.classes {
        if !type_ids.insert(c.type_id) {
            return Err(Error::invalid_data(format!(
                "duplicate AssetRipper class ID {}",
                c.type_id
            )));
        }
        for (mode, root) in [
            (SchemaMode::Editor, c.editor_root_node),
            (SchemaMode::Release, c.release_root_node),
        ] {
            let Some(root) = root else { continue };
            let mut stack = vec![(root, 0usize)];
            let mut nodes = vec![];
            while let Some((n, expected_level)) = stack.pop() {
                if usize::from(n.level) != expected_level {
                    return Err(Error::invalid_data(format!(
                        "invalid node nesting in {} class {}: expected level {}, found {}",
                        dump.version, c.type_id, expected_level, n.level
                    )));
                }
                node_count = node_count
                    .checked_add(1)
                    .ok_or_else(|| Error::invalid_data("AssetRipper node count overflow"))?;
                if node_count > limits.max_nodes {
                    return Err(Error::limit_exceeded(
                        "AssetRipper nodes",
                        node_count as u64,
                        limits.max_nodes as u64,
                    ));
                }
                string_bytes = string_bytes
                    .checked_add(n.type_name.len())
                    .and_then(|size| size.checked_add(n.name.len()))
                    .ok_or_else(|| Error::invalid_data("AssetRipper string byte count overflow"))?;
                if string_bytes > limits.max_string_bytes {
                    return Err(Error::limit_exceeded(
                        "AssetRipper string bytes",
                        string_bytes as u64,
                        limits.max_string_bytes as u64,
                    ));
                }
                if n.byte_size < -1 || n.name.is_empty() || n.type_name.is_empty() {
                    return Err(Error::format(format!(
                        "invalid node in {} class {} {mode:?} index {}",
                        dump.version, c.type_id, n.index
                    )));
                }
                nodes.push(TypeNode {
                    level: n.level,
                    type_name: n.type_name,
                    name: n.name,
                    index: n.index,
                    byte_size: n.byte_size,
                    version: n.version.into(),
                    type_flags: n.type_flags.into(),
                    meta_flags: n.meta_flag,
                    ..Default::default()
                });
                let next_level = expected_level
                    .checked_add(1)
                    .ok_or_else(|| Error::invalid_data("AssetRipper nesting overflow"))?;
                stack.extend(
                    n.sub_nodes
                        .into_iter()
                        .rev()
                        .map(|child| (child, next_level)),
                );
            }
            classes.insert((c.type_id, mode), Arc::new(TypeTree::new(nodes)?));
        }
    }
    Ok((dump.version, classes))
}
#[derive(Default)]
pub struct AssetRipperTypeTreeGeneratorRegistry {
    files: HashMap<String, PathBuf>,
    loaded: RwLock<HashMap<String, Classes>>,
    limits: AssetRipperLimits,
}

impl AssetRipperTypeTreeGeneratorRegistry {
    pub fn new_from_path(path: impl AsRef<Path>) -> Result<Self> {
        Self::new_from_path_with_limits(path, AssetRipperLimits::default())
    }
    pub fn new_from_path_with_limits(
        path: impl AsRef<Path>,
        limits: AssetRipperLimits,
    ) -> Result<Self> {
        let mut this = Self {
            limits,
            ..Self::default()
        };
        this.add_via_path(path)?;
        Ok(this)
    }
    pub fn new_from_reader(reader: impl Read) -> Result<Self> {
        Self::new_from_reader_with_limits(reader, AssetRipperLimits::default())
    }
    pub fn new_from_reader_with_limits(
        reader: impl Read,
        limits: AssetRipperLimits,
    ) -> Result<Self> {
        let mut this = Self {
            limits,
            ..Self::default()
        };
        this.add_via_reader(reader)?;
        Ok(this)
    }
    pub fn add_via_reader(&mut self, reader: impl Read) -> Result<()> {
        let (v, classes) = parse(reader, self.limits)?;
        self.loaded
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .entry(v)
            .or_default()
            .extend(classes);
        Ok(())
    }
    pub fn add_via_path(&mut self, path: impl AsRef<Path>) -> Result<()> {
        let p = path.as_ref();
        if !p.is_dir() {
            return self.add_via_reader(std::io::BufReader::new(std::fs::File::open(p)?));
        }
        let sub = p.join("InfoJson");
        let mut found = false;
        let mut found_files = HashMap::new();
        for e in std::fs::read_dir(if sub.is_dir() { &sub } else { p })? {
            let path = e?.path();
            if path.is_file()
                && path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("json"))
            {
                let version = path
                    .file_stem()
                    .ok_or_else(|| Error::format("JSON dump has no version name"))?
                    .to_string_lossy()
                    .into_owned();
                if self.files.contains_key(&version) || found_files.contains_key(&version) {
                    return Err(Error::conflict(format!(
                        "duplicate AssetRipper version file {version}"
                    )));
                }
                found_files.insert(version, path);
                found = true;
            }
        }
        if !found {
            return Err(Error::not_found("no InfoJson dumps"));
        }
        self.files.extend(found_files);
        Ok(())
    }
    pub fn load_version(&self, version: &str) -> Result<bool> {
        if self
            .loaded
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(version)
        {
            return Ok(true);
        }
        let Some(path) = self.files.get(version) else {
            return Ok(false);
        };
        let mut state = self.loaded.write().unwrap_or_else(|e| e.into_inner());
        if !state.contains_key(version) {
            let (v, classes) = parse(
                std::io::BufReader::new(std::fs::File::open(path)?),
                self.limits,
            )
            .map_err(|e| Error::with_source(path.display().to_string(), e))?;
            if v != version {
                return Err(Error::format(format!("expected {version}, found {v}")));
            }
            state.insert(v, classes);
        }
        Ok(true)
    }
}
impl SchemaResolver for AssetRipperTypeTreeGeneratorRegistry {
    fn resolve(&self, k: &SchemaKey) -> Result<Option<ResolvedSchema>> {
        self.load_version(&k.unity_version)?;
        Ok(self
            .loaded
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&k.unity_version)
            .and_then(|c| c.get(&(k.class_id.0, k.mode)))
            .map(|t| ResolvedSchema::class(t.clone(), k)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(
        level: u8,
        ty: &str,
        name: &str,
        sub_nodes: Vec<serde_json::Value>,
    ) -> serde_json::Value {
        json!({
            "TypeName": ty,
            "Name": name,
            "Level": level,
            "ByteSize": 4,
            "Index": 0,
            "Version": 1,
            "TypeFlags": 0,
            "MetaFlag": 0,
            "SubNodes": sub_nodes,
        })
    }

    fn dump(classes: serde_json::Value) -> Vec<u8> {
        json!({
            "Version": "2022.3.1f1",
            "Classes": classes,
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn rejects_duplicate_class_ids_and_bad_nesting() {
        let root = node(0, "Root", "Base", vec![]);
        let duplicate = dump(json!([
            {"TypeID": 1, "EditorRootNode": root, "ReleaseRootNode": null},
            {"TypeID": 1, "EditorRootNode": null, "ReleaseRootNode": null}
        ]));
        assert!(
            AssetRipperTypeTreeGeneratorRegistry::new_from_reader(duplicate.as_slice()).is_err()
        );

        let bad = dump(json!([{
            "TypeID": 1,
            "EditorRootNode": node(1, "Root", "Base", vec![]),
            "ReleaseRootNode": null
        }]));
        assert!(AssetRipperTypeTreeGeneratorRegistry::new_from_reader(bad.as_slice()).is_err());
    }

    #[test]
    fn enforces_input_node_and_string_limits() {
        let root = node(0, "Root", "Base", vec![]);
        let bytes = dump(json!([{
            "TypeID": 1,
            "EditorRootNode": root,
            "ReleaseRootNode": null
        }]));
        let limits = AssetRipperLimits {
            max_input_bytes: bytes.len() - 1,
            ..Default::default()
        };
        assert!(
            AssetRipperTypeTreeGeneratorRegistry::new_from_reader_with_limits(
                bytes.as_slice(),
                limits
            )
            .is_err()
        );

        let limits = AssetRipperLimits {
            max_nodes: 0,
            ..Default::default()
        };
        assert!(
            AssetRipperTypeTreeGeneratorRegistry::new_from_reader_with_limits(
                bytes.as_slice(),
                limits
            )
            .is_err()
        );

        let limits = AssetRipperLimits {
            max_string_bytes: 4,
            ..Default::default()
        };
        assert!(
            AssetRipperTypeTreeGeneratorRegistry::new_from_reader_with_limits(
                bytes.as_slice(),
                limits
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_duplicate_version_files() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("2022.3.1f1.json"), b"{}").unwrap();
        let mut registry =
            AssetRipperTypeTreeGeneratorRegistry::new_from_path(directory.path()).unwrap();
        assert!(registry.add_via_path(directory.path()).is_err());
    }
}
