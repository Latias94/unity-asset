//! IL2CPP metadata tables use byte lengths. TypeIndex refers to the native
//! registration table, whereas TypeDefinitionIndex indexes the metadata itself.
use super::{Attributes, Definition, Field, Name, Sig, Types};
use crate::{Error, Result, check_limit};
use std::collections::HashMap;
#[path = "native.rs"]
mod native;
use native::Native;

const NONE: u32 = u32::MAX;
fn bad() -> Error {
    Error::format("invalid IL2CPP table range or index")
}
fn word(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        data.get(offset..)
            .and_then(|s| s.first_chunk())
            .copied()
            .ok_or_else(bad)?,
    ))
}
fn count(row: &[u8], offset: usize) -> usize {
    u16::from_le_bytes([row[offset], row[offset + 1]]) as usize
}
fn records(table: &[u8], stride: usize) -> Result<std::slice::ChunksExact<'_, u8>> {
    if !table.len().is_multiple_of(stride) {
        return Err(bad());
    }
    Ok(table.chunks_exact(stride))
}
fn rows<T>(table: &[T], start: u32, n: usize) -> Result<&[T]> {
    if n == 0 {
        return Ok(&[]);
    }
    table
        .get(start as usize..)
        .and_then(|s| s.get(..n))
        .ok_or_else(bad)
}
struct Header<'a> {
    data: &'a [u8],
    size: usize,
    version: u32,
}
impl<'a> Header<'a> {
    fn read(data: &'a [u8]) -> Result<Self> {
        if word(data, 0)? != 0xfab11baf {
            return Err(Error::format("invalid IL2CPP metadata magic"));
        }
        let version = word(data, 4)?;
        if !(21..=31).contains(&version) {
            return Err(Error::unsupported(format!("IL2CPP metadata v{version}")));
        }
        let size = [word(data, 8)?, word(data, 16)?, word(data, 24)?]
            .into_iter()
            .find(|&x| x != 0)
            .ok_or_else(bad)? as usize;
        if size < 176 || size > data.len() || !size.is_multiple_of(4) {
            return Err(bad());
        }
        Ok(Self {
            data,
            size,
            version,
        })
    }
    fn table(&self, index: usize) -> Result<&'a [u8]> {
        let pos = 8 + index * 8;
        if pos + 8 > self.size {
            return Ok(&[]);
        }
        let offset = word(self.data, pos)? as usize;
        let len = word(self.data, pos + 4)? as usize;
        if len == 0 {
            return Ok(&[]);
        }
        if offset < self.size {
            return Err(bad());
        }
        self.data
            .get(offset..)
            .and_then(|s| s.get(..len))
            .ok_or_else(bad)
    }
    fn text(&self, index: u32) -> Result<&'a str> {
        let rest = self.table(2)?.get(index as usize..).ok_or_else(bad)?;
        let end = rest.iter().position(|&x| x == 0).ok_or_else(bad)?;
        std::str::from_utf8(&rest[..end]).map_err(|_| bad())
    }
    fn layout(&self) -> Result<Layout> {
        // v24 spans four on-disk layouts. The RGCTX table moved to the
        // binary in 24.2, and the byref type index disappeared in v27.
        let candidates: &[(usize, usize, usize)] = match self.version {
            21..=22 => &[(120, 24, 21), (112, 24, 21), (108, 24, 21), (104, 24, 21)],
            23 => &[(104, 32, 21), (104, 24, 21), (108, 32, 21)],
            24 => &[(92, 40, 20), (100, 40, 21), (104, 32, 21), (104, 40, 21)],
            25..=26 => &[(92, 40, 20)],
            _ => &[(88, 40, 20)],
        };
        let defs = self.table(19)?;
        for &(stride, image_size, images) in candidates {
            let Ok(image_data) = self.table(images) else {
                continue;
            };
            if image_data.is_empty()
                || defs.is_empty()
                || !defs.len().is_multiple_of(stride)
                || !image_data.len().is_multiple_of(image_size)
            {
                continue;
            }
            let total = image_data
                .chunks_exact(image_size)
                .try_fold(0u64, |sum, r| Ok::<_, Error>(sum + u64::from(word(r, 12)?)))?;
            if total == (defs.len() / stride) as u64 {
                return Ok(Layout {
                    stride,
                    image_size,
                    images,
                    legacy: stride >= 104,
                });
            }
        }
        Err(Error::format("inconsistent IL2CPP image and type tables"))
    }
}
struct Layout {
    stride: usize,
    image_size: usize,
    images: usize,
    legacy: bool,
}
struct Image {
    start: usize,
    end: usize,
    attribute_start: usize,
    attribute_count: usize,
}
struct Metadata<'a> {
    header: Header<'a>,
    layout: Layout,
    defs: Vec<&'a [u8]>,
    names: Vec<Name>,
    images: Vec<Image>,
    byval: HashMap<u32, usize>,
    native: Option<Native<'a>>,
}
impl<'a> Metadata<'a> {
    fn read(data: &'a [u8], binary: Option<&'a [u8]>) -> Result<Self> {
        let header = Header::read(data)?;
        let layout = header.layout()?;
        let defs: Vec<_> = records(header.table(19)?, layout.stride)?.collect();
        check_limit("IL2CPP definitions", defs.len(), 1 << 20)?;
        let mut images = Vec::new();
        let mut names = vec![Name::default(); defs.len()];
        for image in records(header.table(layout.images)?, layout.image_size)? {
            let assembly = header.text(word(image, 0)?)?;
            let start = word(image, 8)? as usize;
            let n = word(image, 12)? as usize;
            if n == 0 {
                continue;
            }
            let end = crate::add(start, n)?;
            let slots = names.get_mut(start..end).ok_or_else(bad)?;
            for (row, slot) in defs[start..end].iter().zip(slots) {
                if !slot.full.is_empty() {
                    return Err(bad());
                }
                *slot = Name::script(
                    assembly,
                    header.text(word(row, 4)?)?,
                    header.text(word(row, 0)?)?,
                );
            }
            let (attribute_start, attribute_count) = if layout.image_size >= 40 {
                (word(image, 32)? as usize, word(image, 36)? as usize)
            } else {
                (0, 0)
            };
            images.push(Image {
                start,
                end,
                attribute_start,
                attribute_count,
            });
        }
        let mut byval = HashMap::new();
        let mut parents = vec![None; defs.len()];
        let nested = header.table(15)?;
        for (i, row) in defs.iter().enumerate() {
            let index = word(row, if layout.legacy { 12 } else { 8 })?;
            if index != NONE {
                byval.insert(index, i);
            }
            let start = word(row, layout.stride - 40)?;
            let len = count(row, layout.stride - 16);
            for child in rows(nested, start.saturating_mul(4), len * 4)?.chunks(4) {
                let parent = parents.get_mut(word(child, 0)? as usize).ok_or_else(bad)?;
                if parent.replace(i).is_some() {
                    return Err(bad());
                }
            }
        }
        for i in 0..names.len() {
            let mut parts = Vec::new();
            let mut owner = i;
            while let Some(parent) = parents[owner] {
                check_limit("IL2CPP nested types", parts.len() + 1, 64)?;
                parts.push(names[owner].short());
                owner = parent;
            }
            if owner != i {
                let mut full = names[owner].full.clone();
                for part in parts.into_iter().rev() {
                    full.push('+');
                    full.push_str(part);
                }
                names[i].full = full;
            }
        }
        let native = match binary {
            Some(bytes) => Native::read(bytes, defs.len(), header.version)?,
            None => None,
        };
        Ok(Self {
            header,
            layout,
            defs,
            names,
            images,
            byval,
            native,
        })
    }
    fn resolve(&self, index: u32) -> (Sig, Option<u16>) {
        if let Some(n) = &self.native
            && let Some((sig, flags)) = n.resolve(index, &self.names)
        {
            return (sig, Some(flags));
        }
        if let Some(&i) = self.byval.get(&index) {
            return (Sig::Named(self.names[i].clone()), None);
        }
        // A compact metadata export may use IL2CPP_TYPE_* tags directly.
        let sig = u8::try_from(index)
            .ok()
            .and_then(Sig::primitive)
            .unwrap_or(Sig::Unknown(index));
        (sig, None)
    }
    fn attributes(&self, image: &Image) -> Result<HashMap<u32, Attributes>> {
        let mut result = HashMap::<u32, Attributes>::new();
        let modern = self.header.version >= 29;
        let first = self.layout.images + 4 + if self.header.version < 27 { 2 } else { 0 };
        let ranges = self.header.table(first + usize::from(modern))?;
        let data = self.header.table(first + usize::from(!modern))?;
        let stride = if modern || self.layout.legacy { 8 } else { 12 };
        let methods = self.header.table(5)?;
        for (i, row) in records(ranges, stride)?
            .enumerate()
            .skip(image.attribute_start)
            .take(if self.layout.legacy {
                usize::MAX
            } else {
                image.attribute_count
            })
        {
            if modern {
                let offset = word(row, 4)? as usize;
                if offset == data.len() {
                    continue;
                }
                let mut r = crate::BinaryReader::new(
                    data.get(offset..).ok_or_else(bad)?,
                    crate::Endian::Little,
                );
                let n = compressed_count(&mut r)?;
                check_limit("IL2CPP attributes", n, r.remaining() / 4)?;
                let stride = if self.header.version >= 31 { 36 } else { 32 };
                for _ in 0..n {
                    let ctor = r.u32()? as usize;
                    let method = methods
                        .get(ctor.checked_mul(stride).ok_or_else(bad)?..)
                        .ok_or_else(bad)?;
                    let owner = self.names.get(word(method, 4)? as usize).ok_or_else(bad)?;
                    result.entry(word(row, 0)?).or_default().add(&owner.full);
                }
            } else {
                let key = if self.layout.legacy {
                    i as u32
                } else {
                    word(row, 0)?
                };
                let start = word(row, stride - 8)?;
                let n = word(row, stride - 4)?;
                for item in
                    rows(data, start.saturating_mul(4), n.saturating_mul(4) as usize)?.chunks(4)
                {
                    if let (Sig::Named(attr), _) = self.resolve(word(item, 0)?) {
                        result.entry(key).or_default().add(&attr.full);
                    }
                }
            }
        }
        Ok(result)
    }
    fn types(&self) -> Result<Types> {
        let mut types = Types::new();
        let stride = self.layout.stride;
        let legacy = self.layout.legacy;
        let fields: Vec<_> =
            records(self.header.table(11)?, if legacy { 16 } else { 12 })?.collect();
        let mut defaults = HashMap::new();
        for row in records(self.header.table(7)?, 12)? {
            defaults.insert(word(row, 0)?, word(row, 4)?);
        }
        let parameters = self.header.table(12)?;
        let containers = self.header.table(14)?;
        for image in &self.images {
            let attrs = self.attributes(image)?;
            for i in image.start..image.end {
                let row = self.defs[i];
                let parent = word(
                    row,
                    if legacy {
                        24
                    } else if stride == 88 {
                        16
                    } else {
                        20
                    },
                )?;
                let base = if parent == NONE {
                    None
                } else if let (Sig::Named(name), _) = self.resolve(parent) {
                    Some(name)
                } else {
                    None
                };
                let generic = word(
                    row,
                    if legacy {
                        40
                    } else if stride == 100 {
                        36
                    } else {
                        stride - 64
                    },
                )?;
                if generic != NONE {
                    let container = rows(containers, generic.saturating_mul(16), 16)?;
                    let start = word(container, 12)?;
                    let n = word(container, 4)?;
                    for p in rows(
                        parameters,
                        start.saturating_mul(16),
                        n.saturating_mul(16) as usize,
                    )?
                    .chunks(16)
                    {
                        self.header.text(word(p, 4)?)?;
                    }
                }
                let token = word(row, if legacy { 8 } else { stride - 4 })?;
                let mut def = Definition {
                    base,
                    generic: generic != NONE,
                    serializable: word(row, stride - 60)? & 0x2000 != 0
                        || attrs.get(&token).is_some_and(|a| a.serializable),
                    ..Default::default()
                };
                let start = word(row, stride - 56)?;
                for (j, field) in rows(&fields, start, count(row, stride - 20))?
                    .iter()
                    .enumerate()
                {
                    let index = word(field, 4)?;
                    let (mut sig, flags) = self.resolve(index);
                    if matches!(sig, Sig::Unknown(_))
                        && let Some(&ty) = defaults.get(&(start + j as u32))
                    {
                        sig = self.resolve(ty).0;
                    }
                    let token = word(field, 8)?;
                    def.approximate |= flags.is_none();
                    def.fields.push(Field {
                        name: self.header.text(word(field, 0)?)?.into(),
                        sig,
                        flags: flags.unwrap_or(6),
                        attrs: attrs.get(&token).copied().unwrap_or_default(),
                    });
                }
                types.insert(self.names[i].clone(), def);
            }
        }
        Ok(types)
    }
}
fn compressed_count(r: &mut crate::BinaryReader<'_>) -> Result<usize> {
    let b = r.u8()?;
    Ok(match b {
        0..=127 => b as usize,
        128..=191 => u16::from_be_bytes([b & 63, r.u8()?]) as usize,
        192..=223 => u32::from_be_bytes([b & 31, r.u8()?, r.u8()?, r.u8()?]) as usize,
        240 => r.u32()? as usize,
        _ => return Err(bad()),
    })
}
pub(super) fn parse(bytes: &[u8], binary: Option<&[u8]>) -> Result<Types> {
    Metadata::read(bytes, binary)?.types()
}
