use super::BundleHeader;
use crate::{CompressionCodec, DataView, Error, Result, SerializedFile, add, check_limit};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use unity_asset_core::{PPtr, UnityClass, UnityValue};
#[derive(Debug, Clone)]
pub struct DirectoryNode {
    pub name: String,
    pub flags: u32,
    pub offset: usize,
    pub size: usize,
}
impl DirectoryNode {
    pub fn is_serialized_file(&self) -> bool {
        self.flags & 4 != 0
    }
}
#[derive(Debug)]
pub struct BlockInfo {
    pub offset: usize,
    pub uncompressed_size: usize,
    pub compressed_size: usize,
    pub flags: u16,
    pub start: usize,
    pub(super) lock: Mutex<()>,
}
#[derive(Clone, Copy)]
pub struct BundleLimits {
    #[cfg(feature = "unitycn")]
    pub unitycn_key: Option<[u8; 16]>,
    pub max_block_size: usize,
    pub max_node_size: usize,
    pub max_blocks: usize,
    pub max_nodes: usize,
    pub max_total_serialized_bytes: usize,
    /// A positive LRU budget retains at least the most recent block.
    pub cache_bytes: usize,
}
impl std::fmt::Debug for BundleLimits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BundleLimits")
            .field("max_block_size", &self.max_block_size)
            .field("max_node_size", &self.max_node_size)
            .field("max_blocks", &self.max_blocks)
            .field("max_nodes", &self.max_nodes)
            .field(
                "max_total_serialized_bytes",
                &self.max_total_serialized_bytes,
            )
            .field("cache_bytes", &self.cache_bytes)
            .finish_non_exhaustive()
    }
}
#[cfg(feature = "unitycn")]
impl BundleLimits {
    pub fn with_unitycn_key(mut self, key: [u8; 16]) -> Self {
        self.unitycn_key = Some(key);
        self
    }
}
impl Default for BundleLimits {
    fn default() -> Self {
        Self {
            #[cfg(feature = "unitycn")]
            unitycn_key: None,
            max_block_size: crate::compression::MAX_OUTPUT,
            max_node_size: 2 << 30,
            max_blocks: 1 << 20,
            max_nodes: 1 << 20,
            max_total_serialized_bytes: 2 << 30,
            cache_bytes: 128 << 20,
        }
    }
}
#[derive(Default, Debug)]
pub(super) struct Cache {
    used: usize,
    items: VecDeque<(usize, Arc<[u8]>)>,
}
impl Cache {
    fn insert(&mut self, index: usize, bytes: &Arc<[u8]>, budget: usize) {
        if budget == 0 {
            return;
        }
        while self.items.len() >= 128
            || self
                .used
                .checked_add(bytes.len())
                .is_none_or(|size| size > budget)
        {
            let Some((_, oldest)) = self.items.pop_back() else {
                break;
            };
            self.used -= oldest.len();
        }
        self.used += bytes.len();
        self.items.push_front((index, bytes.clone()));
    }
}
#[test]
fn oversized_single_block_cache() -> Result<()> {
    let payload = [42; 1024];
    let compressed = lz4_flex::block::compress(&payload);
    let mut info = vec![0; 16];
    info.extend(1u32.to_be_bytes());
    info.extend(1024u32.to_be_bytes());
    info.extend((compressed.len() as u32).to_be_bytes());
    info.extend(2u16.to_be_bytes());
    info.extend(1u32.to_be_bytes());
    info.extend(0u64.to_be_bytes());
    info.extend(1024u64.to_be_bytes());
    info.extend(0u32.to_be_bytes());
    info.extend(b"data\0");
    let mut data = b"UnityFS\0".to_vec();
    data.extend(6u32.to_be_bytes());
    data.extend(b"5.x.x\x002018.4.0f1\0");
    data.extend(((data.len() + 20 + info.len() + compressed.len()) as u64).to_be_bytes());
    data.extend((info.len() as u32).to_be_bytes());
    data.extend((info.len() as u32).to_be_bytes());
    data.extend(64u32.to_be_bytes());
    data.extend(info);
    data.extend(compressed);
    for cache_bytes in [64, 0] {
        let bundle = AssetBundle::from_bytes_with_limits(
            data.clone(),
            BundleLimits {
                cache_bytes,
                ..Default::default()
            },
        )?;
        let first = bundle.block(0)?;
        assert_eq!(bundle.node_bytes(0)?, payload);
        let second = bundle.block(0)?;
        assert_eq!(Arc::ptr_eq(&first, &second), cache_bytes > 0);
        let cache = bundle.cache.lock().unwrap();
        assert_eq!(cache.items.len(), usize::from(cache_bytes > 0));
        assert_eq!(cache.used, if cache_bytes > 0 { 1024 } else { 0 });
    }
    Ok(())
}

