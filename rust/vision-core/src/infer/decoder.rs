use super::{contract::HeadLayout, Bgra, Detect};

/// Head layouts after model validation.
/// - batch 维必须恰为 1（`d0 != 1` 零检出），维度不是 3 也零检出；
/// - 端到端 `[1, N, 6]` / `[1, 6, N]`：`rows_first = d1 == 6`
///  （`[1, 6, 6]` 按此规则走 `[1, 6, N]`，不是 `[1, N, 6]`）；
/// - 常规预测头：类别数按 `classes.txt` 长度钳制（`min(num_classes, attrs - 4)`），
///   未指定类别文件时由调用方提供内置类别。
/// - 数据不足一行时直接零检出，不越界读。
#[allow(clippy::too_many_arguments)]
pub(super) fn decode_yolo_head_into(
    dims: &[usize],
    data: &[f32],
    score_thresh: f32,
    iou_thresh: f32,
    scale: f32,
    ox: u32,
    oy: u32,
    img: &Bgra<'_>,
    num_classes: usize,
    scratch: &mut Vec<Detect>,
    layout: Option<HeadLayout>,
) -> Vec<Detect> {
    scratch.clear();
    if dims.len() != 3 || dims[0] != 1 || data.is_empty() || img.w == 0 || img.h == 0 {
        return Vec::new();
    }
    let (d1, d2) = (dims[1], dims[2]);
    if d1.checked_mul(d2).is_none_or(|len| data.len() < len) {
        return Vec::new();
    }
    let extended = num_classes == 16;
    if extended
        && (!scale.is_finite()
            || scale <= 0.0
            || !score_thresh.is_finite()
            || !iou_thresh.is_finite())
    {
        return Vec::new();
    }
    let layout = layout.unwrap_or_else(|| {
        // Test-only calls can pass incomplete class manifests to check the
        // defensive decoder. Every loaded engine supplies its validated layout.
        if d1 == 6 || d2 == 6 {
            HeadLayout::EndToEndXyxy {
                rows_first: d1 == 6,
                proposals: if d1 == 6 { d2 } else { d1 },
            }
        } else {
            let transposed =
                d1 != 4 + num_classes && (d2 == 4 + num_classes || (d2 <= 512 && d1 > d2));
            let (rows, proposals) = if transposed { (d2, d1) } else { (d1, d2) };
            HeadLayout::ConventionalCxcywh {
                transposed,
                proposals,
                classes: rows.saturating_sub(4).min(num_classes),
            }
        }
    });
    if let HeadLayout::EndToEndXyxy {
        rows_first,
        proposals: n,
    } = layout
    {
        for i in 0..n {
            let (x0, y0, x1, y1, s, cls) = if rows_first {
                (
                    data[i],
                    data[d2 + i],
                    data[2 * d2 + i],
                    data[3 * d2 + i],
                    data[4 * d2 + i],
                    data[5 * d2 + i],
                )
            } else {
                let base = i * 6;
                (
                    data[base],
                    data[base + 1],
                    data[base + 2],
                    data[base + 3],
                    data[base + 4],
                    data[base + 5],
                )
            };
            if !(s >= score_thresh)
                || !s.is_finite()
                || cls.fract() != 0.0
                || !(0.0..num_classes as f32).contains(&cls)
            {
                continue;
            }
            if extended && (!valid_coords([x0, y0, x1, y1]) || x1 <= x0 || y1 <= y0) {
                continue;
            }
            scratch.push(map_box_xyxy(x0, y0, x1, y1, s, cls as i32, scale, ox, oy));
        }
    } else if let HeadLayout::ConventionalCxcywh {
        transposed,
        proposals: cols,
        classes: nc,
    } = layout
    {
        let rows = if transposed { d2 } else { d1 };
        if rows < 4 || nc == 0 {
            return Vec::new();
        }
        let at = |r: usize, c: usize| -> f32 {
            if transposed {
                data[c * rows + r]
            } else {
                data[r * cols + c]
            }
        };
        // Most grid cells are background. Check contiguous class planes in
        // groups before decoding coordinates. Preserve ties and candidate order.
        let mut c = 0;
        while c < cols {
            if !transposed
                && score_thresh > 0.0
                && c % 16 == 0
                && cols - c >= 16
                && (0..nc).all(|k| {
                    let base = (4 + k) * cols + c;
                    !data[base..base + 16]
                        .iter()
                        .fold(false, |hit, &s| hit | (s >= score_thresh))
                })
            {
                c += 16;
                continue;
            }
            let current = c;
            c += 1;
            let c = current;
            let mut best = 0usize;
            let mut best_s = 0f32;
            for k in 0..nc {
                let s = at(4 + k, c);
                if s > best_s && (!extended || s.is_finite()) {
                    best_s = s;
                    best = k;
                }
            }
            if !(best_s >= score_thresh) {
                continue;
            }
            let [x, y, w, h] = [at(0, c), at(1, c), at(2, c), at(3, c)];
            if !valid_coords([x, y, w, h]) || w <= 0.0 || h <= 0.0 {
                continue;
            }
            scratch.push(map_box(x, y, w, h, best_s, best as i32, scale, ox, oy));
        }
    }
    scratch.retain(|d| {
        valid_coords([d.x, d.y, d.w, d.h])
            && d.w > 0.0
            && d.h > 0.0
            && d.x < img.w as f32
            && d.y < img.h as f32
            && d.x + d.w > 0.0
            && d.y + d.h > 0.0
    });
    if scratch.is_empty() {
        return Vec::new();
    }
    // C# 的 NMS 使用原帧坐标（允许框延伸到帧外），最后才归一化并钳制。
    let kept = nms_in_place(scratch, iou_thresh, extended);
    let inv_w = 1.0 / img.w as f32;
    let inv_h = 1.0 / img.h as f32;
    if extended {
        return scratch[..kept]
            .iter()
            .filter_map(|d| {
                let x = (d.x * inv_w).clamp(0.0, 1.0);
                let y = (d.y * inv_h).clamp(0.0, 1.0);
                let w = ((d.x + d.w) * inv_w).clamp(0.0, 1.0) - x;
                let h = ((d.y + d.h) * inv_h).clamp(0.0, 1.0) - y;
                (w > 0.0 && h > 0.0).then_some(Detect { x, y, w, h, ..*d })
            })
            .collect();
    }
    let img_w = img.w as f32;
    let img_h = img.h as f32;
    scratch[..kept]
        .iter()
        .filter_map(|d| {
            let x = (d.x * inv_w).clamp(0.0, 1.0);
            let y = (d.y * inv_h).clamp(0.0, 1.0);
            let in_x = d.x >= 0.0 && d.x + d.w <= img_w;
            let in_y = d.y >= 0.0 && d.y + d.h <= img_h;
            let w = if in_x {
                (d.w * inv_w).clamp(0.0, 1.0)
            } else {
                ((d.x + d.w) * inv_w).clamp(0.0, 1.0) - x
            };
            let h = if in_y {
                (d.h * inv_h).clamp(0.0, 1.0)
            } else {
                ((d.y + d.h) * inv_h).clamp(0.0, 1.0) - y
            };
            (w > 0.0 && h > 0.0).then_some(Detect { x, y, w, h, ..*d })
        })
        .collect()
}

