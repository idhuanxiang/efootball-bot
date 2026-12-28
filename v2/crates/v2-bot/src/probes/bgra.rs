use super::*;

// ---------------------------------------------------------------------------
// 帧访问
// ---------------------------------------------------------------------------

pub(super) struct BgraView<'a> {
    pub(super) data: &'a [u8],
    pub(super) w: usize,
    pub(super) h: usize,
    pub(super) stride: usize,
}

impl<'a> BgraView<'a> {
    pub(super) fn from_frame(frame: &'a Frame) -> Option<Self> {
        let w = frame.w as usize;
        let h = frame.h as usize;
        let stride = if frame.stride > 0 {
            frame.stride as usize
        } else {
            w * 4
        };
        if w < 100 || h < 100 || stride < w * 4 {
            return None;
        }
        if frame.bgra.len() < (h - 1) * stride + w * 4 {
            return None;
        }
        Some(Self {
            data: &frame.bgra,
            w,
            h,
            stride,
        })
    }

    #[inline]
    pub(super) fn px(&self, x: usize, y: usize) -> (u8, u8, u8) {
        let i = y * self.stride + x * 4;
        (self.data[i], self.data[i + 1], self.data[i + 2]) // B, G, R
    }

    /// 归一化区域 → 像素范围（钳制到帧内）。
    pub(super) fn rect(&self, x0: f64, x1: f64, y0: f64, y1: f64) -> (usize, usize, usize, usize) {
        let xa = ((self.w as f64 * x0).max(0.0) as usize).min(self.w);
        let xb = ((self.w as f64 * x1).max(0.0) as usize).min(self.w);
        let ya = ((self.h as f64 * y0).max(0.0) as usize).min(self.h);
        let yb = ((self.h as f64 * y1).max(0.0) as usize).min(self.h);
        (xa, xb, ya, yb)
    }
}

/// Confirm an adjacent rectangular button fill, independently of its OCR.
pub(crate) fn popup_has_unlabelled_button(frame: &Frame, anchor_x: f32, anchor_y: f32) -> bool {
    popup_has_unlabelled_in_band(frame, anchor_x, anchor_y, false)
}

pub(crate) fn weekly_footer_has_unlabelled_button(frame: &Frame, anchor_x: f32, anchor_y: f32) -> bool {
    popup_has_unlabelled_in_band(frame, anchor_x, anchor_y, true)
}

pub(super) fn popup_has_unlabelled_in_band(frame: &Frame, anchor_x: f32, anchor_y: f32, footer: bool) -> bool {
    let Some(view) = BgraView::from_frame(frame) else { return false };
    let (x, y) = (f64::from(anchor_x), f64::from(anchor_y));
    let y_band = if footer { 0.88..=0.96 } else { 0.36..=0.83 };
    if !(0.16..=0.84).contains(&x) || !y_band.contains(&y) {
        return false;
    }

    // Require the recognized label inside one button band, then require a
    // separate, similarly sized band on the same column (or row). Sample
    // parallel lines to avoid treating isolated text or a focus glow as a button.
    for vertical in [true, false] {
        let (main, cross) = if vertical { (y, x) } else { (x, y) };
        let bands = popup_button_bands(&view, main, cross, vertical, footer);
        for anchor in bands.iter().filter(|b| (b.center() - main).abs() <= 0.018) {
            let anchor_cross = popup_button_bands(&view, cross, anchor.center(), !vertical, footer);
            for other in bands.iter().filter(|b| {
                let gap = (b.start - anchor.end).max(anchor.start - b.end);
                let ratio = b.size() / anchor.size();
                gap >= 0.008
                    && (b.center() - anchor.center()).abs() <= if vertical { 0.178 } else { 0.39 }
                    && (0.65..=1.55).contains(&ratio)
            }) {
                let other_cross = popup_button_bands(&view, cross, other.center(), !vertical, footer);
                if anchor_cross.iter().filter(|b| (b.center() - cross).abs() <= 0.035)
                    .any(|a| other_cross.iter().any(|b| {
                        (a.center() - b.center()).abs() <= 0.026
                            && (0.65..=1.55).contains(&(b.size() / a.size()))
                    }))
                {
                    return true;
                }
            }
        }
    }
    false
}

#[derive(Clone, Copy)]
pub(super) struct ButtonBand {
    start: f64,
    end: f64,
}

impl ButtonBand {
    fn center(self) -> f64 { (self.start + self.end) * 0.5 }
    fn size(self) -> f64 { self.end - self.start }
}

