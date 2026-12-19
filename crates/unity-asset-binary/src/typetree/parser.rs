use super::{TypeNode, TypeTree, common_strings::CommonStrings};
use crate::{BinaryReader, Error, Result, check_limit, size};
use std::{collections::HashMap, sync::Arc};
#[derive(Debug, Default, Clone)]
pub struct TreeBlob {
    pub hash: [u8; 16],
    pub version: u32,
    pub ref_hashes: Vec<[u8; 16]>,
    pub tree: Option<Arc<TypeTree>>,
}
impl TreeBlob {
    pub fn parse(r: &mut BinaryReader, v: u32, common: &CommonStrings) -> Result<Self> {
        let mut blob = Self {
            version: v,
            ..Default::default()
        };
        if v >= 23 {
            blob.hash = r.array()?;
            let n = r.u32()? as usize;
            if n == 0 {
                return Ok(blob);
            }
            let mut payload = BinaryReader::new(r.read_slice(n)?, r.endian);
            if payload.read_slice(4)? != b"mhtt" {
                return Err(Error::format("missing mhtt"));
            }
            blob.version = payload.u32()?;
            blob.tree = read_blob(&mut payload, blob.version, common)?;
            for _ in 0..payload.count(16)? {
                blob.ref_hashes.push(payload.array()?)
            }
            if payload.remaining() != 0 {
                return Err(Error::format("unexpected mhtt trailer"));
            }
        } else {
            blob.tree = if v == 10 || v >= 12 {
                read_blob(r, v, common)?
            } else {
                Some(Arc::new(legacy(r, v)?))
            };
        }
        Ok(blob)
    }
    pub(crate) fn expand(
        &self,
        shared: &HashMap<[u8; 16], TreeBlob>,
        budget: &mut usize,
    ) -> Result<Option<Arc<TypeTree>>> {
        let Some(tree) = &self.tree else {
            return Ok(None);
        };
        if !tree.nodes.iter().any(|n| n.type_flags & 32 != 0) {
            return Ok(self.tree.clone());
        }
        fn append(
            blob: &TreeBlob,
            i: usize,
            shared: &HashMap<[u8; 16], TreeBlob>,
            path: &mut Vec<[u8; 16]>,
            out: &mut Vec<TypeNode>,
            depth: u8,
            budget: &mut usize,
        ) -> Result<()> {
            check_limit("shared depth", depth as usize, 128)?;
            let Some(tree) = &blob.tree else {
                return Ok(());
            };
            let node = &tree.nodes[i];
            if node.type_flags & 32 != 0 {
                let key = *blob
                    .ref_hashes
                    .get(size(node.ref_type_hash)?)
                    .ok_or_else(|| Error::format("invalid shared subtree index"))?;
                if path.contains(&key) || path.len() >= 128 {
                    return Err(Error::format("cyclic or deep shared subtree"));
                }
                let child = shared
                    .get(&key)
                    .ok_or_else(|| Error::format("missing shared subtree"))?;
                path.push(key);
                append(child, 0, shared, path, out, depth, budget)?;
                path.pop();
            } else {
                for j in tree.children(i) {
                    let n = &tree.nodes[j];
                    *budget = budget
                        .checked_sub(128 + n.name.len() + n.type_name.len())
                        .ok_or_else(|| Error::invalid_data("shared subtree expansion too large"))?;
                    let mut n = n.clone();
                    n.level = depth + 1;
                    out.push(n);
                    append(blob, j, shared, path, out, depth + 1, budget)?;
                }
            }
            Ok(())
        }
        let mut nodes = vec![tree.nodes[0].clone()];

        append(self, 0, shared, &mut vec![], &mut nodes, 0, budget)?;
        Ok(Some(Arc::new(TypeTree::new(nodes)?)))
    }
}
fn read_blob(
    r: &mut BinaryReader,
    v: u32,
    common: &CommonStrings,
) -> Result<Option<Arc<TypeTree>>> {
    let count = check_limit("nodes", r.count(if v >= 19 { 32 } else { 24 })?, 1 << 20)?;
    let len = r.u32()? as usize;
    let mut nodes = Vec::new();
    for _ in 0..count {
        let version = r.u16()?.into();
        let level = r.u8()?;
        let type_flags = r.u8()?.into();
        let offsets = (r.u32()?, r.u32()?);
        let n = TypeNode {
            level,
            type_flags,
            version,
            byte_size: r.i32()?,
            index: r.i32()?,
            meta_flags: r.u32()?,
            ref_type_hash: if v >= 19 { r.u64()? } else { 0 },
            ..Default::default()
        };
        nodes.push((n, offsets));
    }
    let strings = r.read_slice(len)?;
    if count == 0 {
        return Ok(None);
    }
    let resolve = |offset: u32| -> Result<String> {
        if offset & 0x80000000 != 0 {
            return common
                .get(offset & 0x7fffffff)
                .map(str::to_owned)
                .ok_or_else(|| Error::format(format!("unknown common string {offset:#x}")));
        }
        let mut s = BinaryReader::new(strings, r.endian);
        s.seek(offset as usize)?;
        s.cstring()
    };
    let mut total = 0;
    let mut tree = TypeTree::new(
        nodes
            .into_iter()
            .map(|(mut n, (ty, name))| {
                n.type_name = resolve(ty)?;
                n.name = resolve(name)?;
                total = check_limit(
                    "tree strings",
                    total + n.name.len() + n.type_name.len(),
                    64 << 20,
                )?;
                Ok(n)
            })
            .collect::<Result<_>>()?,
    )?;
    tree.strings = strings.into();
    Ok(Some(Arc::new(tree)))
}
fn legacy(r: &mut BinaryReader, v: u32) -> Result<TypeTree> {
    let mut pending = vec![1];
    let mut nodes = vec![];
    while let Some(left) = pending.last_mut() {
        if *left == 0 {
            pending.pop();
            continue;
        }
        *left -= 1;
        let level = check_limit("tree depth", pending.len() - 1, 128)? as u8;
        let mut n = TypeNode::new(level, r.cstring()?, r.cstring()?);
        n.byte_size = r.i32()?;
        if v == 2 {
            n.variable_count = r.i32()?
        }
        if v != 3 {
            n.index = r.i32()?
        }
        n.type_flags = r.u32()?;
        n.version = r.i32()?;
        if v != 3 {
            n.meta_flags = r.u32()?
        }
        pending.push(r.count(18)?);
        nodes.push(n);
    }
    TypeTree::new(nodes)
}
