//! Owned source, immutable original syntax and editable Unity projections.

use crate::{
    ClassId, DocumentHeader, FileHeader, LineEnding, PathId, Result, UnityAssetError, UnityClass,
    UnityValue, YamlLimits, YamlNode, YamlWarning, header, parse, patch::PatchWriter,
};
use std::{fs, ops::Range, path::Path, str::FromStr};
use unity_asset_core::class_name;

#[derive(Debug, Clone)]
pub struct YamlEntry {
    pub header: Option<DocumentHeader>,
    pub class: UnityClass,
    pub stripped: bool,
    pub anchor: PathId,
    pub extra_header: String,
    pub source_range: Range<usize>,
    pub root: Option<YamlNode>,
    pub(crate) body_offset: usize,
    pub(crate) wrapped: bool,
    pub(crate) dirty: bool,
}

impl YamlEntry {
    pub fn new(anchor: impl Into<PathId>, class: UnityClass) -> Self {
        Self {
            header: None,
            class,
            anchor: anchor.into(),
            stripped: false,
            extra_header: String::new(),
            source_range: 0..0,
            root: None,
            body_offset: 0,
            wrapped: true,
            dirty: true,
        }
    }
    pub fn with_stripped(mut self, stripped: bool) -> Self {
        self.stripped = stripped;
        self
    }

    fn load(
        source: &str,
        section: header::Section<'_>,
        warnings: &mut Vec<YamlWarning>,
        limits: YamlLimits,
    ) -> Result<Self> {
        let root = parse::tree(source, &section, limits)?;
        let fields = root.fields().ok_or_else(|| {
            UnityAssetError::format(format!("expected Unity mapping at line {}", root.line))
        })?;
        let candidate = match fields {
            [(key, value)] if value.fields().is_some() => key.text(),
            _ => None,
        };
        let wrapper = parse::class_wrapper(&section, candidate)?;
        let (id, name) = wrapper.unwrap_or_else(|| (ClassId(0), class_name(0).unwrap_or("Object")));
        let header = section.header;
        let properties = if wrapper.is_some() {
            &fields[0].1
        } else {
            &root
        };
        let UnityValue::Object(map) = properties.project(warnings) else {
            unreachable!()
        };
        Ok(Self {
            class: UnityClass::with_properties(id, name, *map),
            wrapped: wrapper.is_some(),
            anchor: header.as_ref().map_or(PathId::NULL, |h| h.file_id),
            stripped: header.as_ref().is_some_and(|h| h.stripped),
            extra_header: header
                .as_ref()
                .map(|h| source[h.extra.clone()].to_owned())
                .unwrap_or_default(),
            header,
            source_range: section.range,
            body_offset: section.body_offset,
            root: Some(root),
            dirty: false,
        })
    }

    /// The original syntax remains stable across edits, including removal of fields.
    pub fn properties_node(&self) -> Option<&YamlNode> {
        let root = self.root.as_ref()?;
        if self.wrapped {
            Some(&root.fields()?.first()?.1)
        } else {
            Some(root)
        }
    }
    pub fn field_span(&self, path: &str) -> Option<Range<usize>> {
        Some(self.properties_node()?.get_path(path)?.span.clone())
    }
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }
}

#[derive(Clone, Debug, Default)]
pub struct YamlDocument {
    source: String,
    preamble: Range<usize>,
    entries: Vec<YamlEntry>,
    warnings: Vec<YamlWarning>,
    pub has_bom: bool,
    pub line_ending: LineEnding,
}

