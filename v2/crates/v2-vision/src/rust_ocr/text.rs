use super::image::Region;

#[derive(Clone, Copy)]
pub(super) struct TextBox {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl TextBox {
    pub fn crop(self, w: usize, h: usize) -> Region {
        let x = (self.x0.floor() as usize).min(w - 1);
        let y = (self.y0.floor() as usize).min(h - 1);
        Region {
            x,
            y,
            w: (self.x1.ceil() as usize).clamp(x + 1, w) - x,
            h: (self.y1.ceil() as usize).clamp(y + 1, h) - y,
        }
    }
}

#[derive(Default)]
pub(super) struct Components {
    mask: Vec<u8>,
    pending: Vec<usize>,
    tiny: bool,
}

// Detector maps are sparse. Skip eight background pixels at a time,
// keeping the exact scalar seed order even for a partial final block.
fn first_foreground(mask: &[u8]) -> Option<usize> {
    // Skip a whole empty cache line without changing seed order.
    let mut skipped = 0;
    while let Some(block) = mask.get(skipped..skipped + 64) {
        if block != [0u8; 64] { break; }
        skipped += 64;
    }
    let mut blocks = mask[skipped..].chunks_exact(8);
    for (i, block) in blocks.by_ref().enumerate() {
        let bits = u64::from_le_bytes(block.try_into().unwrap());
        if bits != 0 {
            return Some(skipped + i * 8 + bits.trailing_zeros() as usize / 8);
        }
    }
    let tail = blocks.remainder();
    tail.iter().position(|&v| v != 0).map(|i| mask.len() - tail.len() + i)
}

#[test]
fn sparse_scan_preserves_first_seed_across_block_edges() {
    for n in [0, 1, 7, 8, 63, 64, 65, 127, 320] {
        let mut mask = vec![0; n];
        assert_eq!(first_foreground(&mask), None);
        for i in (0..n).rev() {
            mask[i] = 1;
            assert_eq!(first_foreground(&mask), Some(i));
        }
    }
}

impl Components {
    pub fn for_tier(tiny: bool) -> Self {
        Self { tiny, ..Self::default() }
    }

    pub fn detect(&mut self, values: &[f32], w: usize, h: usize, scale: (f32, f32), field: bool, out: &mut Vec<TextBox>) {
        let (sx, sy) = scale;
        out.clear();
        self.mask.clear();
        self.mask.extend(values.iter().map(|&v| u8::from(v > 0.3)));
        let mut cursor = 0;
        while let Some(offset) = first_foreground(&self.mask[cursor..]) {
            let start = cursor + offset;
            cursor = start + 1;
            self.mask[start] = 0;
            self.pending.push(start);
            let (mut left, mut right, mut top, mut bottom) = (w, 0, h, 0);
            let (mut count, mut sum) = (0, 0.0_f32);
            while let Some(index) = self.pending.pop() {
                let (x, y) = (index % w, index / w);
                left = left.min(x);
                right = right.max(x);
                top = top.min(y);
                bottom = bottom.max(y);
                count += 1;
                sum += values[index];
                let mut visit = |next: usize| {
                    if self.mask[next] != 0 {
                        self.mask[next] = 0;
                        self.pending.push(next);
                    }
                };
                // Preserve row-major neighbour order and thus f32 summation order.
                if x > 0 && x + 1 < w && y > 0 && y + 1 < h {
                    for next in [index - w - 1, index - w, index - w + 1,
                                 index - 1, index + 1,
                                 index + w - 1, index + w, index + w + 1] {
                        visit(next);
                    }
                } else {
                    for row in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                        for col in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                            visit(row * w + col);
                        }
                    }
                }
            }
            // Weak components often come from the artwork behind the menus.
            // Use a higher floor for short components before running the recognizer.
            let short = (bottom - top + 1) as f32 * sy < 9.0;
            let threshold = if short && !field {
                if self.tiny { 0.65 } else { 0.67 }
            } else {
                0.55
            };
            if count < 3 || sum < threshold * count as f32 {
                continue;
            }
            let bw = (right - left + 1) as f32;
            let bh = (bottom - top + 1) as f32;
            let margin = 1.7 * bw * bh / (2.0 * (bw + bh));
            let x0 = ((left as f32 - 0.5 - margin) * sx).max(0.0);
            let y0 = ((top as f32 - 0.5 - margin) * sy).max(0.0);
            let x1 = (right as f32 + 0.5 + margin) * sx;
            let y1 = (bottom as f32 + 0.5 + margin) * sy;
            if x1 - x0 >= 4.0 && y1 - y0 >= 4.0 {
                out.push(TextBox { x0, y0, x1, y1 });
            }
        }
    }
}