#[test]
fn node_range_reads_only_the_requested_multi_block_span() -> Result<()> {
    let bundle = AssetBundle {
        #[cfg(feature = "unitycn")]
        decryptor: None,
        header: BundleHeader {
            signature: "UnityFS".into(),
            version: 6,
            unity_version: String::new(),
            unity_revision: String::new(),
            flags: 0,
            extra: 0,
            hash: [0; 16],
            crc: 0,
        },
        nodes: vec![DirectoryNode {
            name: "data".into(),
            flags: 0,
            offset: 0,
            size: 8,
        }],
        blocks: vec![
            BlockInfo {
                offset: 0,
                uncompressed_size: 4,
                compressed_size: 4,
                flags: 0,
                start: 0,
                lock: Mutex::new(()),
            },
            BlockInfo {
                offset: 4,
                uncompressed_size: 4,
                compressed_size: 4,
                flags: 0,
                start: 4,
                lock: Mutex::new(()),
            },
        ],
        data: DataView::from(vec![0, 1, 2, 3, 4, 5, 6, 7]),
        cache: Mutex::default(),
        limits: BundleLimits::default(),
    };
    assert_eq!(bundle.node_range(0, 2, 4)?, [2, 3, 4, 5]);
    assert_eq!(bundle.node_range(0, 8, 0)?, Vec::<u8>::new());
    assert!(bundle.node_range(0, 7, 2).is_err());
    assert!(bundle.node_range(0, u64::MAX, 1).is_err());
    assert!(bundle.node_range(1, 0, 1).is_err());
    Ok(())
}
#[derive(Debug)]
pub struct AssetBundle {
    #[cfg(feature = "unitycn")]
    pub(super) decryptor: Option<super::ArchiveStorageDecryptor>,
    pub header: BundleHeader,
    pub(super) nodes: Vec<DirectoryNode>,
    pub(super) blocks: Vec<BlockInfo>,
    pub(super) data: DataView,
    pub(super) cache: Mutex<Cache>,
    pub(super) limits: BundleLimits,
}
impl AssetBundle {
    pub fn nodes(&self) -> &[DirectoryNode] {
        &self.nodes
    }
    /// Versions 1-5 have no directory flags. Their directory offsets refer
    /// directly to the already decompressed legacy payload.
    pub fn node_is_serialized_file(&self, index: usize) -> bool {
        let Some(node) = self.nodes.get(index) else {
            return false;
        };
        if self.header.version >= 6 {
            return node.is_serialized_file();
        }
        if node.name.rsplit_once('.').is_some_and(|(_, ext)| {
            ext.eq_ignore_ascii_case("ress") || ext.eq_ignore_ascii_case("resource")
        }) {
            return false;
        }
        let prefix = &self.data[node.offset..node.offset + node.size.min(48)];
        crate::sniff_unity_file_kind_with_len(prefix, node.size as u64)
            == Some(crate::UnityFileKind::SerializedFile)
    }

