mod astc;
mod etc;
use super::{Error, Result, TextureFormat, encode_texture2d, swizzle};
use image::{RgbaImage, imageops};
use texture_compressor::{self as bc, Effort, Format, Settings};

#[derive(Debug, Clone)]
pub struct TextureEncodeOptions {
    pub flip: bool,
    pub platform: i32,
    pub platform_blob: Option<Vec<u8>>,
}
impl Default for TextureEncodeOptions {
    fn default() -> Self {
        Self {
            flip: true,
            platform: 0,
            platform_blob: None,
        }
    }
}
/// Encode one base mip, replicating boundary texels of incomplete blocks.
/// The default options convert from top-left image to bottom-left Unity storage.
pub fn encode_texture_image(
    image: &RgbaImage,
    target: TextureFormat,
    options: &TextureEncodeOptions,
) -> Result<(Vec<u8>, TextureFormat)> {
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return Err(Error::invalid_data("empty texture"));
    }
    let blob = options.platform_blob.as_deref();
    let mut bytes = if swizzle::is_switch_swizzled(options.platform, blob) {
        let gobs = swizzle::get_switch_gobs_per_block(blob.unwrap())?;
        let (bw, bh) = swizzle::block_size(target)?;
        let (pw, ph) = swizzle::get_padded_texture_size(w, h, bw, bh, gobs)?;
        let padded = RgbaImage::from_fn(pw, ph, |x, y| {
            let y = y.min(h - 1);
            *image.get_pixel(x.min(w - 1), if options.flip { h - 1 - y } else { y })
        });
        swizzle::swizzle(
            &encode_texture2d(&padded, target, false)?,
            pw,
            ph,
            bw,
            bh,
            gobs,
        )?
    } else {
        encode_texture2d(image, target, options.flip)?
    };
    if swizzle::xbox_swap(options.platform, target) {
        swizzle::swap_words(&mut bytes)
    }
    Ok((bytes, target))
}
fn encode_bc(image: &RgbaImage, format: Format) -> std::result::Result<Vec<u8>, bc::Error> {
    let settings = Settings::new(format, Effort::Balanced);
    let (w, h) = image.dimensions();
    let stride = w as usize * 4;
    if format == Format::Bc6hUf16 {
        let data: Vec<_> = image.as_raw().iter().map(|&v| v as f32 / 255.).collect();
        bc::encode_hdr(bc::HdrImageView::rgba_f32(&data, w, h, stride)?, &settings)
    } else {
        bc::encode(
            bc::ImageView::rgba8(image.as_raw(), w, h, stride)?,
            &settings,
        )
    }
}
fn bc_format(target: TextureFormat) -> Option<Format> {
    use TextureFormat::*;
    match target {
        DXT1 => Some(Format::Bc1),
        DXT5 => Some(Format::Bc3),
        BC4 => Some(Format::Bc4),
        BC5 => Some(Format::Bc5),
        BC6H => Some(Format::Bc6hUf16),
        BC7 => Some(Format::Bc7),
        _ => None,
    }
}
pub(super) fn supports(target: TextureFormat) -> bool {
    use TextureFormat::*;
    bc_format(target).is_some()
        || matches!(
            target,
            ETC_RGB4
                | ETC2_RGB
                | ETC2_RGBA1
                | ETC2_RGBA8
                | EAC_R
                | EAC_RG
                | EAC_R_SIGNED
                | EAC_RG_SIGNED
        )
        || matches!(target as i32, 48..=59)
}
pub(super) fn compressed(image: &RgbaImage, target: TextureFormat, flip: bool) -> Result<Vec<u8>> {
    if !supports(target) {
        return Err(Error::unsupported(format!("encoding {target:?}")));
    }
    if image.width() == 0 || image.height() == 0 {
        return Err(Error::invalid_data("empty texture"));
    }
    let flipped = flip.then(|| imageops::flip_vertical(image));
    let image = flipped.as_ref().unwrap_or(image);
    if let Some(format) = bc_format(target) {
        return encode_bc(image, format)
            .map_err(|e| Error::invalid_data(format!("BC encoding: {e:?}")));
    }
    let (w, h) = image.dimensions();
    let astc = swizzle::astc_side(target);
    let astc_alpha =
        astc.is_some() && (target as i32 >= 54 || image.pixels().any(|pixel| pixel[3] != 255));
    let side = astc.unwrap_or(4);
    let mut output = Vec::new();
    let mut pixels = [[0u8; 4]; 144];
    let block = &mut pixels[..(side * side) as usize];
    for y in (0..h).step_by(side as usize) {
        for x in (0..w).step_by(side as usize) {
            for (i, p) in block.iter_mut().enumerate() {
                *p = image
                    .get_pixel(
                        (x + i as u32 % side).min(w - 1),
                        (y + i as u32 / side).min(h - 1),
                    )
                    .0;
            }
            if astc.is_some() {
                output.extend(astc::encode(block, side as usize, astc_alpha))
            } else {
                etc::encode(block, target, &mut output)
            }
        }
    }
    Ok(output)
}