pub(super) fn popup_button_bands(v: &BgraView<'_>, main: f64, cross: f64, vertical: bool, footer: bool) -> Vec<ButtonBand> {
    let (step, reach, min, max, offset) = if vertical {
        (0.004, 0.235, 0.034, 0.102, 0.043)
    } else {
        (0.006, 0.47, 0.100, 0.400, 0.012)
    };
    let first = (main - reach).max(if vertical { 0.29 } else { 0.08 });
    let last = (main + reach).min(if vertical {
        if footer { 0.99 } else { 0.89 }
    } else { 0.92 });
    let mut strips = Vec::with_capacity(((last - first) / step) as usize + 1);
    let mut pos = first;
    while pos <= last {
        let colors = [-1.52, -1.0, 1.0, 1.52].map(|f| {
            let across = (cross + f * offset).clamp(0.0, 0.999);
            let (x, y) = if vertical { (across, pos) } else { (pos, across) };
            v.px((x * v.w as f64) as usize, (y * v.h as f64) as usize)
        });
        strips.push(colors);
        pos += step;
    }
    let difference = |a: (u8, u8, u8), b: (u8, u8, u8)| {
        a.0.abs_diff(b.0).max(a.1.abs_diff(b.1)).max(a.2.abs_diff(b.2))
    };
    let edges: Vec<_> = (2..strips.len().saturating_sub(2)).filter(|&i| {
        (0..4).filter(|&j| difference(strips[i - 2][j], strips[i + 2][j]) >= 16).count() >= 3
    }).collect();
    let mut out: Vec<ButtonBand> = Vec::new();
    for &i in &edges {
        for &j in &edges {
            if j <= i { continue; }
            let size = (j - i) as f64 * step;
            if size < min { continue; }
            if size > max { break; }
            let a = strips[i - 2];
            let b = strips[j + 2];
            let inside = [strips[i + (j - i) / 4], strips[(i + j) / 2], strips[j - (j - i) / 4]];
            // Both sides should return to approximately the same background.
            // Check interior across a broad region, not a lone boundary line.
            let strong = (0..4).filter(|&lane| {
                difference(a[lane], b[lane]) <= 14
                    && inside.iter().all(|c| difference(a[lane], c[lane]) >= 17)
                    // Highlighted buttons may use a horizontal gradient.
                    && difference(inside[0][lane], inside[2][lane]) <= if vertical { 38 } else { 70 }
            }).count();
            if strong < 3 {
                continue;
            }
            let hit = ButtonBand { start: first + i as f64 * step, end: first + j as f64 * step };
            if !out.iter().any(|b| (b.center() - hit.center()).abs() < 0.014) {
                out.push(hit);
            }
        }
    }
    out
}

/// 当前帧相对基准分辨率的面积比（`RegionProbe.AreaFactor`）。
#[must_use]
pub fn area_factor(w: u32, h: u32) -> f64 {
    if w == 0 || h == 0 {
        return 1.0;
    }
    REF_WIDTH * REF_HEIGHT / (f64::from(w) * f64::from(h))
}

/// 把采样计数换算到 1280×720 基准（`RegionProbe.ToReference`）。
#[must_use]
pub fn to_reference(count: usize, w: u32, h: u32) -> i32 {
    if count == 0 {
        return 0;
    }
    (count as f64 * area_factor(w, h)).round() as i32
}

// ---------------------------------------------------------------------------
// 区域计数（`RegionProbe`，2px 步进）
// ---------------------------------------------------------------------------

/// 区域内绿色像素计数：G>100 且比 R、B 均高出 40 以上。
#[must_use]
pub fn count_green(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64) -> usize {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0;
    };
    let (xa, xb, ya, yb) = v.rect(x0, x1, y0, y1);
    let mut count = 0usize;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            if g > 100 && i32::from(g) > i32::from(r) + 40 && i32::from(g) > i32::from(b) + 40 {
                count += 1;
            }
            x += 2;
        }
        y += 2;
    }
    count
}

/// 区域内红色像素计数：R≥80 且比 G、B 均高出 45 以上。
#[must_use]
pub fn count_red(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64) -> usize {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0;
    };
    let (xa, xb, ya, yb) = v.rect(x0, x1, y0, y1);
    let mut count = 0usize;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            if r >= 80 && i32::from(r) > i32::from(g) + 45 && i32::from(r) > i32::from(b) + 45 {
                count += 1;
            }
            x += 2;
        }
        y += 2;
    }
    count
}

