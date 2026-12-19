//! Generate script layouts without executing managed or native code.
mod builder;
mod dotnet;
mod il2cpp;

use super::{
    JsonTypeTreeRegistry, ResolvedSchema, SchemaCoverage, SchemaKey, SchemaMode, SchemaResolver,
    TypeTree,
};
use crate::{Error, Result};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::Path,
    sync::Arc,
};
use unity_asset_core::ScriptId;

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Name {
    assembly: String,
    full: String,
}
impl Name {
    fn new(assembly: &str, full: &str) -> Self {
        let assembly = super::registry::assembly_name(assembly);
        Self {
            assembly: assembly.into(),
            full: full.replace('/', "+"),
        }
    }
    fn script(assembly: &str, namespace: &str, class: &str) -> Self {
        if namespace.is_empty() {
            Self::new(assembly, class)
        } else {
            Self::new(assembly, &format!("{namespace}.{class}"))
        }
    }
    fn short(&self) -> &str {
        self.full.rsplit(['.', '+']).next().unwrap_or_default()
    }
}

#[derive(Clone, Debug)]
enum Sig {
    Named(Name),
    Generic(Name, Arc<[Sig]>),
    Var(u32),
    Array(Arc<Sig>),
    Skip,
    Unknown,
}
impl Sig {
    fn generic(name: Name, mut args: Vec<Sig>) -> Self {
        if name.full == "System.Collections.Generic.List`1" && args.len() == 1 {
            return Self::Array(Arc::new(args.remove(0)));
        }
        Self::Generic(name, args.into())
    }
    fn substitute(&self, args: &[Sig]) -> Self {
        match self {
            Self::Var(index) => args.get(*index as usize).cloned().unwrap_or(Self::Unknown),
            Self::Array(item) => Self::Array(Arc::new(item.substitute(args))),
            Self::Generic(name, params) => Self::Generic(
                name.clone(),
                params.iter().map(|param| param.substitute(args)).collect(),
            ),
            _ => self.clone(),
        }
    }
    fn primitive(tag: u8) -> Option<Self> {
        let name = [
            "Boolean", "Char", "SByte", "Byte", "Int16", "UInt16", "Int32", "UInt32", "Int64",
            "UInt64", "Single", "Double", "String",
        ]
        .get(usize::from(tag.checked_sub(2)?))?;
        Some(Self::Named(Name::script("", "System", name)))
    }
}

#[derive(Default, Clone, Copy)]
struct Attributes {
    serialize: bool,
    reference: bool,
    skip: bool,
    serializable: bool,
}
impl Attributes {
    fn add(&mut self, name: &str) {
        match name.strip_suffix("Attribute").unwrap_or(name) {
            "UnityEngine.SerializeField" => self.serialize = true,
            "UnityEngine.SerializeReference" => self.reference = true,
            "System.NonSerialized" => self.skip = true,
            "System.Serializable" => self.serializable = true,
            _ => (),
        }
    }
}
struct Field {
    name: String,
    sig: Sig,
    flags: u16,
    attrs: Attributes,
}
impl Field {
    fn serialized(&self) -> bool {
        // Static, InitOnly, Literal and NotSerialized take precedence over visibility.
        self.flags & 0xf0 == 0
            && !self.attrs.skip
            && (self.flags & 7 == 6 || self.attrs.serialize || self.attrs.reference)
    }
}
#[derive(Default)]
struct Definition {
    base: Option<Sig>,
    fields: Vec<Field>,
    serializable: bool,
    arity: usize,
    approximate: bool,
}
type Types = BTreeMap<Name, Definition>;

