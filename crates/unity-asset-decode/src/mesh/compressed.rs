//! Unity packed vectors use least-significant-bit-first fields without alignment.
use super::{Error, Mesh, Result, Value, bytes, uint};
#[derive(Clone, Debug, Default)]
pub struct PackedIntVector {
    pub num_items: u32,
    pub bit_size: u32,
    pub data: Vec<u8>,
}
impl PackedIntVector {
    fn parse(v: &Value) -> Result<Self> {
        Ok(Self {
            num_items: uint(v.get("m_NumItems"), "m_NumItems")?,
            bit_size: uint(v.get("m_BitSize"), "m_BitSize")?,
            data: bytes(v.get("m_Data"))?,
        })
    }
    pub fn unpack_ints(&self) -> Result<Vec<u32>> {
        let n = self.num_items;
        let width = self.bit_size;
        if width > 32 || n > 1 << 26 || u64::from(n) * u64::from(width) > self.data.len() as u64 * 8
        {
            return Err(Error::invalid_data("invalid packed vector size"));
        }
        let mut input = self.data.iter();
        let mut pending = 0u64;
        let mut available = 0;
        let mask = (1u64 << width) - 1;
        Ok((0..n)
            .map(|_| {
                while available < width {
                    pending |= u64::from(*input.next().unwrap()) << available;
                    available += 8;
                }
                let item = pending & mask;
                pending >>= width;
                available -= width;
                item as u32
            })
            .collect())
    }
}
#[derive(Clone, Debug, Default)]
pub struct PackedFloatVector {
    pub packed: PackedIntVector,
    pub range: f32,
    pub start: f32,
}
impl PackedFloatVector {
    fn parse(v: &Value) -> Result<Self> {
        let number = |k| {
            v.get(k)
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .filter(|v| v.is_finite())
                .ok_or_else(|| Error::invalid_data(format!("invalid packed {k}")))
        };
        Ok(Self {
            packed: PackedIntVector::parse(v)?,
            range: number("m_Range")?,
            start: number("m_Start")?,
        })
    }
    /// The serialized item count already counts scalar components. Validate the tuple width.
    pub fn unpack_floats(&self, item_count_multiplier: usize) -> Result<Vec<f32>> {
        if item_count_multiplier == 0
            || !(self.packed.num_items as usize).is_multiple_of(item_count_multiplier)
        {
            return Err(Error::invalid_data("incomplete packed attribute"));
        }
        let values = self.packed.unpack_ints()?;
        let scale = self.range as f64 / ((1u64 << self.packed.bit_size) - 1).max(1) as f64;
        Ok(values
            .into_iter()
            .map(|n| (n as f64 * scale + self.start as f64) as f32)
            .collect())
    }
}
fn axis(x: f32, y: f32, sign: u32) -> [f32; 3] {
    let r = x.hypot(y);
    if r > 1. {
        return [x / r, y / r, 0.];
    }
    let z = (1. - x * x - y * y).max(0.).sqrt();
    [x, y, if sign == 0 { -z } else { z }]
}
fn invalid() -> Error {
    Error::invalid_data("inconsistent compressed mesh attributes")
}
impl Mesh {
    pub(super) fn decompress(&mut self, v: &Value, width: usize) -> Result<Vec<u8>> {
        let field = |k| {
            v.get(k)
                .filter(|a| a.get("m_NumItems").and_then(Value::as_u64) != Some(0))
        };
        let floats = |k, d| -> Result<Vec<f32>> {
            match field(k) {
                Some(a) => PackedFloatVector::parse(a)?.unpack_floats(d),
                None => Ok(vec![]),
            }
        };
        let ints = |k| -> Result<Vec<u32>> {
            match field(k) {
                Some(a) => PackedIntVector::parse(a)?.unpack_ints(),
                None => Ok(vec![]),
            }
        };
        let positions = floats("m_Vertices", 3)?;
        if !positions.is_empty() {
            self.vertices = positions.as_chunks::<3>().0.to_vec();
        }
        let n = self.vertices.len();
        let uv = floats("m_UV", 1)?;
        if !uv.is_empty() {
            let mut info = v
                .get("m_UVInfo")
                .map_or(Ok(0), |a| uint(Some(a), "m_UVInfo"))?;
            if info == 0 {
                info = if uv.len() == 4 * n { 0x55 } else { 5 };
            }
            let mut rest = uv.as_slice();
            for dest in &mut self.uv {
                let dim = (info as usize & 3) + 1;
                let present = info & 4 != 0;
                info >>= 4;
                if present {
                    let (channel, tail) = rest.split_at_checked(dim * n).ok_or_else(invalid)?;
                    rest = tail;
                    *dest = channel
                        .chunks_exact(dim)
                        .map(|a| {
                            let mut arr = [0., 0., 0., 1.];
                            arr[..dim].copy_from_slice(a);
                            arr
                        })
                        .collect();
                }
            }
            if !rest.is_empty() {
                return Err(invalid());
            }
        }
        for tangent in [false, true] {
            let (values, signs) = if tangent {
                ("m_Tangents", "m_TangentSigns")
            } else {
                ("m_Normals", "m_NormalSigns")
            };
            let xy = floats(values, 2)?;
            if xy.is_empty() {
                continue;
            }
            let flags = ints(signs)?;
            let stride = if tangent { 2 } else { 1 };
            if xy.len() != 2 * n || flags.len() != stride * n {
                return Err(invalid());
            }
            let axes = xy
                .as_chunks::<2>()
                .0
                .iter()
                .zip(flags.chunks_exact(stride))
                .map(|(v, s)| (axis(v[0], v[1], s[0]), s));
            if tangent {
                self.tangents = axes
                    .map(|([x, y, z], s)| [x, y, z, if s[1] == 0 { -1. } else { 1. }])
                    .collect()
            } else {
                self.normals = axes.map(|(a, _)| a).collect()
            }
        }
        let colors = floats("m_FloatColors", 4)?;
        if !colors.is_empty() {
            if colors.len() != n * 4 {
                return Err(invalid());
            }
            self.colors = colors.as_chunks::<4>().0.to_vec();
        } else if let Some(vector) = field("m_Colors") {
            let packed = PackedIntVector::parse(vector)?;
            if packed.num_items as usize != n || packed.bit_size != 32 {
                return Err(invalid());
            }
            self.colors = packed
                .unpack_ints()?
                .into_iter()
                .map(|color| color.to_le_bytes().map(|channel| f32::from(channel) / 255.))
                .collect();
        }
        let weights = ints("m_Weights")?;
        if !weights.is_empty() {
            let mut bones = ints("m_BoneIndices")?.into_iter();
            let mut weights = weights.into_iter();
            for _ in 0..n {
                let mut w = [0.; 4];
                let mut b = [0; 4];
                let mut remaining = 31;
                for j in 0..4 {
                    let value = if j == 3 {
                        remaining
                    } else {
                        weights.next().ok_or_else(invalid)?
                    };
                    if value > remaining {
                        return Err(invalid());
                    }
                    w[j] = value as f32 / 31.;
                    b[j] = bones.next().ok_or_else(invalid)?;
                    remaining -= value;
                    if remaining == 0 {
                        break;
                    }
                }
                self.bone_weights.push(w);
                self.bone_indices.push(b);
            }
            if bones.next().is_some() || weights.next().is_some() {
                return Err(invalid());
            }
        }
        let mut indices = vec![];
        for i in ints("m_Triangles")? {
            if width == 2 && i > 65535 {
                return Err(invalid());
            }
            indices.extend(&i.to_le_bytes()[..width]);
        }
        Ok(indices)
    }
}
