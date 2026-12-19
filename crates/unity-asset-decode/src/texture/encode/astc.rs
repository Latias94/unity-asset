//! One partition, direct LDR endpoints and a 4x4 weight grid.
type Color = [u8; 4];
fn distance(a: Color, b: Color) -> i32 {
    a.into_iter()
        .zip(b)
        .map(|(x, y)| (x as i32 - y as i32).pow(2))
        .sum()
}
fn farthest(block: &[Color], from: Color) -> Color {
    *block.iter().max_by_key(|&&p| distance(p, from)).unwrap()
}

pub(super) fn encode(block: &mut [Color], side: usize, alpha: bool) -> [u8; 16] {
    if !alpha {
        for p in block.iter_mut() {
            p[3] = 255
        }
    }
    let mut a = farthest(block, block[0]);
    let mut b = farthest(block, a);
    if a == b {
        let mut out = [255; 16];
        out[0] = 0xfc;
        out[1] = 0xfd;
        for (v, pair) in a.into_iter().zip(out[8..].as_chunks_mut::<2>().0) {
            pair.fill(v)
        }
        return out;
    }
    // Refine the diameter estimate with power iteration on the centered
    // samples. Project min/max onto the principal axis to avoid introducing
    // unrelated channel variation when an edge dominates the block.
    (a, b) = principal_endpoints(block, a, b);
    // Direct endpoint pairs with descending RGB sums trigger blue contraction.
    let sum = |p: Color| p[..3].iter().map(|&x| x as i32).sum::<i32>();
    if sum(a) > sum(b) {
        std::mem::swap(&mut a, &mut b)
    }
    // 17 configuration bits. Mode 0x42 uses 32 weight bits, 0x53 uses 48.
    // Both leave enough room for full eight-bit endpoint values.
    let (mode, cem, bits) = if alpha {
        (0x42u128, 12, 2)
    } else {
        (0x53u128, 8, 3)
    };
    let mut encoded = mode | (cem << 13);
    for c in 0..if alpha { 4 } else { 3 } {
        encoded |= (a[c] as u128 | (b[c] as u128) << 8) << (17 + c * 16);
    }
    let norm = distance(a, b) as f32;
    let mut weights = [0f32; 16];
    let mut mass = [0f32; 16];
    for (i, p) in block.iter().enumerate() {
        let dot: i32 = (0..4)
            .map(|c| (p[c] as i32 - a[c] as i32) * (b[c] as i32 - a[c] as i32))
            .sum();
        let scale = 3. / (side - 1) as f32;
        let (x, y) = ((i % side) as f32 * scale, (i / side) as f32 * scale);
        for j in y.floor() as usize..=(y.ceil() as usize).min(3) {
            for k in x.floor() as usize..=(x.ceil() as usize).min(3) {
                let basis = (1. - (x - k as f32).abs()) * (1. - (y - j as f32).abs());
                weights[j * 4 + k] += basis * dot as f32 / norm;
                mass[j * 4 + k] += basis;
            }
        }
    }
    // ASTC's binary integer sequences run from bit 127 toward bit zero.
    let max = (1u128 << bits) - 1;
    for (i, w) in weights.iter().enumerate() {
        let q = ((w / mass[i]).clamp(0., 1.) * max as f32).round() as u128;
        encoded |= q.reverse_bits() >> (bits * i);
    }
    encoded.to_le_bytes()
}

fn principal_endpoints(block: &[Color], a: Color, b: Color) -> (Color, Color) {
    let mean: [f32; 4] = std::array::from_fn(|c| {
        block.iter().map(|p| p[c] as f32).sum::<f32>() / block.len() as f32
    });
    let centered = |p: &Color| -> [f32; 4] { std::array::from_fn(|c| p[c] as f32 - mean[c]) };
    let dot = |u: [f32; 4], v: [f32; 4]| (0..4).map(|c| u[c] * v[c]).sum::<f32>();
    let mut axis = std::array::from_fn(|c| b[c] as f32 - a[c] as f32);
    for _ in 0..3 {
        let mut next = [0.; 4];
        for p in block {
            let v = centered(p);
            let scale = dot(axis, v);
            for c in 0..4 {
                next[c] += v[c] * scale;
            }
        }
        let length = dot(next, next).sqrt();
        if length <= f32::EPSILON {
            return (a, b);
        }
        axis = next.map(|v| v / length);
    }
    let (mut lo, mut hi) = (0f32, 0f32);
    for p in block {
        let t = dot(centered(p), axis);
        lo = lo.min(t);
        hi = hi.max(t);
    }
    let endpoint = |t: f32| std::array::from_fn(|c| (mean[c] + axis[c] * t).round() as u8);
    let pair = (endpoint(lo), endpoint(hi));
    if pair.0 == pair.1 { (a, b) } else { pair }
}
