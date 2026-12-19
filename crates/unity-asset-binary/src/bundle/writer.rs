use super::*;
use crate::{
    BinaryWriter, CompressionCodec as Codec, Endian, Error, Result, add, io::aligned, narrow,
};
use indexmap::IndexMap;
use std::io::{Cursor, Seek, Write};
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum UnityPyPacker {
    #[default]
    None,
    Lz4,
    Lz4Hc,
    Lzma,
    Original,
    CustomFlags {
        data_flag: u32,
        block_info_flag: u16,
    },
}
impl UnityPyPacker {
    pub fn from_unitypy_str(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "none" => Self::None,
            "lz4" => Self::Lz4,
            "lz4hc" => Self::Lz4Hc,
            "lzma" => Self::Lzma,
            "original" => Self::Original,
            _ => return None,
        })
    }
}
#[derive(Clone, Copy, Default, Debug)]
pub struct PackerOptions {
    pub packer: UnityPyPacker,
}
#[derive(Default)]
pub struct BundleEdits {
    edits: IndexMap<String, (Vec<u8>, Option<u32>)>,
}
impl BundleEdits {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }
    pub fn replace_file_bytes(&mut self, name: impl Into<String>, bytes: Vec<u8>) {
        self.edits.insert(name.into(), (bytes, None));
    }
    pub fn add_file_bytes(&mut self, name: impl Into<String>, bytes: Vec<u8>, flags: u32) {
        self.edits.insert(name.into(), (bytes, Some(flags)));
    }
    pub fn add_cab(&mut self, cab: WritableCab) {
        self.add_file_bytes(cab.name, cab.bytes, cab.flags)
    }
}
struct Entry<'a> {
    node: DirectoryNode,
    bytes: Option<&'a [u8]>,
}
struct Plan<'a> {
    bundle: &'a AssetBundle,
    entries: Vec<Entry<'a>>,
}
impl<'a> Plan<'a> {
    fn new(bundle: &'a AssetBundle, edits: &'a BundleEdits) -> Result<Self> {
        let mut entries = vec![];
        let mut seen = std::collections::HashSet::new();
        for n in &bundle.nodes {
            let mut node = n.clone();
            let mut bytes = None;
            if let Some((b, flags)) = edits.edits.get(&n.name) {
                if !seen.insert(&n.name) {
                    return Err(Error::conflict("ambiguous bundle edit"));
                }
                node.size = b.len();
                node.flags = flags.unwrap_or(n.flags);
                bytes = Some(b.as_slice());
            }
            entries.push(Entry { node, bytes })
        }
        for (name, (b, flags)) in &edits.edits {
            if !seen.contains(name) {
                let flags = flags.ok_or_else(|| Error::not_found(name))?;
                entries.push(Entry {
                    node: DirectoryNode {
                        name: name.clone(),
                        offset: 0,
                        size: b.len(),
                        flags,
                    },
                    bytes: Some(b),
                })
            }
        }
        Ok(Self { bundle, entries })
    }
    fn visit(&self, mut emit: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        for e in &self.entries {
            if let Some(b) = e.bytes {
                emit(b)?
            } else {
                self.bundle
                    .visit_range(e.node.offset, e.node.size, &mut emit)?
            }
        }
        Ok(())
    }
    fn directory(&self, w: &mut BinaryWriter, legacy: bool, mut offset: usize) -> Result<()> {
        w.u32(narrow(self.entries.len())?)?;
        for e in &self.entries {
            let n = &e.node;
            if legacy {
                w.cstring(&n.name)?;
                w.u32(narrow(offset)?)?;
                w.u32(narrow(n.size)?)?
            } else {
                w.u64(offset as u64)?;
                w.u64(n.size as u64)?;
                w.u32(n.flags)?;
                w.cstring(&n.name)?
            }
            offset = add(offset, n.size)?;
        }
        Ok(())
    }
    /// Stream chunks independently. A front directory needs a sizing pass before emission.
    fn chunks(&self, flags: u16, mut emit: impl FnMut(&[u8]) -> Result<()>) -> Result<Vec<u8>> {
        let codec = Codec::from_flags(flags.into())?;
        let explicit = self.bundle.header.version >= 9;
        let mut table = BinaryWriter::new(Endian::Big);
        table.zeros(20)?;
        let mut count = 0;
        let mut offset = 0;
        let mut flush = |raw: &[u8]| -> Result<()> {
            let packed = codec.compress(raw)?;
            let (bytes, f) = if packed.len() < raw.len() {
                (packed.as_slice(), flags)
            } else {
                (raw, flags & !63)
            };
            table.u32(narrow(raw.len())?)?;
            table.u32(narrow(bytes.len())?)?;
            table.u16(f)?;
            if explicit {
                table.u64(offset as u64)?
            }
            count += 1;
            emit(bytes)?;
            offset = add(offset, bytes.len())?;
            if explicit {
                let next = aligned(offset, 16)?;
                emit(&[0; 16][..next - offset])?;
                offset = next
            }
            Ok(())
        };
        let chunk = if codec == Codec::Lzma {
            8 << 20
        } else {
            128 << 10
        };
        let mut buffer = Vec::new();
        self.visit(|mut b| {
            while !b.is_empty() {
                let n = b.len().min(chunk - buffer.len());
                buffer.extend_from_slice(&b[..n]);
                b = &b[n..];
                if buffer.len() == chunk {
                    flush(&buffer)?;
                    buffer.clear()
                }
            }
            Ok(())
        })?;
        if !buffer.is_empty() {
            flush(&buffer)?
        }
        self.directory(&mut table, false, 0)?;
        table.seek(16)?;
        table.u32(narrow(count)?)?;
        Ok(table.into_bytes())
    }
    fn legacy<W: Write + Seek>(&self, mut w: BinaryWriter, mut out: BinaryWriter<W>) -> Result<()> {
        let h = &self.bundle.header;
        let v = h.version;
        let mut dir = BinaryWriter::new(Endian::Big);
        let n = aligned(
            self.entries
                .iter()
                .try_fold(4, |s, e| add(s, e.node.name.len() + 9))?,
            4,
        )?;
        self.directory(&mut dir, true, n)?;
        dir.align(4)?;
        let raw_len = narrow(
            self.entries
                .iter()
                .try_fold(n, |sum, e| add(sum, e.node.size))?,
        )?;
        if v >= 4 {
            w.zeros(20)?;
        }
        let patch = w.position()?;
        w.zeros(24 + 4 * usize::from(v >= 2) + 4 * usize::from(v >= 3))?;
        w.align(4)?;
        let header = w.into_bytes();
        let start = out.position()?;
        out.write(&header)?;
        let dir = dir.into_bytes();
        if h.signature == "UnityWeb" {
            let mut encoder = lzma_rust2::LzmaWriter::new_use_header(
                &mut out,
                &lzma_rust2::LzmaOptions::with_preset(3),
                Some(raw_len.into()),
            )?;
            encoder.write_all(&dir)?;
            self.visit(|b| Ok(encoder.write_all(b)?))?;
            encoder.finish()?;
        } else {
            out.write(&dir)?;
            self.visit(|b| out.write(b))?;
        }
        let end = out.position()?;
        let total = narrow(end - start)?;
        let size = narrow(header.len())?;
        out.seek(add(start, patch)?)?;
        for x in [total, size, 1, 1, total - size, raw_len] {
            out.u32(x)?;
        }
        if v >= 2 {
            out.u32(total)?;
        }
        if v >= 3 {
            out.u32(narrow(n)?)?;
        }
        out.seek(end)
    }
}
pub struct BundleWriter;
impl BundleWriter {
    pub fn save(b: &AssetBundle, e: &BundleEdits, o: PackerOptions) -> Result<Vec<u8>> {
        let mut out = Cursor::new(vec![]);
        Self::write_to(b, e, o, &mut out)?;
        Ok(out.into_inner())
    }
    pub fn write_to(
        b: &AssetBundle,
        e: &BundleEdits,
        o: PackerOptions,
        out: impl Write + Seek,
    ) -> Result<()> {
        let plan = Plan::new(b, e)?;
        let mut h = b.header.clone();
        let mut head = BinaryWriter::new(Endian::Big);
        head.cstring(&h.signature)?;
        head.u32(h.version)?;
        head.cstring(&h.unity_version)?;
        head.cstring(&h.unity_revision)?;
        let mut w = BinaryWriter::with_stream(out, Endian::Big);
        if h.version < 6 {
            return plan.legacy(head, w);
        }
        use UnityPyPacker::*;
        let (flags, block) = match o.packer {
            None => (64, 64),
            Lz4 => (194, 2),
            Lz4Hc => (195, 3),
            Lzma => (65, 1),
            Original => (
                h.flags,
                b.blocks
                    .iter()
                    .find(|b| b.flags & 63 != 0)
                    .or(b.blocks.first())
                    .map_or(64, |b| b.flags),
            ),
            CustomFlags {
                data_flag,
                block_info_flag,
            } => (data_flag, block_info_flag),
        };
        h.flags = flags & !h.encryption_mask();
        let block = block & !(h.encryption_mask() as u16 | 0x100);
        if h.flags & 64 == 0 {
            return Err(Error::unsupported("separate bundle directory"));
        }
        let codec = Codec::from_flags(h.flags)?;
        let pos = head.position()?;
        head.zeros(16)?;
        head.u32(h.flags)?;
        if h.signature != "UnityFS" {
            head.u8(h.extra)?
        }
        if h.aligned_header() {
            head.align(16)?
        }
        let base = w.position()?;
        w.write(&head.into_bytes())?;
        let at_end = h.flags & 128 != 0;
        let pad = |w: &mut BinaryWriter<_>| -> Result<()> {
            if h.padded() {
                let p = w.position()? - base;
                w.zeros(aligned(p, 16)? - p)?
            }
            Ok(())
        };
        let table = if at_end {
            pad(&mut w)?;
            plan.chunks(block, |b| w.write(b))?
        } else {
            plan.chunks(block, |_| Ok(()))?
        };
        let packed = codec.compress(&table)?;
        w.write(&packed)?;
        if !at_end {
            pad(&mut w)?;
            plan.chunks(block, |b| w.write(b))?;
        }
        let end = w.position()?;
        w.seek(add(base, pos)?)?;
        w.u64((end - base) as u64)?;
        w.u32(narrow(packed.len())?)?;
        w.u32(narrow(table.len())?)?;
        w.seek(end)
    }
}

/// A writable resource "cab" (Unity `.resS` / `.resource`) buffer.
///
/// This mirrors UnityPy's `get_writeable_cab()` writer behavior at a minimal level:
/// callers append bytes and record offsets/sizes into streamed-resource fields.
#[derive(Debug, Clone)]
pub struct WritableCab {
    pub name: String,
    pub flags: u32,
    bytes: Vec<u8>,
}

impl WritableCab {
    pub fn new(name: impl Into<String>, flags: u32) -> Self {
        Self {
            name: name.into(),
            flags,
            bytes: Vec::new(),
        }
    }

    pub fn bytes(&self) -> &[u8] {
        self.bytes.as_slice()
    }

    pub fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn append(&mut self, data: &[u8]) -> Result<u64> {
        let offset = self.len();
        let new_len = self
            .bytes
            .len()
            .checked_add(data.len())
            .ok_or_else(|| Error::format("WritableCab size overflow"))?;
        self.bytes.reserve(new_len.saturating_sub(self.bytes.len()));
        self.bytes.extend_from_slice(data);
        Ok(offset)
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}
