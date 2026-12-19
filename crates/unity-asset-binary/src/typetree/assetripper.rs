use super::*;
use crate::{Error, Result};
use serde::Deserialize;
use std::{
    collections::HashMap,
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
fn parse(reader: impl Read) -> Result<(String, Classes)> {
    let dump: Dump = serde_json::from_reader(reader).map_err(|e| Error::format(e.to_string()))?;
    if dump.version.is_empty() || dump.version.contains('*') {
        return Err(Error::format("expected exact version"));
    }
    let mut classes = Classes::new();
    for c in dump.classes {
        for (mode, root) in [
            (SchemaMode::Editor, c.editor_root_node),
            (SchemaMode::Release, c.release_root_node),
        ] {
            let Some(root) = root else { continue };
            let mut stack = vec![root];
            let mut nodes = vec![];
            while let Some(n) = stack.pop() {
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
                stack.extend(n.sub_nodes.into_iter().rev());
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
}
impl AssetRipperTypeTreeGeneratorRegistry {
    pub fn new_from_path(path: impl AsRef<Path>) -> Result<Self> {
        let mut this = Self::default();
        this.add_via_path(path)?;
        Ok(this)
    }
    pub fn new_from_reader(reader: impl Read) -> Result<Self> {
        let mut this = Self::default();
        this.add_via_reader(reader)?;
        Ok(this)
    }
    pub fn add_via_reader(&mut self, reader: impl Read) -> Result<()> {
        let (v, classes) = parse(reader)?;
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
        for e in std::fs::read_dir(if sub.is_dir() { &sub } else { p })? {
            let path = e?.path();
            if path.is_file()
                && path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("json"))
            {
                self.files.insert(
                    path.file_stem().unwrap().to_string_lossy().into_owned(),
                    path,
                );
                found = true;
            }
        }
        if !found {
            return Err(Error::not_found("no InfoJson dumps"));
        }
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
            let (v, classes) = parse(std::io::BufReader::new(std::fs::File::open(path)?))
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
