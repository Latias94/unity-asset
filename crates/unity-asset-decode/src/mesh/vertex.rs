use super::*;
use std::collections::BTreeMap;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum VertexFormat {
    Float32,
    Float16,
    UNorm8,
    SNorm8,
    UNorm16,
    SNorm16,
    UInt8,
    SInt8,
    UInt16,
    SInt16,
    UInt32,
    SInt32,
}
impl VertexFormat {
    fn parse(id: u32, year: u16) -> Result<Self> {
        use VertexFormat::*;
        let invalid = || Error::unsupported(format!("Unity {year} vertex format {id}"));
        // Unity 2017/18 kept an extra Color slot before UNorm8.
        if year < 2017 {
            return match id {
                0 => Ok(Float32),
                1 => Ok(Float16),
                2 => Ok(UNorm8),
                3 => Ok(UInt8),
                4 => Ok(UInt32),
                _ => Err(invalid()),
            };
        }
        let i = if year < 2019 && id > 2 { id - 1 } else { id };
        [
            Float32, Float16, UNorm8, SNorm8, UNorm16, SNorm16, UInt8, SInt8, UInt16, SInt16,
            UInt32, SInt32,
        ]
        .get(i as usize)
        .copied()
        .ok_or_else(invalid)
    }
    fn width(self) -> usize {
        use VertexFormat::*;
        match self {
            Float32 | UInt32 | SInt32 => 4,
            Float16 | UNorm16 | SNorm16 | UInt16 | SInt16 => 2,
            _ => 1,
        }
    }
    fn read(self, b: &[u8]) -> f32 {
        use VertexFormat::*;
        let word = || u16::from_le_bytes([b[0], b[1]]);
        let four = || b[..4].try_into().unwrap();
        match self {
            Float32 => f32::from_le_bytes(four()),
            Float16 => crate::half(word()),
            UNorm8 => b[0] as f32 / 255.,
            SNorm8 => (b[0] as i8 as f32 / 127.).max(-1.),
            UNorm16 => word() as f32 / 65535.,
            SNorm16 => (word() as i16 as f32 / 32767.).max(-1.),
            UInt8 => b[0] as f32,
            SInt8 => b[0] as i8 as f32,
            UInt16 => word() as f32,
            SInt16 => word() as i16 as f32,
            UInt32 => u32::from_le_bytes(four()) as f32,
            SInt32 => i32::from_le_bytes(four()) as f32,
        }
    }
}
#[derive(Debug, Clone)]
pub struct Channel {
    pub stream: u8,
    pub offset: u8,
    pub format: VertexFormat,
    pub dimension: u8,
    pub attribute: usize,
}
#[derive(Default)]
struct Stream {
    stride: usize,
    start: usize,
}
impl Mesh {
    pub(super) fn unpack(
        &mut self,
        channels: &[Value],
        data: &[u8],
        year: u16,
        count: usize,
        legacy_streams: Option<&[Value]>,
    ) -> Result<()> {
        let mut streams = BTreeMap::<u8, Stream>::new();
        for (slot, v) in channels.iter().enumerate() {
            let byte = |k| {
                u8::try_from(uint(v.get(k), k)?)
                    .map_err(|_| Error::invalid_data("invalid channel byte"))
            };
            let mut dimension = byte("dimension")? & 15;
            if dimension == 0 {
                continue;
            }
            if dimension > 4 {
                return Err(Error::invalid_data("invalid channel dimension"));
            }
            let raw = uint(v.get("format"), "format")?;
            let format = VertexFormat::parse(raw, year)?;
            // Map old color/UV/tangent slots to the modern attribute order.
            if year == 4 && slot > 5 {
                return Err(Error::unsupported("unknown Unity 4 channel slot"));
            }
            let attribute = if year < 2018 {
                match slot {
                    5 if year == 4 => 2,

                    2..=6 => slot + 1,
                    7 => 2,
                    _ => slot,
                }
            } else {
                slot
            };
            if year < 2019 && attribute == 3 && raw == 2 {
                dimension = 4
            }
            let stream = byte("stream")?;
            let offset = byte("offset")?;
            let layout = streams.entry(stream).or_default();
            layout.stride = layout
                .stride
                .max(offset as usize + dimension as usize * format.width());
            self.channels.push(Channel {
                stream,
                offset,
                format,
                dimension,
                attribute,
            });
        }
        let mut end = 0usize;
        for (&index, layout) in &mut streams {
            if let Some(explicit) = legacy_streams {
                let stream = explicit
                    .get(index as usize)
                    .ok_or_else(|| Error::unsupported("missing Unity 4 stream descriptor"))?;
                let field = |name| {
                    uint(stream.get(name), name)
                        .map(|n| n as usize)
                        .map_err(|_| Error::unsupported("invalid Unity 4 stream descriptor"))
                };
                let stride = field("stride")?;
                // The computed stride is the furthest end of any active channel.
                if stride < layout.stride {
                    return Err(Error::unsupported("Unity 4 channel exceeds stream stride"));
                }
                layout.start = field("offset")?;
                layout.stride = stride;
            } else {
                layout.start = end
                    .checked_next_multiple_of(16)
                    .ok_or_else(|| Error::invalid_data("vertex stream offset overflow"))?;
            }
            end = layout
                .stride
                .checked_mul(count)
                .and_then(|len| layout.start.checked_add(len))
                .filter(|&n| n <= data.len())
                .ok_or_else(|| Error::invalid_data("truncated vertex stream"))?;
        }
        for ch in &self.channels {
            let stream = &streams[&ch.stream];
            let values = (0..count).map(|i| {
                let start = stream.start + stream.stride * i + ch.offset as usize;
                let mut v = [0., 0., 0., 1.];
                for (j, x) in v.iter_mut().take(ch.dimension as usize).enumerate() {
                    *x = ch.format.read(&data[start + j * ch.format.width()..])
                }
                v
            });
            match ch.attribute {
                0 => self.vertices = values.map(|[x, y, z, _]| [x, y, z]).collect(),
                1 => self.normals = values.map(|[x, y, z, _]| [x, y, z]).collect(),
                2 => self.tangents = values.collect(),
                3 => self.colors = values.collect(),
                4..=11 => self.uv[ch.attribute - 4] = values.collect(),
                _ => {} // Blend channels still contribute to the stream stride.
            }
        }
        // Positions may be provided separately by CompressedMesh. The caller
        // checks the final position count after merging both sources.
        Ok(())
    }
}
