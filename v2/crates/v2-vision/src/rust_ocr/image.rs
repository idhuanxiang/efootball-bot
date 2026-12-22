use super::Bgra;

pub(super) const DET_NORM: [(f32, f32); 3] = [(0.485, 0.229), (0.456, 0.224), (0.406, 0.225)];
pub(super) const REC_NORM: [(f32, f32); 3] = [(0.5, 0.5); 3];

#[derive(Clone, Copy)]
pub(super) struct Region {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

impl Region {
    pub fn full(img: &Bgra<'_>) -> Self {
        Self { x: 0, y: 0, w: img.w as usize, h: img.h as usize }
    }
}

#[derive(Clone, Copy)]
struct Sample {
    left: usize,
    right: usize,
    weight: f32,
}

fn sample(out: usize, scale: f32, length: usize) -> Sample {
    let pos = (out as f32 + 0.5) * scale - 0.5;
    let left = pos.floor().max(0.0) as usize;
    Sample { left, right: (left + 1).min(length - 1), weight: (pos - left as f32).clamp(0.0, 1.0) }
}

#[cfg(target_arch = "x86_64")]
struct ColumnBlock {
    left: [i32; 8],
    right: [i32; 8],
    weights: [f32; 8],
}
pub(super) struct Resampler {
    columns: Vec<Sample>,
    rows: Vec<Sample>,
    row_layout: Option<(usize, usize)>,
    // Cache geometry only. Pixels and the output tensor are refreshed on every call.
    column_layout: Option<(usize, usize, bool)>,
    padding: [f32; 3],
    lut: [[f32; 256]; 3],
    norm: [(f32, f32); 3],
    #[cfg(target_arch = "x86_64")]
    avx2: bool,
    #[cfg(target_arch = "x86_64")]
    blocks: Vec<ColumnBlock>,
}

impl Resampler {
    pub fn new(norm: [(f32, f32); 3], pad_black: bool) -> Self {
        let lut = std::array::from_fn(|c| {
            std::array::from_fn(|v| (v as f32 / 255.0 - norm[c].0) / norm[c].1)
        });
        let padding = if pad_black { lut.map(|channel| channel[0]) } else { [0.0; 3] };
        Self {
            columns: Vec::new(),
            rows: Vec::new(),
            row_layout: None,
            column_layout: None,
            padding,
            lut,
            norm,
            #[cfg(target_arch = "x86_64")]
            avx2: std::is_x86_feature_detected!("avx2"),
            #[cfg(target_arch = "x86_64")]
            blocks: Vec::new(),
        }
    }

    pub fn write(
        &mut self,
        img: &Bgra<'_>,
        crop: Region,
        size: (usize, usize),
        pitch: usize,
        out: &mut [f32],
    ) {
        self.write_with_pool(img, crop, size, pitch, out, None);
    }

