//! Streaming metadata and reference extraction. Memory is proportional to
//! nesting depth and the current object's output, independent of file size.

use crate::{ClassId, Guid, PathId, Result, ScalarStyle, UnityAssetError, YamlRef, header, parse};
use granit_parser::Event;
use std::{borrow::Cow, fmt::Write};
use std::{collections::HashMap, ops::Range};
use unity_asset_core::class_name;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScannedRef {
    /// Relative to the class properties, using core dot/index syntax.
    pub path: String,
    /// One-based source line where the reference mapping starts.
    pub line: usize,
    pub reference: YamlRef,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScannedEntry {
    pub class_id: ClassId,
    pub class_name: String,
    pub file_id: PathId,
    pub stripped: bool,
    pub line: usize,
    pub name: Option<String>,
    pub tag: Option<String>,
    pub script_guid: Option<Guid>,
    pub game_object: Option<PathId>,
    pub father: Option<PathId>,
    pub children: Vec<PathId>,
    pub components: Vec<PathId>,
    pub references: Vec<ScannedRef>,
}

pub struct YamlScanner;
impl YamlScanner {
    pub fn iter(source: &str) -> impl Iterator<Item = Result<ScannedEntry>> + '_ {
        header::split(source)
            .1
            .map(|section| scan_section(section?))
    }
    pub fn scan(source: &str) -> Result<Vec<ScannedEntry>> {
        Self::iter(source).collect()
    }
    pub fn scan_bytes(bytes: &[u8]) -> Result<Vec<ScannedEntry>> {
        Self::scan(std::str::from_utf8(bytes).map_err(|e| UnityAssetError::format(e.to_string()))?)
    }
}

#[derive(Default)]
struct Candidate {
    file_id: Option<PathId>,
    guid: Option<Option<Guid>>,
    asset_type: Option<Option<i32>>,
}
impl Candidate {
    // Distinguish absent optional members from present but invalid ones, as
    // YamlRef::from_unity_value does. Irrelevant scalar values stay borrowed.
    fn field(&mut self, key: &str, scalar: Option<(&str, ScalarStyle)>) {
        let integer = || {
            let (s, style) = scalar?;
            if !style.is_plain() {
                return None;
            }
            parse::plain_value(s)?.as_i64()
        };
        match key {
            "fileID" => self.file_id = integer().map(PathId),
            "guid" => self.guid = Some(scalar.and_then(|(text, _)| Guid::from_hex(text).ok())),
            "type" => self.asset_type = Some(integer().and_then(|n| n.try_into().ok())),
            _ => {}
        }
    }
    fn reference(self) -> Option<YamlRef> {
        Some(YamlRef {
            file_id: self.file_id?,
            guid: match self.guid {
                Some(g) => Some(g?),
                None => None,
            },
            asset_type: match self.asset_type {
                Some(t) => Some(t?),
                None => None,
            },
        })
    }
}

enum Container<'a> {
    Mapping {
        key: Option<Cow<'a, str>>,
        candidate: Candidate,
        // Only collection values that emitted references need tracking.
        emitted: HashMap<Cow<'a, str>, Range<usize>>,
    },
    Sequence {
        index: usize,
    },
}
struct Frame<'a> {
    container: Container<'a>,
    line: usize,
    parent_len: usize,
    field: Option<(Cow<'a, str>, usize)>,
}

#[derive(Default)]
struct Metadata {
    name: Option<String>,
    tag: Option<String>,
}
impl Metadata {
    fn field(&mut self, key: &str, text: Option<&str>) {
        match key {
            "m_Name" => self.name = text.map(str::to_owned),
            "m_TagString" => self.tag = text.map(str::to_owned),
            _ => {}
        }
    }
}

