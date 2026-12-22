use super::{Bgra, Detect};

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
) -> Vec<Detect> {
    scratch.clear();
    if dims.len() != 3 || dims[0] != 1 || data.is_empty() {
        return Vec::new();
    }
    let (d1, d2) = (dims[1], dims[2]);
    if d1 == 6 || d2 == 6 {
        let rows_first = d1 == 6;
        let n = if rows_first { d2 } else { d1 };
        if data.len() < n * 6 {
            return Vec::new();
        }
        for i in 0..n {
            let (x0, y0, x1, y1, s, cls) = if rows_first {
                (
                    data[i],
                    data[d2 + i],
                    data[2 * d2 + i],
                    data[3 * d2 + i],
                    data[4 * d2 + i],
                    data[5 * d2 + i] as i32,
                )
            } else {
                let base = i * 6;
                (
                    data[base],
                    data[base + 1],
                    data[base + 2],
                    data[base + 3],
                    data[base + 4],
                    data[base + 5] as i32,
                )
            };
            if !(s >= score_thresh) {
                continue;
            }
            scratch.push(map_box_xyxy(x0, y0, x1, y1, s, cls, scale, ox, oy));
        }
    } else {
        // Prefer the explicit attribute dimension, including small proposal counts.
        let transposed = d1 != 4 + num_classes && (d2 == 4 + num_classes || (d2 <= 512 && d1 > d2));
        let (rows, cols, transposed) = if transposed {
            (d2, d1, true)
        } else {
            (d1, d2, false)
        };
        if data.len() < rows * cols {
            return Vec::new();
        }
        let at = |r: usize, c: usize| -> f32 {
            if transposed {
                data[c * rows + r]
            } else {
                data[r * cols + c]
            }
        };
        let nc = rows.saturating_sub(4).min(num_classes);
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
                if s > best_s {
                    best_s = s;
                    best = k;
                }
            }
            if !(best_s >= score_thresh) {
                continue;
            }
            scratch.push(map_box(
                at(0, c),
                at(1, c),
                at(2, c),
                at(3, c),
                best_s,
                best as i32,
                scale,
                ox,
                oy,
            ));
        }
    }
    if scratch.is_empty() {
        return Vec::new();
    }
    // C# 的 NMS 使用原帧坐标（允许框延伸到帧外），最后才归一化并钳制。
    let kept = nms_in_place(scratch, iou_thresh);
    let inv_w = 1.0 / img.w as f32;
    let inv_h = 1.0 / img.h as f32;
    scratch[..kept]
        .iter()
        .map(|d| Detect {
            x: (d.x * inv_w).clamp(0.0, 1.0),
            y: (d.y * inv_h).clamp(0.0, 1.0),
            w: (d.w * inv_w).clamp(0.0, 1.0),
            h: (d.h * inv_h).clamp(0.0, 1.0),
            ..*d
        })
        .collect()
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
    decode_yolo_head_into(dims, data, score_thresh, iou_thresh, scale, ox, oy, img, num_classes, &mut scratch)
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

fn nms_in_place(dets: &mut [Detect], iou_thresh: f32) -> usize {
    dets.sort_by(|a, b| b.s.total_cmp(&a.s));
    let mut kept = 0;
    for i in 0..dets.len() {
        let d = &dets[i];
        let mut keep = true;
        // 与 C# `YoloDetector.NonMaxSuppression` 一致：IoU 超阈值即压，不分
        // 类别——重叠的不同类框只留分数高的一个。
        for k in &dets[..kept] {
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
    fn decode_empty_and_both_head_layouts() {
        let blank = Bgra { data: &[], w: 640, h: 360, stride: 2560 };
        let mut scratch = Vec::new();
        assert!(decode_yolo_head_into(&[1, 300, 6], &[], 0.25, 0.45, 1.0, 0, 0, &blank, 9, &mut scratch).is_empty());

        let e2e = [10.0, 20.0, 110.0, 120.0, 0.9, 4.0];
        let out = decode_yolo_head_into(&[1, 1, 6], &e2e, 0.25, 0.45, 1.0, 0, 0, &blank, 9, &mut scratch);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].c, 4);

        let e2e_rf = [10.0, 20.0, 110.0, 120.0, 0.85, 2.0];
        let out_rf = decode_yolo_head_into(&[1, 6, 1], &e2e_rf, 0.25, 0.45, 1.0, 0, 0, &blank, 9, &mut scratch);
        assert_eq!(out_rf.len(), 1);
        assert_eq!(out_rf[0].c, 2);

        let mut conv = vec![0.0f32; 13];
        conv[0] = 60.0; conv[1] = 60.0; conv[2] = 40.0; conv[3] = 40.0; conv[4 + 3] = 0.8;
        let out_c = decode_yolo_head_into(&[1, 13, 1], &conv, 0.25, 0.45, 1.0, 0, 0, &blank, 9, &mut scratch);
        assert_eq!(out_c.len(), 1);
        assert_eq!(out_c[0].c, 3);
        let out_ct = decode_yolo_head_into(&[1, 1, 13], &conv, 0.25, 0.45, 1.0, 0, 0, &blank, 9, &mut scratch);
        assert_eq!(out_ct.len(), 1);
        assert_eq!(out_ct[0].c, 3);
    }
}
