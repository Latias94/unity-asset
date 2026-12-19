use super::{Attributes, Definition, Field, Name, Sig, Types};
use crate::{Error, Result, check_limit};
use clrmeta::{
    CodedIndex, CodedIndexKind, Metadata, MetadataRoot, TableId, TablesHeader, reader::Reader,
};
use object::read::pe::{ImageNtHeaders, PeFile, PeFile32, PeFile64};
use std::collections::HashMap;

fn bad(e: impl std::fmt::Display) -> Error {
    Error::format(format!("CLR metadata: {e}"))
}

pub(super) fn metadata(bytes: &[u8]) -> Result<Option<&[u8]>> {
    if let Ok(pe) = PeFile32::parse(bytes) {
        return cli_metadata(pe);
    }
    cli_metadata(PeFile64::parse(bytes).map_err(bad)?)
}
fn cli_metadata<Pe: ImageNtHeaders>(pe: PeFile<'_, Pe>) -> Result<Option<&[u8]>> {
    let Some(directory) = pe.data_directory(object::pe::IMAGE_DIRECTORY_ENTRY_COM_DESCRIPTOR)
    else {
        return Ok(None);
    };
    let sections = pe.section_table();
    let cli = directory.data(pe.data(), &sections).map_err(bad)?;
    let mut reader = Reader::new(cli);
    let size = reader.read_u32().map_err(bad)? as usize;
    if size < 72 || size > cli.len() {
        return Err(bad("invalid COR20 header length"));
    }
    reader.read_u32().map_err(bad)?;
    let rva = reader.read_u32().map_err(bad)?;
    let len = reader.read_u32().map_err(bad)? as usize;
    let data = sections
        .pe_data_at(pe.data(), rva)
        .and_then(|x| x.get(..len))
        .ok_or_else(|| bad("invalid metadata range"))?;
    Ok(Some(data))
}
pub(super) fn parse(bytes: &[u8]) -> Result<Types> {
    definitions(metadata(bytes)?.ok_or_else(|| bad("missing CLI directory"))?)
}

