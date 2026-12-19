pub(super) type Encode = fn([u8; 4], &mut Vec<u8>);
#[cfg(feature = "texture-advanced")]
type BlockDecode = fn(&[u8], usize, usize, &mut [u32]) -> std::result::Result<(), &'static str>;

#[cfg(feature = "texture-advanced")]
pub(super) enum Layout {
    Square(usize, usize), // side, encoded bytes
    Pvrtc { block_width: usize, opaque: bool },
    Crunch,
}

pub(super) enum Codec {
    Raw {
        stride: usize,
        read: fn(&[u8]) -> [u8; 4],
        write: Option<Encode>,
    },
    #[cfg(feature = "texture-advanced")]
    Blocks(BlockDecode, Layout),
    Unsupported,
}

// Each entry binds the wire ID to its reader and optional writer. Compressed
// IDs remain recognizable in builds without the backend.
macro_rules! formats {
    ($version:ident; $($name:ident = $id:literal => $codec:expr),+ $(,)?) => {
        #[allow(non_camel_case_types)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
        #[repr(i32)]
        pub enum TextureFormat { $($name = $id),+ }

        impl From<i32> for TextureFormat {
            fn from(id: i32) -> Self {
                match id {
                    $($id => Self::$name,)+
                    _ => Self::Unknown,
                }
            }
        }

        impl TextureFormat {
            pub const ALL: &'static [Self] = &[$(Self::$name),+];

            pub(super) fn codec(self, $version: bool) -> Codec {
                match self { $(Self::$name => $codec),+ }
            }

            pub fn can_decode(self) -> bool {
                !matches!(self.codec(true), Codec::Unsupported)
            }

            pub fn can_encode(self) -> bool {
                matches!(self.codec(true), Codec::Raw { write: Some(_), .. })
            }
        }
    };
}
macro_rules! block {
    ($decoder:ident, $layout:expr) => {{
        #[cfg(feature = "texture-advanced")]
        {
            Codec::Blocks(texture2ddecoder::$decoder, $layout)
        }
        #[cfg(not(feature = "texture-advanced"))]
        {
            Codec::Unsupported
        }
    }};
}
fn raw(stride: usize, read: fn(&[u8]) -> [u8; 4], write: Option<Encode>) -> Codec {
    Codec::Raw {
        stride,
        read,
        write,
    }
}
fn word(p: &[u8]) -> u16 {
    u16::from_le_bytes([p[0], p[1]])
}
fn unit(n: f32) -> u8 {
    (n.clamp(0.0, 1.0) * 255.0).round() as u8
}
fn high(p: &[u8]) -> u8 {
    ((word(p) as u32 + 128) / 257) as u8
}
fn h(p: &[u8]) -> u8 {
    unit(crate::half(word(p)))
}
fn f(p: &[u8]) -> u8 {
    unit(f32::from_le_bytes(p[..4].try_into().unwrap()))
}
fn shared(p: &[u8]) -> [u8; 4] {
    let n = u32::from_le_bytes(p.try_into().unwrap());
    let scale = 2f32.powi((n >> 27) as i32 - 24);
    let channel = |shift: u32| unit(((n >> shift) & 511) as f32 * scale);
    [channel(0), channel(9), channel(18), 255]
}
fn nibbles(p: &[u8]) -> [u8; 4] {
    [p[1] >> 4, p[1] & 15, p[0] >> 4, p[0] & 15].map(|n| n * 17)
}
fn rgb565(p: &[u8]) -> [u8; 4] {
    let v = word(p) as u32;
    let expand = |n: u32, max: u32| ((n * 255 + max / 2) / max) as u8;
    [
        expand(v >> 11, 31),
        expand((v >> 5) & 63, 63),
        expand(v & 31, 31),
        255,
    ]
}
fn pack565([r, g, b, _]: [u8; 4], out: &mut Vec<u8>) {
    let pack = |v: u8, max: u16| (u16::from(v) * max + 127) / 255;
    out.extend((pack(r, 31) << 11 | pack(g, 63) << 5 | pack(b, 31)).to_le_bytes());
}
fn pack4444(p: [u8; 4], out: &mut Vec<u8>) {
    let [r, g, b, a] = p.map(|n| ((n as u16 + 8) / 17) as u8);
    out.extend([b << 4 | a, r << 4 | g]);
}
formats! { unity_crunch;
    Unknown = -1 => Codec::Unsupported,
    Alpha8 = 1 => raw(1,|p|[255,255,255,p[0]],Some(|p,o|o.push(p[3]))),
    ARGB4444 = 2 => raw(2,|p|{let [a,r,g,b]=nibbles(p);[r,g,b,a]},None),
    RGB24 = 3 => raw(3,|p|[p[0],p[1],p[2],255],Some(|p,o|o.extend(&p[..3]))),
    RGBA32 = 4 => raw(4,|p|p.try_into().unwrap(),Some(|p,o|o.extend(p))),
    ARGB32 = 5 => raw(4,|p|[p[1],p[2],p[3],p[0]],Some(|[r,g,b,a],o|o.extend([a,r,g,b]))),
    RGB565 = 7 => raw(2,rgb565,Some(pack565)),
    R16 = 9 => raw(2,|p|[high(p),0,0,255],Some(|p,o|o.extend([p[0];2]))),
    DXT1 = 10 => block!(decode_bc1, Layout::Square(4, 8)),
    DXT5 = 12 => {
        #[cfg(feature = "texture-advanced")]
        { Codec::Blocks(decode_bc3, Layout::Square(4, 16)) }
        #[cfg(not(feature = "texture-advanced"))]
        { Codec::Unsupported }
    },
    RGBA4444 = 13 => raw(2,nibbles,Some(pack4444)),
    BGRA32 = 14 => raw(4,|p|[p[2],p[1],p[0],p[3]],Some(|[r,g,b,a],o|o.extend([b,g,r,a]))),
    RHalf = 15 => raw(2,|p|[h(p),0,0,255],None),
    RGHalf = 16 => raw(4,|p|[h(p),h(&p[2..]),0,255],None),
    RGBAHalf = 17 => raw(8,|p|std::array::from_fn(|i|h(&p[i*2..])),None),
    RFloat = 18 => raw(4,|p|[f(p),0,0,255],None),
    RGFloat = 19 => raw(8,|p|[f(p),f(&p[4..]),0,255],None),
    RGBAFloat = 20 => raw(16,|p|std::array::from_fn(|i|f(&p[i*4..])),None),
    YUY2 = 21 => Codec::Unsupported,
    RGB9e5Float = 22 => raw(4,shared,None),
    BC6H = 24 => block!(decode_bc6_unsigned, Layout::Square(4, 16)),
    BC7 = 25 => block!(decode_bc7, Layout::Square(4, 16)),
    BC4 = 26 => block!(decode_bc4, Layout::Square(4, 8)),
    BC5 = 27 => block!(decode_bc5, Layout::Square(4, 16)),
    DXT1Crunched = 28 => crunch(unity_crunch),
    DXT5Crunched = 29 => crunch(unity_crunch),
    PVRTC_RGB2 = 30 => block!(decode_pvrtc_2bpp, Layout::Pvrtc { block_width: 8, opaque: true }),
    PVRTC_RGBA2 = 31 => block!(decode_pvrtc_2bpp, Layout::Pvrtc { block_width: 8, opaque: false }),
    PVRTC_RGB4 = 32 => block!(decode_pvrtc_4bpp, Layout::Pvrtc { block_width: 4, opaque: true }),
    PVRTC_RGBA4 = 33 => block!(decode_pvrtc_4bpp, Layout::Pvrtc { block_width: 4, opaque: false }),
    ETC_RGB4 = 34 => block!(decode_etc1, Layout::Square(4, 8)),
    EAC_R = 41 => block!(decode_eacr, Layout::Square(4, 8)),
    EAC_R_SIGNED = 42 => block!(decode_eacr_signed, Layout::Square(4, 8)),
    EAC_RG = 43 => block!(decode_eacrg, Layout::Square(4, 16)),
    EAC_RG_SIGNED = 44 => block!(decode_eacrg_signed, Layout::Square(4, 16)),
    ETC2_RGB = 45 => block!(decode_etc2_rgb, Layout::Square(4, 8)),
    ETC2_RGBA1 = 46 => block!(decode_etc2_rgba1, Layout::Square(4, 8)),
    ETC2_RGBA8 = 47 => block!(decode_etc2_rgba8, Layout::Square(4, 16)),
    ASTC_RGB_4x4 = 48 => block!(decode_astc_4_4, Layout::Square(4, 16)),
    ASTC_RGB_5x5 = 49 => block!(decode_astc_5_5, Layout::Square(5, 16)),
    ASTC_RGB_6x6 = 50 => block!(decode_astc_6_6, Layout::Square(6, 16)),
    ASTC_RGB_8x8 = 51 => block!(decode_astc_8_8, Layout::Square(8, 16)),
    ASTC_RGB_10x10 = 52 => block!(decode_astc_10_10, Layout::Square(10, 16)),
    ASTC_RGB_12x12 = 53 => block!(decode_astc_12_12, Layout::Square(12, 16)),
    ASTC_RGBA_4x4 = 54 => block!(decode_astc_4_4, Layout::Square(4, 16)),
    ASTC_RGBA_5x5 = 55 => block!(decode_astc_5_5, Layout::Square(5, 16)),
    ASTC_RGBA_6x6 = 56 => block!(decode_astc_6_6, Layout::Square(6, 16)),
    ASTC_RGBA_8x8 = 57 => block!(decode_astc_8_8, Layout::Square(8, 16)),
    ASTC_RGBA_10x10 = 58 => block!(decode_astc_10_10, Layout::Square(10, 16)),
    ASTC_RGBA_12x12 = 59 => block!(decode_astc_12_12, Layout::Square(12, 16)),
    ASTC_HDR_4x4 = 66 => block!(decode_astc_4_4, Layout::Square(4, 16)),
    ASTC_HDR_5x5 = 67 => block!(decode_astc_5_5, Layout::Square(5, 16)),
    ASTC_HDR_6x6 = 68 => block!(decode_astc_6_6, Layout::Square(6, 16)),
    ASTC_HDR_8x8 = 69 => block!(decode_astc_8_8, Layout::Square(8, 16)),
    ASTC_HDR_10x10 = 70 => block!(decode_astc_10_10, Layout::Square(10, 16)),
    ASTC_HDR_12x12 = 71 => block!(decode_astc_12_12, Layout::Square(12, 16)),
    RG16 = 62 => raw(2,|p|[p[0],p[1],0,255],Some(|p,o|o.extend(&p[..2]))),
    R8 = 63 => raw(1,|p|[p[0],0,0,255],Some(|p,o|o.push(p[0]))),
    ETC_RGB4Crunched = 64 => block!(decode_unity_crunch, Layout::Crunch),
    ETC2_RGBA8Crunched = 65 => block!(decode_unity_crunch, Layout::Crunch),
    RG32 = 72 => raw(4,|p|[high(p),high(&p[2..]),0,255],None),
    RGB48 = 73 => raw(6,|p|[high(p),high(&p[2..]),high(&p[4..]),255],None),
    RGBA64 = 74 => raw(8,|p|std::array::from_fn(|i|high(&p[i*2..])),None),
}
// texture2ddecoder 0.1.2 exposes only decoded pixels for both Crunch variants.
// Its private unpackers send DXT5 through its BC1-style color path, so the
// reversed-endpoint correction below applies only to uncrunched BC3 blocks.
fn crunch(unity: bool) -> Codec {
    if unity {
        block!(decode_unity_crunch, Layout::Crunch)
    } else {
        block!(decode_crunch, Layout::Crunch)
    }
}

