use super::{TypeNode, TypeTree};
use crate::{Error, Result};
use serde::Deserialize;
use std::{
    collections::HashMap,
    io::Read,
    path::Path,
    sync::{Arc, Mutex},
};
use unity_asset_core::{ClassId, ScriptId};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, Deserialize)]
pub enum SchemaMode {
    Editor,
    #[default]
    Release,
}
pub type TypeTreeSerializationMode = SchemaMode;
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SchemaKey {
    pub unity_version: String,
    pub class_id: ClassId,
    pub script_id: Option<ScriptId>,
    pub mode: SchemaMode,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaCoverage {
    Complete,
    Partial,
    Opaque,
}
#[derive(Debug, Clone)]
pub struct ResolvedSchema {
    pub tree: Arc<TypeTree>,
    pub coverage: SchemaCoverage,
}
impl ResolvedSchema {
    pub(super) fn class(tree: Arc<TypeTree>, key: &SchemaKey) -> Self {
        Self {
            tree,
            coverage: if key.class_id.0 == 114 || key.script_id.is_some() {
                SchemaCoverage::Partial
            } else {
                SchemaCoverage::Complete
            },
        }
    }
}
pub trait SchemaResolver: Send + Sync {
    fn resolve(&self, key: &SchemaKey) -> Result<Option<ResolvedSchema>>;

    /// Resolve the identity stored in a MonoScript when it is available.
    fn resolve_script(
        &self,
        _key: &SchemaKey,
        _assembly: &str,
        _namespace: &str,
        _class_name: &str,
    ) -> Result<Option<ResolvedSchema>> {
        Ok(None)
    }
}
pub trait ScriptTypeTreeGenerator: Send + Sync {
    fn generate(&self, key: &SchemaKey) -> Result<Option<TypeTree>>;
}
pub struct ScriptTypeTreeGeneratorRegistry {
    generator: Arc<dyn ScriptTypeTreeGenerator>,
    cache: Mutex<HashMap<SchemaKey, Arc<TypeTree>>>,
}
impl ScriptTypeTreeGeneratorRegistry {
    pub fn new(generator: Arc<dyn ScriptTypeTreeGenerator>) -> Self {
        Self {
            generator,
            cache: Mutex::default(),
        }
    }
}
impl SchemaResolver for ScriptTypeTreeGeneratorRegistry {
    fn resolve(&self, key: &SchemaKey) -> Result<Option<ResolvedSchema>> {
        if key.script_id.is_none() {
            return Ok(None);
        }
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if !cache.contains_key(key)
            && let Some(t) = self.generator.generate(key)?
        {
            cache.insert(key.clone(), Arc::new(t));
        }
        Ok(cache.get(key).map(|t| ResolvedSchema {
            tree: t.clone(),
            coverage: SchemaCoverage::Complete,
        }))
    }
}
#[derive(Default)]
pub struct CompositeTypeTreeRegistry(pub Vec<Arc<dyn SchemaResolver>>);
impl SchemaResolver for CompositeTypeTreeRegistry {
    fn resolve_script(
        &self,
        key: &SchemaKey,
        assembly: &str,
        namespace: &str,
        class_name: &str,
    ) -> Result<Option<ResolvedSchema>> {
        for resolver in &self.0 {
            if let Some(schema) = resolver.resolve_script(key, assembly, namespace, class_name)? {
                return Ok(Some(schema));
            }
        }
        Ok(None)
    }
    fn resolve(&self, key: &SchemaKey) -> Result<Option<ResolvedSchema>> {
        let mut partial = None;
        for r in &self.0 {
            if let Some(s) = r.resolve(key)? {
                if s.coverage == SchemaCoverage::Complete {
                    return Ok(Some(s));
                }
                if s.coverage == SchemaCoverage::Partial {
                    partial = Some(s)
                }
            }
        }
        Ok(partial)
    }
}
#[derive(Deserialize)]
struct JsonFile {
    schema: u32,
    entries: Vec<Entry>,
}
#[derive(Deserialize)]
struct Entry {
    unity_version: Option<String>,
    class_id: i32,
    script_id: Option<String>,
    mode: Option<SchemaMode>,
    type_tree: Nodes,
}
#[derive(Deserialize)]
struct Nodes {
    nodes: Vec<JsonNode>,
}
// Accept both the flat arena and the nested schema 1/2 registry format.
#[derive(Deserialize)]
struct JsonNode {
    #[serde(flatten)]
    node: TypeNode,
    #[serde(default)]
    children: Vec<JsonNode>,
}
impl Nodes {
    fn compile(self) -> Result<TypeTree> {
        let nested = self.nodes.iter().any(|n| !n.children.is_empty());
        let mut stack: Vec<_> = self.nodes.into_iter().rev().map(|n| (0u8, n)).collect();
        let mut nodes = Vec::new();
        while let Some((level, mut n)) = stack.pop() {
            if nested {
                n.node.level = level;
            }
            nodes.push(n.node);
            stack.extend(n.children.into_iter().rev().map(|child| (level + 1, child)));
        }
        TypeTree::new(nodes)
    }
}
struct JsonKey {
    unity_version: String,
    class_id: ClassId,
    script_id: Option<ScriptId>,
    mode: Option<SchemaMode>,
}
#[derive(Default)]
pub struct JsonTypeTreeRegistry {
    entries: Vec<(JsonKey, Arc<TypeTree>)>,
    #[cfg(feature = "typetree-gen")]
    pub(super) scripts: super::generator::ScriptTrees,
}
impl JsonTypeTreeRegistry {
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self> {
        Self::from_reader(std::fs::File::open(path)?)
    }
    pub fn from_reader(reader: impl Read) -> Result<Self> {
        let file: JsonFile =
            serde_json::from_reader(reader).map_err(|e| Error::format(e.to_string()))?;
        if !matches!(file.schema, 1 | 2) {
            return Err(Error::unsupported("JSON schema"));
        }
        let mut entries = vec![];
        for e in file.entries {
            let key = JsonKey {
                unity_version: e
                    .unity_version
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| "*".into()),
                class_id: ClassId(e.class_id),
                script_id: e.script_id.as_deref().map(ScriptId::from_hex).transpose()?,
                mode: e.mode,
            };
            entries.push((key, Arc::new(e.type_tree.compile()?)))
        }
        Ok(Self {
            entries,
            #[cfg(feature = "typetree-gen")]
            scripts: Default::default(),
        })
    }
}
impl SchemaResolver for JsonTypeTreeRegistry {
    #[cfg(feature = "typetree-gen")]
    fn resolve_script(
        &self,
        key: &SchemaKey,
        assembly: &str,
        namespace: &str,
        class_name: &str,
    ) -> Result<Option<ResolvedSchema>> {
        self.scripts
            .resolve_script(key, assembly, namespace, class_name)
    }
    fn resolve(&self, k: &SchemaKey) -> Result<Option<ResolvedSchema>> {
        #[cfg(feature = "typetree-gen")]
        if let Some(s) = self.scripts.resolve(k)? {
            return Ok(Some(s));
        }
        Ok(self
            .entries
            .iter()
            .filter(|(e, _)| {
                e.class_id == k.class_id
                    && e.mode.is_none_or(|mode| mode == k.mode)
                    && (e.script_id.is_none() || e.script_id == k.script_id)
                    && (e.unity_version == k.unity_version
                        || e.unity_version
                            .strip_suffix('*')
                            .is_some_and(|p| k.unity_version.starts_with(p)))
            })
            .max_by_key(|(e, _)| {
                (
                    e.script_id.is_some(),
                    e.unity_version == k.unity_version,
                    e.unity_version.len(),
                    e.mode.is_some(),
                )
            })
            .map(|(e, t)| {
                if e.script_id.is_some() {
                    ResolvedSchema {
                        tree: t.clone(),
                        coverage: SchemaCoverage::Complete,
                    }
                } else {
                    ResolvedSchema::class(t.clone(), k)
                }
            }))
    }
}