/// 区域内蓝色像素计数：B>110 且比 R、G 均高出 55 以上。
#[must_use]
pub fn count_blue(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64) -> usize {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0;
    };
    let (xa, xb, ya, yb) = v.rect(x0, x1, y0, y1);
    let mut count = 0usize;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            if b > 110 && i32::from(b) > i32::from(r) + 55 && i32::from(b) > i32::from(g) + 55 {
                count += 1;
            }
            x += 2;
        }
        y += 2;
    }
    count
}

/// 区域内亮度中位数（3px 步进采样，`RegionProbe.MedianLuma`）。
#[must_use]
pub fn median_luma(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64) -> i32 {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0;
    };
    let (xa, xb, ya, yb) = v.rect(x0, x1, y0, y1);
    let mut lumas: Vec<i32> = Vec::new();
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            lumas.push((i32::from(b) + i32::from(g) + i32::from(r)) / 3);
            x += 3;
        }
        y += 3;
    }
    if lumas.is_empty() {
        return 0;
    }
    lumas.sort_unstable();
    lumas[lumas.len() / 2]
}


// ---------------------------------------------------------------------------
// 弹窗按钮像素（`PopupBrain.BandLuma` / `AccentShare`）
// ---------------------------------------------------------------------------

/// 按钮底色中位亮度：文字左右各 5% 宽、上下各半个字高的亮带取中位数。
#[must_use]
pub fn band_luma(frame: &Frame, word: &Word) -> i32 {
    let pad_x = 0.05f64;
    let pad_y = f64::from(word.h) * 0.5;
    let x0 = f64::from(word.x) - pad_x;
    let x1 = f64::from(word.x) + f64::from(word.w) + pad_x;
    let y0 = f64::from(word.y) - pad_y;
    let y1 = f64::from(word.y) + f64::from(word.h) + pad_y;
    median_luma(
        frame,
        x0.clamp(0.0, 1.0),
        x1.clamp(0.0, 1.0),
        y0.clamp(0.0, 1.0),
        y1.clamp(0.0, 1.0),
    )
}

/// 按钮周围的青蓝填充占比：B≥150 且 B-R≥70、B-G≥40 的像素占比。
/// 焦点键青蓝填充（RGB 33,150,243），未聚焦纯白（255）。
#[must_use]
pub fn accent_share(frame: &Frame, word: &Word) -> f32 {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0.0;
    };
    let pad_x = 0.06f64;
    let pad_y = f64::from(word.h) * 0.6;
    let (xa, xb, ya, yb) = v.rect(
        (f64::from(word.x) - pad_x).clamp(0.0, 1.0),
        (f64::from(word.x) + f64::from(word.w) + pad_x).clamp(0.0, 1.0),
        (f64::from(word.y) - pad_y).clamp(0.0, 1.0),
        (f64::from(word.y) + f64::from(word.h) + pad_y).clamp(0.0, 1.0),
    );
    let mut hit = 0u32;
    let mut total = 0u32;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            total += 1;
            if b >= 150 && i32::from(b) - i32::from(r) >= 70 && i32::from(b) - i32::from(g) >= 40 {
                hit += 1;
            }
            x += 1;
        }
        y += 1;
    }
    if total == 0 {
        0.0
    } else {
        hit as f32 / total as f32
    }
}

// ---------------------------------------------------------------------------
// 黑底居中面板（`PopupBrain.IsDialogPanelOnBlack`，掉线重连版式兜底）
// ---------------------------------------------------------------------------

/// 面板亮度阈值（实机弹窗面板 200~232 浅灰，聚焦键青蓝亮度 131；
/// C# 值，**未在真机帧上标定**）。
pub(super) const PANEL_LUMA: i32 = 110;
/// 面板外「暗像素」的亮度上限（C# 值，**未在真机帧上标定**）。
pub(super) const OUTSIDE_DARK_PIXEL: i32 = 12;
/// 面板外整屏暗像素最低占比（重连帧 0.999，活动页浮面板 0.614；
/// C# 值，**未在真机帧上标定**）。
pub(super) const OUTSIDE_DARK_SHARE: f64 = 0.90;