#[cfg(feature = "texture-advanced")]
fn decode_bc3(
    data: &[u8],
    width: usize,
    height: usize,
    pixels: &mut [u32],
) -> Result<(), &'static str> {
    let mut blocks = data.as_chunks::<16>().0.iter();
    for y in (0..height).step_by(4) {
        for x in (0..width).step_by(4) {
            let b = blocks.next().ok_or("truncated BC3 block")?;
            let (a0, a1) = (u16::from(b[0]), u16::from(b[1]));
            let mut alpha = [b[0], b[1], 0, 0, 0, 0, 0, 255];
            let steps = if a0 > a1 { 7 } else { 5 };
            for i in 1..steps {
                alpha[i as usize + 1] = (((steps - i) * a0 + i * a1) / steps) as u8;
            }
            // BC3 always has four colors, even for equal or reversed endpoints.
            let c0 = rgb565(&b[8..]);
            let c1 = rgb565(&b[10..]);
            let blend = |weight: u16| {
                std::array::from_fn(|i| {
                    ((weight * u16::from(c0[i]) + (3 - weight) * u16::from(c1[i])) / 3) as u8
                })
            };
            let colors = [c0, c1, blend(2), blend(1)];
            let ai = u64::from_le_bytes(b[..8].try_into().unwrap()) >> 16;
            let ci = u32::from_le_bytes(b[12..].try_into().unwrap());
            for row in 0..4.min(height - y) {
                for col in 0..4.min(width - x) {
                    let i = row * 4 + col;
                    let [r, g, b, _] = colors[((ci >> (2 * i)) & 3) as usize];
                    let a = alpha[((ai >> (3 * i)) & 7) as usize];
                    pixels[(y + row) * width + x + col] = u32::from_le_bytes([b, g, r, a]);
                }
            }
        }
    }
    Ok(())
}
