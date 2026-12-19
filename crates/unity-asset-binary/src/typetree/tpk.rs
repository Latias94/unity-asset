use super::{common_strings::CommonStrings, *};
use crate::{
    BinaryReader, CompressionCodec as Codec, Endian, Error, Result, UnityVersion, check_limit,
};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::{Arc, Mutex},
};
#[derive(Default)]
struct Roots {
    editor: Option<u16>,
    release: Option<u16>,
}
struct Node {
    ty: u16,
    name: u16,
    size: i32,
    version: u16,
    flags: u8,
    meta: u32,
    children: Vec<u16>,
}
pub struct TpkTypeTreeRegistry {
    classes: HashMap<i32, BTreeMap<u64, Roots>>,
    nodes: Vec<Node>,
    strings: Vec<String>,
    common: BTreeMap<u64, CommonStrings>,
    cache: Mutex<HashMap<u16, Arc<TypeTree>>>,
}
impl TpkTypeTreeRegistry {
    /// Shared class database and compiled tree cache.
    #[cfg(feature = "builtin-tpk")]
    pub fn builtin() -> Result<&'static Self> {
        static TPK: std::sync::OnceLock<std::result::Result<TpkTypeTreeRegistry, String>> =
            std::sync::OnceLock::new();
        TPK.get_or_init(|| {
            Self::from_bytes(include_bytes!("../../resources/lzma.tpk")).map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| Error::format(format!("embedded TPK: {e}")))
    }
    /// Stable order, including classes removed in recent releases.
    pub fn class_ids(&self) -> Vec<i32> {
        let mut ids: Vec<_> = self.classes.keys().copied().collect();
        ids.sort_unstable();
        ids
    }
    /// Newest available schema, preferring release over editor at the same version.
    pub fn resolve_latest(&self, class_id: i32) -> Option<TypeTree> {
        let root = self
            .classes
            .get(&class_id)?
            .values()
            .rev()
            .find_map(|r| r.release.or(r.editor))?;
        self.build(root).ok().map(|tree| (*tree).clone())
    }
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self> {
        Self::from_bytes(&std::fs::read(path)?)
    }
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let mut h = BinaryReader::new(data, Endian::Little);
        if h.read_slice(4)? != b"TPK*" {
            return Err(Error::format("bad TPK magic"));
        }
        let version = h.u8()?;
        if !matches!(version, 1 | 2) {
            return Err(Error::unsupported("TPK version"));
        }
        let codec = match h.u8()? {
            0 => Codec::None,
            1 => Codec::Lz4,
            2 => Codec::Lzma,
            3 => Codec::Brotli,
            _ => return Err(Error::unsupported("TPK codec")),
        };
        if h.u8()? != 0 {
            return Err(Error::unsupported("TPK data type"));
        }
        h.read_slice(5)?;
        let compressed = h.u32()? as usize;
        let len = h.u32()? as usize;
        check_limit("TPK payload", len, 64 << 20)?;
        let bytes = codec.decompress(h.read_slice(compressed)?, len)?;
        let mut r = BinaryReader::new(&bytes, Endian::Little);
        r.u64()?;
        let versions = r.count(8)?;
        r.read_slice(versions * 8)?;
        let mut classes = HashMap::new();
        for _ in 0..check_limit("TPK classes", r.count(8)?, 65536)? {
            let id = r.i32()?;
            if classes.contains_key(&id) {
                return Err(Error::invalid_data(format!("duplicate TPK class ID {id}")));
            }
            let mut history = BTreeMap::new();
            let mut previous_version = None;
            for _ in 0..check_limit("TPK history", r.count(9)?, 65536)? {
                let v = r.u64()?;
                if previous_version.is_some_and(|previous| v <= previous) {
                    return Err(Error::invalid_data(format!(
                        "TPK class {id} version records are not strictly increasing"
                    )));
                }
                previous_version = Some(v);
                let mut roots = Roots::default();
                if r.u8()? != 0 {
                    r.u32()?;
                    let flags = r.u8()?;
                    if flags & 64 != 0 {
                        roots.editor = Some(r.u16()?)
                    }
                    if flags & 128 != 0 {
                        roots.release = Some(r.u16()?)
                    }
                }
                history.insert(v, roots);
            }
            classes.insert(id, history);
        }
        let mut tables = vec![];
        for _ in 0..check_limit("common versions", r.count(9)?, 4096)? {
            let v = r.u64()?;
            let mut pairs = vec![];
            let mut count = 0;
            if version == 1 {
                count = r.u8()? as usize
            } else {
                for _ in 0..r.count(4)? {
                    pairs.push((r.u16()?, r.u16()?))
                }
            }
            tables.push((v, count, pairs));
        }
        let mut indices = vec![];
        if version == 1 {
            for _ in 0..r.count(2)? {
                indices.push(r.u16()?)
            }
        }
        let mut nodes = vec![];
        for _ in 0..check_limit("TPK nodes", r.count(17)?, 65536)? {
            let mut node = Node {
                ty: r.u16()?,
                name: r.u16()?,
                size: r.i32()?,
                version: r.u16()?,
                flags: r.u8()?,
                meta: r.u32()?,
                children: vec![],
            };
            for _ in 0..r.u16()? {
                node.children.push(r.u16()?)
            }
            nodes.push(node)
        }
        let mut strings = vec![];
        for _ in 0..check_limit("TPK strings", r.count(1)?, 65536)? {
            let mut len = 0;
            for shift in (0..=28).step_by(7) {
                let b = r.u8()?;
                len |= usize::from(b & 127) << shift;
                if b & 128 == 0 {
                    break;
                }
                if shift == 28 {
                    return Err(Error::format("invalid TPK varint"));
                }
            }
            strings.push(r.string(check_limit("TPK string", len, 65535)?)?)
        }
        if r.remaining() != 0 {
            return Err(Error::format("unexpected TPK trailer"));
        }
        let mut common = BTreeMap::new();
        let mut total = 0;
        for (v, count, pairs) in tables {
            let mut map = CommonStrings::default();
            let mut offset = 0;
            let mut insert = |offset, id: u16| -> Result<u32> {
                let s = strings
                    .get(id as usize)
                    .ok_or_else(|| Error::format("bad common string index"))?;
                total = check_limit("common strings", total + s.len() + 64, 32 << 20)?;
                map.0.insert(offset, s.clone());
                Ok(s.len() as u32 + 1)
            };
            for &id in indices
                .get(..count)
                .ok_or_else(|| Error::format("bad common count"))?
            {
                offset += insert(offset, id)?
            }
            for (off, id) in pairs {
                insert(off.into(), id)?;
            }
            common.insert(v, map);
        }
        Ok(Self {
            classes,
            nodes,
            strings,
            common,
            cache: Mutex::default(),
        })
    }
    pub fn common_strings(&self, version: &UnityVersion) -> Option<&CommonStrings> {
        self.common
            .range(..=version.packed())
            .next_back()
            .map(|(_, t)| t)
    }
    fn build(&self, root: u16) -> Result<Arc<TypeTree>> {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tree) = cache.get(&root) {
            return Ok(tree.clone());
        }
        let mut stack = vec![(root, 0u8)];
        let mut path = vec![];
        let mut out = vec![];
        let mut total = 0;
        while let Some((id, level)) = stack.pop() {
            path.truncate(level as usize);
            if level > 128 || path.contains(&id) {
                return Err(Error::format("cyclic or deep TPK tree"));
            }
            path.push(id);
            let n = self
                .nodes
                .get(id as usize)
                .ok_or_else(|| Error::format("bad TPK node index"))?;
            let get = |s: u16| {
                self.strings
                    .get(s as usize)
                    .ok_or_else(|| Error::format("bad TPK string index"))
            };
            let ty = get(n.ty)?;
            let name = get(n.name)?;
            total = check_limit(
                "TPK expansion",
                total + ty.len() + name.len() + 128 + n.children.len() * 4,
                32 << 20,
            )?;
            out.push(TypeNode {
                index: out.len() as i32,
                level,
                type_name: ty.clone(),
                name: name.clone(),
                byte_size: n.size,
                version: n.version.into(),
                type_flags: n.flags.into(),
                meta_flags: n.meta,
                ..Default::default()
            });
            stack.extend(n.children.iter().rev().map(|&id| (id, level + 1)));
        }
        let tree = Arc::new(TypeTree::new(out)?);
        cache.insert(root, tree.clone());
        Ok(tree)
    }
}
impl SchemaResolver for TpkTypeTreeRegistry {
    fn resolve(&self, k: &SchemaKey) -> Result<Option<ResolvedSchema>> {
        let v = UnityVersion::parse(&k.unity_version)?.packed();
        let root = self
            .classes
            .get(&k.class_id.0)
            .and_then(|h| h.range(..=v).next_back())
            .and_then(|(_, r)| match k.mode {
                SchemaMode::Editor => r.editor,
                SchemaMode::Release => r.release,
            });
        root.map(|id| self.build(id).map(|t| ResolvedSchema::class(t, k)))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TpkClassEntry<'a> = (i32, &'a [(u64, Option<u16>)]);