/// 黑底 + 居中浅色面板：四边近黑 + 9×9 线收敛同一矩形 + 环外仍黑 +
/// 面板外整屏几乎全黑 + 面板内浅灰低饱和。五道闸缺一不可。
#[must_use]
pub fn is_dialog_panel_on_black(frame: &Frame) -> bool {
    if frame.w < 320 || frame.h < 240 {
        return false;
    }
    // 顶带从 0.055 起（避开 Windows 标题栏）；其余三边同 C#。
    if median_luma(frame, 0.05, 0.95, 0.055, 0.13) > 30 {
        return false;
    }
    if median_luma(frame, 0.05, 0.95, 0.90, 0.98) > 30 {
        return false;
    }
    if median_luma(frame, 0.02, 0.10, 0.30, 0.70) > 30 {
        return false;
    }
    if median_luma(frame, 0.90, 0.98, 0.30, 0.70) > 30 {
        return false;
    }
    let Some((px0, px1, py0, py1)) = panel_rect(frame) else {
        return false;
    };
    let pw = px1 - px0;
    let ph = py1 - py0;
    if pw < 0.25 || pw > 0.92 || ph < 0.15 || ph > 0.88 {
        return false;
    }
    if ((px0 + px1) / 2.0 - 0.5).abs() > 0.12 {
        return false;
    }
    let cy = (py0 + py1) / 2.0;
    if cy < 0.28 || cy > 0.72 {
        return false;
    }
    if ring_luma(frame, px0, px1, py0, py1) > 45 {
        return false;
    }
    if outside_dark_share(frame, px0, px1, py0, py1) < OUTSIDE_DARK_SHARE {
        return false;
    }
    let ix0 = px0 + 0.06;
    let ix1 = px1 - 0.06;
    let iy0 = py0 + 0.06;
    let iy1 = py1 - 0.06;
    if ix1 - ix0 < 0.05 || iy1 - iy0 < 0.03 {
        return false;
    }
    if median_luma(frame, ix0, ix1, iy0, iy1) < 150 {
        return false;
    }
    median_chroma(frame, ix0, ix1, iy0, iy1) <= 32
}

/// 某一扫描线上的亮段范围（亮度 ≥110 的最早/最末采样点，且该线 ≥35% 是亮的）。
pub(super) fn bright_extent(frame: &Frame, horizontal: bool, at: f64) -> Option<(f64, f64)> {
    let v = BgraView::from_frame(frame)?;
    let n = if horizontal { v.w } else { v.h };
    let fixed_max = if horizontal { v.h } else { v.w };
    if fixed_max == 0 {
        return None;
    }
    let fixed_idx = ((if horizontal { v.h } else { v.w } as f64 * at) as usize).min(fixed_max - 1);
    let mut first: Option<usize> = None;
    let mut last = 0usize;
    let mut hits = 0usize;
    let mut samples = 0usize;
    let mut i = 0usize;
    while i < n {
        samples += 1;
        let (b, g, r) = if horizontal {
            v.px(i, fixed_idx)
        } else {
            v.px(fixed_idx, i)
        };
        let luma = (i32::from(b) + i32::from(g) + i32::from(r)) / 3;
        if luma >= PANEL_LUMA {
            hits += 1;
            if first.is_none() {
                first = Some(i);
            }
            last = i;
        }
        i += 2;
    }
    let first = first?;
    if hits * 100 < samples * 35 {
        return None;
    }
    Some((first as f64 / n as f64, (last + 1) as f64 / n as f64))
}

pub(super) fn median_f64(mut values: Vec<f64>) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

/// 面板矩形（归一化）：9 横线 + 9 竖线的亮段中位数收敛，≥60% 的线对得上。
pub(super) fn panel_rect(frame: &Frame) -> Option<(f64, f64, f64, f64)> {
    let mut h_starts = Vec::new();
    let mut h_ends = Vec::new();
    let mut y = 0.30f64;
    while y <= 0.7001 {
        if let Some((a, b)) = bright_extent(frame, true, y) {
            h_starts.push(a);
            h_ends.push(b);
        }
        y += 0.05;
    }
    let mut v_starts = Vec::new();
    let mut v_ends = Vec::new();
    let mut x = 0.30f64;
    while x <= 0.7001 {
        if let Some((a, b)) = bright_extent(frame, false, x) {
            v_starts.push(a);
            v_ends.push(b);
        }
        x += 0.05;
    }
    if h_starts.len() < 5 || v_starts.len() < 5 {
        return None;
    }
    let hx0 = median_f64(h_starts.clone());
    let hx1 = median_f64(h_ends.clone());
    let vy0 = median_f64(v_starts.clone());
    let vy1 = median_f64(v_ends.clone());
    if hx1 - hx0 < 0.20 || vy1 - vy0 < 0.12 {
        return None;
    }
    let h_agree = h_starts
        .iter()
        .zip(h_ends.iter())
        .filter(|(s, e)| (*s - hx0).abs() <= 0.06 && (*e - hx1).abs() <= 0.06)
        .count();
    let v_agree = v_starts
        .iter()
        .zip(v_ends.iter())
        .filter(|(s, e)| (*s - vy0).abs() <= 0.06 && (*e - vy1).abs() <= 0.06)
        .count();
    if h_agree * 10 < h_starts.len() * 6 || v_agree * 10 < v_starts.len() * 6 {
        return None;
    }
    Some((hx0, hx1, vy0, vy1))
}