    /// Prefer a full archive path. Never guess between ambiguous basenames.
    pub fn find_resource_node(&self, path: &str) -> Result<Option<usize>> {
        fn normalized(path: &str) -> &str {
            let path = path.trim_start_matches(['/', '\\']);
            let path = if path
                .get(..8)
                .is_some_and(|p| p.eq_ignore_ascii_case("archive:"))
            {
                &path[8..]
            } else {
                path
            };
            path.trim_start_matches(['/', '\\'])
        }
        fn basename(path: &str) -> &str {
            path.rsplit(['/', '\\']).next().unwrap_or_default()
        }
        let path = normalized(path);
        for full in [true, false] {
            let mut matches = self.nodes.iter().enumerate().filter(|(_, node)| {
                let name = normalized(&node.name);
                if full {
                    name.len() == path.len()
                        && name.bytes().zip(path.bytes()).all(|(a, b)| {
                            a.eq_ignore_ascii_case(&b)
                                || matches!((a, b), (b'/', b'\\') | (b'\\', b'/'))
                        })
                } else {
                    basename(name).eq_ignore_ascii_case(basename(path))
                }
            });
            if let Some((index, _)) = matches.next() {
                if matches.next().is_some() {
                    return Err(Error::conflict(format!("ambiguous bundle resource {path}")));
                }
                return Ok(Some(index));
            }
        }
        Ok(None)
    }
    pub fn blocks(&self) -> &[BlockInfo] {
        &self.blocks
    }
    // Only readers of this block serialize. The short global cache lock is
    // released before decompression. Moving hits prevents duplicate LRU entries.
    fn block(&self, i: usize) -> Result<Arc<[u8]>> {
        let b = &self.blocks[i];
        let _guard = b.lock.lock().unwrap_or_else(|e| e.into_inner());
        let cache = || self.cache.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut c = cache();
            if let Some(j) = c.items.iter().position(|x| x.0 == i) {
                let hit = c.items.remove(j).unwrap();
                let bytes = hit.1.clone();
                c.items.push_front(hit);
                return Ok(bytes);
            }
        }
        let src = &self.data[b.offset..b.offset + b.compressed_size];
        #[cfg(feature = "unitycn")]
        let decrypted;
        #[cfg(feature = "unitycn")]
        let src = if b.flags & 0x100 != 0
            && let Some(d) = &self.decryptor
        {
            check_limit("encrypted block", src.len(), self.limits.max_block_size)?;
            decrypted = d.decrypt_block(src, i)?;
            &decrypted[..]
        } else {
            src
        };
        let bytes: Arc<[u8]> = CompressionCodec::from_flags(b.flags.into())?
            .decode(
                src,
                Some(b.uncompressed_size),
                self.limits.max_block_size,
                false,
            )?
            .into();
        cache().insert(i, &bytes, self.limits.cache_bytes);
        Ok(bytes)
    }
    pub fn node_bytes(&self, i: usize) -> Result<Vec<u8>> {
        let size = self
            .nodes
            .get(i)
            .map(|node| node.size)
            .ok_or_else(|| Error::not_found("directory index"))?;
        self.node_range(i, 0, size as u64)
    }
    pub fn node_range(&self, i: usize, offset: u64, size: u64) -> Result<Vec<u8>> {
        let node = self
            .nodes
            .get(i)
            .ok_or_else(|| Error::not_found("directory index"))?;
        let node_size = u64::try_from(node.size)
            .map_err(|_| Error::invalid_data("directory node size exceeds u64"))?;
        let end = offset
            .checked_add(size)
            .ok_or_else(|| Error::invalid_data("directory range overflow"))?;
        if offset > node_size || end > node_size {
            return Err(Error::out_of_bounds(
                offset,
                size,
                node_size.saturating_sub(offset),
            ));
        }
        let offset = usize::try_from(offset)
            .map_err(|_| Error::invalid_data("directory range offset exceeds address space"))?;
        let size = usize::try_from(size)
            .map_err(|_| Error::invalid_data("directory range size exceeds address space"))?;
        check_limit("node size", size, self.limits.max_node_size)?;
        let start = add(node.offset, offset)?;
        let mut out = vec![];
        out.try_reserve_exact(size)
            .map_err(|_| Error::invalid_data("cannot allocate directory range"))?;
        self.visit_range(start, size, |chunk| {
            out.extend_from_slice(chunk);
            Ok(())
        })?;
        Ok(out)
    }
    pub(super) fn visit_range(
        &self,
        start: usize,
        size: usize,
        mut emit: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        let end = add(start, size)?;
        let first = self
            .blocks
            .partition_point(|b| b.start + b.uncompressed_size <= start);
        for (i, b) in self.blocks.iter().enumerate().skip(first) {
            if b.start >= end {
                break;
            }
            if b.uncompressed_size == 0 {
                continue;
            }
            let range = start.saturating_sub(b.start)..(end - b.start).min(b.uncompressed_size);
            if b.flags & 63 == 0 {
                emit(&self.data[b.offset + range.start..b.offset + range.end])?
            } else {
                emit(&self.block(i)?[range])?
            }
        }
        Ok(())
    }
    pub fn serialized_file(&self, i: usize) -> Result<SerializedFile> {
        SerializedFile::from_bytes(self.node_bytes(i)?)
    }
}
#[derive(Debug)]
pub struct ContainerEntry {
    pub path: String,
    pub asset: PPtr,
    pub preload_index: usize,
    pub preload_size: usize,
}
#[derive(Debug)]
pub struct BundleContainer {
    pub preload_table: Vec<PPtr>,
    pub entries: Vec<ContainerEntry>,
}
impl BundleContainer {
    pub fn from_class(class: &UnityClass) -> Result<Self> {
        let bad = || Error::format("invalid AssetBundle container");
        let array = |key| {
            class
                .get(key)
                .and_then(UnityValue::as_array)
                .ok_or_else(bad)
        };
        let preload_table = array("m_PreloadTable")?
            .iter()
            .map(|v| PPtr::from_unity_value(v).ok_or_else(bad))
            .collect::<Result<Vec<_>>>()?;
        let mut entries = vec![];
        for p in array("m_Container")? {
            let path = p
                .get("first")
                .and_then(UnityValue::as_str)
                .ok_or_else(bad)?
                .to_owned();
            let info = p.get("second").ok_or_else(bad)?;
            let number = |key| {
                info.get(key)
                    .and_then(UnityValue::as_u64)
                    .and_then(|x| usize::try_from(x).ok())
                    .ok_or_else(bad)
            };
            let preload_index = number("preloadIndex")?;
            let preload_size = number("preloadSize")?;
            if add(preload_index, preload_size)? > preload_table.len() {
                return Err(bad());
            }
            let asset = info
                .get("asset")
                .and_then(PPtr::from_unity_value)
                .ok_or_else(bad)?;
            entries.push(ContainerEntry {
                path,
                asset,
                preload_index,
                preload_size,
            })
        }
        Ok(Self {
            preload_table,
            entries,
        })
    }
}
impl SerializedFile {
    pub fn container(&self) -> Result<Option<BundleContainer>> {
        self.handles()
            .find(|h| h.info().class_id.0 == 142)
            .map(|h| BundleContainer::from_class(&h.read()?.class))
            .transpose()
    }
}