fn valid_coords(coords: [f32; 4]) -> bool {
    coords.into_iter().all(f32::is_finite)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn decode_yolo_head(
    dims: &[usize],
    data: &[f32],
    score_thresh: f32,
    iou_thresh: f32,
    scale: f32,
    ox: u32,
    oy: u32,
    _iw: u32,
    _ih: u32,
    img: &Bgra<'_>,
    num_classes: usize,
) -> Vec<Detect> {
    let mut scratch = Vec::new();
    decode_yolo_head_into(
        dims,
        data,
        score_thresh,
        iou_thresh,
        scale,
        ox,
        oy,
        img,
        num_classes,
        &mut scratch,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn map_box_xyxy(
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    score: f32,
    cls: i32,
    scale: f32,
    ox: u32,
    oy: u32,
) -> Detect {
    let w = (x1 - x0).max(0.0);
    let h = (y1 - y0).max(0.0);
    map_box(x0 + w * 0.5, y0 + h * 0.5, w, h, score, cls, scale, ox, oy)
}

#[allow(clippy::too_many_arguments)]
fn map_box(
    cx: f32,
    cy: f32,
    w: f32,
    h: f32,
    score: f32,
    cls: i32,
    scale: f32,
    ox: u32,
    oy: u32,
) -> Detect {
    // 原帧像素坐标：保留帧外坐标供 NMS 使用。
    let x0 = (cx - w * 0.5 - ox as f32) / scale;
    let y0 = (cy - h * 0.5 - oy as f32) / scale;
    let x1 = (cx + w * 0.5 - ox as f32) / scale;
    let y1 = (cy + h * 0.5 - oy as f32) / scale;
    Detect {
        c: cls,
        s: score,
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    }
}

fn nms_in_place(dets: &mut [Detect], iou_thresh: f32, extended: bool) -> usize {
    dets.sort_by(|a, b| b.s.total_cmp(&a.s));
    let mut kept = 0;
    for i in 0..dets.len() {
        let d = &dets[i];
        let mut keep = true;
        // 与 C# `YoloDetector.NonMaxSuppression` 一致：IoU 超阈值即压，不分
        // 类别——重叠的不同类框只留分数高的一个。
        for k in &dets[..kept] {
            // On the candidate, semantic layers may coincide. Focused and
            // unfocused remain mutually exclusive for the same button.
            if extended && k.c != d.c && !(matches!(k.c, 10 | 11) && matches!(d.c, 10 | 11)) {
                continue;
            }
            let ix0 = k.x.max(d.x);
            let iy0 = k.y.max(d.y);
            let ix1 = (k.x + k.w).min(d.x + d.w);
            let iy1 = (k.y + k.h).min(d.y + d.h);
            if ix1 <= ix0 || iy1 <= iy0 {
                continue;
            }
            let inter = (ix1 - ix0) * (iy1 - iy0);
            let uni = k.w * k.h + d.w * d.h - inter;
            if uni > 0.0 && inter / uni > iou_thresh {
                keep = false;
                break;
            }
        }
        if keep {
            dets.swap(kept, i);
            kept += 1;
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_head_preserves_focus_without_changing_legacy_suppression() {
        let img = Bgra {
            data: &[],
            w: 640,
            h: 360,
            stride: 2560,
        };
        let rows: Vec<_> = [10., 2., 11., 1., 16., 9.5, -1.]
            .into_iter()
            .flat_map(|id| [10., 20., 110., 120., 0.95 - id * 0.001, id])
            .collect();
        for (nc, expected) in [(9, vec![1]), (16, vec![1, 2, 10])] {
            let out = decode_yolo_head_into(
                &[1, 7, 6],
                &rows,
                0.25,
                0.45,
                1.,
                0,
                0,
                &img,
                nc,
                &mut Vec::new(),
                None,
            );
            assert_eq!(out.iter().map(|d| d.c).collect::<Vec<_>>(), expected);
        }
        let mut row = [0f32; 20];
        row[..4].copy_from_slice(&[80., 80., 40., 40.]);
        row[19] = 0.8;
        for shape in [[1, 1, 20], [1, 20, 1]] {
            let out = decode_yolo_head_into(
                &shape,
                &row,
                0.25,
                0.45,
                1.,
                0,
                0,
                &img,
                16,
                &mut Vec::new(),
                None,
            );
            assert_eq!(out[0].c, 15);
        }
    }

    #[test]
    fn nine_class_decoder_rejects_zero_sized_frames() {
        let box_row = [1.0, 1.0, 4.0, 4.0, 0.9, 2.0];
        for (w, h) in [(0, 8), (8, 0), (0, 0)] {
            let image = Bgra {
                data: &[],
                w,
                h,
                stride: 0,
            };
            let out = decode_yolo_head_into(
                &[1, 1, 6],
                &box_row,
                0.25,
                0.45,
                1.0,
                0,
                0,
                &image,
                9,
                &mut Vec::new(),
                None,
            );
            assert!(
                out.is_empty(),
                "zero-sized frame {w}x{h} must not return a box"
            );
        }
    }
    #[test]
    fn decode_empty_and_both_head_layouts() {
        let blank = Bgra {
            data: &[],
            w: 640,
            h: 360,
            stride: 2560,
        };
        let mut scratch = Vec::new();
        assert!(decode_yolo_head_into(
            &[1, 300, 6],
            &[],
            0.25,
            0.45,
            1.0,
            0,
            0,
            &blank,
            9,
            &mut scratch,
            None
        )
        .is_empty());

        let e2e = [10.0, 20.0, 110.0, 120.0, 0.9, 4.0];
        let out = decode_yolo_head_into(
            &[1, 1, 6],
            &e2e,
            0.25,
            0.45,
            1.0,
            0,
            0,
            &blank,
            9,
            &mut scratch,
            None,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].c, 4);

        let e2e_rf = [10.0, 20.0, 110.0, 120.0, 0.85, 2.0];
        let out_rf = decode_yolo_head_into(
            &[1, 6, 1],
            &e2e_rf,
            0.25,
            0.45,
            1.0,
            0,
            0,
            &blank,
            9,
            &mut scratch,
            None,
        );
        assert_eq!(out_rf.len(), 1);
        assert_eq!(out_rf[0].c, 2);

        let mut conv = vec![0.0f32; 13];
        conv[0] = 60.0;
        conv[1] = 60.0;
        conv[2] = 40.0;
        conv[3] = 40.0;
        conv[4 + 3] = 0.8;
        let out_c = decode_yolo_head_into(
            &[1, 13, 1],
            &conv,
            0.25,
            0.45,
            1.0,
            0,
            0,
            &blank,
            9,
            &mut scratch,
            None,
        );
        assert_eq!(out_c.len(), 1);
        assert_eq!(out_c[0].c, 3);
        let out_ct = decode_yolo_head_into(
            &[1, 1, 13],
            &conv,
            0.25,
            0.45,
            1.0,
            0,
            0,
            &blank,
            9,
            &mut scratch,
            None,
        );
        assert_eq!(out_ct.len(), 1);
        assert_eq!(out_ct[0].c, 3);
    }

    #[test]
    fn eleven_class_decoder_clips_box_extent_and_drops_non_finite() {
        let blank = Bgra { data: &[], w: 640, h: 360, stride: 2560 };
        let mut scratch = Vec::new();
        let data = [
            // Starts off left edge (-20px) with width 100px -> visible right edge is 80px.
            -20.0f32, 10.0, 80.0, 50.0, 0.9, 2.0,
            // Non-finite coordinate with valid score must be rejected.
            f32::NAN, 10.0, 80.0, 50.0, 0.95, 2.0,
        ];
        let out = decode_yolo_head_into(
            &[1, 2, 6],
            &data,
            0.25,
            0.45,
            1.0,
            0,
            0,
            &blank,
            11,
            &mut scratch,
            None,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].x, 0.0);
        assert!((out[0].w - 80.0 / 640.0).abs() < 1e-6, "got w={}", out[0].w);
    }

    #[test]
    fn in_bounds_formal_box_matches_baseline_bits_while_clipping_off_edge() {
        let frame = Bgra { data: &[], w: 1280, h: 720, stride: 5120 };
        let inv_w = 1.0 / 1280.0f32;
        let inv_h = 1.0 / 720.0f32;
        let (x0, y0, x1, y1) = (1000.3f32, 648.3f32, 1240.1f32, 696.1f32);
        let mapped = map_box_xyxy(x0, y0, x1, y1, 0.9, 2, 1.0, 0, 0);
        // Guarantee we actually exercise the 1-ULP difference between
        // ((x + w) * inv) - (x * inv) and (w * inv) for an in-bounds box.
        assert_ne!(
            (((mapped.x + mapped.w) * inv_w).clamp(0.0, 1.0) - (mapped.x * inv_w).clamp(0.0, 1.0))
                .to_bits(),
            (mapped.w * inv_w).clamp(0.0, 1.0).to_bits(),
            "test fixture must exhibit bit-level ULP drift"
        );
        let mut scratch = Vec::new();
        let data = [x0, y0, x1, y1, 0.9, 2.0];
        for nc in [9usize, 11] {
            let out = decode_yolo_head_into(
                &[1, 1, 6],
                &data,
                0.25,
                0.45,
                1.0,
                0,
                0,
                &frame,
                nc,
                &mut scratch,
                None,
            );
            assert_eq!(out.len(), 1);
            assert_eq!(out[0].x.to_bits(), (mapped.x * inv_w).clamp(0.0, 1.0).to_bits(), "nc={nc}");
            assert_eq!(out[0].y.to_bits(), (mapped.y * inv_h).clamp(0.0, 1.0).to_bits(), "nc={nc}");
            assert_eq!(out[0].w.to_bits(), (mapped.w * inv_w).clamp(0.0, 1.0).to_bits(), "nc={nc}");
            assert_eq!(out[0].h.to_bits(), (mapped.h * inv_h).clamp(0.0, 1.0).to_bits(), "nc={nc}");
        }
        // Right/bottom overflowing box is still clipped to frame bounds.
        let overflow = [1200.0f32, 680.0, 1320.0, 760.0, 0.9, 2.0];
        let clipped = decode_yolo_head_into(
            &[1, 1, 6],
            &overflow,
            0.25,
            0.45,
            1.0,
            0,
            0,
            &frame,
            11,
            &mut scratch,
            None,
        );
        assert_eq!(clipped.len(), 1);
        assert!((clipped[0].x + clipped[0].w - 1.0).abs() < 1e-6);
        assert!((clipped[0].y + clipped[0].h - 1.0).abs() < 1e-6);
    }
}
