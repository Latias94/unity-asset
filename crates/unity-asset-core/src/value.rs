//! Compact dynamic Unity value representation and typed numeric arrays.

use indexmap::IndexMap;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// Compact homogeneous primitive array used on hot binary paths (meshes, curves, weights, raw buffers).
///
/// Storing 1M `f32` values in `TypedArray::F32` takes ~3.81 MiB instead of ~68.66 MiB in `Vec<UnityValue>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TypedArray {
    Bool(Vec<bool>),
    I8(Vec<i8>),
    U8(Vec<u8>),
    I16(Vec<i16>),
    U16(Vec<u16>),
    I32(Vec<i32>),
    U32(Vec<u32>),
    I64(Vec<i64>),
    U64(Vec<u64>),
    F32(Vec<f32>),
    F64(Vec<f64>),
}

impl TypedArray {
    pub fn len(&self) -> usize {
        match self {
            Self::Bool(v) => v.len(),
            Self::I8(v) => v.len(),
            Self::U8(v) => v.len(),
            Self::I16(v) => v.len(),
            Self::U16(v) => v.len(),
            Self::I32(v) => v.len(),
            Self::U32(v) => v.len(),
            Self::I64(v) => v.len(),
            Self::U64(v) => v.len(),
            Self::F32(v) => v.len(),
            Self::F64(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Bool(_) => "bool[]",
            Self::I8(_) => "i8[]",
            Self::U8(_) => "u8[]",
            Self::I16(_) => "i16[]",
            Self::U16(_) => "u16[]",
            Self::I32(_) => "i32[]",
            Self::U32(_) => "u32[]",
            Self::I64(_) => "i64[]",
            Self::U64(_) => "u64[]",
            Self::F32(_) => "f32[]",
            Self::F64(_) => "f64[]",
        }
    }

    /// Materialize elements as `Vec<UnityValue>` when callers explicitly request generic values.
    pub fn to_unity_values(&self) -> Vec<UnityValue> {
        match self {
            Self::Bool(v) => v.iter().copied().map(UnityValue::Bool).collect(),
            Self::I8(v) => v.iter().map(|&x| UnityValue::Int(i64::from(x))).collect(),
            Self::U8(v) => v.iter().map(|&x| UnityValue::UInt(u64::from(x))).collect(),
            Self::I16(v) => v.iter().map(|&x| UnityValue::Int(i64::from(x))).collect(),
            Self::U16(v) => v.iter().map(|&x| UnityValue::UInt(u64::from(x))).collect(),
            Self::I32(v) => v.iter().map(|&x| UnityValue::Int(i64::from(x))).collect(),
            Self::U32(v) => v.iter().map(|&x| UnityValue::UInt(u64::from(x))).collect(),
            Self::I64(v) => v.iter().copied().map(UnityValue::Int).collect(),
            Self::U64(v) => v.iter().copied().map(UnityValue::UInt).collect(),
            Self::F32(v) => v.iter().map(|&x| UnityValue::Float(f64::from(x))).collect(),
            Self::F64(v) => v.iter().copied().map(UnityValue::Float).collect(),
        }
    }
}

/// Dynamic value representing a Unity YAML or binary TypeTree field.
///
/// Heap-heavy variants (`Object`, `TypedArray`) are boxed to keep inline enum size compact (`<= 32` bytes).
#[derive(Debug, Clone, PartialEq)]
pub enum UnityValue {
    Null,
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    String(String),
    Bytes(Vec<u8>),
    TypedArray(Box<TypedArray>),
    Array(Vec<UnityValue>),
    Object(Box<IndexMap<String, UnityValue>>),
}

// Compile-time mechanical gate: prevent enum bloat regression (previously 72 bytes).
const _: () = assert!(std::mem::size_of::<UnityValue>() <= 32);

impl UnityValue {
    pub fn object(map: IndexMap<String, UnityValue>) -> Self {
        Self::Object(Box::new(map))
    }

    pub fn empty_object() -> Self {
        Self::Object(Box::new(IndexMap::new()))
    }

    pub fn typed_array(arr: TypedArray) -> Self {
        Self::TypedArray(Box::new(arr))
    }

    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Bool(_) => "bool",
            Self::Int(_) => "i64",
            Self::UInt(_) => "u64",
            Self::Float(_) => "f64",
            Self::String(_) => "string",
            Self::Bytes(_) => "bytes",
            Self::TypedArray(arr) => arr.kind_name(),
            Self::Array(_) => "array",
            Self::Object(_) => "object",
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(i) => Some(*i),
            Self::UInt(u) => i64::try_from(*u).ok(),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::UInt(u) => Some(*u),
            Self::Int(i) => u64::try_from(*i).ok(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(f) => Some(*f),
            Self::Int(i) => Some(*i as f64),
            Self::UInt(u) => Some(*u as f64),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(b) => Some(b.as_slice()),
            Self::TypedArray(arr) => match arr.as_ref() {
                TypedArray::U8(b) => Some(b.as_slice()),
                _ => None,
            },
            Self::String(s) => Some(s.as_bytes()),
            _ => None,
        }
    }

