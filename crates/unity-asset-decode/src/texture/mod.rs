//! Texture2D and Texture2DArray base mip decoding and encoding.
#[cfg(feature = "texture-encode")]
mod encode;
mod formats;
pub mod swizzle;
use crate::{ResourceResolver, Result, StreamingInfo, UnityAssetError as Error, bytes, uint};
#[cfg(feature = "texture-encode")]
pub use encode::{TextureEncodeOptions, encode_texture_image};
use formats::Codec;
pub use formats::TextureFormat;
#[cfg(feature = "texture-advanced")]
pub use formats::{AtcAlpha, decode_atc_rgba8_block};
use image::{Rgba, RgbaImage};
use unity_asset_binary::UnityVersion;
use unity_asset_core::UnityClass;

#[derive(Debug, Clone)]
pub struct Texture2D {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub format: TextureFormat,
    pub mip_count: u32,
    pub platform: i32,
    pub platform_blob: Option<Vec<u8>>,
    pub image_data: Vec<u8>,
    pub stream_data: StreamingInfo,
    /// Absent version selects modern Unity Crunch. Supply the serialized file version for legacy DXT.
    pub unity_version: Option<UnityVersion>,
}
impl Texture2D {
    pub fn from_class(c: &UnityClass) -> Result<Self> {
        Self::parse(
            c,
            c.class_id.0 == 187 || c.class_name == "Texture2DArray",
            None,
        )
    }
    fn parse(c: &UnityClass, array: bool, version: Option<UnityVersion>) -> Result<Self> {
        let modern_array = array
            && version
                .as_ref()
                .is_none_or(|v| (v.major, v.minor) >= (2019, 1));
        let format = if modern_array && c.get("m_Format").is_some() {
            graphics_format(uint(c.get("m_Format"), "m_Format")?)?
        } else if let Some(v) = c.get("m_TextureFormat").or_else(|| c.get("m_Format")) {
            TextureFormat::from(
                v.as_i64()
                    .and_then(|n| i32::try_from(n).ok())
                    .ok_or_else(|| Error::invalid_data("invalid texture format"))?,
            )
        } else {
            graphics_format(uint(c.get("m_GraphicsFormat"), "m_GraphicsFormat")?)?
        };
        Ok(Self {
            name: c.name().unwrap_or_default().into(),
            width: uint(c.get("m_Width"), "m_Width")?,
            height: uint(c.get("m_Height"), "m_Height")?,
            format,
            platform: 0,
            platform_blob: c
                .get("m_PlatformBlob")
                .map(|v| bytes(Some(v)))
                .transpose()?,
            mip_count: c
                .get("m_MipCount")
                .map_or(Ok(1), |v| uint(Some(v), "m_MipCount"))?,
            image_data: bytes(c.get("image data").or_else(|| c.get("m_ImageData")))?,
            stream_data: StreamingInfo::parse(c.get("m_StreamData"))?,
            unity_version: version,
        })
    }
    pub fn with_platform(mut self, platform: i32) -> Self {
        self.platform = platform;
        self
    }
    pub fn with_version(mut self, version: &str) -> Result<Self> {
        self.unity_version = Some(UnityVersion::parse(version)?);
        Ok(self)
    }
    /// Decode to top-left origin, ready for image export.
    pub fn decode_to_image(&self, resolver: Option<&dyn ResourceResolver>) -> Result<RgbaImage> {
        self.decode_with_flip(resolver, true)
    }
    pub fn decode_with_flip(
        &self,
        resolver: Option<&dyn ResourceResolver>,
        flip_y: bool,
    ) -> Result<RgbaImage> {
        self.decode(&self.stream_data.data(&self.image_data, resolver)?, flip_y)
    }
    fn decode(&self, data: &[u8], flip_y: bool) -> Result<RgbaImage> {
        let modern = self
            .unity_version
            .as_ref()
            .is_none_or(|v| (v.major, v.minor) >= (2017, 3));
        let (w, h) = (self.width, self.height);
        let blob = self.platform_blob.as_deref();
        if swizzle::is_switch_swizzled(self.platform, blob) {
            let gobs = swizzle::get_switch_gobs_per_block(blob.unwrap())?;
            let (bw, bh) = swizzle::block_size(self.format)?;
            let (pw, ph) = swizzle::get_padded_texture_size(w, h, bw, bh, gobs)?;
            let linear = swizzle::deswizzle(data, pw, ph, bw, bh, gobs)?;
            let image = decode(&linear, pw, ph, self.format, false, modern)?;
            let mut cropped = image::imageops::crop_imm(&image, 0, 0, w, h).to_image();
            if flip_y {
                image::imageops::flip_vertical_in_place(&mut cropped)
            }
            return Ok(cropped);
        }
        if swizzle::xbox_swap(self.platform, self.format) {
            let mut swapped = data.to_vec();
            swizzle::swap_words(&mut swapped);
            return decode(&swapped, w, h, self.format, flip_y, modern);
        }
        decode(data, w, h, self.format, flip_y, modern)
    }
    pub fn save_png(
        &self,
        path: impl AsRef<std::path::Path>,
        resolver: Option<&dyn ResourceResolver>,
    ) -> Result<()> {
        self.decode_to_image(resolver)?
            .save_with_format(path, image::ImageFormat::Png)
            .map_err(|e| Error::with_source("writing texture PNG", e))
    }
}

