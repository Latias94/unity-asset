//! Format-agnostic Unity object property container.

use crate::identity::ClassId;
use crate::value::{PathSeg, UnityValue, parse_path_segments};
use indexmap::IndexMap;
use std::fmt;

/// A Unity object's class identity and ordered property map.
///
/// Format-specific metadata (YAML anchor/`stripped`, binary `PathId`/offsets) is owned by
/// the format crates (`unity-asset-yaml` / `unity-asset-binary`), keeping `UnityClass` clean.
#[derive(Debug, Clone, PartialEq)]
pub struct UnityClass {
    pub class_id: ClassId,
    pub class_name: String,
    properties: IndexMap<String, UnityValue>,
}

impl UnityClass {
    pub fn new(class_id: impl Into<ClassId>, class_name: impl Into<String>) -> Self {
        Self {
            class_id: class_id.into(),
            class_name: class_name.into(),
            properties: IndexMap::new(),
        }
    }

    pub fn with_properties(
        class_id: impl Into<ClassId>,
        class_name: impl Into<String>,
        properties: IndexMap<String, UnityValue>,
    ) -> Self {
        Self {
            class_id: class_id.into(),
            class_name: class_name.into(),
            properties,
        }
    }

    pub fn get(&self, key: &str) -> Option<&UnityValue> {
        self.properties.get(key)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut UnityValue> {
        self.properties.get_mut(key)
    }

    pub fn set(&mut self, key: impl Into<String>, value: impl Into<UnityValue>) {
        self.properties.insert(key.into(), value.into());
    }

    pub fn remove(&mut self, key: &str) -> Option<UnityValue> {
        self.properties.shift_remove(key)
    }

    pub fn has_property(&self, key: &str) -> bool {
        self.properties.contains_key(key)
    }

    pub fn properties(&self) -> &IndexMap<String, UnityValue> {
        &self.properties
    }

    pub fn properties_mut(&mut self) -> &mut IndexMap<String, UnityValue> {
        &mut self.properties
    }

    pub fn into_properties(self) -> IndexMap<String, UnityValue> {
        self.properties
    }

    pub fn name(&self) -> Option<&str> {
        self.properties
            .get("m_Name")
            .or_else(|| self.properties.get("name"))
            .and_then(UnityValue::as_str)
    }

    /// Read a nested value by dot/index path (e.g. `"m_StreamData.path"` or `"m_Component[0].component.fileID"`).
    pub fn get_path(&self, path: &str) -> Option<&UnityValue> {
        let segments = parse_path_segments(path)?;
        let (PathSeg::Key(key), rest) = segments.split_first()? else {
            return None;
        };
        self.properties.get(*key)?.walk(rest)
    }
    /// Mutable reference to a nested value by dot/index path.
    pub fn get_path_mut(&mut self, path: &str) -> Option<&mut UnityValue> {
        let segments = parse_path_segments(path)?;
        let (PathSeg::Key(key), rest) = segments.split_first()? else {
            return None;
        };
        self.properties.get_mut(*key)?.walk_mut(rest)
    }
}

impl fmt::Display for UnityClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}({})", self.class_name, self.class_id)
    }
}
