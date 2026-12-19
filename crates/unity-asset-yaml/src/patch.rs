//! Deferred source splicing. Only explicitly edited entries need a tree walk.

use crate::{
    NodeKind, Result, StructureStyle, UnityAssetError, UnityValue, YamlDocument, YamlEntry,
    YamlLimits, YamlNode, emit, parse,
};
use indexmap::IndexMap;
use std::ops::Range;

#[derive(Clone, Copy)]
enum Parent<'a> {
    Mapping(&'a YamlNode),
    BlockSequence,
    FlowSequence,
}

pub struct PatchWriter<'a> {
    source: &'a str,
    out: String,
    cursor: usize,
    limits: YamlLimits,
}

impl<'a> PatchWriter<'a> {
    pub fn write(doc: &'a YamlDocument) -> String {
        Self::try_write(doc, YamlLimits::default())
            .expect("YAML patch output exceeds configured limits")
    }

    pub fn try_write(doc: &'a YamlDocument, limits: YamlLimits) -> Result<String> {
        for entry in doc.entries() {
            emit::validate_entry(entry, limits)?;
        }
        let mut writer = Self {
            source: doc.source(),
            out: String::with_capacity(doc.source().len().min(limits.max_output_bytes)),
            cursor: 0,
            limits,
        };
        let header = doc.header();
        if header.has_bom {
            writer.out.push('\u{feff}');
        }
        writer.out.push_str(header.preamble);
        let nl = doc.line_ending;
        if doc.source().is_empty() && !doc.entries().is_empty() {
            writer.out.push_str(&emit::preamble(nl));
        }
        for entry in doc.entries() {
            if entry.root.is_none() {
                if !writer.out.is_empty() && !writer.out.ends_with(['\r', '\n', '\u{feff}']) {
                    writer.out.push_str(nl.as_str());
                }
                writer.out.push_str(&emit::try_entry(entry, nl, limits)?);
            } else if !entry.is_dirty() {
                writer
                    .out
                    .push_str(&writer.source[entry.source_range.clone()]);
            } else {
                writer.edited(entry, nl)?;
            }
            if writer.out.len() > limits.max_output_bytes {
                return Err(UnityAssetError::limit_exceeded(
                    "YAML output bytes",
                    writer.out.len() as u64,
                    limits.max_output_bytes as u64,
                ));
            }
        }
        Ok(writer.out)
    }
    fn edited(&mut self, entry: &YamlEntry, ending: crate::LineEnding) -> Result<()> {
        let start = self.out.len();
        self.cursor = entry.source_range.start;
        let renamed = entry.wrapped
            && entry
                .root
                .as_ref()
                .and_then(|n| n.get(&entry.class.class_name))
                .is_none();
        if entry
            .header
            .as_ref()
            .is_some_and(|h| h.class_id != entry.class.class_id)
        {
            self.out
                .push_str(&emit::try_entry(entry, ending, self.limits)?);
            return Ok(());
        }
        let fields = entry.properties_node().and_then(YamlNode::fields).unwrap();
        if !renamed && self.mapping(fields, entry.class.properties()) {
            self.out
                .push_str(&self.source[self.cursor..entry.source_range.end]);
        } else {
            // A structural change invalidates earlier splices in this entry only.
            self.out.truncate(start);
            self.out
                .push_str(&self.source[entry.source_range.start..entry.body_offset]);
            self.out
                .push_str(&emit::try_body(entry, ending, self.limits)?);
        }
        Ok(())
    }
    fn mapping(
        &mut self,
        fields: &[(YamlNode, YamlNode)],
        map: &IndexMap<String, UnityValue>,
    ) -> bool {
        if fields.len() == map.len()
            && fields
                .iter()
                .zip(map.keys())
                .all(|((key, _), name)| key.text() == Some(name))
        {
            return fields
                .iter()
                .zip(map.values())
                .all(|((key, node), value)| self.value(node, value, Parent::Mapping(key)));
        }
        // Keep all shadowed occurrences verbatim. The projection exposes the last.
        let last: IndexMap<_, _> = fields.iter().map(|(k, v)| (k.text().unwrap(), v)).collect();
        if !last.keys().copied().eq(map.keys().map(String::as_str)) {
            return false;
        }
        fields.iter().all(|(key, node)| {
            let name = key.text().unwrap();
            last[name].span != node.span || self.value(node, &map[name], Parent::Mapping(key))
        })
    }
    fn value(&mut self, node: &YamlNode, value: &UnityValue, parent: Parent<'_>) -> bool {
        match (&node.kind, value) {
            (NodeKind::Scalar { style, value: text }, _) => {
                let unchanged = match (parse::resolved(text, *style), value) {
                    (Some(UnityValue::Float(a)), UnityValue::Float(b)) => {
                        a.to_bits() == b.to_bits()
                    }
                    (None, UnityValue::String(s)) => s == text,
                    (None, _) => false,
                    (Some(original), _) => &original == value,
                };
                if unchanged {
                    return true;
                }
            }
            (NodeKind::Mapping { fields, style }, UnityValue::Object(map)) => {
                let checkpoint = (self.cursor, self.out.len());
                if self.mapping(fields, map) {
                    return true;
                }
                if *style != StructureStyle::Flow {
                    return false;
                }
                self.cursor = checkpoint.0;
                self.out.truncate(checkpoint.1);
            }
            (NodeKind::Sequence { items, style }, UnityValue::Array(values))
                if items.len() == values.len() =>
            {
                return items.iter().zip(values).all(|(item, v)| {
                    self.value(
                        item,
                        v,
                        if *style == StructureStyle::Flow {
                            Parent::FlowSequence
                        } else {
                            Parent::BlockSequence
                        },
                    )
                });
            }
            (
                NodeKind::Mapping {
                    style: StructureStyle::Block,
                    ..
                }
                | NodeKind::Sequence {
                    style: StructureStyle::Block,
                    ..
                },
                _,
            ) => return false,
            _ => {}
        }
        let mut text = if matches!(parent, Parent::FlowSequence) && value.is_null() {
            "null".into()
        } else {
            emit::flow(value)
        };
        if let NodeKind::Scalar { style, .. } = &node.kind
            && (style.is_folded() || style.is_literal())
        {
            let header = node
                .raw(self.source)
                .split(['\r', '\n'])
                .next()
                .unwrap_or_default();
            if let Some(comment) = header.find('#') {
                text.push_str(&header[header[..comment].trim_end().len()..]);
            }
        }
        self.replace(node.span.clone(), &text, parent)
    }
    fn replace(&mut self, span: Range<usize>, text: &str, parent: Parent<'_>) -> bool {
        if span.start < self.cursor {
            return false;
        }
        self.out.push_str(&self.source[self.cursor..span.start]);
        if span.is_empty() && !text.is_empty() {
            // A set-like flow map such as {key, other: 2} has no colon.
            if let Parent::Mapping(key) = parent
                && !self.source[key.span.end..span.start].contains(':')
            {
                self.out.push(':');
            }
            self.out.push(' ');
        }
        self.out.push_str(text);
        self.cursor = span.end;
        true
    }
}
