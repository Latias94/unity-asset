use super::{
    AssemblyTypeTreeGenerator, Definition, Name, SchemaCoverage, SchemaMode, Sig, TypeTree,
};
#[cfg(feature = "builtin-tpk")]
use crate::typetree::{SchemaKey, SchemaResolver, TpkTypeTreeRegistry};
use crate::{Error, Result, UnityVersion, check_limit, typetree::TypeNode};

const ALIGN: u32 = 0x4000;
const MAX_DEPTH: usize = 10;
const MONO: &str = "UnityEngine.MonoBehaviour";

const SCRIPTABLE: &str = "UnityEngine.ScriptableObject";

struct Instance<'a> {
    def: &'a Definition,
    args: std::sync::Arc<[Sig]>,
}
impl AssemblyTypeTreeGenerator {
    fn chain(&self, mut current: Sig) -> Result<(Vec<Instance<'_>>, String)> {
        let mut chain = Vec::new();
        loop {
            let (name, args) = match current {
                Sig::Named(name) => (name, Default::default()),
                Sig::Generic(name, args) => (name, args),
                _ => return Err(Error::unsupported("unresolved base type")),
            };
            if matches!(
                name.full.as_str(),
                MONO | SCRIPTABLE
                    | "UnityEngine.Object"
                    | "System.Object"
                    | "System.ValueType"
                    | "System.Enum"
            ) {
                return Ok((chain, name.full));
            }
            let Some(def) = self.types.get(&name) else {
                return Ok((chain, name.full));
            };
            check_limit("inheritance depth", chain.len() + 1, 128)?;
            if def.arity != args.len() {
                return Err(Error::unsupported(format!(
                    "unbound parameters for {}",
                    name.full
                )));
            }
            let parent = def.base.as_ref().map(|base| base.substitute(&args));
            chain.push(Instance { def, args });
            let Some(parent) = parent else {
                return Ok((chain, String::new()));
            };
            current = parent;
        }
    }
    pub(super) fn build(
        &self,
        name: &Name,
        version: &str,
        mode: SchemaMode,
        use_builtin_tpk: bool,
    ) -> Result<Option<(TypeTree, SchemaCoverage)>> {
        if self.types.get(name).is_none_or(|def| def.arity != 0) {
            return Ok(None);
        }
        let (chain, base) = self.chain(Sig::Named(name.clone()))?;
        if !matches!(base.as_str(), MONO | SCRIPTABLE) || chain.is_empty() {
            return Ok(None);
        }
        let mut builder = Builder {
            generator: self,
            nodes: Vec::new(),
            version: UnityVersion::parse(version)?,
            references: false,
            truncated: false,
            coverage: SchemaCoverage::Complete,
        };
        builder.header(version, mode, use_builtin_tpk && self.use_builtin_tpk)?;
        builder.fields(&chain, 1, 0)?;
        if builder.references && !builder.truncated {
            builder.registry()?;
        }
        for (index, node) in builder.nodes.iter_mut().enumerate() {
            node.index = index as i32;
        }
        Ok(Some((TypeTree::new(builder.nodes)?, builder.coverage)))
    }
}
struct Builder<'a> {
    generator: &'a AssemblyTypeTreeGenerator,
    nodes: Vec<TypeNode>,
    version: UnityVersion,
    references: bool,
    truncated: bool,
    coverage: SchemaCoverage,
}
impl Builder<'_> {
    fn push(&mut self, l: u8, ty: &str, name: &str, size: i32) -> Result<usize> {
        let i = check_limit("generated TypeTree nodes", self.nodes.len(), 262143)?;
        self.nodes.push(TypeNode {
            byte_size: size,
            version: 1,
            ..TypeNode::new(l, ty, name)
        });
        Ok(i)
    }
    fn header(&mut self, _version: &str, mode: SchemaMode, _enabled: bool) -> Result<()> {
        #[cfg(feature = "builtin-tpk")]
        if _enabled
            && let Some(schema) = TpkTypeTreeRegistry::builtin()?.resolve(&SchemaKey {
                unity_version: _version.into(),
                class_id: 114.into(),
                script_id: None,
                mode,
            })?
        {
            self.nodes.extend_from_slice(schema.tree.nodes());
            return Ok(());
        }
        if mode == SchemaMode::Editor {
            return Err(Error::unsupported(
                "editor MonoBehaviour header requires a matching TPK",
            ));
        }
        self.push(0, "MonoBehaviour", "Base", -1)?;
        self.pointer(1, "GameObject", "m_GameObject")?;
        let enabled = self.push(1, "UInt8", "m_Enabled", 1)?;
        self.nodes[enabled].meta_flags = ALIGN;
        self.pointer(1, "MonoScript", "m_Script")?;
        self.string(1, "m_Name")
    }
    fn pointer(&mut self, l: u8, ty: &str, name: &str) -> Result<()> {
        let wide = self.version.major >= 5;
        self.push(l, &format!("PPtr<{ty}>"), name, if wide { 12 } else { 8 })?;
        self.push(l + 1, "int", "m_FileID", 4)?;
        if wide {
            self.push(l + 1, "SInt64", "m_PathID", 8)?;
        } else {
            self.push(l + 1, "int", "m_PathID", 4)?;
        }
        Ok(())
    }
    fn array(&mut self, l: u8) -> Result<()> {
        let i = self.push(l, "Array", "Array", -1)?;
        self.nodes[i].type_flags = 1;
        self.nodes[i].meta_flags = ALIGN;
        self.push(l + 1, "int", "size", 4)?;
        Ok(())
    }
    fn string(&mut self, l: u8, name: &str) -> Result<()> {
        self.push(l, "string", name, -1)?;
        self.array(l + 1)?;
        self.push(l + 2, "char", "data", 1)?;
        Ok(())
    }
    fn fields(&mut self, chain: &[Instance<'_>], level: u8, depth: usize) -> Result<()> {
        for Instance { def, args } in chain.iter().rev() {
            if def.approximate {
                self.coverage = SchemaCoverage::Partial;
            }
            for field in def.fields.iter().filter(|f| f.serialized()) {
                let start = self.nodes.len();
                self.field(
                    &field.sig.substitute(args),
                    &field.name,
                    level,
                    depth,
                    false,
                    field.attrs.reference,
                )?;
                if self.truncated {
                    self.nodes.truncate(start);
                    return Ok(());
                }
            }
        }
        Ok(())
    }
    fn field(
        &mut self,
        sig: &Sig,
        name: &str,
        l: u8,
        depth: usize,
        element: bool,
        reference: bool,
    ) -> Result<()> {
        if let Sig::Array(item) = sig {
            if element || depth >= MAX_DEPTH {
                return Ok(());
            }
            let start = self.push(l, "vector", name, -1)?;
            self.array(l + 1)?;
            self.field(item, "data", l + 2, depth, true, reference)?;
            if self.nodes.len() == start + 3 {
                self.nodes.truncate(start);
            }
            return Ok(());
        }
        if reference {
            self.references = true;
            let i = self.push(l, "managedReference", name, 8)?;
            self.nodes[i].type_flags = 2;
            self.push(l + 1, "SInt64", "rid", 8)?;
            return Ok(());
        }
        let ty = match sig {
            Sig::Named(ty) => ty,
            Sig::Generic(ty, _) => {
                if (self.version.major, self.version.minor) < (2020, 1) {
                    return Ok(());
                }
                ty
            }
            Sig::Unknown | Sig::Var(_) => {
                self.coverage = SchemaCoverage::Partial;
                self.truncated = true;
                return Ok(());
            }
            _ => return Ok(()),
        };
        if ty.full == "System.String" {
            return self.string(l, name);
        }
        if let Some((kind, size)) = primitive(&ty.full) {
            let i = self.push(l, kind, name, size)?;
            if size < 4 && !element {
                self.nodes[i].meta_flags = ALIGN;
            }
            return Ok(());
        }
        if ty.full.starts_with("UnityEngine.") && self.builtin(ty.short(), l, name)? {
            return Ok(());
        }
        let (chain, base) = self.generator.chain(sig.clone())?;
        if matches!(
            base.as_str(),
            MONO | "UnityEngine.Object" | "UnityEngine.ScriptableObject"
        ) || engine_object(&base)
        {
            return self.pointer(l, ty.short(), name);
        }
        let Some(def) = chain.first() else {
            if ty.full.starts_with("System.") {
                return Ok(());
            }
            return Err(Error::not_found(format!(
                "field {name} requires {} in {}",
                ty.full, ty.assembly
            )));
        };
        if base == "System.Enum" {
            let value = def
                .def
                .fields
                .iter()
                .find(|f| f.name == "value__")
                .ok_or_else(|| Error::format("enum missing value__"))?;
            let Sig::Named(underlying) = &value.sig else {
                return Err(Error::unsupported("unresolved enum storage"));
            };
            if primitive(&underlying.full).is_none() {
                return Err(Error::format("invalid enum storage"));
            }
            return self.field(&value.sig, name, l, depth, element, false);
        }
        if !def.def.serializable || depth >= MAX_DEPTH {
            return Ok(());
        }
        if !matches!(base.as_str(), "" | "System.Object" | "System.ValueType") {
            return Err(Error::not_found(format!(
                "unresolved base {base} for {name}"
            )));
        }
        let start = self.push(l, ty.short(), name, -1)?;
        self.fields(&chain, l + 1, depth + 1)?;
        if self.nodes.len() == start + 1 {
            self.nodes.pop();
        } else {
            self.finish_size(start);
        }
        Ok(())
    }
    fn finish_size(&mut self, start: usize) {
        let level = self.nodes[start].level + 1;
        let mut size = 0i32;
        for child in self.nodes[start + 1..].iter().filter(|n| n.level == level) {
            if child.byte_size < 0 {
                return;
            }
            size += child.byte_size;
            if child.aligned() {
                size = (size + 3) & !3;
            }
        }
        self.nodes[start].byte_size = size;
    }
    fn registry(&mut self) -> Result<()> {
        if self.version.major < 2021 {
            return Err(Error::unsupported("legacy managed reference registry"));
        }
        self.push(1, "ManagedReferencesRegistry", "references", -1)?;
        self.push(2, "int", "version", 4)?;
        self.push(2, "vector", "RefIds", -1)?;
        self.array(3)?;
        self.push(4, "ReferencedObject", "data", -1)?;
        self.push(5, "SInt64", "rid", 8)?;
        self.push(5, "ReferencedManagedType", "type", -1)?;
        for key in ["class", "ns", "asm"] {
            self.string(6, key)?;
        }
        self.push(5, "ReferencedObjectData", "data", -1)?;
        Ok(())
    }
    fn builtin(&mut self, kind: &str, l: u8, name: &str) -> Result<bool> {
        let ty = match kind {
            "Vector2" => "Vector2f",
            "Vector3" => "Vector3f",
            "Vector4" => "Vector4f",
            "Quaternion" => "Quaternionf",
            "Matrix4x4" => "Matrix4x4f",
            "Color" => "ColorRGBA",
            "Color32" => "ColorRGBA",
            "Rect" => "Rectf",
            "Bounds" => "AABB",
            "BoundsInt" => "BoundsInt",
            "LayerMask" => "BitField",
            "Vector2Int" | "Vector3Int" | "RectInt" | "AnimationCurve" | "Gradient" | "Hash128"
            | "GUID" | "PropertyName" => kind,
            _ => return Ok(false),
        };
        let start = self.push(l, ty, name, -1)?;
        let child = l + 1;
        match kind {
            "Vector2" | "Vector3" | "Vector4" | "Quaternion" | "Vector2Int" | "Vector3Int"
            | "Color" | "Rect" | "RectInt" => {
                let names: &[&str] = match kind {
                    "Vector2" | "Vector2Int" => &["x", "y"],
                    "Vector3" | "Vector3Int" => &["x", "y", "z"],
                    "Color" => &["r", "g", "b", "a"],
                    "Rect" | "RectInt" => &["x", "y", "width", "height"],
                    _ => &["x", "y", "z", "w"],
                };
                let scalar = if kind.ends_with("Int") {
                    "int"
                } else {
                    "float"
                };
                for key in names {
                    self.push(child, scalar, key, 4)?;
                }
            }
            "Matrix4x4" => {
                for i in 0..16 {
                    self.push(child, "float", &format!("e{}{}", i / 4, i % 4), 4)?;
                }
            }
            "Color32" => {
                self.push(child, "unsigned int", "rgba", 4)?;
            }
            "Bounds" => {
                self.builtin("Vector3", child, "m_Center")?;
                self.builtin("Vector3", child, "m_Extent")?;
            }
            "BoundsInt" => {
                self.builtin("Vector3Int", child, "m_Position")?;
                self.builtin("Vector3Int", child, "m_Size")?;
            }
            "LayerMask" => {
                self.push(child, "unsigned int", "m_Bits", 4)?;
            }
            "Hash128" => {
                for i in 0..16 {
                    self.push(child, "UInt8", &format!("bytes[{i}]"), 1)?;
                }
            }
            "GUID" => {
                for i in 0..4 {
                    self.push(child, "unsigned int", &format!("data[{i}]"), 4)?;
                }
            }
            "PropertyName" => self.string(child, "id")?,
            "AnimationCurve" => self.curve(child)?,
            "Gradient" => self.gradient(child)?,
            _ => unreachable!(),
        }
        self.finish_size(start);
        Ok(true)
    }
    fn curve(&mut self, l: u8) -> Result<()> {
        self.push(l, "vector", "m_Curve", -1)?;
        self.array(l + 1)?;
        let weighted = self.version.major >= 2018;
        self.push(l + 2, "Keyframe", "data", if weighted { 28 } else { 16 })?;
        for key in ["time", "value", "inSlope", "outSlope"] {
            self.push(l + 3, "float", key, 4)?;
        }
        if weighted {
            self.push(l + 3, "int", "weightedMode", 4)?;
            self.push(l + 3, "float", "inWeight", 4)?;
            self.push(l + 3, "float", "outWeight", 4)?;
        }
        for key in ["m_PreInfinity", "m_PostInfinity"] {
            self.push(l, "int", key, 4)?;
        }
        if (self.version.major, self.version.minor) >= (5, 3) {
            self.push(l, "int", "m_RotationOrder", 4)?;
        }
        Ok(())
    }
    fn gradient(&mut self, l: u8) -> Result<()> {
        let version = (self.version.major, self.version.minor);
        for i in 0..8 {
            self.builtin(
                if version >= (5, 6) {
                    "Color"
                } else {
                    "Color32"
                },
                l,
                &format!("key{i}"),
            )?;
        }
        for prefix in ["ctime", "atime"] {
            for i in 0..8 {
                self.push(l, "UInt16", &format!("{prefix}{i}"), 2)?;
            }
        }
        if version >= (2022, 2) {
            self.push(l, "UInt8", "m_Mode", 1)?;
            self.push(l, "SInt8", "m_ColorSpace", 1)?;
        } else if version >= (5, 5) {
            self.push(l, "int", "m_Mode", 4)?;
        }
        self.push(l, "UInt8", "m_NumColorKeys", 1)?;
        let end = self.push(l, "UInt8", "m_NumAlphaKeys", 1)?;
        self.nodes[end].meta_flags = ALIGN;
        Ok(())
    }
}
fn primitive(name: &str) -> Option<(&'static str, i32)> {
    Some(match name {
        "System.Boolean" => ("bool", 1),
        "System.SByte" => ("SInt8", 1),
        "System.Byte" => ("UInt8", 1),
        "System.Int16" => ("SInt16", 2),
        "System.Char" | "System.UInt16" => ("UInt16", 2),
        "System.Int32" => ("int", 4),
        "System.UInt32" => ("unsigned int", 4),
        "System.Int64" => ("SInt64", 8),
        "System.UInt64" => ("UInt64", 8),
        "System.Single" => ("float", 4),
        "System.Double" => ("double", 8),
        _ => return None,
    })
}
// Common external references when the engine assemblies were not supplied.
fn engine_object(name: &str) -> bool {
    matches!(
        name.strip_prefix("UnityEngine."),
        Some(
            "GameObject"
                | "Component"
                | "Behaviour"
                | "Transform"
                | "RectTransform"
                | "Texture"
                | "Texture2D"
                | "RenderTexture"
                | "Sprite"
                | "Material"
                | "Shader"
                | "Mesh"
                | "Renderer"
                | "MeshRenderer"
                | "AudioClip"
                | "AudioSource"
                | "Animator"
                | "AnimationClip"
                | "Camera"
                | "Light"
                | "Font"
                | "TextAsset"
                | "Collider"
                | "Rigidbody"
        )
    )
}
