use super::*;
use super::bgra::*;

// ---------------------------------------------------------------------------
// 满级换人巡逻探针（G15②，C# `MaxLevelSwapBrain` 像素部分）
// ---------------------------------------------------------------------------

/// 能力点橙圈徽标阈值（C# `HasAbilityPointBadge`：橙圈 1103 像素、0 点
/// 0 像素，阈值 150；**未在真机帧上标定**）。
pub const ABILITY_BADGE_MIN_PIXELS: i32 = 150;
/// 亮卡高亮占比阈值（C# `FirstBrightCardIndex`：暗卡实测 1.5%、亮卡
/// 最低 2.7%，阈值 0.021；**未在真机帧上标定**）。
pub const BRIGHT_CARD_MIN_SHARE: f32 = 0.021;
/// 排序蓝勾阈值（C# `IsOverallRatingChecked`：亮蓝 ≥15 像素；
/// **未在真机帧上标定**）。
pub const OVERALL_RATING_MIN_PIXELS: i32 = 15;
/// 排序箭头最少亮像素（C# `IsSortArrowUp`：总亮像素 <40 读不出；
/// **未在真机帧上标定**）。
pub const SORT_ARROW_MIN_TOTAL: u32 = 40;
/// 后备卡列心（兜底，C# `BenchColumnsFixed`：实机 2026-10-25 截图
/// 1280×720 归一化）。
pub const BENCH_COLUMNS_FIXED: [f64; 5] = [0.174, 0.290, 0.405, 0.520, 0.635];
/// 后备卡行顶（C# `BenchRowTops`：名字行中心上移 0.085，两帧实测一致）。
pub const BENCH_ROW_TOPS: [f64; 4] = [0.228, 0.389, 0.550, 0.710];

/// BT.601 亮度（C# `CardHighlightPixels` / `Binarize` 同款权重）。
#[inline]
pub(super) fn luma601(b: u8, g: u8, r: u8) -> i32 {
    (i32::from(b) * 114 + i32::from(g) * 587 + i32::from(r) * 299) / 1000
}

/// 能力点橙像素数（详情页数据栏能力点值区，x 0.55–0.66、y 0.395–0.475；
/// 橙色 r>180 / g 90~200 / b<100 / r−b>120；全扫，换算到基准分辨率）。
pub(super) fn ability_badge_pixels(v: &BgraView) -> i32 {
    let (xa, xb, ya, yb) = v.rect(0.55, 0.66, 0.395, 0.475);
    let mut n = 0usize;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            if r > 180 && (90..200).contains(&g) && b < 100 && i32::from(r) - i32::from(b) > 120 {
                n += 1;
            }
            x += 1;
        }
        y += 1;
    }
    to_reference(n, v.w as u32, v.h as u32)
}

/// 卡格列心：第一行球员名字 OCR 词按 x 间隙聚类推导（C#
/// `BenchColumnCenters`：名字行 y 0.28–0.345、x 0.08–0.68，单字符
/// 碎片不算，同名多词间隙 <0.030 归一组；不足 3 组返回空，由调用方
/// 退回固定列）。
#[must_use]
pub fn bench_column_centers(words: &[Word]) -> Vec<f64> {
    let mut xs: Vec<f64> = words
        .iter()
        .filter(|w| {
            let cx = f64::from(w.x + w.w / 2.0);
            let cy = f64::from(w.y + w.h / 2.0);
            cy > 0.28
                && cy < 0.345
                && cx > 0.08
                && cx < 0.68
                && w.text.chars().filter(|c| !c.is_whitespace()).count() >= 2
        })
        .map(|w| f64::from(w.x + w.w / 2.0))
        .collect();
    xs.sort_by(f64::total_cmp);
    let mut groups: Vec<(f64, f64)> = Vec::new();
    for x in xs {
        if let Some(last) = groups.last_mut() {
            if x - last.1 < 0.030 {
                last.1 = x;
                continue;
            }
        }
        groups.push((x, x));
    }
    if groups.len() < 3 {
        return Vec::new();
    }
    groups.iter().map(|g| (g.0 + g.1) / 2.0).collect()
}

