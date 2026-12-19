//! Map linked addresses to file-backed sections. No target code is loaded.
use super::{Name, Sig, word};
use crate::{Error, Result};
use object::{Object, ObjectSection, SectionKind};

pub(super) struct Native<'a> {
    sections: Vec<(u64, &'a [u8])>,
    width: usize,
    version: u32,
    pointers: &'a [u8],
    parameters: &'a [u8],
}
impl<'a> Native<'a> {
    pub(super) fn read(
        data: &'a [u8],
        types: usize,
        version: u32,
        parameters: &'a [u8],
    ) -> Result<Option<Self>> {
        let file =
            object::File::parse(data).map_err(|e| Error::format(format!("GameAssembly: {e}")))?;
        if !file.is_little_endian() {
            return Err(Error::unsupported("big-endian GameAssembly"));
        }
        let width = if file.is_64() { 8 } else { 4 };
        let mut sections = Vec::new();
        for section in file.sections() {
            if matches!(
                section.kind(),
                SectionKind::Data
                    | SectionKind::ReadOnlyData
                    | SectionKind::Unknown
                    | SectionKind::Other
            ) && let Ok(bytes) = section.data()
                && !bytes.is_empty()
            {
                sections.push((section.address(), bytes));
            }
        }
        sections.sort_by_key(|s| s.0);
        let mut native = Self {
            sections,
            width,
            version,
            pointers: &[],
            parameters,
        };
        // Il2CppMetadataRegistration contains adjacent count/pointer pairs for
        // types, method specs, field offsets and type definition sizes.
        for &(_, section) in &native.sections {
            for (slot, chunk) in section.chunks_exact(width).enumerate().skip(6) {
                if word(chunk, 0)? as usize != types {
                    continue;
                }
                let start = (slot - 6) * width;
                let Some(table) = section[start..].get(..8 * width) else {
                    break;
                };
                if version >= 22 && word(table, 4 * width)? as usize != types {
                    continue;
                }
                let n = word(table, 0)? as usize;
                if n < types {
                    continue;
                }
                if let Some(addr) = native.ptr(table, 1)
                    && let Some(pointers) =
                        native.at(addr).and_then(|b| b.get(..n.checked_mul(width)?))
                    && let Some(first) = native.ptr(pointers, 0).and_then(|addr| native.at(addr))
                    && let Some(&tag) = first.get(width + 2)
                    && (1..=0x21).contains(&tag)
                {
                    native.pointers = pointers;
                    return Ok(Some(native));
                }
            }
        }
        Ok(None)
    }
    fn ptr(&self, data: &[u8], index: usize) -> Option<u64> {
        let data = data.get(index.checked_mul(self.width)?..)?;
        if self.width == 8 {
            Some(u64::from_le_bytes(*data.first_chunk()?))
        } else {
            Some(word(data, 0).ok()?.into())
        }
    }
    fn at(&self, address: u64) -> Option<&'a [u8]> {
        if address == 0 {
            return None;
        }
        let i = self
            .sections
            .partition_point(|s| s.0 <= address)
            .checked_sub(1)?;
        let (start, data) = self.sections[i];
        data.get(usize::try_from(address - start).ok()?..)
    }
    pub(super) fn resolve(&self, index: u32, names: &[Name]) -> Option<(Sig, u16)> {
        self.signature(
            self.ptr(self.pointers, index as usize)?,
            names,
            0,
            &mut 4096,
        )
    }
    fn signature(
        &self,
        address: u64,
        names: &[Name],
        depth: usize,
        remaining: &mut usize,
    ) -> Option<(Sig, u16)> {
        *remaining = remaining.checked_sub(1)?;
        if depth >= 16 {
            return None;
        }
        let ty = self.at(address)?;
        let data = self.ptr(ty, 0)?;
        let bits = word(ty, self.width).ok()?;
        let tag = (bits >> 16) as u8;
        let sig = match tag {
            0x11 | 0x12 => Sig::Named(names.get(data as u32 as usize)?.clone()),
            0x13 => {
                let offset = (data as u32 as usize).checked_mul(16)?;
                let parameter = self.parameters.get(offset..)?.get(..16)?;
                Sig::Var(super::count(parameter, 12) as u32)
            }
            0x1d => Sig::Array(self.signature(data, names, depth + 1, remaining)?.0.into()),
            0x15 => {
                let class = self.at(data)?;
                let name = if self.version >= 27 {
                    let Sig::Named(name) = self
                        .signature(self.ptr(class, 0)?, names, depth + 1, remaining)?
                        .0
                    else {
                        return None;
                    };
                    name
                } else {
                    names.get(word(class, 0).ok()? as usize)?.clone()
                };
                let inst = self.at(self.ptr(class, 1)?)?;
                let count = word(inst, 0).ok()? as usize;
                if count > *remaining {
                    return None;
                }
                let pointers = self.at(self.ptr(inst, 1)?)?;
                let mut args = Vec::with_capacity(count);
                for index in 0..count {
                    let address = self.ptr(pointers, index)?;
                    args.push(self.signature(address, names, depth + 1, remaining)?.0);
                }
                Sig::generic(name, args)
            }
            0x0f | 0x10 | 0x14 | 0x16 | 0x18 | 0x19 | 0x1b | 0x1c | 0x1e => Sig::Skip,
            _ => Sig::primitive(tag)?,
        };
        Some((sig, bits as u16))
    }
}
