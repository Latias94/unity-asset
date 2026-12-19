//! Per-platform LZ4 segments and legacy (8-byte) or segmented (12-byte) directories.
use super::{Error, Result, UnityClass, V, bytes, uint};
use std::fmt::Write;
const PLATFORMS: [&str; 21] = [
    "openGL",
    "d3d9",
    "xbox360",
    "ps3",
    "d3d11",
    "gles",
    "glesdesktop",
    "flash",
    "d3d11_9x",
    "gles3",
    "psp2",
    "ps4",
    "xboxone",
    "psm",
    "metal",
    "glcore",
    "n3ds",
    "wiiu",
    "vulkan",
    "switch",
    "xboxone_d3d12",
];
#[derive(Clone, Debug)]
pub(super) struct ShaderProgram {
    platform: String,
    entries: Vec<ShaderSubProgram>,
}
#[derive(Clone, Debug)]
struct ShaderSubProgram {
    version: u32,
    kind: u32,
    keywords: Vec<String>,
    code_size: usize,
    source: Option<String>,
}
fn invalid() -> Error {
    Error::invalid_data("invalid shader program blob")
}
fn word(data: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        data.get(at..at + 4)
            .ok_or_else(invalid)?
            .try_into()
            .unwrap(),
    ))
}
fn array(v: &V) -> Vec<V> {
    if let Some(a) = v.as_typed_array() {
        a.to_unity_values()
    } else {
        v.as_array().unwrap_or_default().to_vec()
    }
}
fn rows(c: &UnityClass, key: &str) -> Result<Vec<Vec<usize>>> {
    let data = c.get(key).ok_or_else(invalid)?;
    let parse = |x: &V| uint(Some(x), key).map(|x| x as usize);
    array(data)
        .iter()
        .map(|v| {
            if v.as_u64().is_some() {
                Ok(vec![parse(v)?])
            } else {
                array(v).iter().map(parse).collect()
            }
        })
        .collect()
}
pub(super) fn read(c: &UnityClass) -> Result<Vec<ShaderProgram>> {
    let blob = bytes(
        c.get("compressedBlob")
            .or_else(|| c.get("m_CompressedBlob")),
    )?;
    if blob.is_empty() {
        return Ok(vec![]);
    }
    let offsets = rows(c, "offsets")?;
    let lengths = rows(c, "compressedLengths")?;
    let sizes = rows(c, "decompressedLengths")?;
    let platforms = c.get("platforms").map(array).unwrap_or_default();
    if offsets.is_empty() || offsets.len() != sizes.len() || lengths.len() != sizes.len() {
        return Err(invalid());
    }
    let mut programs = vec![];
    let mut budget = 256usize << 20;
    for (i, starts) in offsets.iter().enumerate() {
        if starts.is_empty() || starts.len() != lengths[i].len() || starts.len() != sizes[i].len() {
            return Err(invalid());
        }
        let mut segments = vec![];
        for (j, &start) in starts.iter().enumerate() {
            let size = sizes[i][j];
            let length = lengths[i][j];
            budget = budget
                .checked_sub(size)
                .ok_or_else(|| Error::limit_exceeded("shader programs", size as u64, 256 << 20))?;
            let data = blob
                .get(start..)
                .and_then(|s| s.get(..length))
                .ok_or_else(invalid)?;
            let segment = if size == 0 && length == 0 {
                vec![]
            } else {
                lz4_flex::block::decompress(data, size)
                    .map_err(|e| Error::with_source("decompressing shader program", e))?
            };
            if segment.len() != size {
                return Err(invalid());
            }
            segments.push(segment);
        }
        if segments[0].is_empty() {
            continue;
        }
        let id = platforms.get(i).and_then(V::as_i64).unwrap_or(-1);
        let platform = PLATFORMS
            .get(id as usize)
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("platform-{id}"));
        let entries = directory(&segments, 12).or_else(|_| directory(&segments, 8))?;
        programs.push(ShaderProgram { platform, entries });
    }
    Ok(programs)
}
fn directory(segments: &[Vec<u8>], stride: usize) -> Result<Vec<ShaderSubProgram>> {
    let data = &segments[0];
    let count = word(data, 0)? as usize;
    if count > (data.len() - 4) / stride {
        return Err(invalid());
    }
    // Bound materialized entries even when many directory records alias a segment.
    let mut remaining = 256usize << 20;
    let mut entries = vec![];
    for i in 0..count {
        let pos = 4 + i * stride;
        let start = word(data, pos)? as usize;
        let size = word(data, pos + 4)? as usize;
        let part = if stride == 12 {
            word(data, pos + 8)? as usize
        } else {
            0
        };
        if part == 0 && start < 4 + stride * count {
            return Err(invalid());
        }
        let bytes = segments
            .get(part)
            .and_then(|v| v.get(start..))
            .and_then(|v| v.get(..size))
            .ok_or_else(invalid)?;
        remaining = remaining
            .checked_sub(size.max(std::mem::size_of::<ShaderSubProgram>()))
            .ok_or_else(invalid)?;
        entries.push(ShaderSubProgram::parse(bytes)?);
    }
    Ok(entries)
}
impl ShaderSubProgram {
    fn parse(data: &[u8]) -> Result<Self> {
        let version = word(data, 0)?;
        let kind = word(data, 4)?;
        let mut cursor = if version >= 201608170 { 24 } else { 20 };
        let mut keywords = vec![];
        let groups = if (201806140..202012090).contains(&version) {
            2
        } else {
            1
        };
        for _ in 0..groups {
            let n = word(data, cursor)?;
            cursor += 4;
            for _ in 0..n {
                let len = word(data, cursor)? as usize;
                cursor += 4;
                let name = data.get(cursor..cursor + len).ok_or_else(invalid)?;
                keywords.push(std::str::from_utf8(name).map_err(|_| invalid())?.into());
                cursor += len.next_multiple_of(4);
            }
        }
        let code_size = word(data, cursor)? as usize;
        cursor += 4;
        let code = data.get(cursor..cursor + code_size).ok_or_else(invalid)?;
        let source = if matches!(kind, 1..=8 | 23 | 24 | 26..=30) {
            std::str::from_utf8(code)
                .ok()
                .map(|s| s.trim_end_matches('\0').to_owned())
        } else {
            None
        };
        Ok(Self {
            version,
            kind,
            keywords,
            code_size,
            source,
        })
    }
}
impl ShaderProgram {
    pub(super) fn summary(&self, out: &mut String) {
        writeln!(
            out,
            "  // ShaderProgram {} ({} subprograms)",
            self.platform,
            self.entries.len()
        )
        .unwrap();
        for (i, e) in self.entries.iter().enumerate() {
            writeln!(
                out,
                "  // ShaderSubProgram {i}: version {}, GPU type {}, {} bytes, keywords {:?}",
                e.version, e.kind, e.code_size, e.keywords
            )
            .unwrap();
        }
    }
    pub(super) fn describe(&self, out: &mut String, index: usize, kind: i64) {
        if let Some(entry) = self
            .entries
            .get(index)
            .filter(|e| kind == 0 || i64::from(e.kind) == kind)
        {
            writeln!(out, "      // SubProgram {:?} index {index}", self.platform).unwrap();
            if let Some(code) = &entry.source {
                for line in code.lines() {
                    writeln!(out, "      // {}", line.replace('\r', " ")).unwrap();
                }
            }
        }
    }
}
