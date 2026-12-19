use super::super::formats::EAC_MOD;
use super::TextureFormat::{self, *};

type Pixel = [u8; 4];
pub(super) fn encode(p: &[Pixel], target: TextureFormat, out: &mut Vec<u8>) {
    let signed = matches!(target, EAC_R_SIGNED | EAC_RG_SIGNED);
    if matches!(target, EAC_R | EAC_RG | EAC_R_SIGNED | EAC_RG_SIGNED) {
        out.extend(channel(p, 0, signed));
        if matches!(target, EAC_RG | EAC_RG_SIGNED) {
            out.extend(channel(p, 1, signed))
        }
    } else {
        if target == ETC2_RGBA8 {
            out.extend(channel(p, 3, false))
        }
        out.extend(color(p, target == ETC2_RGBA1));
    }
}
// ETC selectors are column-major. EAC stores the first selector in bits 47:45.
fn column(i: usize) -> usize {
    (i % 4) * 4 + i / 4
}
fn channel(p: &[Pixel], c: usize, signed: bool) -> [u8; 8] {
    let (mut lo, mut hi) = (255, 0);
    for v in p {
        lo = lo.min(v[c] as i32);
        hi = hi.max(v[c] as i32)
    }
    let mut best = (i32::MAX, 0u64);
    for (t, table) in EAC_MOD.iter().enumerate() {
        let span = table[7] - table[3];
        let scale = ((hi - lo + span / 2) / span).clamp(1, 15);
        for mul in [scale, (scale + 1).min(15)] {
            // Quantize the decoded eight-bit preview. Signed R11 uses a
            // 1023 bias before the right shift and reserves base -128.
            let base = ((lo + hi - mul * (table[7] + table[3]) + 1) / 2)
                .clamp(0, if signed { 254 } else { 255 });
            let raw = if signed { base - 127 } else { base };
            let mut bits = ((raw as u8 as u64) << 56) | (((mul * 16 + t as i32) as u64) << 48);
            let mut err = 0;
            for (i, v) in p.iter().enumerate() {
                let mut nearest = (i32::MAX, 0);
                for (code, &m) in table.iter().enumerate() {
                    let diff = (base + mul * m).clamp(0, 255) - v[c] as i32;
                    nearest = nearest.min((diff * diff, code));
                }
                err += nearest.0;
                bits |= (nearest.1 as u64) << (45 - 3 * column(i));
            }
            best = best.min((err, bits));
        }
    }
    best.1.to_be_bytes()
}
const MOD: [[i32; 2]; 8] = [
    [2, 8],
    [5, 17],
    [9, 29],
    [13, 42],
    [18, 60],
    [24, 80],
    [33, 106],
    [47, 183],
];
fn color(p: &[Pixel], punch: bool) -> [u8; 8] {
    let transparent = punch && p.iter().any(|v| v[3] < 128);
    let mut best = (i32::MAX, 0u64);
    for flip in [false, true] {
        let half = |i: usize| if flip { i / 8 } else { i % 4 / 2 };
        let mut sums = [[0; 3]; 2];
        let mut counts = [0; 2];
        for (i, v) in p.iter().enumerate() {
            if !transparent || v[3] >= 128 {
                let h = half(i);
                counts[h] += 1;
                for (sum, &x) in sums[h].iter_mut().zip(v) {
                    *sum += x as i32;
                }
            }
        }
        for differential in [false, true] {
            if punch && !differential {
                continue;
            }
            let mut bits = ((flip as u64) << 32) | (((differential && !transparent) as u64) << 33);
            let mut bases = [[0; 3]; 2];
            for c in 0..3 {
                let quantize = |h: usize| {
                    let n = counts[h].max(1) * 255;
                    (sums[h][c] * if differential { 31 } else { 15 } + n / 2) / n
                };
                let (mut a, mut b) = (quantize(0), quantize(1));
                if counts[0] == 0 {
                    a = b
                }
                if counts[1] == 0 {
                    b = a
                }
                let byte = if differential {
                    let delta = (b - a).clamp(-4, 3);
                    a = ((a + b - delta + 1) / 2).clamp(0, 31);
                    b = a + delta;
                    bases[0][c] = a * 8 + a / 4;
                    bases[1][c] = b * 8 + b / 4;
                    (a << 3) | (delta & 7)
                } else {
                    bases[0][c] = a * 17;
                    bases[1][c] = b * 17;
                    (a << 4) | b
                };
                bits |= (byte as u64) << (56 - 8 * c);
            }
            let mut error = 0;
            for (h, base) in bases.iter().enumerate() {
                let mut chosen = (i32::MAX, 0);
                for (t, &[small, large]) in MOD.iter().enumerate() {
                    let mut trial = (t as u64) << (37 - 3 * h);
                    let mut cost = 0;
                    for (i, v) in p.iter().enumerate().filter(|(i, _)| half(*i) == h) {
                        let mut nearest = (i32::MAX, 0);
                        if transparent && v[3] < 128 {
                            nearest = (0, 2)
                        } else {
                            for (code, m) in
                                [if transparent { 0 } else { small }, large, -small, -large]
                                    .into_iter()
                                    .enumerate()
                            {
                                if transparent && code == 2 {
                                    continue;
                                }
                                let err = (0..3)
                                    .map(|c| ((base[c] + m).clamp(0, 255) - v[c] as i32).pow(2))
                                    .sum();
                                nearest = nearest.min((err, code as u64));
                            }
                        }
                        cost += nearest.0;
                        trial |= ((nearest.1 & 1) | ((nearest.1 & 2) << 15)) << column(i);
                    }
                    chosen = chosen.min((cost, trial));
                }
                bits |= chosen.1;
                error += chosen.0;
            }
            best = best.min((error, bits));
        }
    }
    best.1.to_be_bytes()
}