    fn tpk(classes: &[TpkClassEntry<'_>]) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.extend(0u64.to_le_bytes());
        payload.extend(0u32.to_le_bytes());
        payload.extend((classes.len() as u32).to_le_bytes());
        for &(class_id, history) in classes {
            payload.extend(class_id.to_le_bytes());
            payload.extend((history.len() as u32).to_le_bytes());
            for &(version, root) in history {
                payload.extend(version.to_le_bytes());
                match root {
                    Some(root) => {
                        payload.push(1);
                        payload.extend(0u32.to_le_bytes());
                        payload.push(128);
                        payload.extend(root.to_le_bytes());
                    }
                    None => payload.push(0),
                }
            }
        }
        payload.extend(0u32.to_le_bytes());
        payload.extend(1u32.to_le_bytes());
        payload.extend(0u16.to_le_bytes());
        payload.extend(1u16.to_le_bytes());
        payload.extend((-1i32).to_le_bytes());
        payload.extend(1u16.to_le_bytes());
        payload.push(0);
        payload.extend(0u32.to_le_bytes());
        payload.extend(0u16.to_le_bytes());
        payload.extend(2u32.to_le_bytes());
        for value in ["Root", "Base"] {
            payload.push(value.len() as u8);
            payload.extend(value.as_bytes());
        }
        let mut output = b"TPK*".to_vec();
        output.extend([2, 0, 0, 0, 0, 0, 0, 0]);
        output.extend((payload.len() as u32).to_le_bytes());
        output.extend((payload.len() as u32).to_le_bytes());
        output.extend(payload);
        output
    }

    #[test]
    fn rejects_duplicate_class_versions() {
        let data = tpk(&[(1, &[(2, Some(0)), (2, None)])]);
        let error = match TpkTypeTreeRegistry::from_bytes(&data) {
            Ok(_) => panic!("duplicate version accepted"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("strictly increasing"),
            "{error:?}"
        );
    }

    #[test]
    fn rejects_out_of_order_class_versions() {
        let data = tpk(&[(1, &[(3, Some(0)), (2, None)])]);
        let error = match TpkTypeTreeRegistry::from_bytes(&data) {
            Ok(_) => panic!("out-of-order version accepted"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("strictly increasing"),
            "{error:?}"
        );
    }

    #[test]
    fn rejects_duplicate_class_ids() {
        let data = tpk(&[(1, &[(2, Some(0))]), (1, &[(3, Some(0))])]);
        let error = match TpkTypeTreeRegistry::from_bytes(&data) {
            Ok(_) => panic!("duplicate class ID accepted"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("duplicate TPK class ID"),
            "{error:?}"
        );
    }

    #[test]
    fn preserves_missing_class_tombstones() {
        let data = tpk(&[(1, &[(2, Some(0)), (3, None)])]);
        let registry =
            TpkTypeTreeRegistry::from_bytes(&data).unwrap_or_else(|error| panic!("{error:?}"));
        let history = registry.classes.get(&1).unwrap();
        assert!(history.get(&2).unwrap().release.is_some());
        assert!(history.get(&3).unwrap().release.is_none());
    }

    #[cfg(feature = "builtin-tpk")]
    #[test]
    fn builtin_tpk_loads_after_validation() {
        let registry = TpkTypeTreeRegistry::builtin().unwrap();
        assert!(!registry.class_ids().is_empty());
    }
}