// clrmeta indexes the tables stream directly and reserves space for each row count.
// Check both against the bounded PE directory before handing it the input.
fn checked_metadata(data: &[u8]) -> Result<Metadata> {
    let root = MetadataRoot::parse(data).map_err(bad)?;
    for s in &root.streams {
        if s.offset
            .checked_add(s.size)
            .is_none_or(|end| end as usize > data.len())
        {
            return Err(bad("invalid stream range"));
        }
    }
    let s = root.tables_stream().ok_or_else(|| bad("missing tables"))?;
    let mut r = Reader::new(&data[s.offset as usize..][..s.size as usize]);
    let header = TablesHeader::parse(&mut r, s.name == "#-").map_err(bad)?;
    let rows: u64 = header.row_counts.iter().copied().map(u64::from).sum();
    if rows * 2 > r.remaining() as u64 {
        return Err(bad("impossible table counts"));
    }
    Metadata::parse(data).map_err(bad)
}
struct Names<'a> {
    md: &'a Metadata,
    assembly: String,
    parents: HashMap<u32, u32>,
}
impl Names<'_> {
    fn string(&self, index: u32) -> Result<&str> {
        self.md.strings.get(index).map_err(bad)
    }
    fn get(&self, token: CodedIndex, depth: usize) -> Result<Name> {
        check_limit("CLR nested types", depth, 64)?;
        let row = token.row;
        match token.table {
            Some(TableId::TypeDef) => {
                let t = self
                    .md
                    .get_type_def(row)
                    .ok_or_else(|| bad("invalid TypeDef"))?;
                let short = self.string(t.type_name)?;
                if let Some(&parent) = self.parents.get(&row) {
                    let mut name = self.get(
                        CodedIndex {
                            table: Some(TableId::TypeDef),
                            row: parent,
                        },
                        depth + 1,
                    )?;
                    name.full.push('+');
                    name.full.push_str(short);
                    return Ok(name);
                }
                Ok(Name::script(
                    &self.assembly,
                    self.string(t.type_namespace)?,
                    short,
                ))
            }
            Some(TableId::TypeRef) => {
                let t = self
                    .md
                    .get_type_ref(row)
                    .ok_or_else(|| bad("invalid TypeRef"))?;
                let short = self.string(t.type_name)?;
                let scope = t.resolution_scope;
                let assembly = match scope.table {
                    Some(TableId::TypeRef) => {
                        let mut name = self.get(scope, depth + 1)?;
                        name.full.push('+');
                        name.full.push_str(short);
                        return Ok(name);
                    }
                    Some(TableId::AssemblyRef) => {
                        let a = self
                            .md
                            .assembly_refs
                            .get(scope.row.wrapping_sub(1) as usize)
                            .ok_or_else(|| bad("invalid AssemblyRef"))?;
                        self.string(a.name)?
                    }
                    _ => &self.assembly,
                };
                Ok(Name::script(
                    assembly,
                    self.string(t.type_namespace)?,
                    short,
                ))
            }
            _ => Err(bad("invalid named type")),
        }
    }
    fn attribute(&self, ctor: CodedIndex) -> Option<Name> {
        match ctor.table? {
            TableId::MemberRef => {
                let member = self.md.member_refs.get(ctor.row.checked_sub(1)? as usize)?;
                self.get(member.class, 0).ok()
            }
            TableId::MethodDef => {
                let owner = self
                    .md
                    .type_defs
                    .partition_point(|t| t.method_list <= ctor.row);
                self.get(
                    CodedIndex {
                        table: Some(TableId::TypeDef),
                        row: owner as u32,
                    },
                    0,
                )
                .ok()
            }
            _ => None,
        }
    }
    // ECMA-335 II.23.2.4. Decode just Unity-eligible signatures with bounded recursion.
    fn signature(&self, r: &mut Reader<'_>, depth: usize) -> Result<Sig> {
        check_limit("CLR signature depth", depth, 32)?;
        let tag = r.read_u8().map_err(bad)?;
        if let Some(primitive) = Sig::primitive(tag) {
            return Ok(primitive);
        }
        let token = |r: &mut Reader<'_>| -> Result<Name> {
            let coded = CodedIndex::decode(
                CodedIndexKind::TypeDefOrRef,
                r.read_compressed_uint().map_err(bad)?,
            );
            self.get(coded, 0)
        };
        match tag {
            0x11 | 0x12 => Ok(Sig::Named(token(r)?)),
            0x13 => Ok(Sig::Var(r.read_compressed_uint().map_err(bad)?)),
            0x1d => Ok(Sig::Array(self.signature(r, depth + 1)?.into())),
            0x15 => {
                if !matches!(r.read_u8().map_err(bad)?, 0x11 | 0x12) {
                    return Err(bad("invalid generic type"));
                }
                let name = token(r)?;
                let count = r.read_compressed_uint().map_err(bad)?;
                check_limit("CLR generic arguments", count as usize, r.remaining())?;
                let args = (0..count)
                    .map(|_| self.signature(r, depth + 1))
                    .collect::<Result<_>>()?;
                Ok(Sig::generic(name, args))
            }
            0x1f | 0x20 => {
                r.read_compressed_uint().map_err(bad)?;
                self.signature(r, depth + 1)
            }
            0x1e => {
                r.read_compressed_uint().map_err(bad)?;
                Ok(Sig::Skip)
            }
            0x0f | 0x10 => {
                self.signature(r, depth + 1)?;
                Ok(Sig::Skip)
            }
            0x14 => {
                self.signature(r, depth + 1)?;
                r.read_compressed_uint().map_err(bad)?;
                for _ in 0..2 {
                    let count = r.read_compressed_uint().map_err(bad)?;
                    for _ in 0..count {
                        r.read_compressed_uint().map_err(bad)?;
                    }
                }
                Ok(Sig::Skip)
            }
            0x01 | 0x16 | 0x18 | 0x19 | 0x1b | 0x1c => Ok(Sig::Skip),
            _ => Err(bad(format!("invalid element type {tag:#x}"))),
        }
    }
}
pub(super) fn definitions(data: &[u8]) -> Result<Types> {
    let md = checked_metadata(data)?;
    let assembly = md
        .assembly()
        .filter(|a| !a.name.is_empty())
        .ok_or_else(|| bad("missing assembly name"))?
        .name;
    let names = Names {
        md: &md,
        assembly,
        parents: md
            .nested_classes
            .iter()
            .map(|t| (t.nested_class, t.enclosing_class))
            .collect(),
    };
    let mut attrs = HashMap::<_, Attributes>::new();
    for attr in &md.custom_attributes {
        if let Some(table @ (TableId::TypeDef | TableId::Field)) = attr.parent.table
            && let Some(name) = names.attribute(attr.attr_type)
        {
            attrs
                .entry((table, attr.parent.row))
                .or_default()
                .add(&name.full);
        }
    }
    let mut arities = HashMap::new();
    for param in &md.generic_params {
        if param.owner.table == Some(TableId::TypeDef) {
            *arities.entry(param.owner.row).or_default() += 1;
        }
    }
    let mut types = Types::new();
    for (i, t) in md.type_defs.iter().enumerate() {
        let row = i as u32 + 1;
        let name = names.get(
            CodedIndex {
                table: Some(TableId::TypeDef),
                row,
            },
            0,
        )?;
        let end = md
            .type_defs
            .get(i + 1)
            .map_or(md.fields.len() as u32 + 1, |next| next.field_list);
        if t.field_list == 0 || end < t.field_list || end as usize > md.fields.len() + 1 {
            return Err(bad("invalid FieldList"));
        }
        let mut fields = Vec::new();
        for index in t.field_list..end {
            let index = md
                .field_ptrs
                .get(index as usize - 1)
                .map_or(index, |p| p.field);
            let f = md
                .fields
                .get(index.wrapping_sub(1) as usize)
                .ok_or_else(|| bad("invalid field index"))?;
            let mut r = Reader::new(md.blobs.get(f.signature).map_err(bad)?);
            if r.read_u8().map_err(bad)? != 6 {
                return Err(bad("invalid field signature"));
            }
            fields.push(Field {
                name: names.string(f.name)?.into(),
                sig: names.signature(&mut r, 0)?,
                flags: f.flags,
                attrs: attrs.remove(&(TableId::Field, index)).unwrap_or_default(),
            });
        }
        let base = if t.extends.is_null() {
            None
        } else if t.extends.table == Some(TableId::TypeSpec) {
            let spec = md
                .type_specs
                .get(t.extends.row.wrapping_sub(1) as usize)
                .ok_or_else(|| bad("invalid base TypeSpec"))?;
            let mut reader = Reader::new(md.blobs.get(spec.signature).map_err(bad)?);
            Some(names.signature(&mut reader, 0)?)
        } else {
            Some(Sig::Named(names.get(t.extends, 0)?))
        };
        let serializable = t.flags & 0x2000 != 0
            || attrs
                .get(&(TableId::TypeDef, row))
                .is_some_and(|a| a.serializable);
        types.insert(
            name,
            Definition {
                base,
                fields,
                serializable,
                arity: arities.get(&row).copied().unwrap_or_default(),
                approximate: false,
            },
        );
    }
    Ok(types)
}
