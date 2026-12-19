use super::*;
use crate::{
    BinaryReader, CompressionCodec as Codec, DataView, Endian, Error, Result, add, check_limit,
    size,
};
impl AssetBundle {
    pub fn from_bytes(data: Vec<u8>) -> Result<Self> {
        Self::from_view(data.into())
    }
    pub fn from_view(data: DataView) -> Result<Self> {
        Self::parse(data, BundleLimits::default())
    }
    pub fn parse(data: DataView, limits: BundleLimits) -> Result<Self> {
        let mut r = BinaryReader::new(&data, Endian::Big);
        let mut header = BundleHeader::parse(&mut r)?;
        if header.version < 6 {
            return Self::legacy(header, r, limits);
        }
        let length = size(r.u64()?)?;
        if length != data.len() {
            return Err(Error::format("invalid bundle size"));
        }
        let compressed = r.u32()? as usize;
        let raw = r.u32()? as usize;
        header.flags = r.u32()?;
        if header.signature != "UnityFS" {
            header.extra = r.u8()?
        }
        if header.flags & header.encryption_mask() != 0 {
            return Err(Error::unsupported("encrypted bundle"));
        }
        if header.aligned_header() {
            r.align(16)?
        }
        let at_end = header.flags & 128 != 0;
        let end = if at_end {
            length
                .checked_sub(compressed)
                .ok_or_else(|| r.eof(compressed))?
        } else {
            length
        };
        let info = if at_end {
            &data[end..]
        } else {
            r.read_slice(compressed)?
        };
        if header.padded() {
            r.align(16)?
        }
        let body = data.subview(r.position()..end)?;
        let bytes = Codec::from_flags(header.flags)?.decode(
            info,
            Some(raw),
            limits.max_block_size,
            false,
        )?;
        let mut info = BinaryReader::new(&bytes, Endian::Big);
        header.hash = info.array()?;
        let explicit = header.version >= 9;
        let mut blocks = vec![];
        let mut start = 0;
        let mut next = 0;
        for _ in 0..check_limit(
            "blocks",
            info.count(if explicit { 18 } else { 10 })?,
            limits.max_blocks,
        )? {
            let uncompressed_size =
                check_limit("block", info.u32()? as usize, limits.max_block_size)?;
            let compressed_size = info.u32()? as usize;
            let flags = info.u16()?;
            let codec = Codec::from_flags(flags.into())?;
            let offset = if explicit { size(info.u64()?)? } else { next };
            next = add(offset, compressed_size)?;
            if next > body.len() || codec == Codec::None && compressed_size != uncompressed_size {
                return Err(Error::format("invalid block range or raw size"));
            }
            blocks.push(BlockInfo {
                offset,
                compressed_size,
                uncompressed_size,
                flags,
                start,
                lock: Default::default(),
            });
            start = add(start, uncompressed_size)?;
        }
        let mut nodes = vec![];
        for _ in 0..check_limit("nodes", info.count(21)?, limits.max_nodes)? {
            let offset = size(info.u64()?)?;
            let len = size(info.u64()?)?;
            if add(offset, len)? > start {
                return Err(Error::format("directory entry outside blocks"));
            }
            nodes.push(DirectoryNode {
                offset,
                size: len,
                flags: info.u32()?,
                name: info.cstring()?,
            })
        }
        Ok(Self {
            header,
            blocks,
            nodes,
            data: body,
            limits,
            cache: Default::default(),
        })
    }
    fn legacy(mut header: BundleHeader, mut r: BinaryReader, limits: BundleLimits) -> Result<Self> {
        let v = header.version;
        if v >= 4 {
            header.hash = r.array()?;
            header.crc = r.u32()?;
        }
        r.u32()?;
        let offset = r.u32()? as usize;
        r.u32()?;
        let levels = r.count(8)?;
        if levels == 0 {
            return Err(Error::format("missing level"));
        }
        r.read_slice((levels - 1) * 8)?;
        let compressed = r.u32()? as usize;
        let len = check_limit("legacy block", r.u32()? as usize, limits.max_block_size)?;
        if v >= 2 {
            r.u32()?;
        }
        if v >= 3 {
            r.u32()?;
        }
        if offset < r.position() {
            return Err(Error::format("invalid legacy header"));
        }
        r.seek(offset)?;
        let codec = if header.signature == "UnityWeb" {
            Codec::Lzma
        } else {
            Codec::None
        };
        let data: DataView = codec
            .decode(
                r.read_slice(compressed)?,
                Some(len),
                limits.max_block_size,
                true,
            )?
            .into();
        let mut r = BinaryReader::new(&data, Endian::Big);
        let mut nodes = vec![];
        for _ in 0..check_limit("nodes", r.count(9)?, limits.max_nodes)? {
            let name = r.cstring()?;
            let offset = r.u32()? as usize;
            let size = r.u32()? as usize;
            if add(offset, size)? > len {
                return Err(Error::format("legacy entry outside data"));
            }
            nodes.push(DirectoryNode {
                name,
                flags: 0,
                offset,
                size,
            })
        }
        let blocks = vec![BlockInfo {
            offset: 0,
            compressed_size: len,
            uncompressed_size: len,
            start: 0,
            flags: 0,
            lock: Default::default(),
        }];
        Ok(Self {
            header,
            data,
            blocks,
            nodes,
            limits,
            cache: Default::default(),
        })
    }
}
