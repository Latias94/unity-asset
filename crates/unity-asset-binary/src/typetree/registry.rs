use super::{TypeNode, TypeTree};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io::Read,
    path::Path,
    sync::{Arc, Mutex},
};
use unity_asset_core::{ClassId, ScriptId};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, Deserialize, Serialize)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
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
    fn resolve_with_options(
        &self,
        key: &SchemaKey,
        script: Option<(&str, &str, &str)>,
        _use_builtin_tpk: bool,
    ) -> Result<Option<ResolvedSchema>> {
        match script {
            Some((assembly, namespace, class)) => {
                self.resolve_script(key, assembly, namespace, class)
            }
            None => self.resolve(key),
        }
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
        self.resolve_with_options(key, Some((assembly, namespace, class_name)), true)
    }
    fn resolve(&self, key: &SchemaKey) -> Result<Option<ResolvedSchema>> {
        self.resolve_with_options(key, None, true)
    }
    fn resolve_with_options(
        &self,
        key: &SchemaKey,
        script: Option<(&str, &str, &str)>,
        use_builtin_tpk: bool,
    ) -> Result<Option<ResolvedSchema>> {
        let mut partial = None;
        for resolver in &self.0 {
            if let Some(schema) = resolver.resolve_with_options(key, script, use_builtin_tpk)? {
                match schema.coverage {
                    SchemaCoverage::Complete => return Ok(Some(schema)),
                    SchemaCoverage::Partial if partial.is_none() => partial = Some(schema),
                    _ => {}
                }
            }
        }
        Ok(partial)
    }
}

