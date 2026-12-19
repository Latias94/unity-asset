//! Source-relative granit events and an ordered concrete syntax tree.

use crate::{
    Result, ScalarStyle, StructureStyle, UnityAssetError, UnityValue, YamlLimits, header::Section,
};
use granit_parser::{Event, Parser};
use indexmap::IndexMap;
use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YamlWarning {
    pub line: usize,
    pub span: Range<usize>,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct YamlNode {
    /// Half-open UTF-8 byte range in the entire original file.
    pub span: Range<usize>,
    pub line: usize,
    pub kind: NodeKind,
}

#[derive(Clone, Debug)]
pub enum NodeKind {
    Scalar {
        style: ScalarStyle,
        value: String,
    },
    Mapping {
        style: StructureStyle,
        fields: Vec<(YamlNode, YamlNode)>,
    },
    Sequence {
        style: StructureStyle,
        items: Vec<YamlNode>,
    },
}

impl YamlNode {
    pub fn raw<'a>(&self, source: &'a str) -> &'a str {
        &source[self.span.clone()]
    }
    pub fn text(&self) -> Option<&str> {
        match &self.kind {
            NodeKind::Scalar { value, .. } => Some(value),
            _ => None,
        }
    }
    pub fn fields(&self) -> Option<&[(Self, Self)]> {
        match &self.kind {
            NodeKind::Mapping { fields, .. } => Some(fields),
            _ => None,
        }
    }
    pub fn get(&self, key: &str) -> Option<&Self> {
        self.fields()?
            .iter()
            .rev()
            .find(|(k, _)| k.text() == Some(key))
            .map(|(_, v)| v)
    }
    pub fn get_path(&self, path: &str) -> Option<&Self> {
        let mut node = self;
        for part in path.split('.') {
            let mut segments = part.split('[');
            node = node.get(segments.next()?)?;
            for index in segments {
                let NodeKind::Sequence { items, .. } = &node.kind else {
                    return None;
                };
                node = items.get(index.strip_suffix(']')?.parse::<usize>().ok()?)?;
            }
        }
        Some(node)
    }
    pub(crate) fn project(&self, warnings: &mut Vec<YamlWarning>) -> UnityValue {
        match &self.kind {
            NodeKind::Scalar { style, value } => {
                resolved(value, *style).unwrap_or_else(|| UnityValue::String(value.clone()))
            }
            NodeKind::Sequence { items, .. } => {
                UnityValue::Array(items.iter().map(|v| v.project(warnings)).collect())
            }
            NodeKind::Mapping { fields, .. } => {
                let mut map = IndexMap::with_capacity(fields.len());
                for (key, node) in fields {
                    let name = key.text().expect("scalar keys validated by parser");
                    if map
                        .insert(name.to_owned(), node.project(warnings))
                        .is_some()
                    {
                        warnings.push(YamlWarning {
                            line: key.line,
                            span: key.span.clone(),
                            message: format!("duplicate key {name:?}, using the last value"),
                        });
                    }
                }
                UnityValue::object(map)
            }
        }
    }
}

// None means the original string. Patch comparisons can then borrow large blobs.
pub(crate) fn resolved(text: &str, style: ScalarStyle) -> Option<UnityValue> {
    if style.is_plain() {
        plain_value(text)
    } else {
        None
    }
}

// Resolve decimal integers before considering floats. A failed integer parse
// must never silently round an identifier through f64.
pub(crate) fn plain_value(text: &str) -> Option<UnityValue> {
    use UnityValue::*;
    if text.is_empty() || text == "~" || text.eq_ignore_ascii_case("null") {
        return Some(Null);
    }
    if ["true", "yes", "on"]
        .iter()
        .any(|s| text.eq_ignore_ascii_case(s))
    {
        return Some(Bool(true));
    }
    if ["false", "no", "off"]
        .iter()
        .any(|s| text.eq_ignore_ascii_case(s))
    {
        return Some(Bool(false));
    }
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    if unsigned.eq_ignore_ascii_case(".inf") {
        return Some(Float(if text.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        }));
    }
    if unsigned.eq_ignore_ascii_case(".nan") {
        return Some(Float(f64::NAN));
    }
    if unsigned.starts_with('0') && unsigned.as_bytes().get(1).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    if unsigned
        .as_bytes()
        .first()
        .is_some_and(|c| c.is_ascii_digit() || *c == b'.')
    {
        if unsigned.bytes().all(|c| c.is_ascii_digit()) {
            return text
                .parse()
                .ok()
                .map(Int)
                .or_else(|| text.parse().ok().map(UInt));
        }
        if unsigned.contains(['.', 'e', 'E'])
            && !(unsigned.len() >= 32 && unsigned.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            return text
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .map(Float);
        }
    }
    None
}

