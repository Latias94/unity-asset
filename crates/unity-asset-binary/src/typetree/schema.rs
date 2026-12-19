use super::TypeTree;
use crate::{BinaryReader, Error, Result, check_limit};
use indexmap::IndexMap;
use std::{collections::HashMap, sync::Arc};
use unity_asset_core::{PPtr, TypedArray as A, UnityClass, UnityValue as V};
pub type RefTypes = HashMap<(String, String, String), Arc<TypeTree>>;
#[derive(Debug, Clone, Copy)]
pub struct DecodeLimits {
    pub max_elements: usize,
    pub max_bytes: usize,
    pub max_depth: usize,
}
impl Default for DecodeLimits {
    fn default() -> Self {
        Self {
            max_elements: 64 << 20,
            max_bytes: 256 << 20,
            max_depth: 128,
        }
    }
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DecodeMode {
    #[default]
    Strict,
    Lenient,
}
#[derive(Clone, Copy, Default)]
pub struct DecodeOptions<'a> {
    pub limits: DecodeLimits,
    pub mode: DecodeMode,
    pub ref_types: Option<&'a RefTypes>,
}
#[derive(Debug, Clone, Copy)]
pub(super) enum Op {
    Primitive(Primitive),
    String,
    Bytes,
    Array(usize),
    Struct,
    PPtr(PPtrLayout),
    Opaque(usize),
    Unknown,
}
#[derive(Debug, Clone, Copy)]
pub struct PPtrLayout {
    pub file_id: usize,
    pub path_id: usize,
    file: Primitive,
    path: Primitive,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Primitive {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
    F32,
    F64,
    Bool,
}
use Primitive::*;

fn primitive_type(ty: &str) -> Option<Primitive> {
    Some(match ty {
        "SInt8" => I8,
        "UInt8" | "char" => U8,
        "short" | "SInt16" => I16,
        "UInt16" | "unsigned short" => U16,
        "int" | "SInt32" => I32,
        "UInt32" | "unsigned int" | "Type*" => U32,
        "SInt64" | "long long" => I64,
        "UInt64" | "unsigned long long" | "FileSize" => U64,
        "float" => F32,
        "double" => F64,
        "bool" => Bool,
        _ => return None,
    })
}

fn is_integer(p: Primitive) -> bool {
    matches!(p, I8 | U8 | I16 | U16 | I32 | U32 | I64 | U64)
}

fn is_pptr_type(ty: &str) -> bool {
    ty == "PPtr" || ty.starts_with("PPtr<")
}

fn pptr_layout(nodes: &[super::TypeNode], i: usize) -> Result<PPtrLayout> {
    let parent_level = nodes[i].level;
    let end = nodes[i].subtree_end;
    let mut file_id = None;
    let mut path_id = None;
    let mut child = i + 1;
    while child < end {
        if nodes[child].level == parent_level.saturating_add(1) {
            let name = nodes[child].name.as_str();
            let kind = if matches!(name, "m_FileID" | "fileID") {
                Some(&mut file_id)
            } else if matches!(name, "m_PathID" | "pathID") {
                Some(&mut path_id)
            } else {
                None
            };
            if let Some(slot) = kind {
                if slot.is_some() {
                    return Err(Error::format(format!("duplicate PPtr field {name}")));
                }
                let primitive = primitive_type(&nodes[child].type_name)
                    .filter(|primitive| is_integer(*primitive))
                    .ok_or_else(|| Error::format(format!("PPtr field {name} is not an integer")))?;
                if nodes[child].subtree_end != child + 1 {
                    return Err(Error::format(format!("PPtr field {name} is not a leaf")));
                }
                if name == "m_FileID" || name == "fileID" {
                    if primitive.width() > 4 {
                        return Err(Error::format("PPtr file_id exceeds 32 bits"));
                    }
                    *slot = Some((child, primitive));
                } else {
                    *slot = Some((child, primitive));
                }
            }
        }
        child = nodes[child].subtree_end.max(child + 1);
    }
    let (file_id, file) = file_id.ok_or_else(|| Error::format("PPtr is missing file_id"))?;
    let (path_id, path) = path_id.ok_or_else(|| Error::format("PPtr is missing path_id"))?;
    Ok(PPtrLayout {
        file_id,
        path_id,
        file,
        path,
    })
}

pub(super) fn compile(nodes: &[super::TypeNode]) -> Result<Vec<Op>> {
    nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let leaf = i + 1 == n.subtree_end;
            if leaf && n.type_flags & 32 != 0 {
                return Ok(Op::Unknown);
            }
            let ty = n.type_name.as_str();
            if ty == "string" {
                return Ok(Op::String);
            }
            if ty == "TypelessData" {
                return Ok(Op::Bytes);
            }
            if is_pptr_type(ty) {
                return Ok(Op::PPtr(pptr_layout(nodes, i)?));
            }
            if let Some(primitive) = primitive_type(ty) {
                return Ok(Op::Primitive(primitive));
            }
            let array = if ty == "Array" {
                Some(i)
            } else if !leaf
                && nodes[i + 1].type_name == "Array"
                && nodes[i + 1].subtree_end == n.subtree_end
            {
                Some(i + 1)
            } else {
                None
            };
            if let Some(a) = array {
                if a + 2 >= n.subtree_end
                    || nodes[a + 1].subtree_end != a + 2
                    || nodes[a + 2].subtree_end != n.subtree_end
                {
                    return Err(Error::format("malformed Array"));
                }
                return Ok(Op::Array(a + 2));
            }
            Ok(if !leaf {
                Op::Struct
            } else if n.byte_size >= 0 {
                Op::Opaque(n.byte_size as usize)
            } else {
                Op::Unknown
            })
        })
        .collect()
}
impl Primitive {
    fn width(self) -> usize {
        match self {
            Bool | I8 | U8 => 1,
            I16 | U16 => 2,
            I32 | U32 | F32 => 4,
            _ => 8,
        }
    }
    fn read(self, r: &mut BinaryReader) -> Result<V> {
        Ok(match self {
            Bool => V::Bool(r.u8()? != 0),
            I8 => r.i8()?.into(),
            U8 => r.u8()?.into(),
            I16 => r.i16()?.into(),
            U16 => r.u16()?.into(),
            I32 => r.i32()?.into(),
            U32 => r.u32()?.into(),
            I64 => r.i64()?.into(),
            U64 => r.u64()?.into(),
            F32 => r.f32()?.into(),
            F64 => r.f64()?.into(),
        })
    }
    fn array(self, r: &mut BinaryReader, n: usize, keep: bool, aligned: bool) -> Result<V> {
        let width = self.width();
        // The first element may begin at any byte. Following aligned elements
        // start at a multiple of four, even for 8- and 16-bit primitives.
        let bytes = if aligned && n > 0 {
            let first = crate::io::aligned(crate::add(r.position(), width)?, 4)? - r.position();
            crate::add(
                first,
                (n - 1).checked_mul(width.max(4)).ok_or_else(|| r.eof(n))?,
            )?
        } else {
            n.checked_mul(width).ok_or_else(|| r.eof(n))?
        };
        if bytes > r.remaining() {
            return Err(r.eof(bytes));
        }
        if !keep {
            r.read_slice(bytes)?;
            return Ok(V::Null);
        }
        macro_rules! values {
            ($t:ident) => {
                (0..n)
                    .map(|_| {
                        let x = r.$t()?;
                        if aligned {
                            r.align(4)?
                        }
                        Ok(x)
                    })
                    .collect::<Result<Vec<_>>>()?
            };
        }
        macro_rules! read {
            ($t:ident,$kind:ident) => {
                A::$kind(values!($t))
            };
        }
        Ok(V::typed_array(match self {
            Bool => A::Bool(values!(u8).into_iter().map(|b| b != 0).collect()),
            I8 | U8 if aligned => return Ok(V::Bytes(values!(u8))),
            I8 | U8 => return Ok(V::Bytes(r.read_slice(n)?.to_vec())),
            I16 => read!(i16, I16),
            U16 => read!(u16, U16),
            I32 => read!(i32, I32),
            U32 => read!(u32, U32),
            I64 => read!(i64, I64),
            U64 => read!(u64, U64),
            F32 => read!(f32, F32),
            F64 => read!(f64, F64),
        }))
    }
    #[cfg(feature = "write")]
    fn write(self, w: &mut crate::BinaryWriter, v: &V) -> Result<()> {
        let bad = || Error::type_mismatch(format!("{self:?}"), v.to_string());
        match self {
            Bool => w.u8(v.as_bool().ok_or_else(bad)?.into()),
            F32 => w.f32(v.as_f64().ok_or_else(bad)? as f32),
            F64 => w.f64(v.as_f64().ok_or_else(bad)?),
            I8 => w.i8(i8::try_from(v.as_i64().ok_or_else(bad)?).map_err(|_| bad())?),
            U8 => w.u8(u8::try_from(v.as_u64().ok_or_else(bad)?).map_err(|_| bad())?),
            I16 => w.i16(i16::try_from(v.as_i64().ok_or_else(bad)?).map_err(|_| bad())?),
            U16 => w.u16(u16::try_from(v.as_u64().ok_or_else(bad)?).map_err(|_| bad())?),
            I32 => w.i32(i32::try_from(v.as_i64().ok_or_else(bad)?).map_err(|_| bad())?),
            U32 => w.u32(u32::try_from(v.as_u64().ok_or_else(bad)?).map_err(|_| bad())?),
            I64 => w.i64(v.as_i64().ok_or_else(bad)?),
            U64 => w.u64(v.as_u64().ok_or_else(bad)?),
        }
    }
}