// Texture arrays in newer assets use GraphicsFormat, a separate numbering scheme.
fn graphics_format(id: u32) -> Result<TextureFormat> {
    use TextureFormat::*;
    Ok(match id {
        1 | 5 => R8,
        2 | 6 => RG16,
        3 | 7 => RGB24,
        4 | 8 => RGBA32,
        21 => R16,
        22 => RG32,
        23 => RGB48,
        24 => RGBA64,
        45 => RHalf,
        46 => RGHalf,
        48 => RGBAHalf,
        49 => RFloat,
        50 => RGFloat,
        52 => RGBAFloat,
        57 | 59 => BGRA32,
        96 | 97 => DXT1,
        98 | 99 => DXT3,
        100 | 101 => DXT5,
        102 => BC4,
        104 => BC5,
        106 => BC6H,
        108 | 109 => BC7,
        118 => ETC_RGB4,
        119 | 120 => ETC2_RGB,
        121 | 122 => ETC2_RGBA1,
        123 | 124 => ETC2_RGBA8,
        125 => EAC_R,
        126 => EAC_R_SIGNED,
        127 => EAC_RG,
        128 => EAC_RG_SIGNED,
        129 | 130 => ASTC_RGBA_4x4,
        131 | 132 => ASTC_RGBA_5x5,
        133 | 134 => ASTC_RGBA_6x6,
        135 | 136 => ASTC_RGBA_8x8,
        137 | 138 => ASTC_RGBA_10x10,
        139 | 140 => ASTC_RGBA_12x12,
        _ => return Err(Error::unsupported(format!("GraphicsFormat {id}"))),
    })
}
#[derive(Debug, Clone)]
pub struct Texture2DArray {
    pub texture: Texture2D,
    pub depth: u32,
}
impl Texture2DArray {
    pub fn from_class(c: &UnityClass) -> Result<Self> {
        Self::parse(c, None)
    }
    /// Before Unity 2019.1, m_Format was a TextureFormat. Without a version,
    /// from_class assumes the modern GraphicsFormat numbering.
    pub fn from_class_with_version(c: &UnityClass, version: &str) -> Result<Self> {
        Self::parse(c, Some(UnityVersion::parse(version)?))
    }
    fn parse(c: &UnityClass, version: Option<UnityVersion>) -> Result<Self> {
        Ok(Self {
            texture: Texture2D::parse(c, true, version)?,
            depth: uint(c.get("m_Depth"), "m_Depth")?,
        })
    }
    /// Each layer includes its full mip chain.
    pub fn layer_data(
        &self,
        index: u32,
        resolver: Option<&dyn ResourceResolver>,
    ) -> Result<Vec<u8>> {
        if index >= self.depth {
            return Err(Error::invalid_data("layer outside texture array"));
        }
        let t = &self.texture;
        let s = &t.stream_data;
        let total = if s.is_streamed() {
            s.size
        } else {
            t.image_data.len() as u64
        };
        let len = total / u64::from(self.depth);
        if len == 0 || total % u64::from(self.depth) != 0 {
            return Err(Error::invalid_data("invalid texture array length"));
        }
        let start = u64::from(index) * len;
        if s.is_streamed() {
            let range = StreamingInfo {
                path: s.path.clone(),
                offset: s
                    .offset
                    .checked_add(start)
                    .ok_or_else(|| Error::invalid_data("layer offset overflow"))?,
                size: len,
            };
            Ok(range.data(&[], resolver)?.into_owned())
        } else {
            Ok(t.image_data[start as usize..(start + len) as usize].to_vec())
        }
    }
    pub fn decode_layer(
        &self,
        index: u32,
        resolver: Option<&dyn ResourceResolver>,
    ) -> Result<RgbaImage> {
        self.texture
            .decode(&self.layer_data(index, resolver)?, true)
    }
}

