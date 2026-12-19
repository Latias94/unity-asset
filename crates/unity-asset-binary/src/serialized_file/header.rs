use crate::{BinaryReader, Endian, Error, Result, add, size};
use std::ops::Range;
#[derive(Debug, Clone)]
pub struct SerializedFileHeader {
    pub version: u32,
    pub file_size: usize,
    pub data_offset: usize,
    pub metadata_size: usize,
    pub endian: Endian,
    pub metadata: Range<usize>,
    pub data_end: usize,
}
impl SerializedFileHeader {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut r = BinaryReader::new(data, Endian::Big);
        let mut metadata_size = r.u32()? as usize;
        let mut file_size = r.u32()? as usize;
        let version = r.u32()?;
        let mut data_offset = r.u32()? as usize;
        if !(1..=26).contains(&version) {
            return Err(Error::unsupported(format!(
                "SerializedFile version {version}"
            )));
        }
        let (flag, metadata, data_end) = if version < 9 {
            let end = file_size
                .checked_sub(metadata_size)
                .ok_or_else(|| Error::format("invalid metadata size"))?;
            if data_offset < 16 || data_offset > end || metadata_size == 0 {
                return Err(Error::format("invalid legacy offsets"));
            }
            r.seek(end)?;
            (r.u8()?, r.position()..file_size, end)
        } else {
            let flag = r.u8()?;
            r.read_slice(3)?;
            if version >= 22 {
                metadata_size = r.u32()? as usize;
                file_size = size(r.u64()?)?;
                data_offset = size(r.u64()?)?;
                r.u64()?;
            }
            let end = add(r.position(), metadata_size)?;
            if end > data_offset || data_offset > file_size {
                return Err(Error::format("metadata overlaps object data"));
            }
            (flag, r.position()..end, file_size)
        };
        if file_size != data.len() || flag > 1 {
            return Err(Error::format("invalid SerializedFile size or endian"));
        }
        Ok(Self {
            version,
            file_size,
            data_offset,
            metadata_size,
            endian: if flag == 0 {
                Endian::Little
            } else {
                Endian::Big
            },
            metadata,
            data_end,
        })
    }
}
