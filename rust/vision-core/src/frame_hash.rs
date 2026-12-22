//! Stable frame hashing with optional ignored regions, reused from the retired IPC sidecar.

pub fn fnv1a_frame_hash(data: &[u8], w: u32, h: u32, stride: u32, masks: &[[f32; 4]]) -> u64 {
    const OFFSET: u64 = 14695981039346656037;
    const PRIME: u64 = 1099511628211;
    let fallback = OFFSET ^ data.len() as u64;
    let w_us = w as usize;
    let Some(row_bytes) = w_us.checked_mul(4) else {
        return fallback;
    };
    let stride = stride as usize;
    if row_bytes == 0 || h == 0 || stride < row_bytes || data.len() < row_bytes {
        return fallback;
    }
    // Only complete visible rows count. The last row need not include
    // its trailing padding, and padding bytes never contribute to the hash.
    let rows = (1 + (data.len() - row_bytes) / stride).min(h as usize);
    let mut hash = OFFSET ^ (rows * row_bytes) as u64;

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

    for y in (0..rows).step_by(2) {
        // Bounded by the complete-row calculation above.
        let row_base = y * stride;
        let row = &data[row_base..row_base + row_bytes];
        for (x, px) in row.chunks_exact(4).enumerate() {
            if clipped
                .iter()
                .any(|&(x0, y0, x1, y1)| y >= y0 && y < y1 && x >= x0 && x < x1)
            {
                continue;
            }
            let px = u32::from_le_bytes([px[0], px[1], px[2], px[3]]);
            hash ^= px as u64;
            hash = hash.wrapping_mul(PRIME);
        }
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
        assert_eq!(
            all,
            fnv1a_frame_hash(&changed, w, h, stride, &[[0.0, 0.0, 1.0, 1.0]])
        );
        assert_ne!(a, fnv1a_frame_hash(&changed, w, h, stride, &[]));
    }

    #[test]
    fn frame_hash_uses_visible_pixels_not_stride_padding() {
        let packed: Vec<u8> = (0..36).collect();
        let mut padded = vec![255; 46];
        let stride = 17;
        for y in 0..3 {
            padded[y * stride..y * stride + 12].copy_from_slice(&packed[y * 12..(y + 1) * 12]);
        }
        let masks = [[0.0, 0.0, 0.3, 1.0]];
        for mask in [&[][..], &masks[..]] {
            let expected = fnv1a_frame_hash(&packed, 3, 3, 12, mask);
            assert_eq!(expected, fnv1a_frame_hash(&padded, 3, 3, 17, mask));
            padded[13] = padded[13].wrapping_add(1);
            assert_eq!(expected, fnv1a_frame_hash(&padded, 3, 3, 17, mask));
        }
        let before = fnv1a_frame_hash(&padded, 3, 3, 17, &[]);
        padded[2 * stride + 8] ^= 1;
        assert_ne!(before, fnv1a_frame_hash(&padded, 3, 3, 17, &[]));
    }

    #[test]
    fn frame_hash_ignores_partial_rows_and_rejects_invalid_stride() {
        let data = [73; 25];
        let masks = [[0.0, 0.5, 1.0, 1.0]];
        assert_eq!(
            fnv1a_frame_hash(&data, 3, 100, 16, &masks),
            fnv1a_frame_hash(&data[..12], 3, 1, 12, &masks)
        );
        let invalid = 14695981039346656037u64 ^ data.len() as u64;
        for (w, h, stride) in [
            (3, 5, 0),
            (3, 5, 11),
            (u32::MAX, u32::MAX, u32::MAX),
            (0, 5, 16),
            (3, 0, 16),
        ] {
            assert_eq!(fnv1a_frame_hash(&data, w, h, stride, &[]), invalid);
        }
    }
}
