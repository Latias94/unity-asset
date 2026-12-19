use super::*;
use crate::{
    BinaryWriter, Endian, Error, Result, add, io::aligned, narrow, typetree::SchemaCoverage,
};
use std::{
    collections::HashMap,
    io::{Cursor, Seek, Write},
};
use unity_asset_core::{PathId, UnityClass, UnityValue};

pub fn allocate_external_file_id(
    version: u32,
    externals: &mut Vec<FileIdentifier>,
    candidate: &FileIdentifier,
) -> Result<i32> {
    if candidate.temp_empty.as_bytes().contains(&0) || candidate.path.as_bytes().contains(&0) {
        return Err(Error::format("external identifier contains embedded NUL"));
    }
    if version < 5
        && (!candidate.guid.is_zero() || candidate.type_ != 0 || !candidate.temp_empty.is_empty())
    {
        return Err(Error::format(format!(
            "SerializedFile v{version} cannot represent external GUID, type, or temp_empty"
        )));
    }
    if version == 5 && !candidate.temp_empty.is_empty() {
        return Err(Error::format(
            "SerializedFile v5 cannot represent external temp_empty",
        ));
    }
    if let Some(index) = externals.iter().position(|existing| {
        existing.temp_empty == candidate.temp_empty
            && existing.guid == candidate.guid
            && existing.type_ == candidate.type_
            && existing.path == candidate.path
    }) {
        return i32::try_from(index + 1)
            .map_err(|_| Error::invalid_data("external file ID exceeds i32"));
    }
    let id = i32::try_from(externals.len() + 1)
        .map_err(|_| Error::invalid_data("external file ID exceeds i32"))?;
    externals.push(candidate.clone());
    Ok(id)
}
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
        let mut externals = file.externals.clone();
        for e in &edits.additional {
            allocate_external_file_id(v, &mut externals, e)?;
        }
        for e in externals.iter().skip(file.externals.len()) {
            if v >= 6 {
                m.cstring(&e.temp_empty)?
            }
            if v >= 5 {
                m.write(&e.guid.0)?;
                m.i32(e.type_)?
            }
            m.cstring(&e.path)?
        }
        m.write(&meta[file.external_range.end..])?;
        m.seek(file.external_range.start)?;
        m.u32(narrow(externals.len())?)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use unity_asset_core::Guid;

    fn external(path: &str, guid: u8, type_: i32, temp_empty: &str) -> FileIdentifier {
        FileIdentifier {
            path: path.into(),
            guid: Guid([guid; 16]),
            type_,
            temp_empty: temp_empty.into(),
        }
    }

    #[test]
    fn reuses_lowest_exact_external_id_and_preserves_order() {
        let first = external("shared", 1, 0, "a");
        let mut table = vec![first.clone(), external("other", 2, 0, "b"), first.clone()];
        assert_eq!(allocate_external_file_id(6, &mut table, &first).unwrap(), 1);
        let added = external("new", 3, 4, "c");
        assert_eq!(allocate_external_file_id(6, &mut table, &added).unwrap(), 4);
        assert_eq!(table[3], added);
    }

    #[test]
    fn temp_empty_participates_in_matching() {
        let mut table = vec![external("same", 1, 0, "one")];
        let different = external("same", 1, 0, "two");
        assert_eq!(
            allocate_external_file_id(6, &mut table, &different).unwrap(),
            2
        );
    }

    #[test]
    fn rejects_unrepresentable_versions_and_nuls() {
        let mut table = Vec::new();
        assert!(allocate_external_file_id(4, &mut table, &external("a", 1, 0, "")).is_err());
        assert!(allocate_external_file_id(4, &mut table, &external("a", 0, 1, "")).is_err());
        assert!(allocate_external_file_id(5, &mut table, &external("a", 0, 0, "x")).is_err());
        assert!(allocate_external_file_id(6, &mut table, &external("a\0b", 0, 0, "")).is_err());
        assert!(allocate_external_file_id(6, &mut table, &external("a", 0, 0, "x\0")).is_err());
    }
}