    /// Strict byte-buffer accessor (does not coerce `String`).
    pub fn as_raw_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(b) => Some(b.as_slice()),
            Self::TypedArray(arr) => match arr.as_ref() {
                TypedArray::U8(b) => Some(b.as_slice()),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn as_typed_array(&self) -> Option<&TypedArray> {
        match self {
            Self::TypedArray(arr) => Some(arr.as_ref()),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[UnityValue]> {
        match self {
            Self::Array(arr) => Some(arr.as_slice()),
            _ => None,
        }
    }

    pub fn as_array_mut(&mut self) -> Option<&mut Vec<UnityValue>> {
        match self {
            Self::Array(arr) => Some(arr),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&IndexMap<String, UnityValue>> {
        match self {
            Self::Object(map) => Some(map.as_ref()),
            _ => None,
        }
    }

    pub fn as_object_mut(&mut self) -> Option<&mut IndexMap<String, UnityValue>> {
        match self {
            Self::Object(map) => Some(map.as_mut()),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&UnityValue> {
        self.as_object()?.get(key)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut UnityValue> {
        self.as_object_mut()?.get_mut(key)
    }

    /// Read a nested value using a dot/index path such as `"m_RD.texture.m_PathID"` or `"m_Items[0].name"`.
    pub fn get_path(&self, path: &str) -> Option<&UnityValue> {
        if path.is_empty() {
            return Some(self);
        }
        self.walk(&parse_path_segments(path)?)
    }
    pub(crate) fn walk(&self, segments: &[PathSeg<'_>]) -> Option<&UnityValue> {
        let mut cur = self;
        for &seg in segments {
            cur = match seg {
                PathSeg::Key(k) => cur.as_object()?.get(k)?,
                PathSeg::Index(idx) => cur.as_array()?.get(idx)?,
            };
        }
        Some(cur)
    }

    /// Mutable reference to a nested value using a dot/index path.
    pub fn get_path_mut(&mut self, path: &str) -> Option<&mut UnityValue> {
        if path.is_empty() {
            return Some(self);
        }
        self.walk_mut(&parse_path_segments(path)?)
    }
    pub(crate) fn walk_mut(&mut self, segments: &[PathSeg<'_>]) -> Option<&mut UnityValue> {
        let mut cur = self;
        for &seg in segments {
            cur = match seg {
                PathSeg::Key(k) => cur.as_object_mut()?.get_mut(k)?,
                PathSeg::Index(idx) => cur.as_array_mut()?.get_mut(idx)?,
            };
        }
        Some(cur)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PathSeg<'a> {
    Key(&'a str),
    Index(usize),
}

pub(crate) fn parse_path_segments(path: &str) -> Option<Vec<PathSeg<'_>>> {
    let mut out = Vec::new();
    for part in path.split('.') {
        let mut rest = part;
        if let Some(bracket) = rest.find('[') {
            if bracket > 0 {
                out.push(PathSeg::Key(&rest[..bracket]));
            }
            rest = &rest[bracket..];
            while !rest.is_empty() {
                if !rest.starts_with('[') {
                    return None;
                }
                let end = rest.find(']')?;
                let idx_str = &rest[1..end];
                let idx = idx_str.parse::<usize>().ok()?;
                out.push(PathSeg::Index(idx));
                rest = &rest[end + 1..];
            }
        } else {
            out.push(PathSeg::Key(rest));
        }
    }
    Some(out)
}

impl fmt::Display for UnityValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => write!(f, "null"),
            Self::Bool(b) => write!(f, "{b}"),
            Self::Int(i) => write!(f, "{i}"),
            Self::UInt(u) => write!(f, "{u}"),
            Self::Float(fl) => write!(f, "{fl}"),
            Self::String(s) => write!(f, "{s}"),
            Self::Bytes(b) => write!(f, "<bytes len={}>", b.len()),
            Self::TypedArray(arr) => write!(f, "<{} len={}>", arr.kind_name(), arr.len()),
            Self::Array(arr) => {
                write!(f, "[")?;
                for (i, item) in arr.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{item}")?;
                }
                write!(f, "]")
            }
            Self::Object(obj) => {
                write!(f, "{{")?;
                for (i, (k, v)) in obj.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{k}: {v}")?;
                }
                write!(f, "}}")
            }
        }
    }
}

/// Lossy human-friendly JSON projection for `Serialize`, preserving `Bytes` via `serde_bytes`
/// for binary formats and emitting JSON-compatible numbers/arrays/maps for text formats.
impl Serialize for UnityValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Bool(b) => serializer.serialize_bool(*b),
            Self::Int(i) => serializer.serialize_i64(*i),
            Self::UInt(u) => serializer.serialize_u64(*u),
            Self::Float(f) => serializer.serialize_f64(*f),
            Self::String(s) => serializer.serialize_str(s),
            Self::Bytes(b) => serde_bytes::serialize(b, serializer),
            Self::TypedArray(arr) => match arr.as_ref() {
                TypedArray::Bool(v) => v.serialize(serializer),
                TypedArray::I8(v) => v.serialize(serializer),
                TypedArray::U8(v) => serde_bytes::serialize(v, serializer),
                TypedArray::I16(v) => v.serialize(serializer),
                TypedArray::U16(v) => v.serialize(serializer),
                TypedArray::I32(v) => v.serialize(serializer),
                TypedArray::U32(v) => v.serialize(serializer),
                TypedArray::I64(v) => v.serialize(serializer),
                TypedArray::U64(v) => v.serialize(serializer),
                TypedArray::F32(v) => v.serialize(serializer),
                TypedArray::F64(v) => v.serialize(serializer),
            },
            Self::Array(arr) => arr.serialize(serializer),
            Self::Object(obj) => {
                let mut map = serializer.serialize_map(Some(obj.len()))?;
                for (k, v) in obj.iter() {
                    map.serialize_entry(k, v)?;
                }
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for UnityValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct UnityValueVisitor;

        impl<'de> serde::de::Visitor<'de> for UnityValueVisitor {
            type Value = UnityValue;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any valid UnityValue")
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(UnityValue::Null)
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(UnityValue::Null)
            }

            fn visit_some<D: Deserializer<'de>>(
                self,
                deserializer: D,
            ) -> Result<Self::Value, D::Error> {
                UnityValue::deserialize(deserializer)
            }

            fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
                Ok(UnityValue::Bool(v))
            }

            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                Ok(UnityValue::Int(v))
            }

            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                if let Ok(i) = i64::try_from(v) {
                    Ok(UnityValue::Int(i))
                } else {
                    Ok(UnityValue::UInt(v))
                }
            }

            fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
                Ok(UnityValue::Float(v))
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(UnityValue::String(v.to_owned()))
            }

            fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
                Ok(UnityValue::String(v))
            }

