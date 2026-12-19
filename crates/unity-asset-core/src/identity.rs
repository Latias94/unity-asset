//! Strongly-typed Unity object identities and reference primitives.

use crate::class_ids::class_name;
use crate::error::{Result, UnityAssetError};
use crate::value::UnityValue;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// Numeric Unity ClassID (e.g. `1` = `GameObject`, `28` = `Texture2D`, `114` = `MonoBehaviour`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct ClassId(pub i32);

impl ClassId {
    pub const fn new(id: i32) -> Self {
        Self(id)
    }

    pub const fn as_i32(self) -> i32 {
        self.0
    }

    pub fn name(self) -> Option<&'static str> {
        class_name(self.0)
    }
}

impl From<i32> for ClassId {
    fn from(v: i32) -> Self {
        Self(v)
    }
}

impl fmt::Display for ClassId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Signed 64-bit Unity object PathID / YAML fileID.
///
/// Commercial Unity bundles routinely use negative 64-bit `path_id` values;
/// only `0` represents a null reference.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct PathId(pub i64);

impl PathId {
    pub const NULL: Self = Self(0);

    pub const fn new(id: i64) -> Self {
        Self(id)
    }

    pub const fn as_i64(self) -> i64 {
        self.0
    }

    pub const fn is_null(self) -> bool {
        self.0 == 0
    }
}

impl From<i64> for PathId {
    fn from(v: i64) -> Self {
        Self(v)
    }
}

impl fmt::Display for PathId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// 128-bit MonoBehaviour script type hash (`m_ScriptID` / Hash128).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct ScriptId(pub [u8; 16]);

impl ScriptId {
    pub const ZERO: Self = Self([0u8; 16]);

    pub const fn is_zero(self) -> bool {
        u128::from_ne_bytes(self.0) == 0
    }

    pub fn to_hex(self) -> String {
        encode_hex_16(&self.0)
    }

    pub fn from_hex(s: &str) -> Result<Self> {
        decode_hex_16(s).map(Self)
    }
}

impl fmt::Display for ScriptId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl FromStr for ScriptId {
    type Err = UnityAssetError;

    fn from_str(s: &str) -> Result<Self> {
        Self::from_hex(s)
    }
}

/// 128-bit Unity asset GUID (32 lowercase hex chars in `.meta` and YAML references).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct Guid(pub [u8; 16]);

impl Guid {
    pub const ZERO: Self = Self([0u8; 16]);

    pub const fn is_zero(self) -> bool {
        u128::from_ne_bytes(self.0) == 0
    }

    pub fn to_hex(self) -> String {
        encode_hex_16(&self.0)
    }

    pub fn from_hex(s: &str) -> Result<Self> {
        decode_hex_16(s).map(Self)
    }
}

impl fmt::Display for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl FromStr for Guid {
    type Err = UnityAssetError;

    fn from_str(s: &str) -> Result<Self> {
        Self::from_hex(s)
    }
}

/// Canonical binary Unity `PPtr<T>` reference (`file_id` indexes `externals`, `0` = same file).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct PPtr {
    pub file_id: i32,
    pub path_id: PathId,
}

impl PPtr {
    pub const NULL: Self = Self {
        file_id: 0,
        path_id: PathId::NULL,
    };

    pub const fn new(file_id: i32, path_id: i64) -> Self {
        Self {
            file_id,
            path_id: PathId(path_id),
        }
    }

    pub const fn is_null(self) -> bool {
        self.path_id.is_null()
    }

    pub const fn is_internal(self) -> bool {
        self.file_id == 0 && !self.path_id.is_null()
    }

    /// Decode a `PPtr` from a `UnityValue::Object`, accepting both binary (`m_FileID`/`m_PathID`)
    /// and alternate (`fileID`/`pathID`) key spellings.
    pub fn from_unity_value(value: &UnityValue) -> Option<Self> {
        let obj = value.as_object()?;
        let file_id_val = obj.get("m_FileID").or_else(|| obj.get("fileID"))?;
        let path_id_val = obj.get("m_PathID").or_else(|| obj.get("pathID"))?;
        let file_id = i32::try_from(file_id_val.as_i64()?).ok()?;
        let path_id = path_id_val.as_i64()?;
        Some(Self::new(file_id, path_id))
    }

    /// Encode as a binary-style `{ m_FileID, m_PathID }` `UnityValue::Object`.
    pub fn to_unity_value(self) -> UnityValue {
        let mut map = IndexMap::with_capacity(2);
        map.insert(
            "m_FileID".to_owned(),
            UnityValue::Int(i64::from(self.file_id)),
        );
        map.insert("m_PathID".to_owned(), UnityValue::Int(self.path_id.0));
        UnityValue::object(map)
    }
}

/// Canonical Unity YAML reference (`{fileID: <i64>[, guid: <32-hex>, type: <i32>]}`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct YamlRef {
    pub file_id: PathId,
    pub guid: Option<Guid>,
    pub asset_type: Option<i32>,
}

impl YamlRef {
    pub const NULL: Self = Self {
        file_id: PathId::NULL,
        guid: None,
        asset_type: None,
    };

    pub const fn local(file_id: i64) -> Self {
        Self {
            file_id: PathId(file_id),
            guid: None,
            asset_type: None,
        }
    }

    pub const fn external(file_id: i64, guid: Guid, asset_type: i32) -> Self {
        Self {
            file_id: PathId(file_id),
            guid: Some(guid),
            asset_type: Some(asset_type),
        }
    }

    /// A zero fileID is null even when the YAML includes a GUID.
    pub const fn is_null(self) -> bool {
        self.file_id.is_null()
    }

    pub const fn is_external(self) -> bool {
        !self.is_null() && self.guid.is_some()
    }

    pub fn from_unity_value(value: &UnityValue) -> Option<Self> {
        let obj = value.as_object()?;
        let file_id = obj.get("fileID")?.as_i64()?;
        let guid = match obj.get("guid") {
            Some(UnityValue::String(s)) if !s.is_empty() => Some(Guid::from_hex(s).ok()?),
            Some(_) => return None,
            None => None,
        };
        let asset_type = match obj.get("type") {
            Some(v) => Some(i32::try_from(v.as_i64()?).ok()?),
            None => None,
        };
        Some(Self {
            file_id: PathId(file_id),
            guid,
            asset_type,
        })
    }

    pub fn to_unity_value(self) -> UnityValue {
        let mut map = IndexMap::with_capacity(3);
        map.insert("fileID".to_owned(), UnityValue::Int(self.file_id.0));
        if let Some(guid) = self.guid {
            map.insert("guid".to_owned(), UnityValue::String(guid.to_hex()));
        }
        if let Some(t) = self.asset_type {
            map.insert("type".to_owned(), UnityValue::Int(i64::from(t)));
        }
        UnityValue::object(map)
    }
}

fn encode_hex_16(bytes: &[u8; 16]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(32);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn decode_hex_16(s: &str) -> Result<[u8; 16]> {
    let trimmed = s.trim();
    if trimmed.len() != 32 || !trimmed.is_ascii() {
        return Err(UnityAssetError::format(format!(
            "expected 32 hex chars, got length {}",
            trimmed.len()
        )));
    }
    let bytes = trimmed.as_bytes();
    let mut out = [0u8; 16];
    for i in 0..16 {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(UnityAssetError::format(format!(
            "invalid hex character: 0x{b:02x}"
        ))),
    }
}