pub(super) struct Decoder {
    maxima: Vec<f32>,
    indices: Vec<usize>,
    probabilities: Option<bool>,
    #[cfg(target_arch = "x86_64")]
    avx2: bool,
}

impl Default for Decoder {
    fn default() -> Self {
        Self {
            maxima: Vec::new(),
            indices: Vec::new(),
            probabilities: None,
            #[cfg(target_arch = "x86_64")]
            avx2: std::is_x86_feature_detected!("avx2"),
        }
    }
}

impl Decoder {
    pub fn decode(
        &mut self,
        values: &[f32],
        steps: usize,
        classes: usize,
        time_major: bool,
        dict: &[String],
    ) -> (String, f32) {
        self.maxima.resize(steps, f32::NEG_INFINITY);
        self.indices.resize(steps, 0);
        if time_major {
            for (t, row) in values.chunks_exact(classes).enumerate() {
                #[cfg(target_arch = "x86_64")]
                let fastest = if self.avx2 {
                    // Dispatch happens only after the CPU advertises AVX2.
                    Some(unsafe { argmax_avx2(row) })
                } else {
                    None
                };
                #[cfg(not(target_arch = "x86_64"))]
                let fastest: Option<(usize, f32)> = None;
                let (index, maximum) = fastest.unwrap_or_else(|| scalar_max(row, 0, 0, f32::NEG_INFINITY));
                self.indices[t] = index;
                self.maxima[t] = maximum;
            }
        } else {
            // Walk [batch, classes, time] in memory order.
            self.maxima.fill(f32::NEG_INFINITY);
            self.indices.fill(0);
            for (c, column) in values.chunks_exact(steps).enumerate() {
                for ((max, index), &v) in self.maxima.iter_mut().zip(&mut self.indices).zip(column) {
                    if v > *max {
                        *max = v;
                        *index = c;
                    }
                }
            }
        }
        // The bundled PP-OCRv6 models end in Softmax. Custom exports may return logits.
        let probabilities = *self.probabilities.get_or_insert_with(|| {
            [0, steps / 2, steps - 1].into_iter().all(|t| {
                let mut sum = 0.0;
                for c in 0..classes {
                    let v = values[if time_major { t * classes + c } else { c * steps + t }];
                    if !(0.0..=1.0).contains(&v) {
                        return false;
                    }
                    sum += v;
                }
                (sum - 1.0_f32).abs() <= 0.001
            })
        });
        let mut text = String::new();
        let (mut prev, mut score, mut count) = (0, 0.0, 0);
        for (t, (&best, &max)) in self.indices.iter().zip(&self.maxima).enumerate() {
            if best != 0 && best != prev && max.is_finite() {
                text.push_str(dict.get(best - 1).map_or(" ", String::as_str));
                if probabilities {
                    score += max;
                    count += 1;
                } else {
                    let sum: f32 = if time_major {
                        values[t * classes..(t + 1) * classes].iter().map(|&v| (v - max).exp()).sum()
                    } else {
                        values[t..].iter().step_by(steps).map(|&v| (v - max).exp()).sum()
                    };
                    if sum.is_finite() && sum > 0.0 {
                        score += sum.recip();
                        count += 1;
                    }
                }
            }
            prev = best;
        }
        (text, score / count.max(1) as f32)
    }
}

