use crate::{BinaryReader, Endian, Error, Result, check_limit};
use std::io::Read;
pub const MAX_OUTPUT: usize = 256 * 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressionCodec {
    None,
    Lzma,
    Lz4,
    Lz4Hc,
    Brotli,
    Gzip,
}
fn bounded(r: impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    r.take(limit as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| Error::compression(e.to_string()))?;
    check_limit("output", out.len(), limit)?;
    Ok(out)
}
impl CompressionCodec {
    pub(crate) fn from_flags(f: u32) -> Result<Self> {
        Ok(match f & 63 {
            0 => Self::None,
            1 => Self::Lzma,
            2 => Self::Lz4,
            3 => Self::Lz4Hc,
            n => return Err(Error::unsupported(format!("bundle codec {n}"))),
        })
    }
    pub fn decompress(self, data: &[u8], expected: usize) -> Result<Vec<u8>> {
        self.decode(data, Some(expected), MAX_OUTPUT, false)
    }
    pub fn decode(
        self,
        data: &[u8],
        expected: Option<usize>,
        limit: usize,
        legacy: bool,
    ) -> Result<Vec<u8>> {
        let max = check_limit("output", expected.unwrap_or(limit), limit.min(MAX_OUTPUT))?;
        let out = match self {
            Self::None => {
                check_limit("output", data.len(), max)?;
                data.to_vec()
            }
            Self::Lz4 | Self::Lz4Hc => {
                let n = expected.ok_or_else(|| Error::format("missing LZ4 size"))?;
                if n == 0 && data.is_empty() {
                    return Ok(vec![]);
                }
                let mut dst = vec![0; n];
                let actual = lz4_flex::block::decompress_into(data, &mut dst)
                    .map_err(|e| Error::compression(e.to_string()))?;
                dst.truncate(actual);
                dst
            }
            Self::Gzip => bounded(flate2::read::MultiGzDecoder::new(data), max)?,
            Self::Brotli => bounded(brotli::Decompressor::new(data, 4096), max)?,
            Self::Lzma => {
                let mut h = BinaryReader::new(data, Endian::Little);
                let props = h.u8()?;
                let dict = h.u32()?;
                check_limit("LZMA dictionary", dict as usize, 64 << 20)?;
                let mut n = expected.map_or(u64::MAX, |n| n as u64);
                if legacy {
                    let declared = h.u64()?;
                    if declared != u64::MAX {
                        if declared > max as u64 || expected.is_some_and(|n| n as u64 != declared) {
                            return Err(Error::compression("invalid legacy LZMA size"));
                        }
                        n = declared;
                    }
                }
                let mut r = lzma_rust2::LzmaReader::new_with_props(
                    h.read_slice(h.remaining())?,
                    n,
                    props,
                    dict,
                    None,
                )?;
                r.set_relaxed_end_condition(false);
                bounded(r, max)?
            }
        };
        if expected.is_some_and(|n| n != out.len()) {
            return Err(Error::compression(format!(
                "expected {max} bytes, decoded {}",
                out.len()
            )));
        }
        Ok(out)
    }
    #[cfg(feature = "write")]
    pub fn compress(self, data: &[u8]) -> Result<Vec<u8>> {
        self.encode(data, false)
    }
    #[cfg(feature = "write")]
    pub fn encode(self, data: &[u8], legacy: bool) -> Result<Vec<u8>> {
        use std::io::Write;
        Ok(match self {
            Self::None => data.to_vec(),
            Self::Lz4 => lz4_flex::block::compress(data),
            Self::Lz4Hc => lz4_hc(data),
            Self::Lzma => {
                use lzma_rust2::{LzmaOptions, LzmaWriter};
                let mut w = LzmaWriter::new_use_header(
                    Vec::new(),
                    &LzmaOptions::with_preset(3),
                    legacy.then_some(data.len() as u64),
                )?;
                w.write_all(data)?;
                let mut out = w.finish()?;
                if !legacy {
                    out.drain(5..13);
                }
                out
            }
            Self::Gzip => {
                let mut w = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
                w.write_all(data)?;
                w.finish()?
            }
            Self::Brotli => {
                let mut out = vec![];
                {
                    let mut w = brotli::CompressorWriter::new(&mut out, 4096, 6, 22);
                    w.write_all(data)?;
                }
                out
            }
        })
    }
}

/// Search a bounded chain of earlier matches in the LZ4 64 KiB window.
/// Both packing modes use the standard raw LZ4 block decoder.
#[cfg(feature = "write")]
fn lz4_hc(src: &[u8]) -> Vec<u8> {
    fn extended(out: &mut Vec<u8>, n: usize) {
        if let Some(mut rest) = n.checked_sub(15) {
            while rest >= 255 {
                out.push(255);
                rest -= 255;
            }
            out.push(rest as u8)
        }
    }
    fn literals(out: &mut Vec<u8>, data: &[u8], matched: usize) {
        out.push((data.len().min(15) as u8) << 4 | matched.min(15) as u8);
        extended(out, data.len());
        out.extend_from_slice(data)
    }
    let fast = lz4_flex::block::compress(src);
    if src.len() < 13 {
        return fast;
    }
    let mut head = vec![usize::MAX; 65536];
    let mut prev = vec![usize::MAX; 65536];
    let mut out = Vec::new();
    let (mut anchor, mut pos, mut indexed) = (0, 0, 0);
    // A block ends with at least five literals. Its final match starts at
    // least twelve bytes before the end (LZ4 block format constraints).
    while pos + 12 <= src.len() {
        while indexed <= pos {
            let word = u32::from_le_bytes(src[indexed..indexed + 4].try_into().unwrap());
            let hash = (word.wrapping_mul(2654435761) >> 16) as usize;
            prev[indexed & 65535] = head[hash];
            head[hash] = indexed;
            indexed += 1;
        }
        let mut candidate = prev[pos & 65535];
        let mut best = 3;
        let mut distance = 0u16;
        let limit = src.len() - 5 - pos;
        for _ in 0..64 {
            if candidate >= pos || pos - candidate > 65535 {
                break;
            }
            if src[candidate + best] == src[pos + best]
                && src[candidate..candidate + 4] == src[pos..pos + 4]
            {
                let mut n = 4;
                while n < limit && src[candidate + n] == src[pos + n] {
                    n += 1
                }
                if n > best {
                    best = n;
                    distance = (pos - candidate) as u16;
                    if best == limit {
                        break;
                    }
                }
            }
            candidate = prev[candidate & 65535];
        }
        if distance == 0 {
            pos += 1;
            continue;
        }
        literals(&mut out, &src[anchor..pos], best - 4);
        out.extend(distance.to_le_bytes());
        extended(&mut out, best - 4);
        pos += best;
        anchor = pos;
        if out.len() >= fast.len() {
            return fast;
        }
    }
    literals(&mut out, &src[anchor..], 0);
    if out.len() < fast.len() { out } else { fast }
}