fn scan_section(section: header::Section<'_>) -> Result<ScannedEntry> {
    let mut out = ScannedEntry {
        line: section.body_line,
        ..Default::default()
    };
    if let Some(h) = &section.header {
        out.file_id = h.file_id;
        out.stripped = h.stripped;
        out.line = h.line;
    }
    let mut stack = Vec::<Frame>::new();
    let mut shadowed = Vec::new();
    let mut path = String::new();
    let mut root_keys = 0;
    let mut wrapper = None;
    let mut flat = Metadata::default();
    let mut nested = Metadata::default();
    let mut seen_root = false;
    for result in parse::events(&section) {
        let parse::Token { event, line, .. } = result?;
        if matches!(event, Event::MappingEnd { .. } | Event::SequenceEnd { .. }) {
            let frame = stack
                .pop()
                .ok_or_else(|| UnityAssetError::format("unmatched collection end"))?;
            if let Container::Mapping { candidate, .. } = frame.container
                && let Some(reference) = candidate.reference()
            {
                out.references.push(ScannedRef {
                    path: path.clone(),
                    line: frame.line,
                    reference,
                });
            }
            if let Some((field, start)) = frame.field
                && start < out.references.len()
                && let Some(Container::Mapping { emitted, .. }) =
                    stack.last_mut().map(|f| &mut f.container)
            {
                emitted.insert(field, start..out.references.len());
            }
            path.truncate(frame.parent_len);
            continue;
        }
        let parent_len = path.len();
        let mut parent_field = None;
        let depth = stack.len();
        match stack.last_mut().map(|f| &mut f.container) {
            None => {
                if seen_root || !matches!(event, Event::MappingStart { .. }) {
                    return Err(UnityAssetError::format(format!(
                        "expected Unity mapping at line {line}"
                    )));
                }
                seen_root = true;
            }
            Some(Container::Sequence { index }) => {
                write!(path, "[{index}]").unwrap();
                *index += 1;
            }
            Some(Container::Mapping {
                key,
                candidate,
                emitted,
            }) => {
                let Some(field) = key.take() else {
                    let Event::Scalar { style, value, .. } = event else {
                        return Err(UnityAssetError::unsupported("non-scalar Unity mapping key"));
                    };
                    *key = Some(if style.is_omitted() {
                        Cow::Borrowed("")
                    } else {
                        value
                    });
                    continue;
                };
                if depth == 1 {
                    root_keys += 1;
                    if root_keys == 1 && matches!(event, Event::MappingStart { .. }) {
                        wrapper = Some(field.clone());
                    }
                }
                let scalar = if let Event::Scalar { value, style, .. } = &event {
                    let text = if style.is_omitted() {
                        ""
                    } else {
                        value.as_ref()
                    };
                    Some((text, *style))
                } else {
                    None
                };
                if let Some(range) = emitted.remove(&field) {
                    shadowed.push(range);
                }
                if depth == 1 {
                    flat.field(&field, scalar.map(|s| s.0));
                } else if depth == 2 && root_keys == 1 {
                    nested.field(&field, scalar.map(|s| s.0));
                }
                candidate.field(&field, scalar);
                if scalar.is_some() {
                    continue;
                }
                if depth > 1 {
                    path.push('.');
                }
                path.push_str(&field);
                parent_field = Some((field, out.references.len()));
            }
        }
        let container = match event {
            Event::MappingStart { .. } => Container::Mapping {
                key: None,
                candidate: Candidate::default(),
                emitted: HashMap::new(),
            },
            Event::SequenceStart { .. } => Container::Sequence { index: 0 },
            _ => {
                path.truncate(parent_len);
                continue;
            }
        };
        stack.push(Frame {
            container,
            line,
            parent_len,
            field: parent_field,
        });
    }
    if !seen_root {
        return Err(UnityAssetError::format(format!(
            "missing body at line {}",
            section.body_line
        )));
    }
    // Keep indices stable until all ancestors have finished. Derive hierarchy
    // and script metadata only from the surviving references.
    if !shadowed.is_empty() {
        let mut keep = vec![true; out.references.len()];
        for range in shadowed {
            keep[range].fill(false);
        }
        let mut keep = keep.into_iter();
        out.references.retain(|_| keep.next().unwrap());
    }
    let candidate = wrapper.as_deref().filter(|_| root_keys == 1);
    let meta = if let Some((id, name)) = parse::class_wrapper(&section, candidate)? {
        out.class_id = id;
        for r in &mut out.references {
            let prefix = if r.path == name {
                name.len()
            } else {
                name.len() + 1
            };
            r.path.drain(..prefix);
        }
        out.class_name = name.to_owned();
        nested
    } else {
        out.class_name = class_name(0).unwrap_or("Object").to_owned();
        flat
    };
    out.name = meta.name;
    out.tag = meta.tag;
    for occurrence in &out.references {
        let r = occurrence.reference;
        match occurrence.path.as_str() {
            "m_Script" => out.script_guid = r.guid,
            "m_GameObject" => out.game_object = Some(r.file_id),
            "m_Father" => out.father = Some(r.file_id),
            p if indexed(p, "m_Children[", "]") => out.children.push(r.file_id),
            p if indexed(p, "m_Component[", "].component") || indexed(p, "m_Component[", "]") => {
                out.components.push(r.file_id)
            }
            _ => {}
        }
    }
    Ok(out)
}
fn indexed(path: &str, prefix: &str, suffix: &str) -> bool {
    path.strip_prefix(prefix)
        .and_then(|p| p.strip_suffix(suffix))
        .is_some_and(|s| s.parse::<usize>().is_ok())
}