            fn visit_bytes<E>(self, v: &[u8]) -> Result<Self::Value, E> {
                Ok(UnityValue::Bytes(v.to_vec()))
            }

            fn visit_byte_buf<E>(self, v: Vec<u8>) -> Result<Self::Value, E> {
                Ok(UnityValue::Bytes(v))
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let mut out = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(4096));
                while let Some(elem) = seq.next_element()? {
                    out.push(elem);
                }
                Ok(UnityValue::Array(out))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut out = IndexMap::with_capacity(map.size_hint().unwrap_or(0).min(4096));
                while let Some((k, v)) = map.next_entry::<String, UnityValue>()? {
                    out.insert(k, v);
                }
                Ok(UnityValue::Object(Box::new(out)))
            }
        }

        deserializer.deserialize_any(UnityValueVisitor)
    }
}

impl From<bool> for UnityValue {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}
impl From<i8> for UnityValue {
    fn from(v: i8) -> Self {
        Self::Int(i64::from(v))
    }
}
impl From<i16> for UnityValue {
    fn from(v: i16) -> Self {
        Self::Int(i64::from(v))
    }
}
impl From<i32> for UnityValue {
    fn from(v: i32) -> Self {
        Self::Int(i64::from(v))
    }
}
impl From<i64> for UnityValue {
    fn from(v: i64) -> Self {
        Self::Int(v)
    }
}
impl From<u8> for UnityValue {
    fn from(v: u8) -> Self {
        Self::UInt(u64::from(v))
    }
}
impl From<u16> for UnityValue {
    fn from(v: u16) -> Self {
        Self::UInt(u64::from(v))
    }
}
impl From<u32> for UnityValue {
    fn from(v: u32) -> Self {
        Self::UInt(u64::from(v))
    }
}
impl From<u64> for UnityValue {
    fn from(v: u64) -> Self {
        Self::UInt(v)
    }
}
impl From<f32> for UnityValue {
    fn from(v: f32) -> Self {
        Self::Float(f64::from(v))
    }
}
impl From<f64> for UnityValue {
    fn from(v: f64) -> Self {
        Self::Float(v)
    }
}
impl From<String> for UnityValue {
    fn from(v: String) -> Self {
        Self::String(v)
    }
}
impl From<&str> for UnityValue {
    fn from(v: &str) -> Self {
        Self::String(v.to_owned())
    }
}
impl From<Vec<u8>> for UnityValue {
    fn from(v: Vec<u8>) -> Self {
        Self::Bytes(v)
    }
}
impl From<TypedArray> for UnityValue {
    fn from(v: TypedArray) -> Self {
        Self::TypedArray(Box::new(v))
    }
}
impl From<Vec<UnityValue>> for UnityValue {
    fn from(v: Vec<UnityValue>) -> Self {
        Self::Array(v)
    }
}
impl From<IndexMap<String, UnityValue>> for UnityValue {
    fn from(v: IndexMap<String, UnityValue>) -> Self {
        Self::Object(Box::new(v))
    }
}