pub fn decode_texture2d(
    data: &[u8],
    width: u32,
    height: u32,
    format: TextureFormat,
    flip_y: bool,
) -> Result<RgbaImage> {
    decode(data, width, height, format, flip_y, true)
}
fn decode(
    data: &[u8],
    width: u32,
    height: u32,
    format: TextureFormat,
    flip_y: bool,
    modern: bool,
) -> Result<RgbaImage> {
    let count = u64::from(width) * u64::from(height);
    if count == 0 {
        return Err(Error::invalid_data("empty texture"));
    }
    if count > 1 << 28 {
        return Err(Error::limit_exceeded("texture pixels", count, 1 << 28));
    }
    match format.codec(modern) {
        Codec::Unsupported => Err(Error::unsupported(format!("decoding {format:?}"))),
        Codec::Raw { stride, read, .. } => {
            if (data.len() as u64) < count * stride as u64 {
                return Err(Error::invalid_data("truncated texture"));
            }
            Ok(RgbaImage::from_fn(width, height, |x, y| {
                let start = source_index(x, y, width, height, flip_y) * stride;
                Rgba(read(&data[start..start + stride]))
            }))
        }
        #[cfg(feature = "texture-advanced")]
        Codec::Blocks(decode, layout) => {
            use formats::Layout;
            let (mut w, mut h) = (width as usize, height as usize);
            let mut opaque = false;
            match layout {
                Layout::Square(side, bytes) => {
                    if data.len() < w.div_ceil(side) * h.div_ceil(side) * bytes {
                        return Err(Error::invalid_data(format!("truncated {format:?} blocks")));
                    }
                }
                Layout::Pvrtc {
                    block_width,
                    opaque: rgb,
                } => {
                    // PVRTC stores at least two blocks along each axis, even for tiny mips.
                    w = w.max(block_width * 2);
                    h = h.max(8);
                    opaque = rgb;
                    if (data.len() as u64)
                        < w.div_ceil(block_width) as u64 * h.div_ceil(4) as u64 * 8
                    {
                        return Err(Error::invalid_data("truncated PVRTC"));
                    }
                }
                Layout::Crunch => validate_crunch(data, width, height)?,
            }
            if w as u64 * h as u64 > 1 << 28 {
                return Err(Error::limit_exceeded(
                    "padded pixels",
                    w as u64 * h as u64,
                    1 << 28,
                ));
            }
            let mut pixels = vec![0; w * h];
            decode(data, w, h, &mut pixels).map_err(Error::invalid_data)?;
            if w != width as usize {
                for y in 1..height as usize {
                    pixels.copy_within(y * w..y * w + width as usize, y * width as usize)
                }
            }
            if opaque {
                for p in &mut pixels {
                    *p |= 0xff00_0000
                }
            }
            Ok(bgra_u32_to_rgba(&pixels, width, height, flip_y))
        }
    }
}

#[cfg(feature = "texture-advanced")]
fn validate_crunch(data: &[u8], width: u32, height: u32) -> Result<()> {
    if data.len() < 74
        || !data.starts_with(b"Hx")
        || u16::from_be_bytes([data[12], data[13]]) as u32 != width
        || u16::from_be_bytes([data[14], data[15]]) as u32 != height
        || u32::from_be_bytes(data[6..10].try_into().unwrap()) as usize > data.len()
        || data[16] == 0
        || data[16] > 16
        || data[17] != 1
        || 70 + 4 * data[16] as usize > data.len()
    {
        return Err(Error::invalid_data("invalid Crunch header"));
    }
    Ok(())
}
fn source_index(x: u32, y: u32, width: u32, height: u32, flip: bool) -> usize {
    let row = if flip { height - 1 - y } else { y };
    row as usize * width as usize + x as usize
}
#[cfg(feature = "texture-advanced")]
fn bgra_u32_to_rgba(buf: &[u32], width: u32, height: u32, flip_y: bool) -> RgbaImage {
    RgbaImage::from_fn(width, height, |x, y| {
        let px = buf[source_index(x, y, width, height, flip_y)];
        Rgba([
            (px >> 16) as u8,
            (px >> 8) as u8,
            px as u8,
            (px >> 24) as u8,
        ])
    })
}
pub fn encode_texture2d(image: &RgbaImage, format: TextureFormat, flip_y: bool) -> Result<Vec<u8>> {
    #[cfg(feature = "texture-encode")]
    if !matches!(format.codec(true), Codec::Raw { .. }) {
        return encode::compressed(image, format, flip_y);
    }
    let Codec::Raw {
        stride,
        write: Some(write),
        ..
    } = format.codec(true)
    else {
        return Err(Error::unsupported(format!("encoding {format:?}")));
    };
    let mut out = Vec::with_capacity(image.as_raw().len() / 4 * stride);
    for y in 0..image.height() {
        let row = if flip_y { image.height() - 1 - y } else { y };
        for x in 0..image.width() {
            write(image.get_pixel(x, row).0, &mut out)
        }
    }
    Ok(out)
}