/// 面板外面那圈（左右上各 0.012~0.05 宽）中位亮度的最大值。
pub(super) fn ring_luma(frame: &Frame, px0: f64, px1: f64, py0: f64, py1: f64) -> i32 {
    let mut worst = -1i32;
    let mut bands = 0u32;
    let band = |x0: f64, x1: f64, y0: f64, y1: f64, worst: &mut i32, bands: &mut u32| {
        if x1 - x0 < 0.008 || y1 - y0 < 0.008 {
            return;
        }
        if x0 < 0.0 || y0 < 0.0 || x1 > 1.0 || y1 > 1.0 {
            return;
        }
        *bands += 1;
        *worst = (*worst).max(median_luma(frame, x0, x1, y0, y1));
    };
    band(
        px0 - 0.05,
        px0 - 0.012,
        py0 + 0.04,
        py1 - 0.04,
        &mut worst,
        &mut bands,
    );
    band(
        px1 + 0.012,
        px1 + 0.05,
        py0 + 0.04,
        py1 - 0.04,
        &mut worst,
        &mut bands,
    );
    band(
        px0 + 0.04,
        px1 - 0.04,
        py0 - 0.05,
        py0 - 0.012,
        &mut worst,
        &mut bands,
    );
    band(
        px0 + 0.04,
        px1 - 0.04,
        py1 + 0.012,
        py1 + 0.05,
        &mut worst,
        &mut bands,
    );
    if bands < 2 {
        999
    } else {
        worst
    }
}

/// 面板矩形之外整屏的暗像素占比（4px 网格取样，跳过面板内部）。
pub(super) fn outside_dark_share(frame: &Frame, px0: f64, px1: f64, py0: f64, py1: f64) -> f64 {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0.0;
    };
    let ix0 = (px0 * v.w as f64) as usize;
    let ix1 = (px1 * v.w as f64) as usize;
    let iy0 = (py0 * v.h as f64) as usize;
    let iy1 = (py1 * v.h as f64) as usize;
    let mut dark = 0u32;
    let mut total = 0u32;
    let mut y = 0usize;
    while y < v.h {
        let mut x = 0usize;
        while x < v.w {
            if !(x >= ix0 && x < ix1 && y >= iy0 && y < iy1) {
                let (b, g, r) = v.px(x, y);
                total += 1;
                if (i32::from(b) + i32::from(g) + i32::from(r)) / 3 <= OUTSIDE_DARK_PIXEL {
                    dark += 1;
                }
            }
            x += 4;
        }
        y += 4;
    }
    if total == 0 {
        0.0
    } else {
        dark as f64 / total as f64
    }
}

/// 区域色度中位数（每像素 max-min 通道差）：浅灰弹窗 ≈0，金色徽章/彩色海报 ≫30。
pub(super) fn median_chroma(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64) -> i32 {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0;
    };
    let (xa, xb, ya, yb) = v.rect(x0, x1, y0, y1);
    let mut vals: Vec<i32> = Vec::new();
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            let (b, g, r) = (i32::from(b), i32::from(g), i32::from(r));
            vals.push(b.max(g).max(r) - b.min(g).min(r));
            x += 3;
        }
        y += 3;
    }
    if vals.is_empty() {
        return 0;
    }
    vals.sort_unstable();
    vals[vals.len() / 2]
}

// ---------------------------------------------------------------------------
// 比赛页磁贴焦点（`HubTileLocator` 像素部分）
// ---------------------------------------------------------------------------

/// 磁贴行三格的横向区间（归一化；C# `HubTileLocator` 值，
/// **未在真机帧上标定**）。
pub const HUB_SLOTS: [(f64, f64); 3] = [(0.050, 0.340), (0.355, 0.645), (0.650, 0.950)];

