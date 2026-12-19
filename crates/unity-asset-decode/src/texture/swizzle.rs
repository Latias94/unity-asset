//! Tegra X1 block-linear layout. Each GOB contains eight 64-byte rows.
use super::{Codec, Error, Result, TextureFormat};
pub fn is_switch_swizzled(platform: i32, blob: Option<&[u8]>) -> bool {
    platform == 38 && blob.and_then(|b| b.get(8..12)).is_some_and(|v| v != [0; 4])
}
pub fn get_switch_gobs_per_block(blob: &[u8]) -> Result<u32> {
    let log = blob
        .get(8..12)
        .map(|v| u32::from_le_bytes(v.try_into().unwrap()))
        .filter(|n| *n <= 5)
        .ok_or_else(|| Error::invalid_data("invalid Tegra block height"))?;
    Ok(1 << log)
}
/// Dimensions in pixels of a 16-byte unit.
pub fn block_size(format: TextureFormat) -> Result<(u32, u32)> {
    use TextureFormat::*;
    match format {
        DXT1 | BC4 | ETC_RGB4 | ETC2_RGB | ETC2_RGBA1 | ATC_RGB4 | EAC_R | EAC_R_SIGNED
        | ETC_RGB4_3DS | ETC_RGBA8_3DS => Ok((8, 4)),
        DXT3 | DXT5 | BC5 | BC6H | BC7 | ETC2_RGBA8 | ATC_RGBA8 | EAC_RG | EAC_RG_SIGNED => {
            Ok((4, 4))
        }
        _ => match format.codec(true) {
            Codec::Raw { stride, .. } if 16 % stride == 0 => Ok((16 / stride as u32, 1)),
            _ => astc_side(format)
                .map(|s| (s, s))
                .ok_or_else(|| Error::unsupported(format!("Tegra layout for {format:?}"))),
        },
    }
}
pub(super) fn astc_side(format: TextureFormat) -> Option<u32> {
    let index = match format as i32 {
        n @ 48..=59 => (n - 48) % 6,
        n @ 66..=71 => n - 66,
        _ => return None,
    };
    Some([4, 5, 6, 8, 10, 12][index as usize])
}
pub fn get_padded_texture_size(w: u32, h: u32, bw: u32, bh: u32, gobs: u32) -> Result<(u32, u32)> {
    let invalid = || Error::invalid_data("invalid Tegra dimensions");
    if !gobs.is_power_of_two() || gobs > 32 || bw == 0 || bh == 0 || w == 0 || h == 0 {
        return Err(invalid());
    }
    let w = w
        .checked_next_multiple_of(bw.checked_mul(4).ok_or_else(invalid)?)
        .ok_or_else(invalid)?;
    let h = h
        .checked_next_multiple_of(bh.checked_mul(8 * gobs).ok_or_else(invalid)?)
        .ok_or_else(invalid)?;
    if u64::from(w) * u64::from(h) > 1 << 28 {
        return Err(invalid());
    }
    Ok((w, h))
}
pub fn swizzle(data: &[u8], w: u32, h: u32, bw: u32, bh: u32, gobs: u32) -> Result<Vec<u8>> {
    reorder::<true>(data, w, h, bw, bh, gobs)
}
pub fn deswizzle(data: &[u8], w: u32, h: u32, bw: u32, bh: u32, gobs: u32) -> Result<Vec<u8>> {
    reorder::<false>(data, w, h, bw, bh, gobs)
}
fn reorder<const SWIZZLE: bool>(
    data: &[u8],
    w: u32,
    h: u32,
    bw: u32,
    bh: u32,
    gobs: u32,
) -> Result<Vec<u8>> {
    if (w, h) != get_padded_texture_size(w, h, bw, bh, gobs)? {
        return Err(Error::invalid_data("unaligned Tegra surface"));
    }
    let columns = (w / bw) as usize;
    let rows = (h / bh) as usize;
    let span = 8 * gobs as usize;
    let len = (columns * rows)
        .checked_mul(16)
        .filter(|&n| n <= data.len())
        .ok_or_else(|| Error::invalid_data("truncated Tegra surface"))?;
    let mut out = vec![0; len];
    let mut tiled = 0;
    for top in (0..rows).step_by(span) {
        for left in (0..columns).step_by(4) {
            for y in (top..top + span).step_by(8) {
                for n in 0..32 {
                    let x = left + ((n >> 3) & 2) + ((n >> 1) & 1);
                    let row = y + ((n >> 1) & 6) + (n & 1);
                    let linear = (row * columns + x) * 16;
                    let (src, dst) = if SWIZZLE {
                        (linear, tiled)
                    } else {
                        (tiled, linear)
                    };
                    out[dst..dst + 16].copy_from_slice(&data[src..src + 16]);
                    tiled += 16;
                }
            }
        }
    }
    Ok(out)
}
pub(super) fn xbox_swap(platform: i32, f: TextureFormat) -> bool {
    use TextureFormat::*;
    platform == 11 && matches!(f, RGB565 | DXT1 | DXT1Crunched | DXT5 | DXT5Crunched)
}
pub(super) fn swap_words(data: &mut [u8]) {
    for pair in data.as_chunks_mut::<2>().0 {
        pair.swap(0, 1)
    }
}