/// Only a single mapping-valued key can be a class wrapper. The header ID
/// takes precedence over the registry (custom classes can reuse native IDs).
pub(crate) fn class_wrapper<'a>(
    section: &Section<'_>,
    candidate: Option<&'a str>,
) -> Result<Option<(crate::ClassId, &'a str)>> {
    if let Some(header) = &section.header {
        let name = candidate.ok_or_else(|| {
            UnityAssetError::format(format!(
                "expected a single Unity class mapping at line {}",
                section.body_line
            ))
        })?;
        return Ok(Some((header.class_id, name)));
    }
    Ok(candidate.and_then(|name| {
        unity_asset_core::class_id_by_name(name).map(|id| (crate::ClassId(id), name))
    }))
}

pub(crate) struct Token<'a> {
    pub event: Event<'a>,
    pub span: Range<usize>,
    pub line: usize,
}

pub(crate) fn events<'a>(
    section: &Section<'a>,
) -> impl Iterator<Item = Result<Token<'a>>> + use<'a> {
    let base = section.body_offset;
    let first = section.body_line;
    let options = granit_parser::options! {emit_comments:false};
    Parser::new_from_str_with_options(section.body, options).filter_map(move |result| {
        let (event, span) = match result {
            Ok(pair) => pair,
            Err(e) => {
                return Some(Err(UnityAssetError::format(format!(
                    "YAML line {}, column {}: {}",
                    first + e.marker().line() - 1,
                    e.marker().col() + 1,
                    e.info()
                ))));
            }
        };
        match event {
            Event::Scalar { .. }
            | Event::MappingStart { .. }
            | Event::MappingEnd { .. }
            | Event::SequenceStart { .. }
            | Event::SequenceEnd { .. } => {}
            Event::Alias { .. } | Event::UnresolvedAlias { .. } => {
                return Some(Err(UnityAssetError::unsupported(
                    "YAML aliases in Unity bodies",
                )));
            }
            _ => return None,
        }
        let bytes = span
            .byte_range()
            .expect("granit string input has byte offsets");
        Some(Ok(Token {
            event,
            span: base + bytes.start..base + bytes.end,
            line: first + span.start.line() - 1,
        }))
    })
}

// Granit reports the colon for omitted mapping values, the first content
// character for literal/folded scalars and the first item for indentless lists.
fn normalize(token: &mut Token<'_>, source: &str, previous: usize, is_key: bool) {
    let span = &mut token.span;
    match &token.event {
        Event::Scalar { style, .. } if style.is_omitted() && !is_key => {
            if source.as_bytes().get(span.start) == Some(&b':') {
                span.start += 1;
                span.end = span.start;
            }
        }
        Event::Scalar { style, .. } if style.is_literal() || style.is_folded() => {
            let indicator = if style.is_literal() { '|' } else { '>' };
            let mut header = previous.min(span.start);
            let prefix = &source[header..span.start];
            for part in prefix.split_inclusive(['\r', '\n']) {
                if let Some(offset) = part.split('#').next().and_then(|s| s.find(indicator)) {
                    header += offset;
                    let gap = &source.as_bytes()[header..span.start];
                    let breaks = gap
                        .iter()
                        .enumerate()
                        .filter(|&(i, &c)| {
                            c == b'\n' || (c == b'\r' && gap.get(i + 1) != Some(&b'\n'))
                        })
                        .count();
                    token.line -= breaks;
                    span.start = header;
                    break;
                }
                header += part.len();
            }
            // Leave the final line break and the following key's indentation
            // outside the patch, but keep spaces in the last content line.
            span.end = span.start
                + source[span.clone()]
                    .trim_end_matches([' ', '\t'])
                    .trim_end_matches(['\r', '\n'])
                    .len();
        }
        Event::SequenceStart {
            style: StructureStyle::Block,
            ..
        } => {
            let prefix = source[previous.min(span.start)..span.start].trim_end_matches([' ', '\t']);
            if prefix.ends_with('-') {
                span.start = previous + prefix.len() - 1;
            }
        }
        _ => {}
    }
}