fn integer_as_i64(value: &V) -> Result<i64> {
    value
        .as_i64()
        .ok_or_else(|| Error::type_mismatch("signed integer", value.kind_name()))
}

fn integer_as_u64(value: &V) -> Result<u64> {
    value
        .as_u64()
        .ok_or_else(|| Error::type_mismatch("unsigned integer", value.kind_name()))
}

fn pptr_from_value(t: &TypeTree, layout: PPtrLayout, value: &V) -> Result<PPtr> {
    let object = value
        .as_object()
        .ok_or_else(|| Error::type_mismatch("object", value.kind_name()))?;
    let file = object
        .get(&t.nodes[layout.file_id].name)
        .ok_or_else(|| Error::format("invalid PPtr file_id"))?;
    let path = object
        .get(&t.nodes[layout.path_id].name)
        .ok_or_else(|| Error::format("invalid PPtr path_id"))?;
    let file_id = if matches!(layout.file, I8 | I16 | I32) {
        i32::try_from(integer_as_i64(file)?)
    } else {
        i32::try_from(integer_as_u64(file)?)
    }
    .map_err(|_| Error::format("PPtr file_id is out of range"))?;
    let path_id = if matches!(layout.path, I8 | I16 | I32 | I64) {
        integer_as_i64(path)?
    } else {
        i64::try_from(integer_as_u64(path)?)
            .map_err(|_| Error::format("PPtr path_id is out of range"))?
    };
    Ok(PPtr::new(file_id, path_id))
}