pub(super) fn assembly_name(assembly: &str) -> &str {
    let assembly = assembly.split(',').next().unwrap_or_default().trim();
    assembly
        .rsplit_once('.')
        .filter(|(_, ext)| ext.eq_ignore_ascii_case("dll"))
        .map_or(assembly, |(stem, _)| stem)
}
#[derive(Deserialize, Serialize)]
struct JsonFile<T> {
    schema: u32,
    entries: Vec<Entry<T>>,
}
#[derive(Deserialize, Serialize)]
struct Entry<T> {
    unity_version: Option<String>,
    class_id: i32,
    script_id: Option<String>,
    assembly: Option<String>,
    full_name: Option<String>,
    coverage: Option<SchemaCoverage>,
    mode: Option<SchemaMode>,
    type_tree: T,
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
    identity: Option<(String, String)>,
    coverage: Option<SchemaCoverage>,
    mode: Option<SchemaMode>,
}
#[derive(Default)]
pub struct JsonTypeTreeRegistry {
    entries: Vec<(JsonKey, Arc<TypeTree>)>,
}
impl JsonTypeTreeRegistry {
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self> {
        Self::from_reader(std::fs::File::open(path)?)
    }
    pub fn from_reader(reader: impl Read) -> Result<Self> {
        let file: JsonFile<Nodes> =
            serde_json::from_reader(reader).map_err(|err| Error::format(err.to_string()))?;
        if !matches!(file.schema, 1 | 2) {
            return Err(Error::unsupported("JSON schema"));
        }
        let mut entries = vec![];
        for entry in file.entries {
            let identity = match (entry.assembly, entry.full_name) {
                (Some(assembly), Some(name))
                    if !assembly_name(&assembly).is_empty() && !name.is_empty() =>
                {
                    Some((assembly_name(&assembly).into(), name.replace('/', "+")))
                }
                (None, None) => None,
                _ => return Err(Error::format("incomplete script identity")),
            };
            let key = JsonKey {
                unity_version: entry
                    .unity_version
                    .filter(|version| !version.is_empty())
                    .unwrap_or_else(|| "*".into()),
                class_id: ClassId(entry.class_id),
                script_id: entry
                    .script_id
                    .as_deref()
                    .map(ScriptId::from_hex)
                    .transpose()?,
                identity,
                coverage: entry.coverage,
                mode: entry.mode,
            };
            entries.push((key, Arc::new(entry.type_tree.compile()?)))
        }
        Ok(Self { entries })
    }
    pub fn to_writer(&self, writer: impl std::io::Write) -> Result<()> {
        #[derive(Serialize)]
        struct Tree<'a> {
            nodes: &'a [TypeNode],
        }
        let entries = self
            .entries
            .iter()
            .map(|(key, tree)| {
                let (assembly, full_name) = key.identity.clone().unzip();
                Entry {
                    unity_version: Some(key.unity_version.clone()),
                    class_id: key.class_id.0,
                    script_id: key.script_id.map(ScriptId::to_hex),
                    assembly,
                    full_name,
                    coverage: key.coverage,
                    mode: key.mode,
                    type_tree: Tree {
                        nodes: tree.nodes(),
                    },
                }
            })
            .collect();
        serde_json::to_writer(writer, &JsonFile { schema: 2, entries })
            .map_err(|err| Error::format(err.to_string()))
    }
    #[cfg(feature = "typetree-gen")]
    pub(super) fn insert_script(
        &mut self,
        version: &str,
        assembly: &str,
        full_name: &str,
        script_id: Option<ScriptId>,
        schema: ResolvedSchema,
    ) {
        self.entries.push((
            JsonKey {
                unity_version: version.into(),
                class_id: 114.into(),
                script_id,
                identity: Some((assembly.into(), full_name.into())),
                coverage: Some(schema.coverage),
                mode: Some(SchemaMode::Release),
            },
            schema.tree,
        ));
    }
    fn lookup(&self, key: &SchemaKey, identity: Option<(&str, &str)>) -> Option<ResolvedSchema> {
        let mut best = None;
        let mut ambiguous = false;
        for (entry, tree) in &self.entries {
            let exact = entry.unity_version == key.unity_version;
            if entry.class_id != key.class_id
                || entry.mode.is_some_and(|mode| mode != key.mode)
                || !(exact
                    || entry
                        .unity_version
                        .strip_suffix('*')
                        .is_some_and(|prefix| key.unity_version.starts_with(prefix)))
            {
                continue;
            }
            let priority = if entry.script_id.is_some() && entry.script_id == key.script_id {
                2
            } else if let Some((assembly, name)) = &entry.identity {
                if identity != Some((assembly, name)) {
                    continue;
                }
                1
            } else if entry.script_id.is_none() {
                0
            } else {
                continue;
            };
            let rank = (
                priority,
                exact,
                entry.unity_version.len(),
                entry.mode.is_some(),
            );
            match best {
                Some((previous, _, _)) if previous > rank => continue,
                Some((previous, _, _))
                    if previous == rank && key.class_id.0 == 114 && priority == 0 =>
                {
                    ambiguous = true
                }
                _ => {
                    best = Some((rank, entry, tree));
                    ambiguous = false;
                }
            }
        }
        if ambiguous {
            return None;
        }
        let (_, entry, tree) = best?;
        let mut schema = ResolvedSchema::class(tree.clone(), key);
        if let Some(coverage) = entry.coverage {
            schema.coverage = coverage;
        } else if entry.script_id.is_some() || entry.identity.is_some() {
            schema.coverage = SchemaCoverage::Complete;
        }
        Some(schema)
    }
}
impl SchemaResolver for JsonTypeTreeRegistry {
    fn resolve_script(
        &self,
        key: &SchemaKey,
        assembly: &str,
        namespace: &str,
        class_name: &str,
    ) -> Result<Option<ResolvedSchema>> {
        if key.class_id.0 != 114 {
            return Ok(None);
        }
        let full = if namespace.is_empty() {
            class_name.to_owned()
        } else {
            format!("{namespace}.{class_name}")
        };
        Ok(self.lookup(
            key,
            Some((assembly_name(assembly), &full.replace('/', "+"))),
        ))
    }
    fn resolve(&self, key: &SchemaKey) -> Result<Option<ResolvedSchema>> {
        Ok(self.lookup(key, None))
    }
}
