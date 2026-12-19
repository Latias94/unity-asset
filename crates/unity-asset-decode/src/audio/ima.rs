//! FMOD IMA uses 36 bytes per channel per block. The predictor is frame
//! zero, then four-byte groups alternate channels. The last nibble is padding.
use super::{Error, Result};
const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];
fn advance(sample: i32, index: &mut i32, nibble: u8) -> i32 {
    let step = STEPS[*index as usize];
    let mut delta = step >> 3;
    if nibble & 1 != 0 {
        delta += step >> 2
    }
    if nibble & 2 != 0 {
        delta += step >> 1
    }
    if nibble & 4 != 0 {
        delta += step
    }
    *index = (*index + [-1, -1, -1, -1, 2, 4, 6, 8][(nibble & 7) as usize]).clamp(0, 88);
    (sample + if nibble & 8 == 0 { delta } else { -delta }).clamp(-32768, 32767)
}
pub(super) fn decode(data: &[u8], channels: usize, count: usize) -> Result<Vec<f32>> {
    let blocks = count.div_ceil(64 * channels);
    if blocks > data.len() / (36 * channels) {
        return Err(Error::invalid_data("truncated FSB5 IMA block"));
    }
    let mut out = vec![0.; count];
    for (block, frames) in data
        .chunks_exact(36 * channels)
        .zip(out.chunks_mut(64 * channels))
    {
        for ch in 0..channels {
            let head = &block[4 * ch..];
            let mut sample = i16::from_le_bytes([head[0], head[1]]) as i32;
            let mut index = head[2] as i32;
            if index > 88 {
                return Err(Error::invalid_data("invalid IMA step index"));
            }
            frames[ch] = sample as f32 / 32768.;
            for i in 0..frames.len() / channels - 1 {
                let byte = block[(1 + i / 8) * channels * 4 + ch * 4 + i % 8 / 2];
                let nibble = (byte >> (4 * (i % 2))) & 15;
                sample = advance(sample, &mut index, nibble);
                frames[(i + 1) * channels + ch] = sample as f32 / 32768.;
            }
        }
    }
    Ok(out)
}