/// 一格卡的高亮像素占比（C# `CardHighlightPixels`：采样窗 x=cx±half、
/// y=卡顶+0.012 起 0.115 高，亮度 lum≥180；2px 步进、按占比判）。
pub(super) fn card_highlight_share(v: &BgraView, row: usize, col: usize, columns: &[f64]) -> f32 {
    if row >= BENCH_ROW_TOPS.len() || col >= columns.len() {
        return 0.0;
    }
    let mut half = 0.045;
    if columns.len() >= 2 {
        let spacing = columns[1] - columns[0];
        if spacing > 0.0 {
            half = 0.045f64.min(spacing * 0.42);
        }
    }
    let (xa, xb, ya, yb) = v.rect(
        columns[col] - half,
        columns[col] + half,
        BENCH_ROW_TOPS[row] + 0.012,
        BENCH_ROW_TOPS[row] + 0.012 + 0.115,
    );
    let mut hi = 0u32;
    let mut samples = 0u32;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            samples += 1;
            if luma601(b, g, r) >= 180 {
                hi += 1;
            }
            x += 2;
        }
        y += 2;
    }
    if samples == 0 {
        0.0
    } else {
        hi as f32 / samples as f32
    }
}

/// 整帧平均亮度（C# `FrameMeanLuma`：每 4 像素采样；此处 8px 步进粗采样，
/// 均值稳定，<8 黑帧线判断不变）。
pub(super) fn frame_mean_luma(v: &BgraView) -> f64 {
    let mut sum: i64 = 0;
    let mut n: i64 = 0;
    let mut y = 0;
    while y < v.h {
        let mut x = 0;
        while x < v.w {
            let (b, g, r) = v.px(x, y);
            sum += i64::from(luma601(b, g, r));
            n += 1;
            x += 8;
        }
        y += 8;
    }
    if n == 0 {
        0.0
    } else {
        sum as f64 / n as f64
    }
}

/// 第一张未压暗卡下标（C# `FirstBrightCardIndex`：行优先；-1 = 网格有效
/// 但全暗，等一帧重探；0 = 帧整体太黑）。
#[must_use]
pub fn first_bright_card(frame: &Frame, words: &[Word]) -> i32 {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0;
    };
    let cols = bench_column_centers(words);
    let cols: &[f64] = if cols.len() == 5 {
        &cols
    } else {
        &BENCH_COLUMNS_FIXED
    };
    for row in 0..BENCH_ROW_TOPS.len() {
        for col in 0..cols.len() {
            if card_highlight_share(&v, row, col, cols) >= BRIGHT_CARD_MIN_SHARE {
                return (row * cols.len() + col) as i32;
            }
        }
    }
    if frame_mean_luma(&v) < 8.0 {
        0
    } else {
        -1
    }
}

/// 排序弹窗「整体评价」行是否已有蓝勾（C# `IsOverallRatingChecked`：
/// 行右端 x 0.93–0.985、行中心 ±0.028H，亮蓝 RGB(33,155,243)
/// b>170 / r<120 / g 90–215，≥15 像素；标签词拆读时退回含「整体」的词，
/// 限弹窗列 x<0.8）。
#[must_use]
pub fn overall_rating_checked(frame: &Frame, words: &[Word]) -> bool {
    let Some(v) = BgraView::from_frame(frame) else {
        return false;
    };
    let head = words
        .iter()
        .find(|w| crate::ocr_norm::normalize_text(&w.text).contains("整体评价"))
        .or_else(|| {
            words.iter().find(|w| {
                crate::ocr_norm::normalize_text(&w.text).contains("整体")
                    && f64::from(w.x + w.w / 2.0) < 0.8
            })
        });
    let Some(head) = head else {
        return false;
    };
    let yc = f64::from(head.y + head.h / 2.0);
    let (xa, xb, ya, yb) = v.rect(0.93, 0.985, (yc - 0.028).max(0.0), (yc + 0.028).min(1.0));
    let mut blue = 0usize;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            if b > 170 && r < 120 && g > 90 && g < 215 {
                blue += 1;
            }
            x += 1;
        }
        y += 1;
    }
    to_reference(blue, v.w as u32, v.h as u32) >= OVERALL_RATING_MIN_PIXELS
}