/// A collection of assembly-qualified type definitions. Loading replaces whole assemblies.
pub struct AssemblyTypeTreeGenerator {
    use_builtin_tpk: bool,
    version: String,
    types: Types,
    bindings: HashMap<ScriptId, Name>,
}
impl AssemblyTypeTreeGenerator {
    pub fn new(unity_version: impl Into<String>) -> Self {
        Self {
            use_builtin_tpk: cfg!(feature = "builtin-tpk"),
            version: unity_version.into(),
            types: Types::new(),
            bindings: HashMap::new(),
        }
    }
    pub fn with_builtin_tpk(mut self, enabled: bool) -> Self {
        self.set_use_builtin_tpk(enabled);
        self
    }
    pub fn set_use_builtin_tpk(&mut self, enabled: bool) {
        self.use_builtin_tpk = enabled;
    }
    fn install(&mut self, types: Types) {
        let names: std::collections::HashSet<_> = types.keys().map(|k| &k.assembly).collect();
        self.types.retain(|k, _| !names.contains(&k.assembly));
        self.types.extend(types);
    }
    pub fn load_dll(&mut self, bytes: &[u8]) -> Result<()> {
        self.install(dotnet::parse(bytes)?);
        Ok(())
    }
    pub fn load_managed_dir(&mut self, dir: impl AsRef<Path>) -> Result<usize> {
        let mut paths = fs::read_dir(dir)?
            .map(|e| e.map(|e| e.path()))
            .collect::<std::io::Result<Vec<_>>>()?;
        paths.retain(|p| {
            p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll"))
        });
        paths.sort();
        let mut types = Types::new();
        let mut count = 0;
        for path in paths {
            let data = fs::read(path)?;
            if let Some(metadata) = dotnet::metadata(&data)? {
                types.extend(dotnet::definitions(metadata)?);
                count += 1;
            }
        }
        self.install(types);
        Ok(count)
    }
    /// Field visibility lives in GameAssembly. Metadata-only layouts assume public
    /// fields and are reported as partial by the resolver.
    pub fn load_il2cpp_metadata(&mut self, metadata_bytes: &[u8]) -> Result<()> {
        self.install(il2cpp::parse(metadata_bytes, None)?);
        Ok(())
    }
    pub fn load_il2cpp(&mut self, binary_bytes: &[u8], metadata_bytes: &[u8]) -> Result<()> {
        self.install(il2cpp::parse(metadata_bytes, Some(binary_bytes))?);
        Ok(())
    }
    pub fn load_game_dir(&mut self, game_root: impl AsRef<Path>) -> Result<()> {
        let root = game_root.as_ref();
        let mut dirs = vec![
            root.to_owned(),
            root.join("Data"),
            root.join("Contents/Resources/Data"),
            root.join("assets/bin/Data"),
        ];
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().ends_with("_Data") {
                dirs.push(entry.path());
            }
        }
        dirs.sort();
        for dir in &dirs {
            for sub in ["il2cpp_data/Metadata", "Managed/Metadata", "Metadata", ""] {
                let path = dir.join(sub).join("global-metadata.dat");
                if !path.is_file() {
                    continue;
                }
                let metadata = fs::read(path)?;
                for base in [Some(root), dir.parent(), Some(dir)].into_iter().flatten() {
                    for name in [
                        "GameAssembly.dll",
                        "GameAssembly.so",
                        "libil2cpp.so",
                        "GameAssembly.dylib",
                        "Contents/Frameworks/GameAssembly.dylib",
                        "lib/arm64-v8a/libil2cpp.so",
                    ] {
                        let binary = base.join(name);
                        if binary.is_file() {
                            return self.load_il2cpp(&fs::read(binary)?, &metadata);
                        }
                    }
                }
                return self.load_il2cpp_metadata(&metadata);
            }
        }
        for dir in dirs {
            let managed = dir.join("Managed");
            if managed.is_dir() && self.load_managed_dir(managed)? > 0 {
                return Ok(());
            }
        }
        Err(Error::not_found(
            "Unity Managed directory or global-metadata.dat",
        ))
    }
    /// Bind an opaque serialized script ID, e.g. when the MonoScript is external.
    pub fn bind_script(&mut self, id: ScriptId, assembly: &str, namespace: &str, class_name: &str) {
        self.bindings
            .insert(id, Name::script(assembly, namespace, class_name));
    }
    pub fn generate(&self, assembly: &str, full_name: &str) -> Result<TypeTree> {
        self.build(
            &Name::new(assembly, full_name),
            &self.version,
            SchemaMode::Release,
            true,
        )?
        .map(|(tree, _)| tree)
        .ok_or_else(|| Error::not_found(format!("concrete script {full_name} in {assembly}")))
    }
    pub fn generate_all(&self) -> Vec<(String, String, TypeTree)> {
        self.types
            .keys()
            .filter_map(|name| {
                let (tree, _) = self
                    .build(name, &self.version, SchemaMode::Release, true)
                    .ok()??;
                Some((name.assembly.clone(), name.full.clone(), tree))
            })
            .collect()
    }
    pub fn to_json_registry(&self) -> JsonTypeTreeRegistry {
        let mut registry = JsonTypeTreeRegistry::default();
        let mut bindings = BTreeMap::<_, Vec<_>>::new();
        for (id, name) in &self.bindings {
            bindings.entry(name).or_default().push(*id);
        }
        for name in self.types.keys() {
            let Ok(Some((tree, coverage))) =
                self.build(name, &self.version, SchemaMode::Release, true)
            else {
                continue;
            };
            let schema = ResolvedSchema {
                tree: Arc::new(tree),
                coverage,
            };
            if let Some(ids) = bindings.get_mut(name) {
                ids.sort_unstable();
                for &id in ids.iter() {
                    registry.insert_script(
                        &self.version,
                        &name.assembly,
                        &name.full,
                        Some(id),
                        schema.clone(),
                    );
                }
            } else {
                registry.insert_script(&self.version, &name.assembly, &name.full, None, schema);
            }
        }
        registry
    }
}
impl SchemaResolver for AssemblyTypeTreeGenerator {
    fn resolve(&self, key: &SchemaKey) -> Result<Option<ResolvedSchema>> {
        self.resolve_with_options(key, None, true)
    }
    fn resolve_script(
        &self,
        key: &SchemaKey,
        assembly: &str,
        namespace: &str,
        class_name: &str,
    ) -> Result<Option<ResolvedSchema>> {
        self.resolve_with_options(key, Some((assembly, namespace, class_name)), true)
    }
    fn resolve_with_options(
        &self,
        key: &SchemaKey,
        script: Option<(&str, &str, &str)>,
        use_builtin_tpk: bool,
    ) -> Result<Option<ResolvedSchema>> {
        if key.class_id.0 != 114 {
            return Ok(None);
        }
        let identity =
            script.map(|(assembly, namespace, class)| Name::script(assembly, namespace, class));
        let Some(name) = identity
            .as_ref()
            .or_else(|| key.script_id.and_then(|id| self.bindings.get(&id)))
        else {
            return Ok(None);
        };
        let version = if key.unity_version.is_empty() {
            &self.version
        } else {
            &key.unity_version
        };
        Ok(self
            .build(name, version, key.mode, use_builtin_tpk)?
            .map(|(tree, coverage)| ResolvedSchema {
                tree: Arc::new(tree),
                coverage,
            }))
    }
}