fn scalar_max(row: &[f32], offset: usize, mut index: usize, mut max: f32) -> (usize, f32) {
    for (c, &v) in row.iter().enumerate() {
        if v > max {
            index = offset + c;
            max = v;
        }
    }
    (index, max)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn argmax_avx2(row: &[f32]) -> (usize, f32) {
    use std::arch::x86_64::*;
    let mut best = _mm256_set1_ps(f32::NEG_INFINITY);
    let mut indexes = _mm256_setzero_si256();
    let mut positions = _mm256_setr_epi32(0, 1, 2, 3, 4, 5, 6, 7);
    let stride = _mm256_set1_epi32(8);
    let mut chunks = row.chunks_exact(8);
    for block in &mut chunks {
        let values = _mm256_loadu_ps(block.as_ptr());
        let better = _mm256_cmp_ps::<_CMP_GT_OQ>(values, best);
        best = _mm256_blendv_ps(best, values, better);
        indexes = _mm256_blendv_epi8(indexes, positions, _mm256_castps_si256(better));
        positions = _mm256_add_epi32(positions, stride);
    }
    let (mut maxima, mut positions) = ([0.0; 8], [0_i32; 8]);
    _mm256_storeu_ps(maxima.as_mut_ptr(), best);
    _mm256_storeu_si256(positions.as_mut_ptr().cast(), indexes);
    let (mut index, mut max) = (0, f32::NEG_INFINITY);
    for (v, c) in maxima.into_iter().zip(positions) {
        if v > max || (v == max && (c as usize) < index) {
            index = c as usize;
            max = v;
        }
    }
    scalar_max(chunks.remainder(), row.len() / 8 * 8, index, max)
}
#[cfg(test)]
mod tests {
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn vector_argmax_preserves_ties_nans_and_scalar_tail() {
        if !std::is_x86_feature_detected!("avx2") { return; }
        for len in [0, 32, 97, 6625, 18385] {
            let mut row = vec![f32::NAN; len];
            assert_eq!(unsafe { argmax_avx2(&row) }, (0, f32::NEG_INFINITY));
            for (i, v) in row.iter_mut().enumerate() {
                *v = ((i * 43 + 5) % 1237) as f32 - 1238.0;
            }
            assert_eq!(unsafe { argmax_avx2(&row) }, scalar_max(&row, 0, 0, f32::NEG_INFINITY));
        }
        for len in 1..=65 {
            for pos in 0..len {
                let mut row = vec![f32::NAN; len];
                row[len - 1] = 0.0;
                row[pos] = -0.0;
                let expected = scalar_max(&row, 0, 0, f32::NEG_INFINITY);
                let actual = unsafe { argmax_avx2(&row) };
                assert_eq!((actual.0, actual.1.to_bits()), (expected.0, expected.1.to_bits()));
            }
        }
    }

    use super::*;

    #[test]
    fn decoder_handles_both_tensor_layouts_and_collapses_repeats() {
        let dict = vec!["比".to_owned(), "赛".to_owned()];
        // Consecutive repeats collapse, but a blank permits the same label again.
        let indexes = [1, 1, 0, 1, 2, 2];
        let rows: Vec<f32> = indexes.iter().flat_map(|&index| {
            (0..3).map(move |c| if c == index { 5.0 } else { 0.0 })
        }).collect();
        let columns: Vec<f32> = (0..3)
            .flat_map(|c| (0..indexes.len()).map(move |t| t * 3 + c))
            .map(|index| rows[index])
            .collect();
        let mut decoder = Decoder::default();
        let row_result = decoder.decode(&rows, indexes.len(), 3, true, &dict);
        let col_result = decoder.decode(&columns, indexes.len(), 3, false, &dict);
        assert_eq!(row_result, col_result);
        assert_eq!(row_result.0, "比比赛");
        assert!(row_result.1 > 0.98 && row_result.1 <= 1.0);
    }

    #[test]
    fn bundled_softmax_values_are_used_as_confidence() {
        let mut decoder = Decoder::default();
        let dictionary = vec!["比".to_owned(), "赛".to_owned()];
        let output = [0.01, 0.95, 0.04, 0.0, 0.10, 0.90];
        let (text, score) = decoder.decode(&output, 2, 3, true, &dictionary);
        assert_eq!(text, "比赛");
        assert!((score - 0.925).abs() < 0.0001);
    }
    #[test]
    fn foreground_scan_covers_unaligned_blocks_and_tails() {
        for len in 0..=65 {
            let mut mask = vec![0; len];
            assert_eq!(super::first_foreground(&mask), None);
            for i in (0..len).rev() {
                mask[i] = 1;
                assert_eq!(super::first_foreground(&mask), Some(i));
            }
        }
    }

    #[test]
    fn components_keep_diagonals_separate_from_wrapped_rows() {
        let mut detector = Components::default();
        let mut boxes = Vec::new();
        let mut map = [0.0; 45];
        for i in [6, 7, 8, 9, 19, 29, 42, 43, 44] { map[i] = 1.0; }
        detector.detect(&map, 9, 5, (4., 4.), false, &mut boxes);
        assert_eq!(boxes.len(), 3);
        assert!(boxes[0].x0 > boxes[1].x0 && boxes[2].y0 > boxes[0].y0);
    }

    #[test]
    fn detection_reuses_mask_without_carrying_boxes_to_the_next_frame() {
        let mut detector = Components::default();
        let mut boxes = Vec::new();
        let mut map = [0.0; 64];
        for y in 2..5 {
            for x in 2..5 {
                map[y * 8 + x] = 0.9;
            }
        }
        detector.detect(&map, 8, 8, (2.0, 2.0), false, &mut boxes);
        assert_eq!(boxes.len(), 1);
        assert!(boxes[0].x0 < 4.0 && boxes[0].x1 > 8.0);
        for value in &mut map { if *value > 0.0 { *value = 0.60; } }
        detector.detect(&map, 8, 8, (2., 2.), false, &mut boxes);
        assert!(boxes.is_empty(), "artwork on a full frame");
        detector.detect(&map, 8, 8, (2., 2.), true, &mut boxes);
        assert_eq!(boxes.len(), 1, "small text in a known field");
        detector.detect(&[0.0; 64], 8, 8, (2.0, 2.0), false, &mut boxes);
        assert!(boxes.is_empty());
    }
}