/// 矩形内“非近黑”像素占比（%）：亮度（29B+150G+77R）>>8 > 60。
/// 2px 步进（C# 逐像素；2px 下阈值同口径，速度约 4 倍）。
#[must_use]
pub fn bright_percent(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64) -> i32 {
    bright_percent_at_step(frame, x0, x1, y0, y1, 2)
}

pub(super) fn bright_percent_at_step(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64, step: usize) -> i32 {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0;
    };
    let (xa, xb, ya, yb) = v.rect(x0, x1, y0, y1);
    let mut n = 0u32;
    let mut total = 0u32;
    let mut y = ya;
    while y < yb {
        let mut x = xa;
        while x < xb {
            let (b, g, r) = v.px(x, y);
            let lum = (i32::from(b) * 29 + i32::from(g) * 150 + i32::from(r) * 77) >> 8;
            total += 1;
            if lum > 60 {
                n += 1;
            }
            x += step;
        }
        y += step;
    }
    if total == 0 {
        0
    } else {
        (100.0 * n as f64 / total as f64) as i32
    }
}

/// 卡片矩形边框环上的近白像素数（r/g/b 都高且彼此接近 = 白色亮边）。
#[must_use]
pub fn count_white_ring(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64, ring: f64) -> i32 {
    let Some(v) = BgraView::from_frame(frame) else {
        return 0;
    };
    let (xa, xb, ya, yb) = v.rect(x0, x1, y0, y1);
    if xb <= xa || yb <= ya {
        return 0;
    }
    let rx = ((v.w as f64 * ring) as usize).max(1);
    let ry = ((v.h as f64 * ring) as usize).max(1);
    let count_strip = |xs: usize, xe: usize, ys: usize, ye: usize, v: &BgraView| -> i32 {
        let mut c = 0i32;
        let mut y = ys;
        while y < ye {
            let mut x = xs;
            while x < xe {
                let (b, g, r) = v.px(x, y);
                let (b, g, r) = (i32::from(b), i32::from(g), i32::from(r));
                let mx = r.max(g).max(b);
                let mn = r.min(g).min(b);
                if mx >= 215 && mx - mn <= 35 {
                    c += 1;
                }
                x += 1;
            }
            y += 1;
        }
        c
    };
    let top_end = (ya + ry).min(yb);
    let bot_start = (yb.saturating_sub(ry)).max(top_end);
    let mut count = 0i32;
    count += count_strip(xa, xb, ya, top_end, &v);
    count += count_strip(xa, xb, bot_start, yb, &v);
    if bot_start > top_end {
        let left_end = (xa + rx).min(xb);
        let right_start = (xb.saturating_sub(rx)).max(left_end);
        count += count_strip(xa, left_end, top_end, bot_start, &v);
        count += count_strip(right_start, xb, top_end, bot_start, &v);
    }
    count
}

/// 客户端纵向边界估计（WGC 整窗帧含 12~56px 标题栏时补偿）。
pub(super) fn client_vertical_bounds(frame: &Frame) -> (f64, f64) {
    let expected_h = frame.w as f64 * 9.0 / 16.0;
    let extra = frame.h as f64 - expected_h;
    if extra > 12.0 && extra <= 56.0 {
        (extra, expected_h)
    } else {
        (0.0, frame.h as f64)
    }
}

/// 聚焦卡“更高”判据：磁贴行上方横带（y 0.14~0.19）亮占比。
/// 标定：聚焦格 12%~37%，其余格 0%；最佳 ≥8% 且比次佳高 ≥10pt 才认。
pub(super) fn hub_protrusion_bands(frame: &Frame, step: usize) -> [i32; 3] {
    let (top_off, client_h) = client_vertical_bounds(frame);
    let y0 = (top_off + 0.14 * client_h) / frame.h as f64;
    let y1 = (top_off + 0.19 * client_h) / frame.h as f64;
    HUB_SLOTS.map(|(x0, x1)| bright_percent_at_step(frame, x0, x1, y0, y1, step))
}

pub(super) fn hub_protrusion_candidate(bands: [i32; 3]) -> (usize, i32, i32) {
    let mut best = 0;
    for i in 1..bands.len() {
        if bands[i] > bands[best] {
            best = i;
        }
    }
    let second = bands.iter().enumerate()
        .filter_map(|(i, &value)| (i != best).then_some(value))
        .max().unwrap_or(0);
    (best, bands[best], bands[best] - second)
}