/// 排序箭头探针明细（C# `DiagSortArrow`：箭头区 x 0.92–0.98、y 0.04–0.20；
/// 亮像素 = 任一通道 ≥120；按行统计，行亮像素 ≥2 才计入包围盒；包围盒
/// 高 <12 行不算方向；返回包围盒上半/下半/总亮像素数）。
#[must_use]
pub fn diag_sort_arrow(frame: &Frame) -> (u32, u32, u32) {
    let Some(v) = BgraView::from_frame(frame) else {
        return (0, 0, 0);
    };
    let (xa, xb, ya, yb) = v.rect(0.92, 0.98, 0.04, 0.20);
    let rows = yb.saturating_sub(ya);
    let mut row_lit = vec![0u32; rows];
    let mut first_row: Option<usize> = None;
    let mut last_row: Option<usize> = None;
    for y in ya..yb {
        let mut lit = 0u32;
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            if b >= 120 || g >= 120 || r >= 120 {
                lit += 1;
            }
            x += 1;
        }
        row_lit[y - ya] = lit;
        if lit >= 2 {
            if first_row.is_none() {
                first_row = Some(y);
            }
            last_row = Some(y);
        }
    }
    let total: u32 = row_lit.iter().sum();
    let (Some(first), Some(last)) = (first_row, last_row) else {
        return (0, 0, total);
    };
    if last - first < 12 {
        return (0, 0, total);
    }
    let mid = (first + last) / 2;
    let mut top = 0u32;
    let mut bottom = 0u32;
    for y in first..=last {
        if y <= mid {
            top += row_lit[y - ya];
        } else {
            bottom += row_lit[y - ya];
        }
    }
    (top, bottom, top + bottom)
}

/// 排序箭头方向（C# `IsSortArrowUp`：总亮像素 <40 读不出；上半 ≥ 下半×1.5+3
/// 为 ↑，下半 ≥ 上半×1.5+3 为 ↓，其余读不出）。总亮像素按基准分辨率
/// 换算后再比阈值（C# 阈值在 1280×720 下标定）。
#[must_use]
pub fn sort_arrow_up(frame: &Frame) -> Option<bool> {
    let (top, bottom, total) = diag_sort_arrow(frame);
    arrow_up_from_diag(top, bottom, total, frame.w, frame.h)
}

/// 由箭头探针明细判方向（`sort_arrow_up` 与 `compute_swap_probes` 共用，
/// 避免同一帧算两次包围盒）。
pub(super) fn arrow_up_from_diag(top: u32, bottom: u32, total: u32, w: u32, h: u32) -> Option<bool> {
    if to_reference(total as usize, w, h) < SORT_ARROW_MIN_TOTAL as i32 {
        return None;
    }
    if top >= bottom * 3 / 2 + 3 {
        Some(true)
    } else if bottom >= top * 3 / 2 + 3 {
        Some(false)
    } else {
        None
    }
}

/// 满级换人巡逻探针整组（每帧由 `compute_screen_probes` 算出；无像素
/// 输入时返回 `SwapProbes::empty()`）。
#[must_use]
pub fn compute_swap_probes(frame: &Frame, words: &[Word]) -> SwapProbes {
    let Some(v) = BgraView::from_frame(frame) else {
        return SwapProbes::empty();
    };
    let badge = ability_badge_pixels(&v);
    let (top, bottom, total) = diag_sort_arrow(frame);
    let arrow_up = arrow_up_from_diag(top, bottom, total, frame.w, frame.h);
    SwapProbes {
        has_ability_point_badge: badge >= ABILITY_BADGE_MIN_PIXELS,
        ability_badge_pixels: badge,
        first_bright_card: first_bright_card(frame, words),
        overall_rating_checked: overall_rating_checked(frame, words),
        sort_arrow_up: arrow_up,
        sort_arrow_diag: (top, bottom, total),
    }
}

