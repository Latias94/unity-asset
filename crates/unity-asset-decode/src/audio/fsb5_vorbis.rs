//! Rebuild FMOD's length-prefixed Vorbis packets as an Ogg logical stream.
use super::{Error, Fsb5Codec, Fsb5Subsound, Result, extract_fsb5};
use flate2::read::ZlibDecoder;
use std::{io::Read, sync::OnceLock};

struct VorbisHeaderTable {
    bytes: Vec<u8>,
    index: Vec<(u32, std::ops::Range<usize>)>,
}
impl VorbisHeaderTable {
    fn load() -> Self {
        // The table is a build-time resource, independent of the input bank.
        let mut bytes = Vec::new();
        ZlibDecoder::new(&include_bytes!("../../resources/fsb5_vorbis_headers.zlib")[..])
            .read_to_end(&mut bytes)
            .expect("embedded Vorbis headers");
        assert_eq!(&bytes[..6], b"F5VH\x01\0");
        let word = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let index = (0..word(6) as usize)
            .map(|i| {
                let at = 10 + i * 12;
                let start = word(at + 4) as usize;
                (word(at), start..start + word(at + 8) as usize)
            })
            .collect();
        Self { bytes, index }
    }
    fn get(&self, crc: u32) -> Result<&[u8]> {
        let i = self
            .index
            .binary_search_by_key(&crc, |entry| entry.0)
            .map_err(|_| Error::unsupported(format!("unknown FMOD Vorbis setup {crc:08x}")))?;
        Ok(&self.bytes[self.index[i].1.clone()])
    }
}
static TABLE: OnceLock<VorbisHeaderTable> = OnceLock::new();

// The fixed FMOD setups end in one short mode, or short then long. Each
// mode is 41 bits (block flag, window, transform, mapping). The last set
// bit is the framing bit, followed only by byte alignment padding.
fn two_modes(setup: &[u8]) -> Result<bool> {
    let tail = u128::from_le_bytes(setup[setup.len() - 16..].try_into().unwrap());
    let end = 127 - tail.leading_zeros();
    if (tail >> (end - 88)) & ((1 << 88) - 1) == 1 | (1 << 47) | (1 << 80) {
        Ok(true)
    } else if (tail >> (end - 47)) & ((1 << 47) - 1) == 0 {
        Ok(false)
    } else {
        Err(Error::unsupported("unexpected Vorbis mode table"))
    }
}

#[derive(Default)]
struct Stream {
    bytes: Vec<u8>,
    seq: u32,
}
impl Stream {
    fn page(&mut self, flags: u8, position: u64, lacing: &[u8], data: &[u8]) {
        let start = self.bytes.len();
        let out = &mut self.bytes;
        out.extend(b"OggS\0");
        out.push(flags);
        out.extend(position.to_le_bytes());
        out.extend(1u32.to_le_bytes());
        out.extend(self.seq.to_le_bytes());
        self.seq += 1;
        out.extend([0; 4]);
        out.push(lacing.len() as u8);
        out.extend(lacing);
        out.extend(data);
        let mut crc = 0u32;
        for &b in &out[start..] {
            crc ^= u32::from(b) << 24;
            for _ in 0..8 {
                crc = (crc << 1) ^ if crc >> 31 != 0 { 0x04c11db7 } else { 0 };
            }
        }
        out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
    }
    fn packet(&mut self, mut data: &[u8], flags: u8, position: u64) {
        let mut continued = 0;
        while data.len() >= 255 * 255 {
            self.page(continued, u64::MAX, &[255; 255], &data[..255 * 255]);
            data = &data[255 * 255..];
            continued = 1;
        }
        let mut sizes = [255; 255];
        sizes[data.len() / 255] = (data.len() % 255) as u8;
        self.page(
            flags | continued,
            position,
            &sizes[..=data.len() / 255],
            data,
        );
    }
}

/// Reconstruct an Ogg Vorbis logical stream without re-encoding audio packets.
pub fn extract_fsb5_vorbis_ogg(data: &[u8], subsound_index: usize) -> Result<Vec<u8>> {
    mux(&extract_fsb5(data, subsound_index)?)
}

pub(super) fn mux(sample: &Fsb5Subsound<'_>) -> Result<Vec<u8>> {
    if sample.codec != Fsb5Codec::Vorbis {
        return Err(Error::unsupported("expected FSB5 Vorbis"));
    }
    let crc = sample
        .vorbis_crc
        .ok_or_else(|| Error::unsupported("missing FMOD Vorbis setup CRC"))?;
    let setup = TABLE.get_or_init(VorbisHeaderTable::load).get(crc)?;
    let mixed = two_modes(setup)?;
    if !(1..=255).contains(&sample.channels) || sample.frequency == 0 || sample.samples == 0 {
        return Err(Error::invalid_data("invalid Vorbis parameters"));
    }
    let mut stream = Stream::default();
    let mut id = [0; 30];
    id[..7].copy_from_slice(b"\x01vorbis");
    id[11] = sample.channels as u8;
    id[12..16].copy_from_slice(&sample.frequency.to_le_bytes());
    id[28] = 0xb8;
    id[29] = 1;
    stream.packet(&id, 2, 0);
    let mut headers = b"\x03vorbis\x0b\0\0\0unity-asset\0\0\0\0\x01".to_vec();
    let mut sizes = vec![headers.len() as u8];
    headers.extend(setup);
    sizes.resize(1 + setup.len() / 255, 255);
    sizes.push((setup.len() % 255) as u8);
    stream.page(0, 0, &sizes, &headers);
    let mut data = sample.payload;
    let mut previous = None;
    let mut position = 0u64;
    let frames = u64::from(sample.samples);
    while let [lo, hi, rest @ ..] = data {
        let len = u16::from_le_bytes([*lo, *hi]) as usize;
        if len == 0 {
            break;
        }
        let (packet, next) = rest
            .split_at_checked(len)
            .ok_or_else(|| Error::invalid_data("truncated Vorbis packet"))?;
        if packet[0] & 1 != 0 {
            return Err(Error::invalid_data("unexpected Vorbis header"));
        }
        let block: u64 = if mixed && packet[0] & 2 != 0 {
            2048
        } else {
            256
        };
        if let Some(last) = previous {
            position += (last + block) / 4;
        }
        previous = Some(block);
        let end = next.len() < 2 || next.starts_with(&[0, 0]);
        stream.packet(packet, if end { 4 } else { 0 }, position.min(frames));
        if end {
            break;
        }
        data = next;
    }
    if position < frames {
        return Err(Error::invalid_data(format!(
            "short Vorbis stream: {position} of {frames} frames"
        )));
    }
    Ok(stream.bytes)
}

#[test]
fn embedded_modes() {
    let t = TABLE.get_or_init(VorbisHeaderTable::load);
    assert_eq!(t.index.len(), 161);
    for (crc, _) in &t.index {
        let h = t.get(*crc).unwrap();
        assert!(h.starts_with(b"\x05vorbis"));
        two_modes(h).unwrap();
    }
}