    pub(super) fn write_with_pool(
        &mut self,
        img: &Bgra<'_>,
        crop: Region,
        size: (usize, usize),
        pitch: usize,
        out: &mut [f32],
        pool: Option<&rayon::ThreadPool>,
    ) {
        let (w, h) = size;
        let plane = out.len() / 3;
        let (red, rest) = out.split_at_mut(plane);
        let (green, blue) = rest.split_at_mut(plane);
        for (channel, pad) in [&mut *red, &mut *green, &mut *blue].into_iter().zip(self.padding) {
            channel[h * pitch..].fill(pad);
            if w < pitch {
                for row in channel[..h * pitch].chunks_exact_mut(pitch) {
                    row[w..].fill(pad);
                }
            }
        }
        // Relative coordinates are valid across stride and origin changes.
        // Both AVX2 and scalar paths still read this frame's pixels.
        if self.row_layout != Some((crop.h, h)) {
            let sy = crop.h as f32 / h as f32;
            self.rows.clear();
            self.rows.extend((0..h).map(|y| sample(y, sy, crop.h)));
            self.row_layout = Some((crop.h, h));
        }
        #[cfg(target_arch = "x86_64")]
        let vectorize = self.avx2 && img.stride <= i32::MAX as u32;
        #[cfg(not(target_arch = "x86_64"))]
        let vectorize = false;
        // Index from each crop origin so translated equal-size lines reuse the same SIMD map.
        let column_layout = (crop.w, w, vectorize);
        if self.column_layout != Some(column_layout) {
            let sx = crop.w as f32 / w as f32;
            self.columns.clear();
            self.columns.extend((0..w).map(|x| {
                let mut s = sample(x, sx, crop.w);
                s.left *= 4;
                s.right *= 4;
                s
            }));
            #[cfg(target_arch = "x86_64")]
            if vectorize {
                self.blocks.clear();
                self.blocks.extend(self.columns.as_chunks::<8>().0.iter().map(|lane| ColumnBlock {
                    left: std::array::from_fn(|x| lane[x].left as i32),
                    right: std::array::from_fn(|x| lane[x].right as i32),
                    weights: std::array::from_fn(|x| lane[x].weight),
                }));
            }
            self.column_layout = Some(column_layout);
        }
        let stride = img.stride as usize;
        // Borrow idle recognition workers only for large detector inputs.
        // Keep global row coordinates so band edges sample identical pixels.
        let render = |offset: usize, red: &mut [f32], green: &mut [f32], blue: &mut [f32]| {
            for y in 0..red.len() / pitch {
                let s = self.rows[offset + y];
                let top = &img.data[(crop.y + s.left) * stride + crop.x * 4..];
                let bottom = &img.data[(crop.y + s.right) * stride + crop.x * 4..];
                let row = y * pitch;
                #[cfg(target_arch = "x86_64")]
                let start = if vectorize {
                    // Each horizontal sample reads one complete BGRA pixel in a validated row.
                    unsafe {
                        avx2_row(&self.blocks, top, bottom, s.weight,
                            (&mut red[row..row + w], &mut green[row..row + w], &mut blue[row..row + w]),
                            self.norm,
                        )
                    }
                } else {
                    0
                };
                #[cfg(not(target_arch = "x86_64"))]
                let start = 0;
                for (x, &Sample { left, right, weight }) in self.columns.iter().enumerate().skip(start) {
                    let pixel = |channel: usize| {
                        let a = top[left + channel] as f32 * (1.0 - weight) + top[right + channel] as f32 * weight;
                        let b = bottom[left + channel] as f32 * (1.0 - weight) + bottom[right + channel] as f32 * weight;
                        (a * (1.0 - s.weight) + b * s.weight).round().clamp(0.0, 255.0) as usize
                    };
                    red[row + x] = self.lut[0][pixel(2)];
                    green[row + x] = self.lut[1][pixel(1)];
                    blue[row + x] = self.lut[2][pixel(0)];
                }
            }
        };
        let (red, green, blue) = (&mut red[..h * pitch], &mut green[..h * pitch], &mut blue[..h * pitch]);
        if let Some(pool) = pool.filter(|_| w * h >= 192 * 1024) {
            let rows = h.div_ceil(pool.current_num_threads() + 1);
            let band = rows * pitch;
            pool.in_place_scope(|scope| {
                let (r0, rs) = red.split_at_mut(band);
                let (g0, gs) = green.split_at_mut(band);
                let (b0, bs) = blue.split_at_mut(band);
                for (i, ((r, g), b)) in rs.chunks_mut(band)
                    .zip(gs.chunks_mut(band)).zip(bs.chunks_mut(band)).enumerate()
                {
                    let task = &render;
                    scope.spawn(move |_| task((i + 1) * rows, r, g, b));
                }
                render(0, r0, g0, b0);
            });
        } else {
            render(0, red, green, blue);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn avx2_row(
    blocks: &[ColumnBlock],
    top: &[u8],
    bottom: &[u8],
    vertical: f32,
    channels: (&mut [f32], &mut [f32], &mut [f32]),
    norm: [(f32, f32); 3],
) -> usize {
    use std::arch::x86_64::*;
    let (red, green, blue) = channels;
    let one = _mm256_set1_ps(1.0);
    let half = _mm256_set1_ps(0.5);
    let v255 = _mm256_set1_ps(255.0);
    let max_byte = _mm256_set1_epi32(255);
    let y = _mm256_set1_ps(vertical);
    let one_minus_y = _mm256_sub_ps(one, y);
    let means = [
        _mm256_set1_ps(norm[0].0),
        _mm256_set1_ps(norm[1].0),
        _mm256_set1_ps(norm[2].0),
    ];
    let stds = [
        _mm256_set1_ps(norm[0].1),
        _mm256_set1_ps(norm[1].1),
        _mm256_set1_ps(norm[2].1),
    ];
    for (i, block) in blocks.iter().enumerate() {
        let left = _mm256_loadu_si256(block.left.as_ptr().cast());
        let right = _mm256_loadu_si256(block.right.as_ptr().cast());
        let x = _mm256_loadu_ps(block.weights.as_ptr());
        let one_minus_x = _mm256_sub_ps(one, x);
        let tl = _mm256_i32gather_epi32::<1>(top.as_ptr().cast(), left);
        let tr = _mm256_i32gather_epi32::<1>(top.as_ptr().cast(), right);
        let bl = _mm256_i32gather_epi32::<1>(bottom.as_ptr().cast(), left);
        let br = _mm256_i32gather_epi32::<1>(bottom.as_ptr().cast(), right);
        for (channel, dst) in [(0, &mut *red), (1, &mut *green), (2, &mut *blue)] {
            let bits = _mm_set1_epi64x(((2 - channel) * 8) as i64);
            let unpack = |v| {
                _mm256_cvtepi32_ps(_mm256_and_si256(_mm256_srl_epi32(v, bits), max_byte))
            };
            let a = _mm256_add_ps(
                _mm256_mul_ps(unpack(tl), one_minus_x),
                _mm256_mul_ps(unpack(tr), x),
            );
            let b = _mm256_add_ps(
                _mm256_mul_ps(unpack(bl), one_minus_x),
                _mm256_mul_ps(unpack(br), x),
            );
            let v = _mm256_add_ps(_mm256_mul_ps(a, one_minus_y), _mm256_mul_ps(b, y));
            let truncated = _mm256_cvttps_epi32(v);
            let breakpoint = _mm256_add_ps(_mm256_cvtepi32_ps(truncated), half);
            let round_up = _mm256_castps_si256(_mm256_cmp_ps::<_CMP_GE_OQ>(v, breakpoint));
            let indexes = _mm256_min_epi32(_mm256_sub_epi32(truncated, round_up), max_byte);
            let normalized = _mm256_div_ps(
                _mm256_sub_ps(_mm256_div_ps(_mm256_cvtepi32_ps(indexes), v255), means[channel]),
                stds[channel],
            );
            _mm256_storeu_ps(dst.as_mut_ptr().add(i * 8), normalized);
        }
    }
    blocks.len() * 8
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;

    #[test]
    fn vectorized_resize_matches_scalar_for_a_padded_crop() {
        if !std::is_x86_feature_detected!("avx2") {
            return;
        }
        let pixels: Vec<u8> = (0..400).map(|n| (n * 173 + 61) as u8).collect();
        let frame = Bgra { data: &pixels, w: 12, h: 7, stride: 56 };
        let crop = Region { x: 2, y: 1, w: 8, h: 6 };
        let mut scalar = Resampler::new(DET_NORM, true);
        scalar.avx2 = false;
        let mut vectorized = Resampler::new(DET_NORM, true);
        let (mut first, mut second) = (vec![0.0; 3 * 16 * 11], vec![0.0; 3 * 16 * 11]);
        scalar.write(&frame, crop, (13, 9), 16, &mut first);
        vectorized.write(&frame, crop, (13, 9), 16, &mut second);
        assert_eq!(first, second);
    }

    #[test]
    fn avx2_norm_matches_scalar_lut_bit_exactly_for_all_bytes() {
        if !std::is_x86_feature_detected!("avx2") {
            return;
        }
        let mut pixels = vec![0u8; 256 * 4];
        for v in 0..256usize {
            let b = v as u8;
            pixels[v * 4] = b;
            pixels[v * 4 + 1] = b;
            pixels[v * 4 + 2] = b;
            pixels[v * 4 + 3] = 255;
        }
        let frame = Bgra { data: &pixels, w: 256, h: 1, stride: 256 * 4 };
        let crop = Region { x: 0, y: 0, w: 256, h: 1 };
        for norm in [DET_NORM, REC_NORM] {
            let mut scalar = Resampler::new(norm, true);
            scalar.avx2 = false;
            let mut vectorized = Resampler::new(norm, true);
            let (mut expected, mut actual) = (vec![0.0f32; 3 * 256], vec![0.0f32; 3 * 256]);
            scalar.write(&frame, crop, (256, 1), 256, &mut expected);
            vectorized.write(&frame, crop, (256, 1), 256, &mut actual);
            assert!(
                expected.iter().zip(&actual).all(|(a, b)| a.to_bits() == b.to_bits()),
                "bit-exact mismatch between scalar LUT and AVX2 normalization"
            );
        }
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn parallel_bands_match_serial_with_stride_padding_and_uneven_tail() {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap();
        let pixels: Vec<u8> = (0..(720 * 510 * 4)).map(|n| (n * 173 + n / 17) as u8).collect();
        let frame = Bgra { data: &pixels, w: 715, h: 510, stride: 720 * 4 };
        let crop = Region { x: 3, y: 7, w: 698, h: 499 };
        let mut serial = vec![f32::NAN; 3 * 544 * 416];
        let mut parallel = serial.clone();
        let mut resize = Resampler::new(DET_NORM, true);
        resize.write(&frame, crop, (517, 397), 544, &mut serial);
        resize.write_with_pool(&frame, crop, (517, 397), 544, &mut parallel, Some(&pool));
        assert!(serial.iter().zip(parallel).all(|(a, b)| a.to_bits() == b.to_bits()));
    }

    #[test]
    fn cached_layout_preserves_tensor_when_pixels_stride_or_region_change() {
        let first: Vec<u8> = (0..480).map(|n| (n * 173 + 61) as u8).collect();
        let second: Vec<u8> = (0..480).map(|n| (n * 53 + 17) as u8).collect();
        for norm in [DET_NORM, REC_NORM] {
            for force_scalar in [false, true] {
                let mut reused = Resampler::new(norm, true);
                #[cfg(target_arch = "x86_64")]
                if force_scalar {
                    reused.avx2 = false;
                }
                #[cfg(not(target_arch = "x86_64"))]
                let _ = force_scalar;
                let base = Region { x: 1, y: 0, w: 10, h: 6 };
                for (pixels, stride, crop, size) in [
                    (&first, 56, base, (13, 7)),
                    (&second, 64, base, (13, 7)),
                    (&first, 56, Region { y: 1, h: 5, ..base }, (13, 6)),
                    (&second, 64, Region { x: 2, ..base }, (13, 7)),
                    (&first, 56, Region { w: 8, ..base }, (13, 7)),
                    (&second, 64, base, (16, 7)),
                    (&first, 56, base, (13, 7)),
                ] {
                    let frame = Bgra { data: pixels, w: 12, h: 7, stride };
                    let (mut expected, mut actual) = (vec![f32::NAN; 3 * 16 * 8], vec![f32::NAN; 3 * 16 * 8]);
                    let mut fresh = Resampler::new(norm, true);
                    #[cfg(target_arch = "x86_64")]
                    if force_scalar {
                        fresh.avx2 = false;
                    }
                    fresh.write(&frame, crop, size, 16, &mut expected);
                    reused.write(&frame, crop, size, 16, &mut actual);
                    assert!(expected.iter().zip(&actual).all(|(a, b)| a.to_bits() == b.to_bits()));
                }
            }
        }
    }
}
