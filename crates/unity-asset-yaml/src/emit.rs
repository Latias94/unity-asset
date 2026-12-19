//! Unity block mappings, indentless sequences and compact flow values.

use crate::{LineEnding, Result, UnityValue, YamlEntry, YamlLimits, YamlRef, parse::plain_value};
use indexmap::IndexMap;
use std::fmt::Write;
use unity_asset_core::{UNITY_TAG_URI, UNITY_YAML_VERSION, UnityAssetError};

pub fn preamble(ending: LineEnding) -> String {
    let (major, minor) = UNITY_YAML_VERSION;
    let nl = ending.as_str();
    format!("%YAML {major}.{minor}{nl}%TAG !u! {UNITY_TAG_URI}{nl}")
}

fn string(text: &str) -> String {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if !text.is_empty()
        && text.trim() == text
        && !text.starts_with(['-', '?', ':', '!', '&', '*', '%', '@', '`', '|', '>'])
        && !text.contains(['#', ':', '"', '\'', '[', ']', '{', '}', ','])
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}'))
        && text != "..."
        && plain_value(text).is_none()
        && !digits.as_bytes().first().is_some_and(u8::is_ascii_digit)
    {
        return text.to_owned();
    }
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}') => {
                write!(out, "\\u{:04X}", c as u32).unwrap()
            }
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

fn float(n: f64) -> String {
    if n.is_nan() {
        ".nan".into()
    } else if n == f64::INFINITY {
        ".inf".into()
    } else if n == f64::NEG_INFINITY {
        "-.inf".into()
    } else {
        format!("{n:?}")
    }
}

fn flow_map(map: &IndexMap<String, UnityValue>) -> String {
    let mut out = String::from("{");
    for (i, (key, value)) in map.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&string(key));
        out.push(':');
        if !value.is_null() {
            out.push(' ');
            // Unity writes GUIDs as bare hex even when they begin with a digit.
            match value {
                UnityValue::String(s)
                    if key == "guid"
                        && s.len() == 32
                        && s.bytes().all(|b| b.is_ascii_hexdigit()) =>
                {
                    out.push_str(s)
                }
                _ => out.push_str(&flow(value)),
            }
        }
    }
    out.push('}');
    out
}

pub(crate) fn flow(value: &UnityValue) -> String {
    match value {
        UnityValue::Null => String::new(),
        UnityValue::Bool(b) => b.to_string(),
        UnityValue::Int(n) => n.to_string(),
        UnityValue::UInt(n) => n.to_string(),
        UnityValue::Float(n) => float(*n),
        UnityValue::String(s) => string(s),
        UnityValue::Object(map) => flow_map(map),
        UnityValue::Array(items) => format!(
            "[{}]",
            items
                .iter()
                .map(|v| if v.is_null() { "null".into() } else { flow(v) })
                .collect::<Vec<_>>()
                .join(", ")
        ),
        UnityValue::TypedArray(items) => flow(&UnityValue::Array(items.to_unity_values())),
        UnityValue::Bytes(bytes) => {
            string(&bytes.iter().map(|b| format!("{b:02x}")).collect::<String>())
        }
    }
}

fn compact(value: &UnityValue) -> bool {
    match value {
        UnityValue::Object(map) => {
            map.is_empty()
                || (map
                    .keys()
                    .all(|k| matches!(k.as_str(), "fileID" | "guid" | "type"))
                    && YamlRef::from_unity_value(value).is_some())
                || map
                    .keys()
                    .all(|k| matches!(k.as_str(), "x" | "y" | "z" | "w" | "r" | "g" | "b" | "a"))
                    && map.values().all(|v| v.as_f64().is_some())
        }
        UnityValue::Array(items) => items.is_empty(),
        _ => true,
    }
}

fn charge_node(nodes: &mut usize, depth: usize, limits: YamlLimits) -> Result<()> {
    if depth > limits.max_depth {
        return Err(UnityAssetError::limit_exceeded(
            "YAML depth",
            depth as u64,
            limits.max_depth as u64,
        ));
    }
    *nodes = nodes
        .checked_add(1)
        .ok_or_else(|| UnityAssetError::invalid_data("YAML node count overflow"))?;
    if *nodes > limits.max_nodes {
        return Err(UnityAssetError::limit_exceeded(
            "YAML nodes",
            *nodes as u64,
            limits.max_nodes as u64,
        ));
    }
    Ok(())
}