fn normalize_pptr_field(value: &V, primitive: Primitive) -> Result<V> {
    if matches!(primitive, I8 | I16 | I32 | I64) {
        Ok(V::Int(integer_as_i64(value)?))
    } else {
        Ok(V::UInt(integer_as_u64(value)?))
    }
}

// The operation list is compiled once per tree. Reading modes share a cursor
// and only materialize fields needed for the requested output or dynamic dispatch.
// Encoding supplies the corresponding input value at the same visit sites.
struct Walk<'a, 'b> {
    r: BinaryReader<'a>,
    options: DecodeOptions<'b>,
    scan: bool,
    refs: Vec<PPtr>,
    registry: bool,
    budget: usize,
    #[cfg(feature = "write")]
    w: Option<&'b mut crate::BinaryWriter>,
}
impl TypeTree {
    /// Decode one root. Bound the reader to the object so a final unresolved
    /// managed registry can be preserved verbatim without consuming a sibling.
    pub fn decode(&self, r: &mut BinaryReader, options: DecodeOptions) -> Result<V> {
        Ok(self.run(r, options, true, false)?.0)
    }
    pub fn skip(&self, r: &mut BinaryReader, options: DecodeOptions) -> Result<()> {
        self.run(r, options, false, false)?;
        Ok(())
    }
    pub fn scan_pptrs(&self, r: &mut BinaryReader, options: DecodeOptions) -> Result<Vec<PPtr>> {
        Ok(self.run(r, options, false, true)?.1)
    }
    /// Scan an edited projection without encoding it or guessing pointers by field names.
    pub fn scan_pptrs_value(&self, class: &UnityClass) -> Result<Vec<PPtr>> {
        self.scan_pptrs_value_with_options(class, DecodeOptions::default())
    }
    /// Supply the same managed reference types used to decode the object.
    pub fn scan_pptrs_value_with_options(
        &self,
        class: &UnityClass,
        options: DecodeOptions,
    ) -> Result<Vec<PPtr>> {
        let mut walk = Walk::new(BinaryReader::new(&[], crate::Endian::Little), options);
        walk.scan = true;
        walk.structure(self, 0, 0, Some(class.properties()), false, true)?;
        Ok(walk.refs)
    }
    fn run(
        &self,
        r: &mut BinaryReader,
        options: DecodeOptions,
        keep: bool,
        scan: bool,
    ) -> Result<(V, Vec<PPtr>)> {
        let mut walk = Walk::new(*r, options);
        walk.scan = scan;
        let v = walk.visit(self, 0, 0, None, keep, true)?;
        *r = walk.r;
        Ok((v, walk.refs))
    }
    pub fn peek_name(
        &self,
        r: &mut BinaryReader,
        options: DecodeOptions,
    ) -> Result<Option<String>> {
        if !self.children(0).any(|i| self.nodes[i].name == "m_Name") {
            return Ok(None);
        }
        let mut walk = Walk::new(*r, options);
        for i in self.children(0) {
            let found = self.nodes[i].name == "m_Name";
            let v = walk.visit(self, i, 1, None, found, false)?;
            if found {
                return Ok(v.as_str().map(str::to_owned));
            }
        }
        Ok(None)
    }
    #[cfg(feature = "write")]
    pub fn encode(
        &self,
        w: &mut crate::BinaryWriter,
        value: &V,
        options: DecodeOptions,
    ) -> Result<()> {
        let mut walk = Walk::new(BinaryReader::new(&[], w.endian), options);
        walk.w = Some(w);
        walk.visit(self, 0, 0, Some(value), false, true)?;
        Ok(())
    }
}
impl<'a, 'b> Walk<'a, 'b> {
    fn new(r: BinaryReader<'a>, options: DecodeOptions<'b>) -> Self {
        Self {
            r,
            options,
            scan: false,
            refs: vec![],
            registry: false,
            budget: options.limits.max_bytes,
            #[cfg(feature = "write")]
            w: None,
        }
    }
    fn charge(&mut self, n: usize) -> Result<()> {
        check_limit("decode budget", n, self.budget)?;
        self.budget -= n;
        Ok(())
    }
    fn align(&mut self) -> Result<()> {
        #[cfg(feature = "write")]
        if let Some(w) = &mut self.w {
            return w.align(4);
        }
        self.r.align(4)
    }
    fn visit(
        &mut self,
        t: &TypeTree,
        i: usize,
        depth: usize,
        input: Option<&V>,
        keep: bool,
        tail: bool,
    ) -> Result<V> {
        check_limit("depth", depth, self.options.limits.max_depth.min(128))?;
        let node = &t.nodes[i];
        let op = t.ops[i];
        let registry = node.type_name == "ManagedReferencesRegistry";
        // The value scanner shares structure traversal and managed dispatch with
        // the byte scanner, but skips primitive storage and byte alignment.
        if self.scan
            && let Some(value) = input
        {
            if registry && matches!(value, V::Bytes(_)) {
                return Ok(V::Null);
            }
            match op {
                Op::Struct | Op::PPtr(_) => {
                    let fields = value
                        .as_object()
                        .ok_or_else(|| Error::type_mismatch("object", value.kind_name()))?;
                    self.structure(t, i, depth, Some(fields), false, tail)?;
                    if let Op::PPtr(layout) = op {
                        self.refs.push(pptr_from_value(t, layout, value)?);
                    }
                }
                Op::Array(data) if !matches!(t.ops[data], Op::Primitive(_)) => {
                    let items = value
                        .as_array()
                        .ok_or_else(|| Error::type_mismatch("array", value.kind_name()))?;
                    check_limit(
                        "array length",
                        items.len(),
                        self.options.limits.max_elements,
                    )?;
                    for item in items {
                        self.visit(t, data, depth + 1, Some(item), false, false)?;
                    }
                }
                _ => {}
            }
            return Ok(V::Null);
        }
        #[cfg(feature = "write")]
        let registry_start = if registry
            && node.byte_size >= 0
            && let Some(w) = &mut self.w
        {
            Some(w.position()?)
        } else {
            None
        };
        let start = self.r.position();
        let refs = self.refs.len();
        let budget = self.budget;
        let mut align = node.aligned();
        let out = match op {
            Op::Primitive(p) => {
                #[cfg(feature = "write")]
                if let (Some(w), Some(v)) = (&mut self.w, input) {
                    p.write(w, v)?;
                    if align {
                        self.align()?
                    }
                    return Ok(V::Null);
                }
                p.read(&mut self.r)?
            }
            Op::String | Op::Bytes | Op::Opaque(_) => {
                let string = matches!(op, Op::String);
                align |= string;
                let fixed = if let Op::Opaque(n) = op {
                    Some(n)
                } else {
                    None
                };
                self.bytes(input, keep, string, fixed)?
            }
            Op::Array(data) => {
                align |= t.nodes[data - 2].aligned();
                self.array(t, data, depth, input, keep)?
            }
            Op::Struct | Op::PPtr(_) | Op::Unknown => {
                #[cfg(feature = "write")]
                if registry && let Some(V::Bytes(raw)) = input {
                    let size = match usize::try_from(node.byte_size) {
                        Ok(size) => size,
                        Err(_) if tail => raw.len(),
                        Err(_) => {
                            return Err(Error::unsupported(
                                "unbounded managed registry before sibling",
                            ));
                        }
                    };
                    self.bytes(input, false, false, Some(size))?;
                    if align {
                        self.align()?;
                    }
                    return Ok(V::Null);
                }
                let result = if matches!(op, Op::Unknown) {
                    Err(Error::unsupported(format!(
                        "unknown field type {}",
                        node.type_name
                    )))
                } else {
                    let map = input
                        .map(|v| {
                            v.as_object()
                                .ok_or_else(|| Error::type_mismatch("object", v.kind_name()))
                        })
                        .transpose()?;
                    self.structure(t, i, depth, map, keep, tail)
                };
                match result {
                    Ok(v) => v,
                    Err(e @ Error::LimitExceeded { .. }) => return Err(e),
                    // Preserve unresolved registries only where the extent is known.
                    Err(_)
                        if registry
                            && (tail || node.byte_size >= 0)
                            && input.is_none()
                            && self.r.remaining() + self.r.position() > start =>
                    {
                        self.refs.truncate(refs);
                        self.budget = budget;
                        self.r.seek(start)?;
                        let n =
                            usize::try_from(node.byte_size).unwrap_or_else(|_| self.r.remaining());
                        self.bytes(None, keep, false, Some(n))?
                    }
                    Err(e) => return Err(e),
                }
            }
        };
        #[cfg(feature = "write")]
        if let (Some(start), Some(w)) = (registry_start, &mut self.w)
            && w.position()? - start != node.byte_size as usize
        {
            return Err(Error::invalid_data("managed registry size mismatch"));
        }
        if align {
            self.align()?
        }
        Ok(out)
    }
    fn bytes(
        &mut self,
        _input: Option<&V>,
        keep: bool,
        string: bool,
        fixed: Option<usize>,
    ) -> Result<V> {
        #[cfg(feature = "write")]
        if let (Some(w), Some(v)) = (&mut self.w, _input) {
            if fixed.is_none() && !string {
                if let V::Array(values) = v {
                    w.u32(crate::narrow(values.len())?)?;
                    for x in values {
                        U8.write(w, x)?
                    }
                    return Ok(V::Null);
                }
                if let Some(A::I8(values)) = v.as_typed_array() {
                    w.u32(crate::narrow(values.len())?)?;
                    for &x in values {
                        w.i8(x)?
                    }
                    return Ok(V::Null);
                }
            }
            let b = v
                .as_bytes()
                .ok_or_else(|| Error::type_mismatch("bytes", v.kind_name()))?;
            if let Some(n) = fixed {
                if n != b.len() {
                    return Err(Error::invalid_data("opaque size mismatch"));
                }
            } else {
                w.u32(crate::narrow(b.len())?)?;
            }
            w.write(b)?;
            return Ok(V::Null);
        }
        let n = match fixed {
            Some(n) => n,
            None => self.r.u32()? as usize,
        };
        check_limit("bytes", n, self.options.limits.max_bytes)?;
        if !string && fixed.is_none() {
            check_limit("elements", n, self.options.limits.max_elements)?;
        }
        let b = self.r.read_slice(n)?;
        if !keep {
            return Ok(V::Null);
        }
        self.charge(n)?;
        if string && let Ok(s) = std::str::from_utf8(b) {
            return Ok(s.into());
        }
        Ok(b.to_vec().into())
    }
    fn array(
        &mut self,
        t: &TypeTree,
        data: usize,
        depth: usize,
        _input: Option<&V>,
        keep: bool,
    ) -> Result<V> {
        #[cfg(feature = "write")]
        if let Some(v) = _input {
            return self.write_array(t, data, depth, v);
        }
        let n = check_limit(
            "array length",
            self.r.u32()? as usize,
            self.options.limits.max_elements,
        )?;
        if let Op::Primitive(p) = t.ops[data] {
            let bytes = n.saturating_mul(p.width());
            check_limit("array bytes", bytes, self.options.limits.max_bytes)?;
            if keep {
                self.charge(bytes)?
            }
            return p.array(&mut self.r, n, keep, t.nodes[data].aligned());
        }
        if n > self.r.remaining() {
            return Err(self.r.eof(n));
        }
        if keep {
            self.charge(n.saturating_mul(size_of::<V>()))?
        }
        let mut a = Vec::new();
        for _ in 0..n {
            let x = self.visit(t, data, depth + 1, None, keep, false)?;
            if keep {
                a.push(x)
            }
        }
        Ok(V::Array(a))
    }
    #[cfg(feature = "write")]
    fn write_array(&mut self, t: &TypeTree, data: usize, depth: usize, v: &V) -> Result<V> {
        let w = self.w.as_mut().unwrap();
        match v {
            V::Array(a) => {
                w.u32(crate::narrow(a.len())?)?;
                for x in a {
                    self.visit(t, data, depth + 1, Some(x), false, false)?;
                }
            }
            V::Bytes(b) if matches!(t.ops[data], Op::Primitive(I8 | U8)) => {
                w.u32(crate::narrow(b.len())?)?;
                if t.nodes[data].aligned() {
                    for &x in b {
                        w.u8(x)?;
                        w.align(4)?
                    }
                } else {
                    w.write(b)?
                }
            }
            V::TypedArray(a) => {
                w.u32(crate::narrow(a.len())?)?;
                macro_rules! emit {
                    ($xs:expr) => {
                        for &x in $xs {
                            self.visit(t, data, depth + 1, Some(&V::from(x)), false, false)?;
                        }
                    };
                }
                match a.as_ref() {
                    A::Bool(a) => emit!(a),
                    A::I8(a) => emit!(a),
                    A::U8(a) => emit!(a),
                    A::I16(a) => emit!(a),
                    A::U16(a) => emit!(a),
                    A::I32(a) => emit!(a),
                    A::U32(a) => emit!(a),
                    A::I64(a) => emit!(a),
                    A::U64(a) => emit!(a),
                    A::F32(a) => emit!(a),
                    A::F64(a) => emit!(a),
                }
            }
            _ => return Err(Error::type_mismatch("array", v.kind_name())),
        }
        Ok(V::Null)
    }
    fn structure(
        &mut self,
        t: &TypeTree,
        i: usize,
        depth: usize,
        input: Option<&IndexMap<String, V>>,
        keep: bool,
        tail: bool,
    ) -> Result<V> {
        let node = &t.nodes[i];
        let pointer_layout = match t.ops[i] {
            Op::PPtr(layout) => Some(layout),
            _ => None,
        };
        let pointer = self.scan && input.is_none() && pointer_layout.is_some();
        let referenced = node.type_name == "ReferencedObject";
        let mut fields = IndexMap::new();
        let mut consumed = input.map(|map| vec![false; map.len()]).unwrap_or_default();
        for j in t.children(i) {
            let child = &t.nodes[j];
            if child.type_name == "ManagedReferencesRegistry" {
                if self.registry {
                    continue;
                }
                self.registry = true;
            }
            let field = match input {
                Some(x) => {
                    let (index, _, value) = x
                        .get_full(&child.name)
                        .ok_or_else(|| Error::type_mismatch(&child.name, "missing field"))?;
                    if std::mem::replace(&mut consumed[index], true) {
                        return Err(Error::format(format!("duplicate field {}", child.name)));
                    }
                    Some(value)
                }
                None => None,
            };
            let normalized = pointer_layout
                .and_then(|layout| {
                    if j == layout.file_id {
                        field.map(|value| normalize_pptr_field(value, layout.file))
                    } else if j == layout.path_id {
                        field.map(|value| normalize_pptr_field(value, layout.path))
                    } else {
                        None
                    }
                })
                .transpose()?;
            let field = normalized.as_ref().or(field);
            let capture = keep || pointer || referenced && child.name == "type" && input.is_none();
            let last = tail && child.subtree_end == node.subtree_end;
            let result = if child.type_name == "ReferencedObjectData" {
                let ty = input
                    .and_then(|x| x.get("type"))
                    .or_else(|| fields.get("type"))
                    .ok_or_else(|| Error::format("missing managed type"))?;
                let get = |a: &str, b: &str| {
                    ty.get(a)
                        .or_else(|| ty.get(b))
                        .and_then(V::as_str)
                        .map(str::to_owned)
                        .ok_or_else(|| Error::format("invalid managed type"))
                };
                let key = (
                    get("asm", "m_AssemblyName")?,
                    get("ns", "m_NameSpace")?,
                    get("class", "m_ClassName")?,
                );
                if key.2.is_empty() {
                    if field.is_some_and(|v| !matches!(v,V::Bytes(bytes) if bytes.is_empty())) {
                        return Err(Error::invalid_data(
                            "unexpected data for empty managed type",
                        ));
                    }
                    if child.aligned() && !(self.scan && input.is_some()) {
                        self.align()?
                    }
                    Ok(V::Bytes(vec![]))
                } else {
                    let tree = self
                        .options
                        .ref_types
                        .and_then(|m| m.get(&key))
                        .ok_or_else(|| Error::not_found(format!("managed reference {key:?}")))?;
                    let v = self.visit(tree, 0, depth + 1, field, capture, last)?;
                    if child.aligned() && !(self.scan && input.is_some()) {
                        self.align()?
                    }
                    Ok(v)
                }
            } else {
                self.visit(t, j, depth + 1, field, capture, last)
            };
            let v = match result {
                Err(Error::OutOfBounds { .. })
                    if self.options.mode == DecodeMode::Lenient
                        && input.is_none()
                        && depth == 0 =>
                {
                    break;
                }
                x => x?,
            };
            if capture {
                self.charge(64 + child.name.len())?;
                if fields.insert(child.name.clone(), v).is_some() {
                    return Err(Error::format(format!("duplicate field {}", child.name)));
                }
            }
        }
        if let Some(input) = input
            && let Some(index) = consumed.iter().position(|used| !used)
        {
            return Err(Error::invalid_data(format!(
                "unknown field {}.{}",
                node.type_name,
                input.get_index(index).unwrap().0
            )));
        }
        let v = if keep || pointer {
            V::object(fields)
        } else {
            V::Null
        };
        if pointer {
            self.refs
                .push(pptr_from_value(t, pointer_layout.unwrap(), &v)?);
        }
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "write")]
    use crate::BinaryWriter;

    fn pptr_tree(pointer_type: &str, file_type: &str, path_type: &str) -> Result<TypeTree> {
        TypeTree::new(vec![
            super::super::TypeNode::new(0, "Host", "Base"),
            super::super::TypeNode::new(1, pointer_type, "reference"),
            super::super::TypeNode::new(2, file_type, "m_FileID"),
            super::super::TypeNode::new(2, path_type, "m_PathID"),
        ])
    }

    #[test]
    fn bare_and_generic_pptrs_decode_scan_and_skip_with_signed_path_ids() -> Result<()> {
        for pointer_type in ["PPtr", "PPtr<GameObject>"] {
            let tree = pptr_tree(pointer_type, "int", "SInt64")?;
            let bytes = [3, 0, 0, 0, 0xf6, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
            let mut reader = BinaryReader::new(&bytes, crate::Endian::Little);
            let value = tree.decode(&mut reader, DecodeOptions::default())?;
            assert_eq!(reader.remaining(), 0);
            assert_eq!(
                PPtr::from_unity_value(value.get("reference").unwrap()),
                Some(PPtr::new(3, -10))
            );

            let mut scan_reader = BinaryReader::new(&bytes, crate::Endian::Little);
            assert_eq!(
                tree.scan_pptrs(&mut scan_reader, DecodeOptions::default())?,
                [PPtr::new(3, -10)]
            );
            let mut skip_reader = BinaryReader::new(&bytes, crate::Endian::Little);
            tree.skip(&mut skip_reader, DecodeOptions::default())?;
            assert_eq!(skip_reader.remaining(), 0);

            #[cfg(feature = "write")]
            {
                let mut writer = BinaryWriter::new(crate::Endian::Little);
                tree.encode(&mut writer, &value, DecodeOptions::default())?;
                assert_eq!(writer.into_bytes(), bytes);
            }
        }
        Ok(())
    }

    #[test]
    fn pptr_layout_preserves_unsigned_32_bit_path_ids() -> Result<()> {
        let tree = pptr_tree("PPtr<Object>", "UInt32", "UInt32")?;
        let bytes = [2, 0, 0, 0, 0xff, 0xff, 0xff, 0x7f];
        let mut reader = BinaryReader::new(&bytes, crate::Endian::Little);
        let value = tree.decode(&mut reader, DecodeOptions::default())?;
        assert_eq!(
            tree.scan_pptrs(
                &mut BinaryReader::new(&bytes, crate::Endian::Little),
                DecodeOptions::default()
            )?,
            [PPtr::new(2, i64::from(i32::MAX))]
        );
        assert_eq!(
            value
                .get("reference")
                .unwrap()
                .get("m_PathID")
                .and_then(V::as_u64),
            Some(i32::MAX as u64)
        );
        Ok(())
    }

    #[test]
    fn invalid_pptr_layouts_are_rejected_at_compile_time() {
        for (file_type, path_type, fields) in [
            ("SInt64", "SInt64", vec!["m_FileID", "m_PathID"]),
            ("int", "SInt64", vec!["m_FileID", "m_FileID"]),
            ("bool", "SInt64", vec!["m_FileID", "m_PathID"]),
            ("int", "SInt64", vec!["m_FileID"]),
        ] {
            let mut nodes = vec![
                super::super::TypeNode::new(0, "Host", "Base"),
                super::super::TypeNode::new(1, "PPtr", "reference"),
            ];
            for (index, name) in fields.into_iter().enumerate() {
                let ty = if index == 0 { file_type } else { path_type };
                nodes.push(super::super::TypeNode::new(2, ty, name));
            }
            assert!(TypeTree::new(nodes).is_err());
        }
    }
}
