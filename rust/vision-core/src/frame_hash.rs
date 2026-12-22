//! Stable frame hashing with optional ignored regions, reused from the retired IPC sidecar.

pub fn fnv1a_frame_hash(
    data: &[u8],
    w: u32,
    h: u32,
    stride: u32,
    masks: &[[f32; 4]],
) -> u64 {
    const OFFSET: u64 = 14695981039346656037;
    const PRIME: u64 = 1099511628211;
    if data.len() < 8 || (data.len() & 3) != 0 || w == 0 || h == 0 {
        return OFFSET ^ data.len() as u64;
    }
    let w_us = w as usize;
    let rows = ((data.len() / 4) / w_us).min(h as usize).max(1);
    let mut hash = OFFSET ^ data.len() as u64;

    let clipped: Vec<(usize, usize, usize, usize)> = masks
        .iter()
        .take(16)
        .map(|r| {
            let x0 = ((r[0] * w as f32).floor().max(0.0) as i64).clamp(0, w as i64) as usize;
            let x1 = ((r[2] * w as f32).ceil().max(0.0) as i64).clamp(0, w as i64) as usize;
            let y0 = ((r[1] * rows as f32).floor().max(0.0) as i64).clamp(0, rows as i64) as usize;
            let y1 = ((r[3] * rows as f32).ceil().max(0.0) as i64).clamp(0, rows as i64) as usize;
            (x0, y0, x1, y1)
        })
        .collect();

    let stride = stride as usize;
    let mut y = 0usize;
    while y < rows {
        let row_base = y * stride;
        for x in 0..w_us {
            if clipped
                .iter()
                .any(|&(x0, y0, x1, y1)| y >= y0 && y < y1 && x >= x0 && x < x1)
            {
                continue;
            }
            let i = row_base + x * 4;
            if i + 4 > data.len() {
                break;
            }
            let px = u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
            hash ^= px as u64;
            hash = hash.wrapping_mul(PRIME);
        }
        y += 2;
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::fnv1a_frame_hash;

    #[test]
    fn frame_hash_is_stable_and_respects_masks() {
        let (w, h) = (8u32, 4u32);
        let stride = w * 4;
        let mut fx = vec![0u8; (w * h * 4) as usize];
        for (i, b) in fx.iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }

        // 同帧同遮罩 → 同指纹
        let a = fnv1a_frame_hash(&fx, w, h, stride, &[]);
        assert_eq!(a, fnv1a_frame_hash(&fx, w, h, stride, &[]));

        // 全帧遮罩：所有像素被跳过，碰巧等于「只有种子」的退化值
        let all = fnv1a_frame_hash(&fx, w, h, stride, &[[0.0, 0.0, 1.0, 1.0]]);
        assert_ne!(a, all);

        // 遮罩内任改一像素不影响指纹；不遮罩时则会变
        let mut changed = fx.clone();
        changed[0] = changed[0].wrapping_add(1);
        assert_eq!(all, fnv1a_frame_hash(&changed, w, h, stride, &[[0.0, 0.0, 1.0, 1.0]]));
        assert_ne!(a, fnv1a_frame_hash(&changed, w, h, stride, &[]));
    }
}