fn validate_value(
    value: &UnityValue,
    depth: usize,
    nodes: &mut usize,
    limits: YamlLimits,
) -> Result<()> {
    charge_node(nodes, depth, limits)?;
    match value {
        UnityValue::Object(map) => {
            for item in map.values() {
                charge_node(nodes, depth + 1, limits)?;
                validate_value(item, depth + 1, nodes, limits)?;
            }
        }
        UnityValue::Array(items) => {
            for item in items {
                validate_value(item, depth + 1, nodes, limits)?;
            }
        }
        UnityValue::TypedArray(items) => {
            for _ in 0..items.len() {
                charge_node(nodes, depth + 1, limits)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn validate_entry(entry: &YamlEntry, limits: YamlLimits) -> Result<()> {
    let mut nodes = 0;
    for value in entry.class.properties().values() {
        charge_node(&mut nodes, 1, limits)?;
        validate_value(value, 2, &mut nodes, limits)?;
    }
    Ok(())
}

fn checked_output(output: String, limits: YamlLimits) -> Result<String> {
    if output.len() > limits.max_output_bytes {
        return Err(UnityAssetError::limit_exceeded(
            "YAML output bytes",
            output.len() as u64,
            limits.max_output_bytes as u64,
        ));
    }
    Ok(output)
}

struct Emitter {
    out: String,
    nl: &'static str,
}
impl Emitter {
    fn mapping(&mut self, map: &IndexMap<String, UnityValue>, indent: usize, after_dash: bool) {
        for (i, (key, value)) in map.iter().enumerate() {
            if i > 0 || !after_dash {
                self.out.push_str(&" ".repeat(indent));
            }
            self.out.push_str(&string(key));
            self.out.push(':');
            self.value(value, indent, false);
        }
    }
    fn value(&mut self, value: &UnityValue, indent: usize, after_dash: bool) {
        if compact(value) {
            if !value.is_null() {
                self.out.push(' ');
                self.out.push_str(&flow(value));
            }
            self.out.push_str(self.nl);
            return;
        }
        match value {
            UnityValue::Object(map) => {
                self.out.push_str(if after_dash { " " } else { self.nl });
                self.mapping(map, indent + 2, after_dash);
            }
            UnityValue::Array(items) => {
                self.out.push_str(self.nl);
                let indent = if after_dash { indent + 2 } else { indent };
                for item in items {
                    self.out.push_str(&" ".repeat(indent));
                    self.out.push('-');
                    self.value(item, indent, true);
                }
            }
            _ => unreachable!(),
        }
    }
}

fn render_body(entry: &YamlEntry, ending: LineEnding) -> String {
    let mut e = Emitter {
        out: String::new(),
        nl: ending.as_str(),
    };
    let map = entry.class.properties();
    if entry.wrapped {
        e.out.push_str(&string(&entry.class.class_name));
        e.out.push(':');
        if map.is_empty() {
            e.out.push_str(" {}");
        }
        e.out.push_str(e.nl);
    } else if map.is_empty() {
        e.out.push_str("{}");
        e.out.push_str(e.nl);
    }
    e.mapping(map, if entry.wrapped { 2 } else { 0 }, false);
    e.out
}

fn render_entry(entry: &YamlEntry, ending: LineEnding) -> String {
    let mut out = format!("--- !u!{} &{}", entry.class.class_id, entry.anchor);
    for word in entry
        .extra_header
        .split_whitespace()
        .filter(|s| *s != "stripped")
    {
        out.push(' ');
        out.push_str(word);
    }
    if entry.stripped {
        out.push_str(" stripped");
    }
    out.push_str(ending.as_str());
    out.push_str(&render_body(entry, ending));
    out
}

pub(crate) fn try_body(
    entry: &YamlEntry,
    ending: LineEnding,
    limits: YamlLimits,
) -> Result<String> {
    validate_entry(entry, limits)?;
    checked_output(render_body(entry, ending), limits)
}

/// Canonical tagged Unity entry without file directives.
pub fn entry(entry: &YamlEntry, ending: LineEnding) -> String {
    try_entry(entry, ending, YamlLimits::default()).expect("YAML entry exceeds configured limits")
}

pub(crate) fn try_entry(
    entry: &YamlEntry,
    ending: LineEnding,
    limits: YamlLimits,
) -> Result<String> {
    validate_entry(entry, limits)?;
    checked_output(render_entry(entry, ending), limits)
}
