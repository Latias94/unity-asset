use super::*;
use crate::{
    BinaryReader, DataView, Error, Result, UnityVersion, add, check_limit, size,
    typetree::{RefTypes, TpkTypeTreeRegistry, TreeBlob, common_strings::CommonStrings},
};
use std::collections::HashMap;
use unity_asset_core::{ClassId, Guid, PathId, ScriptId};
fn read_types(
    r: &mut BinaryReader,
    v: u32,
    trees: bool,
    is_ref: bool,
    common: &CommonStrings,
) -> Result<Vec<SerializedType>> {
    let mut list = vec![];
    for _ in 0..check_limit("types", r.count(4)?, 262144)? {
        let id = r.i32()?;
        let is_stripped_type = v >= 16 && r.u8()? != 0;
        let script_type_index = if v >= 17 { r.i16()? } else { -1 };
        let script_id = if v >= 13
            && ((is_ref && script_type_index >= 0) || (v < 16 && id < 0) || (v >= 16 && id == 114))
        {
            Some(ScriptId(r.array()?))
        } else {
            None
        };
        let old_type_hash = if v >= 13 { r.array()? } else { [0; 16] };
        let blob = if trees {
            TreeBlob::parse(r, v, common)?
        } else {
            TreeBlob::default()
        };
        let mut t = SerializedType {
            raw_type_id: id,
            class_id: ClassId(if id < 0 && v < 16 { 114 } else { id }),
            script_type_index,
            script_id,
            is_stripped_type,
            old_type_hash,
            blob,
            type_tree: None,
            type_dependencies: vec![],
            class_name: String::new(),
            namespace: String::new(),
            assembly_name: String::new(),
        };
        if trees && v >= 21 {
            if is_ref {
                t.class_name = r.cstring()?;
                t.namespace = r.cstring()?;
                t.assembly_name = r.cstring()?;
            } else {
                for _ in 0..r.count(4)? {
                    t.type_dependencies.push(r.i32()?)
                }
            }
        }
        list.push(t)
    }
    Ok(list)
}
impl SerializedFile {
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        Self::from_view(bytes.into())
    }
    pub fn from_view(data: DataView) -> Result<Self> {
        Self::parse(data, None)
    }
    pub fn parse(data: DataView, tpk: Option<&TpkTypeTreeRegistry>) -> Result<Self> {
        let header = SerializedFileHeader::parse(&data)?;
        let v = header.version;
        let mut r = BinaryReader::new(&data[header.metadata.clone()], header.endian);
        let unity_version = if v >= 7 {
            r.cstring()?
        } else {
            "2.5.0f5".into()
        };
        let target_platform = if v >= 8 { r.i32()? } else { 0 };
        let trees = v < 13 || r.u8()? != 0;
        let default = CommonStrings::default();
        let common = tpk
            .and_then(|t| t.common_strings(&UnityVersion::parse(&unity_version).ok()?))
            .unwrap_or(&default);
        let mut types = read_types(&mut r, v, trees, false, common)?;
        let by_id: HashMap<_, _> = types
            .iter()
            .enumerate()
            .map(|(i, t)| (t.raw_type_id, i))
            .collect();
        let big = (7..14).contains(&v) && r.i32()? != 0;
        let mut objects = vec![];
        let mut index = HashMap::new();
        for i in 0..check_limit("objects", r.count(16)?, 4 << 20)? {
            if v >= 14 {
                r.align(4)?
            }
            #[cfg(feature = "write")]
            let entry_start = r.position();
            let path_id = PathId(if big || v >= 14 {
                r.i64()?
            } else {
                r.i32()?.into()
            });
            if path_id.is_null() {
                return Err(Error::invalid_data("object table contains null PathID"));
            }
            if index.insert(path_id, i).is_some() {
                return Err(Error::format("duplicate path ID"));
            }
            let rel = if v >= 22 {
                size(r.u64()?)?
            } else {
                r.u32()? as usize
            };
            let start = add(header.data_offset, rel)?;
            let end = add(start, r.u32()? as usize)?;
            if end > header.data_end {
                return Err(Error::out_of_bounds(
                    start as u64,
                    (end - start) as u64,
                    header.data_end.saturating_sub(start) as u64,
                ));
            }
            let raw_type_id = r.i32()?;
            let (type_index, class_id) = if v < 16 {
                (by_id.get(&raw_type_id).copied(), ClassId(r.u16()?.into()))
            } else {
                let idx = raw_type_id as usize;
                (
                    Some(idx),
                    types
                        .get(idx)
                        .ok_or_else(|| Error::format("bad object type index"))?
                        .class_id,
                )
            };
            let is_destroyed = if v < 11 { r.u16()? } else { 0 };
            let script_type_index = if (11..17).contains(&v) {
                let s = r.i16()?;
                if let Some(k) = type_index {
                    types[k].script_type_index = s;
                }
                s
            } else {
                type_index.map_or(-1, |j| types[j].script_type_index)
            };
            let stripped = if matches!(v, 15 | 16) { r.u8()? } else { 0 };
            objects.push(ObjectInfo {
                path_id,
                class_id,
                raw_type_id,
                type_index,
                is_destroyed,
                stripped,
                script_type_index,
                bytes: start..end,
                #[cfg(feature = "write")]
                entry: entry_start..r.position(),
            });
        }
        let mut script_types = vec![];
        if v >= 11 {
            for _ in 0..r.count(8)? {
                let f = r.i32()?;
                let id = if v >= 14 {
                    r.align(4)?;
                    r.i64()?
                } else {
                    r.i32()?.into()
                };
                script_types.push((f, PathId(id)))
            }
        }
        #[cfg(feature = "write")]
        let external_start = r.position();
        let mut externals = vec![];
        for _ in 0..check_limit("externals", r.count(1)?, 1 << 20)? {
            let mut e = FileIdentifier::default();
            if v >= 6 {
                e.temp_empty = r.cstring()?
            }
            if v >= 5 {
                e.guid = Guid(r.array()?);
                e.type_ = r.i32()?
            }
            e.path = r.cstring()?;
            externals.push(e)
        }
        #[cfg(feature = "write")]
        let external_range = external_start..r.position();
        let mut ref_types = if v >= 20 {
            read_types(&mut r, v, trees, true, common)?
        } else {
            vec![]
        };
        let mut shared = HashMap::new();
        if v >= 26 {
            for _ in 0..r.count(20)? {
                let b = TreeBlob::parse(&mut r, v, common)?;
                if shared.insert(b.hash, b).is_some() {
                    return Err(Error::format("duplicate subtree"));
                }
            }
        }
        let user_information = if v >= 5 { r.cstring()? } else { String::new() };
        let mut expansion_budget = 128 << 20;
        for t in types.iter_mut().chain(&mut ref_types) {
            t.type_tree = if v >= 26 {
                t.blob.expand(&shared, &mut expansion_budget)?
            } else {
                t.blob.tree.clone()
            };
        }
        let mut refs = RefTypes::new();
        for t in &ref_types {
            if let Some(tree) = &t.type_tree {
                refs.insert(
                    (
                        t.assembly_name.clone(),
                        t.namespace.clone(),
                        t.class_name.clone(),
                    ),
                    tree.clone(),
                );
            }
        }
        Ok(Self {
            header,
            enable_type_tree: trees,
            big_id_enabled: big,
            data,
            objects,
            types,
            index,
            refs,
            externals,
            ref_types,
            shared,
            unity_version,
            target_platform,
            user_information,
            script_types,
            #[cfg(feature = "write")]
            external_range,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn serialized_file(path_id: i64) -> Vec<u8> {
        let mut metadata = Vec::new();
        metadata.extend(b"2022.3.1f1\0");
        metadata.extend(19i32.to_le_bytes());
        metadata.push(0);
        metadata.extend(1u32.to_le_bytes());
        metadata.extend(49i32.to_le_bytes());
        metadata.push(0);
        metadata.extend((-1i16).to_le_bytes());
        metadata.extend([0; 16]);
        metadata.extend(1u32.to_le_bytes());
        while metadata.len() % 4 != 0 {
            metadata.push(0);
        }
        metadata.extend(path_id.to_le_bytes());
        metadata.extend(0u64.to_le_bytes());
        metadata.extend(1u32.to_le_bytes());
        metadata.extend(0i32.to_le_bytes());
        metadata.extend(0u32.to_le_bytes());
        metadata.extend(0u32.to_le_bytes());
        metadata.extend(0u32.to_le_bytes());
        metadata.extend(b"comment\0");
        let data_offset = (48 + metadata.len()).next_multiple_of(16);
        let file_size = data_offset + 1;
        let mut output = Vec::new();
        output.extend((metadata.len() as u32).to_be_bytes());
        output.extend((file_size as u32).to_be_bytes());
        output.extend(22u32.to_be_bytes());
        output.extend((data_offset as u32).to_be_bytes());
        output.extend([0, 0, 0, 0]);
        output.extend((metadata.len() as u32).to_be_bytes());
        output.extend((file_size as u64).to_be_bytes());
        output.extend((data_offset as u64).to_be_bytes());
        output.extend(0u64.to_be_bytes());
        output.extend(metadata);
        output.resize(data_offset, 0);
        output.push(7);
        output
    }

    #[test]
    fn rejects_null_object_path_ids() {
        let result = SerializedFile::from_bytes(serialized_file(0));
        assert!(result.is_err(), "{result:?}");
    }

    #[test]
    fn accepts_negative_minimum_object_path_id() {
        let result = SerializedFile::from_bytes(serialized_file(i64::MIN));
        assert!(result.is_ok(), "{result:?}");
        let file = result.unwrap();
        assert_eq!(file.objects()[0].path_id, PathId(i64::MIN));
    }
}
