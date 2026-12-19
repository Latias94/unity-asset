use super::*;
use crate::{
    BinaryWriter, Endian, Error, Result, add, io::aligned, narrow, typetree::SchemaCoverage,
};
use std::{
    collections::{HashMap, HashSet},
    io::{Cursor, Seek, Write},
};
use unity_asset_core::{PathId, UnityClass, UnityValue};
#[derive(Default)]
pub struct SerializedFileEdits {
    objects: HashMap<PathId, Vec<u8>>,
    additional: Vec<FileIdentifier>,
}
impl SerializedFileEdits {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn get(&self, id: impl Into<PathId>) -> Option<&[u8]> {
        self.objects.get(&id.into()).map(Vec::as_slice)
    }
    pub fn set_object_bytes(&mut self, id: impl Into<PathId>, bytes: Vec<u8>) {
        self.objects.insert(id.into(), bytes);
    }
    pub fn add_external(&mut self, e: FileIdentifier) {
        self.additional.push(e)
    }
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty() && self.additional.is_empty()
    }
}
pub struct SerializedFileEditSession<'a> {
    file: &'a SerializedFile,
    edits: SerializedFileEdits,
    options: ReadOptions<'a>,
}
impl<'a> SerializedFileEditSession<'a> {
    pub fn new(file: &'a SerializedFile) -> Self {
        Self::with_options(file, ReadOptions::default())
    }
    pub fn with_options(file: &'a SerializedFile, options: ReadOptions<'a>) -> Self {
        Self {
            file,
            options,
            edits: SerializedFileEdits::default(),
        }
    }
    pub fn file(&self) -> &'a SerializedFile {
        self.file
    }
    pub fn edits(&self) -> &SerializedFileEdits {
        &self.edits
    }
    pub fn edits_mut(&mut self) -> &mut SerializedFileEdits {
        &mut self.edits
    }
    pub fn into_edits(self) -> SerializedFileEdits {
        self.edits
    }
    pub fn set_raw_data(&mut self, id: impl Into<PathId>, bytes: Vec<u8>) {
        self.edits.set_object_bytes(id, bytes)
    }
    pub fn edit_object(
        &mut self,
        id: impl Into<PathId>,
        edit: impl FnOnce(&mut UnityClass) -> Result<()>,
    ) -> Result<()> {
        let id = id.into();
        let h = self
            .file
            .object(id)
            .ok_or_else(|| Error::not_found(format!("object {id:?}")))?;
        let schema = h.schema(self.options)?;
        let data = self.edits.get(id).unwrap_or_else(|| h.raw_data());
        if schema.coverage != SchemaCoverage::Complete {
            return Err(Error::unsupported("cannot overwrite incomplete schema"));
        }
        let mut obj = h.decode(data, &schema, self.options)?;
        if obj.coverage != SchemaCoverage::Complete {
            return Err(Error::unsupported("cannot overwrite partial schema"));
        }
        edit(&mut obj.class)?;
        if obj.class.class_id != h.info().class_id
            || obj.class.class_name != schema.tree.nodes()[0].type_name
        {
            return Err(Error::unsupported(
                "cannot change serialized object class identity",
            ));
        }
        let mut w = BinaryWriter::new(self.file.header.endian);
        schema.tree.encode(
            &mut w,
            &UnityValue::object(obj.class.into_properties()),
            h.options(self.options),
        )?;
        self.set_raw_data(id, w.into_bytes());
        Ok(())
    }
    pub fn save_typetree(
        &mut self,
        id: impl Into<PathId>,
        fields: &indexmap::IndexMap<String, UnityValue>,
    ) -> Result<()> {
        self.edit_object(id, |class| {
            class.properties_mut().clone_from(fields);
            Ok(())
        })
    }
}
pub struct SerializedFileWriter;
impl SerializedFileWriter {
    pub fn save(file: &SerializedFile, edits: &SerializedFileEdits) -> Result<Vec<u8>> {
        let mut out = Cursor::new(vec![]);
        Self::write_to(file, edits, &mut out)?;
        Ok(out.into_inner())
    }
    /// Only the object records and appended externals change. Preserve all other metadata
    /// verbatim, including legacy type fields, mhtt hashes and shared subtree references.
    pub fn write_to(
        file: &SerializedFile,
        edits: &SerializedFileEdits,
        out: impl Write + Seek,
    ) -> Result<()> {
        let h = &file.header;
        let v = h.version;
        if edits.objects.keys().any(|k| !file.index.contains_key(k)) {
            return Err(Error::not_found("unknown object edit"));
        }
        let meta = &file.data[h.metadata.clone()];
        let mut m = BinaryWriter::new(h.endian);
        m.write(&meta[..file.external_range.end])?;
        let mut sorted: Vec<_> = file.objects.iter().collect();
        sorted.sort_by_key(|o| o.path_id);
        let bytes = |o: &ObjectInfo| edits.get(o.path_id).unwrap_or(&file.data[o.bytes.clone()]);
        let mut data_len = 0;
        for (slot, obj) in file.objects.iter().zip(&sorted) {
            m.seek(slot.entry.start)?;
            let record = &meta[obj.entry.clone()];
            m.write(record)?;
            let suffix = 4
                + usize::from(v < 16) * 2
                + usize::from(v < 17) * 2
                + usize::from(matches!(v, 15 | 16));
            let size_pos = slot.entry.end - suffix - 4;
            if v >= 22 {
                m.seek(size_pos - 8)?;
                m.u64(data_len as u64)?
            } else {
                m.seek(size_pos - 4)?;
                m.u32(narrow(data_len)?)?
            }
            let n = bytes(obj).len();
            m.u32(narrow(n)?)?;
            data_len = aligned(add(data_len, n)?, 8)?;
        }
        m.seek(file.external_range.end)?;
        let mut seen: HashSet<_> = file
            .externals
            .iter()
            .map(|e| (e.guid, e.type_, e.path.as_str()))
            .collect();
        let mut count = file.externals.len();
        for e in &edits.additional {
            if seen.insert((e.guid, e.type_, &e.path)) {
                count += 1;
                if v >= 6 {
                    m.cstring(&e.temp_empty)?
                }
                if v >= 5 {
                    m.write(&e.guid.0)?;
                    m.i32(e.type_)?
                }
                m.cstring(&e.path)?
            }
        }
        m.write(&meta[file.external_range.end..])?;
        m.seek(file.external_range.start)?;
        m.u32(narrow(count)?)?;
        let metadata = m.into_bytes();
        let header_len = if v < 9 { 16 } else { h.metadata.start };
        let offset = if v < 9 {
            h.data_offset
        } else {
            aligned(add(header_len, metadata.len())?, 16)?
        };
        let mut total = add(offset, data_len)?;
        if v < 9 {
            total = add(total, metadata.len() + 1)?
        }
        let mut w = BinaryWriter::with_stream(out, Endian::Big);
        let start = w.position()?;
        w.write(&file.data[..header_len])?;
        if v >= 22 {
            w.seek(add(start, 20)?)?;
            w.u32(narrow(metadata.len())?)?;
            w.u64(total as u64)?;
            w.u64(offset as u64)?
        } else {
            w.seek(start)?;
            w.u32(narrow(metadata.len() + usize::from(v < 9))?)?;
            w.u32(narrow(total)?)?;
            w.u32(v)?;
            w.u32(narrow(offset)?)?
        }
        w.seek(add(start, header_len)?)?;
        if v >= 9 {
            w.write(&metadata)?
        }
        let pos = w.position()? - start;
        w.zeros(offset - pos)?;
        for obj in sorted {
            let b = bytes(obj);
            w.write(b)?;
            w.zeros(aligned(b.len(), 8)? - b.len())?
        }
        if v < 9 {
            w.u8(u8::from(h.endian == Endian::Big))?;
            w.write(&metadata)?
        }
        Ok(())
    }
}