pub(super) const HUB_PROTRUSION_MIN: i32 = 8;
pub(super) const HUB_PROTRUSION_GAP: i32 = 10;
pub(super) const HUB_PROTRUSION_RECHECK_MARGIN: i32 = 3;

/// 焦点白框判据：`FocusRingMin=100`，最佳分 ≥ 其余最大分 2 倍才认。
pub(super) fn focus_slot_by_ring(frame: &Frame) -> (Option<usize>, String) {
    let (top_off, client_h) = client_vertical_bounds(frame);
    let y0 = (top_off + 0.22 * client_h) / frame.h as f64;
    let y1 = (top_off + 0.78 * client_h) / frame.h as f64;
    let mut scores = [0i32; 3];
    for (i, (x0, x1)) in HUB_SLOTS.iter().enumerate() {
        scores[i] = count_white_ring(frame, *x0, *x1, y0, y1, 0.005);
    }
    let mut best = 0usize;
    for i in 1..3 {
        if scores[i] > scores[best] {
            best = i;
        }
    }
    let rest_max = scores
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != best)
        .map(|(_, s)| *s)
        .max()
        .unwrap_or(0);
    let diag = format!("ring[{},{},{}]", scores[0], scores[1], scores[2]);
    if scores[best] >= 100 && scores[best] >= rest_max * 2 {
        (Some(best), diag)
    } else {
        (None, diag)
    }
}

/// 当前焦点在第几格（0 起）；判不出返回 `None`。几何判据优先，白框兜底。
#[must_use]
pub fn find_focused_slot(frame: &Frame) -> Option<usize> {
    find_focused_slot_with_diag(frame).0
}

/// 同上，附诊断串（`protrusion[…]` / `ring[…]`）。
#[must_use]
pub fn find_focused_slot_with_diag(frame: &Frame) -> (Option<usize>, String) {
    let (slot, diag, _) = inspect_hub_focus(frame);
    (slot, diag)
}

pub(super) fn hub_focus_conflicts(best: usize, peak: i32, gap: i32, ring: Option<usize>) -> bool {
    peak >= HUB_PROTRUSION_MIN && gap >= HUB_PROTRUSION_GAP - HUB_PROTRUSION_RECHECK_MARGIN
        && ring.is_some_and(|slot| slot != best)
}

/// The last flag is true only when a borderline shape was checked at full
/// resolution and the exact geometry and border still could not establish focus.
pub(crate) fn inspect_hub_focus(frame: &Frame) -> (Option<usize>, String, bool) {
    if frame.w < 100 || frame.h < 100 {
        return (None, "invalid".to_string(), false);
    }
    if frame.bgra.len() < frame.w as usize * frame.h as usize * 4 {
        return (None, "short-buf".to_string(), false);
    }
    let coarse = hub_protrusion_bands(frame, 2);
    let (_, peak, gap) = hub_protrusion_candidate(coarse);
    // Is the coarse result within three percentage points of the boundary?
    // This also catches barely rejected candidates, without rereading plain dark bands.
    let rechecked = peak >= HUB_PROTRUSION_MIN - HUB_PROTRUSION_RECHECK_MARGIN
        && (gap - HUB_PROTRUSION_GAP).abs() <= HUB_PROTRUSION_RECHECK_MARGIN;
    let bands = if rechecked { hub_protrusion_bands(frame, 1) } else { coarse };
    let (best, peak, gap) = hub_protrusion_candidate(bands);
    let diag = if rechecked {
        format!("protrusion_exact{bands:?}; coarse{coarse:?}")
    } else {
        format!("protrusion[{},{},{}]", bands[0], bands[1], bands[2])
    };
    if peak >= HUB_PROTRUSION_MIN && gap >= HUB_PROTRUSION_GAP {
        return (Some(best), diag, false);
    }
    let (slot, ring) = focus_slot_by_ring(frame);
    if rechecked {
        // A strong border on a different card can be part of the banner art.
        // Do not let it override a near-threshold geometric signal.
        if hub_focus_conflicts(best, peak, gap, slot) {
            return (None, format!("{diag}; {ring}; conflict"), true);
        }
        let retry = slot.is_none();
        (slot, format!("{diag}; {ring}"), retry)
    } else {
        (slot, ring, false)
    }
}

