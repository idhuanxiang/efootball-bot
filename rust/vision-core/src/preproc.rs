//! 图像预处理：BGRA → RGB、双线性缩放、letterbox、CHW 归一化。
//!
//! 与 C# 侧 `Core/Vision/ImageScaling` 保持同一套几何约定（双线性 + 114 灰边），
//! 便于两侧对同一帧做逐像素等价对照（tests/vision 里有对照用例）。

/// BGRA 源图描述。
pub struct Bgra<'a> {
    pub data: &'a [u8],
    pub w: u32,
    pub h: u32,
    pub stride: u32,
}

impl<'a> Bgra<'a> {
    fn has_valid_rows(&self) -> bool {
        let row_bytes = u64::from(self.w) * 4;
        let stride = u64::from(self.stride);
        self.w > 0 && self.h > 0 && stride >= row_bytes
            && u64::from(self.h - 1) * stride + row_bytes <= self.data.len() as u64
    }

    #[inline]
    fn px(&self, x: u32, y: u32) -> [u8; 4] {
        let off = y as usize * self.stride as usize + x as usize * 4;
        let p = &self.data[off..off + 4];
        [p[0], p[1], p[2], p[3]]
    }
}

/// 双线性缩放到 `dst_w × dst_h`，输出紧密排列的 RGB24（每像素 3 字节）。
pub fn resize_rgb(src: &Bgra<'_>, dst_w: u32, dst_h: u32, dst: &mut Vec<u8>) {
    dst.clear();
    dst.resize(dst_w as usize * dst_h as usize * 3, 0);
    if !src.has_valid_rows() || dst_w == 0 || dst_h == 0 {
        return;
    }
    let sx = src.w as f32 / dst_w as f32;
    let sy = src.h as f32 / dst_h as f32;
    for y in 0..dst_h {
        // 像素中心对齐：与 Skia/WPF 的默认采样一致，避免整体偏移半个像素
        let fy = (y as f32 + 0.5) * sy - 0.5;
        let y0 = fy.floor().max(0.0) as u32;
        let y1 = (y0 + 1).min(src.h - 1);
        let wy = (fy - y0 as f32).clamp(0.0, 1.0);
        let row = y as usize * dst_w as usize * 3;
        for x in 0..dst_w {
            let fx = (x as f32 + 0.5) * sx - 0.5;
            let x0 = fx.floor().max(0.0) as u32;
            let x1 = (x0 + 1).min(src.w - 1);
            let wx = (fx - x0 as f32).clamp(0.0, 1.0);

            let p00 = src.px(x0, y0);
            let p10 = src.px(x1, y0);
            let p01 = src.px(x0, y1);
            let p11 = src.px(x1, y1);

            for c in 0..3 {
                // BGRA → RGB：通道 0=B,1=G,2=R 反序取
                let sc = 2 - c;
                let top = p00[sc] as f32 * (1.0 - wx) + p10[sc] as f32 * wx;
                let bot = p01[sc] as f32 * (1.0 - wx) + p11[sc] as f32 * wx;
                let v = top * (1.0 - wy) + bot * wy;
                dst[row + x as usize * 3 + c] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// letterbox：等比缩放到 `inner` 区域并居中，四周填 `pad`（默认 114，与 C# ImageScaling 一致）
/// 输出紧密 RGB24。
pub fn letterbox_rgb(
    src: &Bgra<'_>,
    out_w: u32,
    out_h: u32,
    pad: u8,
    dst: &mut Vec<u8>,
) -> (f32, u32, u32, u32, u32) {
    dst.clear();
    dst.resize(out_w as usize * out_h as usize * 3, pad);
    if !src.has_valid_rows() || out_w == 0 || out_h == 0 {
        return (1.0, 0, 0, 0, 0);
    }
    let scale = (out_w as f32 / src.w as f32).min(out_h as f32 / src.h as f32);
    let nw = ((src.w as f32 * scale).round() as u32).max(1).min(out_w);
    let nh = ((src.h as f32 * scale).round() as u32).max(1).min(out_h);
    let ox = (out_w - nw) / 2;
    let oy = (out_h - nh) / 2;

    let mut inner = Vec::with_capacity((nw * nh * 3) as usize);
    resize_rgb(src, nw, nh, &mut inner);

    for y in 0..nh {
        let srow = (y * nw * 3) as usize;
        let drow = (((oy + y) * out_w + ox) * 3) as usize;
        let len = (nw * 3) as usize;
        dst[drow..drow + len].copy_from_slice(&inner[srow..srow + len]);
    }
    (scale, ox, oy, nw, nh)
}

/// RGB24 → f32 CHW，按 `1/255` 归一（图像分类/检测模型的通用预处理）。
pub fn rgb_to_chw_f32(rgb: &[u8], w: u32, h: u32, out: &mut [f32]) {
    let n = (w * h) as usize;
    debug_assert!(out.len() >= n * 3);
    for i in 0..n {
        let r = rgb[i * 3] as f32 / 255.0;
        let g = rgb[i * 3 + 1] as f32 / 255.0;
        let b = rgb[i * 3 + 2] as f32 / 255.0;
        out[i] = r;
        out[n + i] = g;
        out[2 * n + i] = b;
    }
}

/// RGB24 → f32 CHW，按 ImageNet 均值方差归一（YOLO/Paddle 的常见变体）。
pub fn rgb_to_chw_f32_norm(rgb: &[u8], w: u32, h: u32, mean: [f32; 3], std: [f32; 3], out: &mut [f32]) {
    let n = (w * h) as usize;
    for i in 0..n {
        for c in 0..3 {
            out[c * n + i] = (rgb[i * 3 + c] as f32 / 255.0 - mean[c]) / std[c];
        }
    }
}

/// YOLO letterbox directly into CHW, keeping RGB8 rounding before normalization.
#[derive(Default)]
pub(crate) struct YoloPreprocess {
    x: Vec<(u32, u32, f32)>,
    tensor: Vec<f32>,
    padding_layout: Option<(u32, u32, u32, u32, u8)>,
    x_shape: (u32, u32),
    y: Vec<(u32, u32, f32)>,
    y_shape: (u32, u32),
    #[cfg(target_arch = "x86_64")]
    blocks: Vec<SampleBlock>,
}

impl YoloPreprocess {
    pub(crate) fn tensor(&self) -> &[f32] { &self.tensor }

    pub(crate) fn run(
        &mut self, src: &Bgra<'_>, out_w: u32, out_h: u32, pad: u8,
    ) -> (f32, u32, u32, u32, u32) {
        let out = &mut self.tensor;
        let pad_byte = pad;
        let n = out_w as usize * out_h as usize;
        let pad = pad as f32 / 255.0;
        out.resize(3 * n, 0.0);
        if !src.has_valid_rows() || out_w == 0 || out_h == 0 {
            self.padding_layout = None;
            out.fill(pad);
            return (1.0, 0, 0, 0, 0);
        }
        let scale = (out_w as f32 / src.w as f32).min(out_h as f32 / src.h as f32);
        let nw = ((src.w as f32 * scale).round() as u32).max(1).min(out_w);
        let nh = ((src.h as f32 * scale).round() as u32).max(1).min(out_h);
        let ox = (out_w - nw) / 2;
        let oy = (out_h - nh) / 2;
        if self.x_shape != (src.w, nw) {
            let sx = src.w as f32 / nw as f32;
            self.x.clear();
            self.x.extend((0..nw).map(|x| axis_sample(x, sx, src.w)));
            #[cfg(target_arch = "x86_64")]
            {
                self.blocks.clear();
                // Only signed 32-bit gather indices and complete 8-pixel blocks.
                if src.w <= i32::MAX as u32 && std::is_x86_feature_detected!("avx2")
                    && self.x.iter().all(|&(a, b, _)| a < src.w && b < src.w)
                {
                    self.blocks.extend(self.x.chunks_exact(8).map(|xs| SampleBlock {
                        left: std::array::from_fn(|i| xs[i].0 as i32),
                        right: std::array::from_fn(|i| xs[i].1 as i32),
                        weights: std::array::from_fn(|i| xs[i].2),
                    }));
                }
            }
            self.x_shape = (src.w, nw);
        }
        if self.y_shape != (src.h, nh) {
            let sy = src.h as f32 / nh as f32;
            self.y.clear();
            self.y.extend((0..nh).map(|y| axis_sample(y, sy, src.h)));
            self.y_shape = (src.h, nh);
        }
        // The tensor is private and only borrowed read-only by ORT. Every
        // content pixel is rewritten, only the constant border survives.
        let layout = (out_w, out_h, nw, nh, pad_byte);
        let refill = self.padding_layout.replace(layout) != Some(layout);
        let width = out_w as usize;
        let (r, rest) = out.split_at_mut(n);
        let (g, b) = rest.split_at_mut(n);
        if refill {
            for c in [&mut *r, &mut *g, &mut *b] {
                c[..oy as usize * width].fill(pad);
                c[(oy + nh) as usize * width..].fill(pad);
            }
        }
        for y in 0..nh {
            let (y0, y1, wy) = self.y[y as usize];
            let line0 = y0 as usize * src.stride as usize;
            let line1 = y1 as usize * src.stride as usize;
            let start = (oy + y) as usize * width;
            let rr = &mut r[start..start + width];
            let gg = &mut g[start..start + width];
            let bb = &mut b[start..start + width];
            let left = ox as usize;
            let right = (ox + nw) as usize;
            if refill && nw != out_w {
                for row in [&mut *rr, &mut *gg, &mut *bb] {
                    row[..left].fill(pad);
                    row[right..].fill(pad);
                }
            }
            #[cfg(target_arch = "x86_64")]
            let done = if self.blocks.is_empty() { 0 } else {
                // SAFETY: block construction checks CPU support and each x index.
                // Limit both source rows to the verified width, including the last row.
                let bytes = src.w as usize * 4;
                unsafe {
                    if nw <= 8192 && nh <= 8192 && src.w == 2 * nw && src.h == 2 * nh {
                        half_row(&src.data[line0..line0 + bytes], &src.data[line1..line1 + bytes],
                            &mut rr[left..right], &mut gg[left..right], &mut bb[left..right]);
                    } else if nw <= 8192 && nh <= 8192 && src.w == 3 * nw && src.h == 3 * nh {
                        sample_blocks::<3>(&self.blocks, &src.data[line0..line0 + bytes],
                            &src.data[line1..line1 + bytes], wy,
                            &mut rr[left..right], &mut gg[left..right], &mut bb[left..right]);
                    } else if nw <= 8192 && nh <= 8192 && src.w == 4 * nw && src.h == 4 * nh {
                        sample_blocks::<4>(&self.blocks, &src.data[line0..line0 + bytes],
                            &src.data[line1..line1 + bytes], wy,
                            &mut rr[left..right], &mut gg[left..right], &mut bb[left..right]);
                    } else {
                        sample_blocks::<0>(&self.blocks, &src.data[line0..line0 + bytes],
                            &src.data[line1..line1 + bytes], wy,
                            &mut rr[left..right], &mut gg[left..right], &mut bb[left..right]);
                    }
                }
                self.blocks.len() * 8
            };
            #[cfg(not(target_arch = "x86_64"))]
            let done = 0;
            for (i, &(x0, x1, wx)) in self.x.iter().enumerate().skip(done) {
                let x0 = x0 as usize * 4;
                let x1 = x1 as usize * 4;
                let p00 = &src.data[line0 + x0..line0 + x0 + 3];
                let p10 = &src.data[line0 + x1..line0 + x1 + 3];
                let p01 = &src.data[line1 + x0..line1 + x0 + 3];
                let p11 = &src.data[line1 + x1..line1 + x1 + 3];
                let sample = |c: usize| {
                    let top = p00[c] as f32 * (1.0 - wx) + p10[c] as f32 * wx;
                    let bot = p01[c] as f32 * (1.0 - wx) + p11[c] as f32 * wx;
                    let v = top * (1.0 - wy) + bot * wy;
                    (v.round().clamp(0.0, 255.0) as u8) as f32 / 255.0
                };
                rr[left + i] = sample(2);
                gg[left + i] = sample(1);
                bb[left + i] = sample(0);
            }
        }
        (scale, ox, oy, nw, nh)
    }
}

// Exact 2:1 only. Four equally weighted bytes give (sum + 2) >> 2.
// Process complete groups of 8; the caller handles any scalar tail.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn half_row(top: &[u8], bottom: &[u8], r: &mut [f32], g: &mut [f32], b: &mut [f32]) {
    use std::arch::x86_64::*;
    for ((((t, u), red), green), blue) in top.chunks_exact(64).zip(bottom.chunks_exact(64))
        .zip(r.chunks_exact_mut(8)).zip(g.chunks_exact_mut(8)).zip(b.chunks_exact_mut(8)) {
        // SAFETY: each row chunk contains two 32-byte loads and each output holds 8 floats.
        unsafe {
            let t0 = _mm256_loadu_si256(t.as_ptr().cast());
            let t1 = _mm256_loadu_si256(t.as_ptr().add(32).cast());
            let u0 = _mm256_loadu_si256(u.as_ptr().cast());
            let u1 = _mm256_loadu_si256(u.as_ptr().add(32).cast());
            macro_rules! channel {
                ($dst:ident, $shift:literal) => {{
                    let unpack = |v| _mm256_and_si256(_mm256_srli_epi32::<$shift>(v), _mm256_set1_epi32(255));
                    let sum = |x, y| _mm256_add_epi32(unpack(x), unpack(y));
                    let pairs = _mm256_packs_epi32(sum(t0, u0), sum(t1, u1));
                    let total = _mm256_madd_epi16(pairs, _mm256_set1_epi16(1));
                    let ordered = _mm256_permute4x64_epi64::<0xd8>(total);
                    let rounded = _mm256_srli_epi32::<2>(_mm256_add_epi32(ordered, _mm256_set1_epi32(2)));
                    _mm256_storeu_ps($dst.as_mut_ptr(), _mm256_div_ps(_mm256_cvtepi32_ps(rounded), _mm256_set1_ps(255.0)));
                }};
            }
            channel!(red, 16);
            channel!(green, 8);
            channel!(blue, 0);
        }
    }
}

#[cfg(target_arch = "x86_64")]
struct SampleBlock {
    left: [i32; 8],
    right: [i32; 8],
    weights: [f32; 8],
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn sample_blocks<const RATIO: u32>(
    blocks: &[SampleBlock], top: &[u8], bottom: &[u8], wy: f32,
    r: &mut [f32], g: &mut [f32], b: &mut [f32],
) {
    use std::arch::x86_64::*;
    debug_assert_eq!(r.len() / 8, blocks.len());
    debug_assert_eq!(g.len(), r.len());
    debug_assert_eq!(b.len(), r.len());
    // Keep the scalar multiply/add order. Round non-negative values by
    // comparing the fractional part, avoiding a double round at 0.5.
    unsafe {
        let one = _mm256_set1_ps(1.0);
        let y = _mm256_set1_ps(wy);
        let inv_y = _mm256_sub_ps(one, y);
        for (i, block) in blocks.iter().enumerate() {
            let x0 = _mm256_loadu_si256(block.left.as_ptr().cast());
            // For exact 3:1 the pixel center is integral. At 4:1 it lies
            // halfway between four source pixels. No fractional resampling
            // is needed. The same checked gather offsets cover padded rows.
            let tl = _mm256_i32gather_epi32::<4>(top.as_ptr().cast(), x0);
            if RATIO == 3 {
                let plane = |shifted| _mm256_div_ps(_mm256_cvtepi32_ps(
                    _mm256_and_si256(shifted, _mm256_set1_epi32(255))), _mm256_set1_ps(255.0));
                _mm256_storeu_ps(r.as_mut_ptr().add(i * 8), plane(_mm256_srli_epi32::<16>(tl)));
                _mm256_storeu_ps(g.as_mut_ptr().add(i * 8), plane(_mm256_srli_epi32::<8>(tl)));
                _mm256_storeu_ps(b.as_mut_ptr().add(i * 8), plane(tl));
                continue;
            }
            let x1 = _mm256_loadu_si256(block.right.as_ptr().cast());
            let x = _mm256_loadu_ps(block.weights.as_ptr());
            let inv_x = _mm256_sub_ps(one, x);
            let tr = _mm256_i32gather_epi32::<4>(top.as_ptr().cast(), x1);
            let bl = _mm256_i32gather_epi32::<4>(bottom.as_ptr().cast(), x0);
            let br = _mm256_i32gather_epi32::<4>(bottom.as_ptr().cast(), x1);
            macro_rules! channel {
                ($dest:ident, $shift:literal) => {{
                    if RATIO == 4 {
                        let byte = |v| _mm256_and_si256(_mm256_srli_epi32::<$shift>(v), _mm256_set1_epi32(255));
                        let sum = _mm256_add_epi32(_mm256_add_epi32(byte(tl), byte(tr)),
                            _mm256_add_epi32(byte(bl), byte(br)));
                        let rounded = _mm256_srli_epi32::<2>(_mm256_add_epi32(sum, _mm256_set1_epi32(2)));
                        _mm256_storeu_ps($dest.as_mut_ptr().add(i * 8),
                            _mm256_div_ps(_mm256_cvtepi32_ps(rounded), _mm256_set1_ps(255.0)));
                    } else {
                        let unpack = |v| _mm256_cvtepi32_ps(_mm256_and_si256(
                            _mm256_srli_epi32::<$shift>(v), _mm256_set1_epi32(255)));
                        let row = |a, b| _mm256_add_ps(_mm256_mul_ps(unpack(a), inv_x),
                            _mm256_mul_ps(unpack(b), x));
                        let v = _mm256_add_ps(_mm256_mul_ps(row(tl, tr), inv_y),
                            _mm256_mul_ps(row(bl, br), y));
                        let lo = _mm256_floor_ps(v);
                        let up = _mm256_cmp_ps::<_CMP_GE_OQ>(_mm256_sub_ps(v, lo), _mm256_set1_ps(0.5));
                        let value = _mm256_add_ps(lo, _mm256_and_ps(one, up));
                        _mm256_storeu_ps($dest.as_mut_ptr().add(i * 8),
                            _mm256_div_ps(value, _mm256_set1_ps(255.0)));
                    }
                }};
            }
            channel!(r, 16);
            channel!(g, 8);
            channel!(b, 0);
        }
    }
}

#[inline]
fn axis_sample(i: u32, scale: f32, limit: u32) -> (u32, u32, f32) {
    let f = (i as f32 + 0.5) * scale - 0.5;
    let lo = f.floor().max(0.0) as u32;
    (lo, (lo + 1).min(limit - 1), (f - lo as f32).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yolo_fused_matches_legacy_tensor_bit_for_bit() {
        let mut fused = YoloPreprocess::default();

        let mut rgb = Vec::new();
        let mut rng = 1701u32;
        for (w,h,ow,oh,padding,shorten) in [
            (34,18,17,17,8,4), (1280,759,640,640,0,0), (1153,713,640,640,3,3),
            (47,29,39,33,1,1), (1,1,9,9,0,0), (31,19,41,32,0,0),
            (1280,720,640,640,0,0), (1280,720,640,640,16,1), (1920,1080,640,640,64,0),
            (2560,1440,640,640,0,0), (1920,1080,640,640,13,13),
            (51,27,17,17,9,9), (36,68,17,17,7,7), (2560,1441,640,640,0,0),
            (721,1281,640,640,12,0), (801,601,640,480,8,0),
            (4,5,8,11,16,16), (4,5,8,11,16,17),
            (1,1,17,13,0,0), (1,15,11,7,0,0), (5,4,0,8,0,0),
            (640,640,640,640,0,0), (1920,1080,640,640,64,0),
        ] {
            let stride = w * 4 + padding;
            let data: Vec<u8> = (0..stride * h - shorten).map(|_| {
                rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                (rng >> 24) as u8
            }).collect();
            let src = Bgra { data: &data, w, h, stride };
            let meta = letterbox_rgb(&src, ow, oh, 114, &mut rgb);
            let mut expected = vec![0.0; (ow * oh * 3) as usize];
            rgb_to_chw_f32(&rgb, ow, oh, &mut expected);
            assert_eq!(fused.run(&src, ow, oh, 114), meta);
            let chw = fused.tensor();
            assert_eq!(chw.len(), expected.len());
            assert!(chw.iter().zip(&expected).all(|(a,b)| a.to_bits() == b.to_bits()),
                "{w}x{h} to {ow}x{oh}, stride {stride}, shortened {shorten}");
        }
    }

    #[test]
    fn short_or_undersized_stride_fills_the_destination_without_reading() {
        for (bytes, stride) in [(15, 8), (16, 7)] {
            let data = vec![255; bytes];
            let src = Bgra { data: &data, w: 2, h: 2, stride };
            let mut dst = Vec::new();
            resize_rgb(&src, 2, 2, &mut dst);
            assert_eq!(dst, vec![0; 12]);
            assert_eq!(letterbox_rgb(&src, 3, 3, 114, &mut dst), (1.0, 0, 0, 0, 0));
            assert_eq!(dst, vec![114; 27]);
        }
    }

    #[test]
    fn letterbox_keeps_aspect_and_pads() {
        let w = 8u32;
        let h = 4u32;
        let mut data = vec![0u8; (w * h * 4) as usize];
        for i in 0..(w * h) as usize {
            data[i * 4] = 10; // B
            data[i * 4 + 1] = 20; // G
            data[i * 4 + 2] = 30; // R
            data[i * 4 + 3] = 255;
        }
        let src = Bgra { data: &data, w, h, stride: w * 4 };
        let mut out = Vec::new();
        let (scale, ox, oy, nw, nh) = letterbox_rgb(&src, 16, 16, 114, &mut out);
        assert_eq!((ox, oy), (0, 4));
        assert_eq!((nw, nh), (16, 8));
        assert!((scale - 2.0).abs() < 1e-6);
        assert_eq!(out.len(), 16 * 16 * 3);
        // 灰边
        assert_eq!(&out[0..3], &[114, 114, 114]);
        // 内容区第二行起点是 RGB(30,20,10)
        let row = (4 * 16 * 3) as usize;
        assert_eq!(&out[row..row + 3], &[30, 20, 10]);
    }

    #[test]
    fn resize_down_keeps_color() {
        let (w, h) = (4u32, 4u32);
        let mut data = vec![0u8; (w * h * 4) as usize];
        for i in 0..(w * h) as usize {
            data[i * 4] = 200;
            data[i * 4 + 1] = 100;
            data[i * 4 + 2] = 50;
            data[i * 4 + 3] = 255;
        }
        let src = Bgra { data: &data, w, h, stride: w * 4 };
        let mut out = Vec::new();
        resize_rgb(&src, 2, 2, &mut out);
        assert_eq!(&out[0..3], &[50, 100, 200]);
    }
}