struct Frame {
    node: YamlNode,
    key: Option<YamlNode>,
}

impl Frame {
    fn expects_key(&self) -> bool {
        matches!(self.node.kind, NodeKind::Mapping { .. }) && self.key.is_none()
    }
    fn push(&mut self, node: YamlNode) -> Result<()> {
        match &mut self.node.kind {
            NodeKind::Sequence { items, .. } => items.push(node),
            NodeKind::Mapping { fields, .. } => {
                if let Some(k) = self.key.take() {
                    fields.push((k, node));
                } else if node.text().is_some() {
                    self.key = Some(node);
                } else {
                    return Err(UnityAssetError::unsupported("non-scalar Unity mapping key"));
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }
    fn finish(mut self, end: usize) -> YamlNode {
        // A block-end event points at the next token, across whitespace and comments.
        self.node.span.end = match &self.node.kind {
            NodeKind::Sequence {
                style: StructureStyle::Block,
                items,
            } => items.last().map(|v| v.span.end),
            NodeKind::Mapping {
                style: StructureStyle::Block,
                fields,
            } => fields.last().map(|(_, v)| v.span.end),
            _ => None,
        }
        .unwrap_or(end);
        self.node
    }
}

pub(crate) fn tree(source: &str, section: &Section<'_>, limits: YamlLimits) -> Result<YamlNode> {
    let mut stack = Vec::<Frame>::new();
    let mut root = None;
    let mut previous = section.body_offset;
    let mut node_count = 0usize;
    for result in events(section) {
        let mut token = result?;
        normalize(
            &mut token,
            source,
            previous,
            stack.last().is_some_and(Frame::expects_key),
        );
        let Token { event, span, line } = token;
        previous = span.end;
        if !matches!(&event, Event::MappingEnd { .. } | Event::SequenceEnd { .. }) {
            node_count = node_count
                .checked_add(1)
                .ok_or_else(|| UnityAssetError::invalid_data("YAML node count overflow"))?;
            if node_count > limits.max_nodes {
                return Err(UnityAssetError::limit_exceeded(
                    "YAML nodes",
                    node_count as u64,
                    limits.max_nodes as u64,
                ));
            }
            let depth = stack.len().saturating_add(1);
            if depth > limits.max_depth {
                return Err(UnityAssetError::limit_exceeded(
                    "YAML depth",
                    depth as u64,
                    limits.max_depth as u64,
                ));
            }
        }
        let node = match event {
            Event::Scalar { style, value, .. } => YamlNode {
                span,
                line,
                kind: NodeKind::Scalar {
                    style,
                    value: if style.is_omitted() {
                        String::new()
                    } else {
                        value.into_owned()
                    },
                },
            },
            Event::MappingEnd { .. } | Event::SequenceEnd { .. } => stack
                .pop()
                .ok_or_else(|| UnityAssetError::format("unmatched collection end"))?
                .finish(span.end),
            _ => {
                let kind = match event {
                    Event::MappingStart { style, .. } => NodeKind::Mapping {
                        style,
                        fields: Vec::new(),
                    },
                    Event::SequenceStart { style, .. } => NodeKind::Sequence {
                        style,
                        items: Vec::new(),
                    },
                    _ => unreachable!(),
                };
                stack.push(Frame {
                    node: YamlNode { span, line, kind },
                    key: None,
                });
                continue;
            }
        };
        if let Some(parent) = stack.last_mut() {
            parent.push(node)?;
        } else if root.replace(node).is_some() {
            return Err(UnityAssetError::format("multiple roots in a Unity body"));
        }
    }
    root.ok_or_else(|| {
        UnityAssetError::format(format!("missing body at line {}", section.body_line))
    })
}