/// Weekly MatchHub only: a raised tile has long, straight, neutral edges
/// above and below its neighbors. Internal poster highlights are not edges.
pub(crate) fn weekly_hub_focus(
    frame: &Frame,
    legacy: (Option<usize>, bool),
) -> (Option<usize>, bool) {
    let Some(v) = BgraView::from_frame(frame) else { return legacy };
    if v.w < 100 || v.h < 100 {
        return legacy;
    }
    let (top, client_h) = client_vertical_bounds(frame);
    let outward = (client_h / 360.0).round().max(1.0) as usize;
    let row_at = |y: f64| ((top + y * client_h) as usize).min(v.h - 1);
    let has_edge = |x0: f64, x1: f64, y0: f64, y1: f64, upper: bool| {
        // Ignore the rounded corners; require at least 70% of the interior
        // span at one y, with a clear contrast to the *outside* of the tile.
        let start = ((x0 + 0.035) * v.w as f64) as usize;
        let end = ((x1 - 0.035) * v.w as f64) as usize;
        let samples = (end - start).div_ceil(2);
        (row_at(y0)..=row_at(y1)).any(|y| {
            let outside = if upper { y.saturating_sub(outward) } else { (y + outward).min(v.h - 1) };
            let hits = (start..end).step_by(2).filter(|&x| {
                let (b, g, r) = v.px(x, y);
                let lo = b.min(g).min(r);
                let hi = b.max(g).max(r);
                let (ob, og, or) = v.px(x, outside);
                lo >= 48 && hi - lo <= 20
                    && lo.saturating_sub(ob.max(og).max(or)) >= 24
            }).count();
            hits * 10 >= samples * 7
        })
    };
    let mut candidate = None;
    for (slot, (x0, x1)) in HUB_SLOTS.into_iter().enumerate() {
        if has_edge(x0, x1, 0.145, 0.187, true)
            && has_edge(x0, x1, 0.855, 0.897, false)
        {
            if candidate.is_some() {
                return (None, true);
            }
            candidate = Some(slot);
        }
    }
    if candidate.is_some() {
        return (candidate, false);
    }
    // If an imperfect frame has conflicting clues, the ring can be part of
    // a poster. Hold for a fresh frame rather than steering away from it.
    let bands = hub_protrusion_bands(frame, 1);
    let (best, peak, gap) = hub_protrusion_candidate(bands);
    if peak >= HUB_PROTRUSION_MIN - HUB_PROTRUSION_RECHECK_MARGIN
        && gap >= HUB_PROTRUSION_GAP - HUB_PROTRUSION_RECHECK_MARGIN
        && legacy.0.is_some_and(|slot| slot != best)
    {
        return (None, true);
    }
    legacy
}

/// Sample a lightweight 4x4 central luma grid (`x in [0.15..0.85], y in [0.15..0.80]`)
/// for zero-cost frame-to-frame motion detection on pre-match cutscenes.
#[must_use]
pub fn frame_luma_grid(frame: &Frame) -> Option<[u8; 16]> {
    let v = BgraView::from_frame(frame)?;
    let (xa, xb, ya, yb) = v.rect(0.15, 0.85, 0.15, 0.80);
    let rw = xb.saturating_sub(xa);
    let rh = yb.saturating_sub(ya);
    if rw < 4 || rh < 4 {
        return None;
    }
    let mut grid = [0u8; 16];
    for gy in 0..4usize {
        let y0 = ya + rh * gy / 4;
        let y1 = ya + rh * (gy + 1) / 4;
        let step_y = ((y1 - y0) / 3).max(1);
        for gx in 0..4usize {
            let x0 = xa + rw * gx / 4;
            let x1 = xa + rw * (gx + 1) / 4;
            let step_x = ((x1 - x0) / 3).max(1);
            let mut sum = 0u32;
            let mut n = 0u32;
            let mut y = y0;
            while y < y1 {
                let mut x = x0;
                while x < x1 {
                    let (b, g, r) = v.px(x, y);
                    sum += (u32::from(b) + u32::from(g) + u32::from(r)) / 3;
                    n += 1;
                    x += step_x;
                }
                y += step_y;
            }
            grid[gy * 4 + gx] = sum.checked_div(n).unwrap_or_default() as u8;
        }
    }
    Some(grid)
}

/// Mean absolute luminance difference across a 4x4 grid (`0.0..=255.0`).
#[must_use]
pub fn frame_motion_mad(prev: &[u8; 16], cur: &[u8; 16]) -> f32 {
    let total: u32 = prev
        .iter()
        .zip(cur.iter())
        .map(|(&a, &b)| u32::from(a.abs_diff(b)))
        .sum();
    total as f32 / 16.0
}