impl YamlDocument {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn parse(source: &str) -> Result<Self> {
        Self::parse_with_limits(source, YamlLimits::default())
    }
    pub fn parse_with_limits(source: &str, limits: YamlLimits) -> Result<Self> {
        Self::from_string_with_limits(source.to_owned(), limits)
    }
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        Self::from_bytes_with_limits(bytes, YamlLimits::default())
    }
    pub fn from_bytes_with_limits(bytes: &[u8], limits: YamlLimits) -> Result<Self> {
        Self::parse_with_limits(
            std::str::from_utf8(bytes).map_err(|e| UnityAssetError::format(e.to_string()))?,
            limits,
        )
    }
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        Self::load_with_limits(path, YamlLimits::default())
    }
    pub fn load_with_limits(path: impl AsRef<Path>, limits: YamlLimits) -> Result<Self> {
        Self::from_string_with_limits(fs::read_to_string(path)?, limits)
    }
    pub fn from_string(source: String) -> Result<Self> {
        Self::from_string_with_limits(source, YamlLimits::default())
    }
    pub fn from_string_with_limits(source: String, limits: YamlLimits) -> Result<Self> {
        if source.len() > limits.max_output_bytes {
            return Err(UnityAssetError::limit_exceeded(
                "YAML input bytes",
                source.len() as u64,
                limits.max_output_bytes as u64,
            ));
        }
        let (file, sections) = header::split(&source);
        let start = if file.has_bom { 3 } else { 0 };
        let mut warnings = Vec::new();
        let entries = sections
            .map(|s| YamlEntry::load(&source, s?, &mut warnings, limits))
            .collect::<Result<_>>()?;
        Ok(Self {
            has_bom: file.has_bom,
            line_ending: file.line_ending,
            preamble: start..start + file.preamble.len(),
            source,
            entries,
            warnings,
        })
    }
    pub fn header(&self) -> FileHeader<'_> {
        FileHeader {
            has_bom: self.has_bom,
            line_ending: self.line_ending,
            preamble: &self.source[self.preamble.clone()],
        }
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn warnings(&self) -> &[YamlWarning] {
        &self.warnings
    }
    pub fn anchor_diagnostics(&self) -> Vec<YamlWarning> {
        header::anchor_diagnostics(&self.source)
    }
    pub fn entries(&self) -> &[YamlEntry] {
        &self.entries
    }
    pub fn get(&self, id: impl Into<PathId>) -> Option<&YamlEntry> {
        let id = id.into();
        self.entries.iter().find(|entry| entry.anchor == id)
    }
    pub fn by_class_id(&self, id: impl Into<ClassId>) -> impl Iterator<Item = &YamlEntry> {
        let id = id.into();
        self.entries
            .iter()
            .filter(move |entry| entry.class.class_id == id)
    }
    pub fn by_class_name(&self, name: &str) -> impl Iterator<Item = &YamlEntry> {
        self.entries
            .iter()
            .filter(move |entry| entry.class.class_name == name)
    }
    pub fn filter(
        &self,
        mut predicate: impl FnMut(&UnityClass) -> bool,
    ) -> impl Iterator<Item = &YamlEntry> {
        self.entries
            .iter()
            .filter(move |entry| predicate(&entry.class))
    }
    fn entry_mut(&mut self, id: PathId) -> Result<&mut YamlEntry> {
        self.entries
            .iter_mut()
            .find(|entry| entry.anchor == id)
            .ok_or_else(|| UnityAssetError::not_found(format!("anchor {id}")))
    }
    /// Insert or replace one top-level field. Keys are literal here, including dots.
    pub fn set_field(
        &mut self,
        id: impl Into<PathId>,
        key: impl Into<String>,
        value: impl Into<UnityValue>,
    ) -> Result<()> {
        self.edit_entry(id, |class| class.set(key, value))
    }
    /// Replace an existing value by a core dot/index path. An empty path
    /// segment addresses the empty key, as in "defines." in PlayerSettings.
    pub fn set_path(
        &mut self,
        id: impl Into<PathId>,
        path: &str,
        value: impl Into<UnityValue>,
    ) -> Result<()> {
        let entry = self.entry_mut(id.into())?;
        let field = entry.class.get_path_mut(path);
        *field.ok_or_else(|| UnityAssetError::not_found(path))? = value.into();
        entry.dirty = true;
        Ok(())
    }
    /// Edits are compared against the original syntax once at write time, so
    /// repeated and overlapping changes cannot leave stale patches behind.
    pub fn edit_entry(
        &mut self,
        id: impl Into<PathId>,
        edit: impl FnOnce(&mut UnityClass),
    ) -> Result<()> {
        let entry = self.entry_mut(id.into())?;
        if entry.root.is_some() && entry.header.is_none() {
            // An untagged wrapper derives its ID from its name. A bare map has neither.
            let mut edited = entry.class.clone();
            edit(&mut edited);
            let representable = if entry.wrapped {
                unity_asset_core::class_id_by_name(&edited.class_name) == Some(edited.class_id.0)
            } else {
                edited.class_id == entry.class.class_id
                    && edited.class_name == entry.class.class_name
            };
            if !representable {
                return Err(UnityAssetError::unsupported(
                    "cannot represent class identity in untagged YAML",
                ));
            }
            entry.class = edited;
        } else {
            edit(&mut entry.class);
        }
        entry.dirty = true;
        Ok(())
    }
    pub fn add_entry(&mut self, mut entry: YamlEntry) -> Result<()> {
        if self.get(entry.anchor).is_some() {
            return Err(UnityAssetError::conflict(format!(
                "duplicate anchor {}",
                entry.anchor
            )));
        }
        // A cloned entry may carry ranges into a different source file.
        entry.root = None;
        entry.header = None;
        entry.source_range = 0..0;
        entry.body_offset = 0;
        entry.wrapped = true;
        entry.dirty = true;
        self.entries.push(entry);
        Ok(())
    }
    pub fn remove_entry(&mut self, id: impl Into<PathId>) -> Option<YamlEntry> {
        let id = id.into();
        let index = self.entries.iter().position(|e| e.anchor == id)?;
        Some(self.entries.remove(index))
    }
    pub fn to_yaml_string(&self) -> String {
        self.try_to_yaml_string(YamlLimits::default())
            .expect("YAML output exceeds configured limits")
    }
    pub fn try_to_yaml_string(&self, limits: YamlLimits) -> Result<String> {
        PatchWriter::try_write(self, limits)
    }
    pub fn save(&self, path: impl AsRef<Path>) -> Result<()> {
        Ok(fs::write(path, self.to_yaml_string())?)
    }
    pub fn try_write_to(&self, path: impl AsRef<Path>, limits: YamlLimits) -> Result<()> {
        fs::write(path, self.try_to_yaml_string(limits)?)?;
        Ok(())
    }
}

impl FromStr for YamlDocument {
    type Err = UnityAssetError;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}
