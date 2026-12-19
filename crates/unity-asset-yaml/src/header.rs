//! Borrowed file preamble and lazy, column-zero Unity document boundaries.

use crate::{ClassId, LineEnding, PathId, Result, UnityAssetError, parse::YamlWarning};
use std::{collections::HashMap, ops::Range};

#[derive(Clone, Debug)]
pub struct FileHeader<'a> {
    pub has_bom: bool,
    pub line_ending: LineEnding,
    /// Everything before the first header or untagged body, excluding the BOM.
    pub preamble: &'a str,
}

#[derive(Clone, Debug)]
pub struct DocumentHeader {
    pub class_id: ClassId,
    pub file_id: PathId,
    pub stripped: bool,
    pub line: usize,
    pub span: Range<usize>,
    pub extra: Range<usize>,
}

#[derive(Debug)]
pub struct Section<'a> {
    pub header: Option<DocumentHeader>,
    pub body: &'a str,
    pub body_line: usize,
    pub body_offset: usize,
    pub range: Range<usize>,
}

pub struct Sections<'a> {
    source: &'a str,
    offset: usize,
    line: usize,
}

// str::lines omits CR-only boundaries and loses terminator widths.
fn line_at(source: &str, offset: usize) -> (&str, usize) {
    let rest = &source[offset..];
    let n = rest.find(['\r', '\n']).unwrap_or(rest.len());
    let width = match rest.as_bytes().get(n..) {
        Some([b'\r', b'\n', ..]) => 2,
        Some([_, ..]) => 1,
        _ => 0,
    };
    (&rest[..n], offset + n + width)
}

pub fn split(source: &str) -> (FileHeader<'_>, Sections<'_>) {
    let has_bom = source.starts_with('\u{feff}');
    let start = if has_bom { 3 } else { 0 };
    let mut offset = start;
    let mut line = 1;
    while offset < source.len() {
        let (text, next) = line_at(source, offset);
        if !(text.trim().is_empty() || text.trim_start().starts_with('#') || text.starts_with('%'))
        {
            break;
        }
        offset = next;
        line += 1;
    }
    (
        FileHeader {
            has_bom,
            line_ending: LineEnding::detect(source.as_bytes()),
            preamble: &source[start..offset],
        },
        Sections {
            source,
            offset,
            line,
        },
    )
}

fn canonical_anchor(id: &str) -> bool {
    if id.is_empty() || id.starts_with('+') {
        return false;
    }
    let digits = id.strip_prefix('-').unwrap_or(id);
    !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'))
        && id != "-0"
        && id.parse::<i64>().is_ok()
}

pub fn anchor_diagnostics(source: &str) -> Vec<YamlWarning> {
    let mut diagnostics = Vec::new();
    let mut anchors = HashMap::<i64, usize>::new();
    let mut offset = usize::from(source.starts_with('﻿')) * 3;
    let mut line = 1;
    while offset < source.len() {
        let (text, next) = line_at(source, offset);
        if let Some(tail) = marker(text)
            && tail.starts_with("!u!")
            && let Some(ampersand) = text.find('&')
        {
            let start = ampersand + 1;
            let token = text[start..].trim_start();
            let whitespace = text[start..].len() - token.len();
            let id = token.split_whitespace().next().unwrap_or_default();
            let span_start = offset + start + whitespace - usize::from(whitespace > 0);
            let span_end = offset + start + whitespace + id.len();
            let span = span_start..span_end;
            if !canonical_anchor(id) {
                diagnostics.push(YamlWarning {
                    line,
                    span: span.clone(),
                    message: format!("non-canonical Unity anchor &{id}"),
                });
            }
            if let Ok(value) = id.parse::<i64>()
                && let Some(first_line) = anchors.insert(value, line)
            {
                diagnostics.push(YamlWarning {
                    line,
                    span,
                    message: format!(
                        "duplicate Unity anchor &{id}; first declared at line {first_line}"
                    ),
                });
            }
        }
        offset = next;
        line += 1;
    }
    diagnostics
}

pub fn validate_anchors(source: &str) -> Vec<YamlWarning> {
    anchor_diagnostics(source)
}

fn marker(line: &str) -> Option<&str> {
    let tail = line.strip_prefix("---")?;
    if !tail.is_empty() && !tail.starts_with([' ', '\t']) {
        return None;
    }
    let tail = tail.trim_start();
    (tail.is_empty() || tail.starts_with('#') || tail.starts_with("!u!")).then_some(tail)
}

fn unity_header(tail: &str, line: usize, span: Range<usize>, end: usize) -> Result<DocumentHeader> {
    let invalid = || UnityAssetError::format(format!("invalid Unity header at line {line}"));
    let (class, anchor) = tail[3..].split_once('&').ok_or_else(invalid)?;
    let class_id = ClassId(class.trim().parse().map_err(|_| invalid())?);
    let anchor = anchor.trim_start();
    let id = anchor.split_whitespace().next().ok_or_else(invalid)?;
    let file_id = PathId(id.parse().map_err(|_| invalid())?);
    let trailing = anchor[id.len()..].trim_start();
    let extra = trailing.split('#').next().unwrap_or_default().trim_end();
    let start = end - trailing.len();
    Ok(DocumentHeader {
        class_id,
        file_id,
        stripped: extra.split_whitespace().any(|s| s == "stripped"),
        line,
        span,
        extra: start..start + extra.len(),
    })
}

impl<'a> Iterator for Sections<'a> {
    type Item = Result<Section<'a>>;
    fn next(&mut self) -> Option<Self::Item> {
        let start = self.offset;
        if start == self.source.len() {
            return None;
        }
        let (first, next) = line_at(self.source, start);
        let mut header = None;
        if let Some(tail) = marker(first) {
            if tail.starts_with("!u!") {
                header = Some(unity_header(
                    tail,
                    self.line,
                    start..next,
                    start + first.len(),
                ));
            }
            self.offset = next;
            self.line += 1;
        }
        let body_offset = self.offset;
        let body_line = self.line;
        while self.offset < self.source.len() {
            let (text, next) = line_at(self.source, self.offset);
            if marker(text).is_some() {
                break;
            }
            self.offset = next;
            self.line += 1;
        }
        Some(header.transpose().map(|header| Section {
            header,
            body: &self.source[body_offset..self.offset],
            body_line,
            body_offset,
            range: start..self.offset,
        }))
    }
}
