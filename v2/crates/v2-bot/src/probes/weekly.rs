use super::swap::luma601;
use super::*;
use super::bgra::*;

// ---------------------------------------------------------------------------
// 周活动完成态绿勾探针（C# `WeeklyBrain.DetectGreenCheck` / `IsMainRewardDone`）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeeklyListPosition {
    pub column: usize,
    pub art: [u8; 24],
}

pub(crate) fn art_distance(a: [u8; 24], b: [u8; 24]) -> u32 {
    a.iter().zip(b).map(|(x, y)| u32::from(x.abs_diff(y))).sum::<u32>() / 24
}

impl WeeklyListPosition {
    pub(crate) fn distance(self, other: Self) -> u32 {
        art_distance(self.art, other.art)
    }
}

fn white_footer(get: impl Fn(f64, f64) -> (u8, u8, u8), x: f64) -> bool {
    [-0.072, -0.048, 0.045, 0.072].into_iter()
        .flat_map(|dx| [0.790, 0.805, 0.818].map(|y| (dx, y)))
        .filter(|&(dx, y)| {
            let (b, g, r) = get(x + dx, y);
            b.min(g).min(r) >= 205
        }).count() >= 9
}

const COLUMNS: [f64; 3] = [0.20, 0.50, 0.80];

fn sample_card_art(get: impl Fn(f64, f64) -> (u8, u8, u8), col_x: f64) -> [u8; 24] {
    let mut art = [0; 24];
    for (i, patch) in art.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        let x = col_x + (i % 4) as f64 * 0.06 - 0.09;
        let y = 0.41 + (i / 4) as f64 * 0.13;
        let mut sum = [0u16; 3];
        for dx in [-0.009, 0.0, 0.009] {
            for dy in [-0.015, 0.0, 0.015] {
                let (b, g, r) = get(x + dx, y + dy);
                for (s, c) in sum.iter_mut().zip([b, g, r]) { *s += u16::from(c); }
            }
        }
        *patch = sum.map(|s| (s / 9) as u8);
    }
    art
}

// While the carousel scrolls, two adjacent selections can occupy the same
// column. Compare small patches inside the selected art, away from timer,
// badges and button. No weekly title or fixed number of events is assumed.
pub(super) fn weekly_list_position(v: &BgraView<'_>, frame: &Frame) -> Option<WeeklyListPosition> {
    let (top, height) = client_vertical_bounds(frame);
    let get = |x: f64, y: f64| v.px((x * v.w as f64) as usize, (top + y * height) as usize);
    let column = COLUMNS.iter().position(|&x| white_footer(get, x))?;
    let art = sample_card_art(get, COLUMNS[column]);
    Some(WeeklyListPosition { column, art })
}

// Sample the adjacent middle card when focused on column 2 so scrolling right
// between two visually similar cards still produces a strong visual delta.
pub(super) fn weekly_list_neighbor_art(v: &BgraView<'_>, frame: &Frame, column: usize) -> Option<[u8; 24]> {
    if column != 2 { return None; }
    let (top, height) = client_vertical_bounds(frame);
    let get = |x: f64, y: f64| v.px((x * v.w as f64) as usize, (top + y * height) as usize);
    Some(sample_card_art(get, COLUMNS[1]))
}

pub(super) fn weekly_list_focus(v: &BgraView<'_>, frame: &Frame) -> WeeklyListFocus {
    use WeeklyListFocus::*;
    let (top, height) = client_vertical_bounds(frame);
    let get = |x: f64, y: f64| v.px((x * v.w as f64) as usize, (top + y * height) as usize);
    let fill = |x| {
        let mut samples = [0; 6];
        for (i, (dx, y)) in [-0.045, 0.055].into_iter()
            .flat_map(|dx| [0.061, 0.088, 0.099].map(|y| (dx, y))).enumerate()
        {
            let (b, g, r) = get(x + dx, y);
            let lo = b.min(g).min(r);
            samples[i] = if b.max(g).max(r) - lo < 23 { lo } else { 0 };
        }
        samples.sort_unstable();
        // White title strokes can hit half the samples. A focused tab must
        // fill a majority on the two sides; keep the dim card test unchanged.
        (samples[3], samples[2] >= 205)
    };
    let (left, left_filled) = fill(0.395);
    let (right, right_filled) = fill(0.602);
    let ai = if left >= 60 && left.saturating_sub(right) >= 20 {
        true
    } else if right >= 60 && right.saturating_sub(left) >= 20 {
        false
    } else {
        return Unknown;
    };
    if left.max(right) >= 205 {
        return match ai {
            true if left_filled => AiTab,
            false if right_filled => PlayersTab,
            _ => Unknown,
        };
    }
    let white_card = COLUMNS.into_iter().filter(|&x| white_footer(get, x)).count() == 1;
    match (ai, white_card) {
        (true, true) => AiCard,
        (false, true) => PlayersCard,
        _ => Unknown,
    }
}

pub(super) fn weekly_list_card_edge(v: &BgraView<'_>, frame: &Frame) -> Option<usize> {
    let (top, height) = client_vertical_bounds(frame);
    let pixel = |x: f64, y: f64| v.px((x * v.w as f64) as usize, (top + y * height) as usize);
    let bright_footer = |x| white_footer(pixel, x);
    let artwork = |x: f64| {
        [0.28, 0.34, 0.40, 0.46, 0.52, 0.58, 0.64, 0.70].into_iter()
            .filter(|&y| {
                let (b, g, r) = pixel(x, y);
                r.max(g) >= 58 || b.min(r).min(g) >= 30
            }).count()
    };
    let (left, right) = (artwork(0.028), artwork(0.979));
    if left <= 1 && right >= 3 && bright_footer(0.20) {
        Some(0)
    } else if left >= 3 && right <= 1 && bright_footer(0.80) {
        Some(3)
    } else {
        None
    }
}

pub(super) const WEEKLY_CARD_RIGHT_EDGES: [f64; 4] = [0.352, 0.643, 0.946, 1.24];

/// 周活动列表卡右上角绿色勾（该活动主要奖励已完成，不进入；阈值 50，换算到 1280×720 基准）。
#[must_use]
pub fn weekly_card_green_checks(frame: &Frame) -> [bool; 4] {
    let mut out = [false; 4];
    for (slot, right) in WEEKLY_CARD_RIGHT_EDGES.iter().enumerate() {
        let count = to_reference(
            count_green(frame, right - 0.065, right - 0.005, 0.150, 0.265),
            frame.w,
            frame.h,
        );
        out[slot] = count >= 50;
    }
    out
}

/// 周活动主页右栏「主要奖励已获得」绿勾像素备份（C# `WeeklyBrain.IsMainRewardDone`）。
#[must_use]
pub fn weekly_main_reward_green_check(frame: &Frame) -> bool {
    to_reference(
        count_green(frame, 0.920, 0.965, 0.635, 0.715),
        frame.w,
        frame.h,
    ) >= 50
}

/// The challenge completion layout places its title badge and main reward
/// above the ordinary points activity's reward ROI. Keep the probes separate.
pub(super) fn weekly_completed_challenge_checks(frame: &Frame) -> bool {
    [(0.362, 0.394, 0.207, 0.256), (0.941, 0.978, 0.475, 0.542)]
        .into_iter().all(|(x0, x1, y0, y1)| {
            to_reference(count_green(frame, x0, x1, y0, y1), frame.w, frame.h) >= 40
        })
}

/// 区域内灰色像素计数（2px 步进采样，C# `RegionProbe.CountGray`）。
#[must_use]
pub fn count_gray(frame: &Frame, x0: f64, x1: f64, y0: f64, y1: f64) -> usize {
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
            let lum = (i32::from(b) + i32::from(g) + i32::from(r)) / 3;
            let mx = b.max(g).max(r);
            let mn = b.min(g).min(r);
            if mx - mn < 30 && (90..=220).contains(&lum) {
                count += 1;
            }
            x += 2;
        }
        y += 2;
    }
    count
}

/// 未登录页焦点按钮探测（C# `MatchBrain.DetectNotLoggedInFocus`）。
#[must_use]
pub fn detect_not_logged_in_focus(frame: &Frame) -> LoginButtonFocus {
    let Some(v) = BgraView::from_frame(frame) else {
        return LoginButtonFocus::None;
    };
    let (xa, xb, ya, yb) = v.rect(0.52, 0.77, 0.47, 0.70);
    let span = (xb.saturating_sub(xa)).max(1);
    let mut best_start = 0usize;
    let mut best_len = 0usize;
    let mut run_start: Option<usize> = None;
    for y in ya..yb {
        let mut sum = 0i64;
        for x in xa..xb {
            let (b, g, r) = v.px(x, y);
            sum += i64::from(luma601(b, g, r));
        }
        if sum / span as i64 >= 140 {
            let s = *run_start.get_or_insert(y);
            let len = y - s + 1;
            if len > best_len {
                best_len = len;
                best_start = s;
            }
        } else {
            run_start = None;
        }
    }
    if best_len < yb.saturating_sub(ya) / 10 {
        return LoginButtonFocus::None;
    }
    let center_y = (best_start as f64 + best_len as f64 / 2.0) / v.h as f64;
    if center_y < 0.58 {
        LoginButtonFocus::Login
    } else {
        LoginButtonFocus::ExitGame
    }
}

pub(super) const CHALLENGE_SLOT_RIGHTS: [f64; 2] = [0.352, 0.645];

// 首卡内部选两个远离标题、编号及底栏的大白底区域；右卡不得同时亮白。
pub(super) fn weekly_challenge_slot_focused(v: &BgraView<'_>, right: bool) -> bool {
    let white = |x0: f64, x1: f64, y0: f64, y1: f64| {
        let mut count = 0;
        for row in 0..5 {
            for col in 0..5 {
                let x = x0 + (x1 - x0) * (f64::from(col) + 0.5) / 5.0;
                let y = y0 + (y1 - y0) * (f64::from(row) + 0.5) / 5.0;
                let (b, g, r) = v.px((x * v.w as f64) as usize, (y * v.h as f64) as usize);
                let lo = b.min(g).min(r);
                let hi = b.max(g).max(r);
                count += i32::from(lo >= 220 && hi - lo <= 22);
            }
        }
        count
    };
    let (x0, x1, other0, other1) = if right {
        (0.39, 0.61, 0.09, 0.31)
    } else {
        (0.09, 0.31, 0.39, 0.61)
    };
    white(x0, x1, 0.53, 0.66) >= 23
        && white(x0, x1, 0.69, 0.81) >= 23
        && white(other0, other1, 0.53, 0.81) <= 2
}

pub(super) fn weekly_challenge_second_card_present(v: &BgraView<'_>) -> bool {
    // Sample inside the lower body, away from the number, title, lock and check.
    let mut dark = 0;
    let mut light = 0;
    for y in [0.57, 0.64, 0.71, 0.78] {
        for x in [0.41, 0.46, 0.52, 0.57, 0.61] {
            let (b, g, r) = v.px((v.w as f64 * x) as usize, (v.h as f64 * y) as usize);
            let lo = b.min(g).min(r);
            let hi = b.max(g).max(r);
            if hi - lo <= 20 {
                dark += i32::from((26..=105).contains(&lo));
                light += i32::from(lo >= 215);
            }
        }
    }
    dark >= 18 || light >= 18
}

pub(super) fn weekly_challenge_third_card_present(v: &BgraView<'_>) -> bool {
    // The lower body of a visible third card is neutral dark or white.
    // Background artwork is not enough to assert a new card.
    let mut dark = 0;
    let mut light = 0;
    for y in [0.57, 0.64, 0.71, 0.78] {
        for x in [0.70, 0.75, 0.80, 0.85, 0.90] {
            let (b, g, r) = v.px((v.w as f64 * x) as usize, (v.h as f64 * y) as usize);
            let lo = b.min(g).min(r);
            if b.max(g).max(r) - lo <= 20 {
                dark += i32::from((26..=105).contains(&lo));
                light += i32::from(lo >= 215);
            }
        }
    }
    dark >= 12 || light >= 12
}

/// 挑战清单左右卡位右下角灰锁图标（C# `WeeklyBrain.DetectChallengeLock`）。
#[must_use]
pub fn weekly_challenge_locks(frame: &Frame) -> [bool; 2] {
    let mut out = [false; 2];
    for (slot, right) in CHALLENGE_SLOT_RIGHTS.iter().enumerate() {
        out[slot] = to_reference(
            count_gray(frame, right - 0.055, right - 0.005, 0.760, 0.850),
            frame.w,
            frame.h,
        ) >= 25;
    }
    out
}

/// 挑战清单左右卡位右上角绿勾（C# `WeeklyBrain.DetectChallengeCheck`）。
#[must_use]
pub fn weekly_challenge_checks(frame: &Frame) -> [bool; 2] {
    let mut out = [false; 2];
    for (slot, right) in CHALLENGE_SLOT_RIGHTS.iter().enumerate() {
        out[slot] = to_reference(
            count_green(frame, right - 0.080, right - 0.005, 0.160, 0.280),
            frame.w,
            frame.h,
        ) >= 40;
    }
    out
}

/// 周活动介绍页「进入 / 详情」按钮聚焦（C# `WeeklyBrain.DetectFocusedIntroButton`）。
#[must_use]
pub fn detect_weekly_intro_focus(frame: &Frame, words: &[Word]) -> WeeklyIntroFocus {
    let find_btn = |kw: &str| -> Option<&Word> {
        words
            .iter()
            .filter(|w| {
                let cx = f64::from(w.x + w.w / 2.0);
                let cy = f64::from(w.y + w.h / 2.0);
                cy > 0.55 && cx < 0.55 && crate::ocr_norm::normalize_text(&w.text).contains(kw)
            })
            .max_by(|a, b| a.h.total_cmp(&b.h))
    };
    let (Some(enter), Some(detail)) = (find_btn("进入"), find_btn("详情")) else {
        return WeeklyIntroFocus::Unknown;
    };
    let band = |w: &Word| -> i32 {
        let pad_y = f64::from(w.h) * 0.5;
        let x0 = (f64::from(w.x) - 0.05).clamp(0.0, 1.0);
        let x1 = (f64::from(w.x + w.w) + 0.05).clamp(0.0, 1.0);
        let y0 = (f64::from(w.y) - pad_y).clamp(0.0, 1.0);
        let y1 = (f64::from(w.y + w.h) + pad_y).clamp(0.0, 1.0);
        median_luma(frame, x0, x1, y0, y1)
    };
    let l_enter = band(enter);
    let l_detail = band(detail);
    let enter_lit = l_enter >= 120;
    let detail_lit = l_detail >= 120;
    if enter_lit && !detail_lit {
        return WeeklyIntroFocus::Enter;
    }
    if detail_lit && !enter_lit {
        return WeeklyIntroFocus::Detail;
    }
    if (l_enter - l_detail).abs() >= 40 {
        return if l_enter > l_detail {
            WeeklyIntroFocus::Enter
        } else {
            WeeklyIntroFocus::Detail
        };
    }
    WeeklyIntroFocus::Unknown
}

/// 阵容挑战底栏「Y 比赛计划」红色叹号徽章（C# `WeeklyBrain.DetectPlanBadge`）。
#[must_use]
pub fn detect_weekly_plan_badge(frame: &Frame, words: &[Word]) -> bool {
    let has_plan_btn = words.iter().any(|w| {
        w.y + w.h / 2.0 > 0.85 && crate::ocr_norm::normalize_text(&w.text).contains("比赛计划")
    });
    if !has_plan_btn {
        return false;
    }
    to_reference(count_red(frame, 0.700, 0.800, 0.865, 0.965), frame.w, frame.h) >= 60
}

/// 比赛计划编辑页左列侧边栏聚焦项（C# `WeeklyBrain.DetectFocusedSidebarItem`）。
#[must_use]
pub fn detect_weekly_sidebar_focus(frame: &Frame, words: &[Word]) -> Option<u8> {
    const ITEMS: [&str; 4] = ["球队", "替补球员", "后备球员", "自动配置球员"];
    let mut best: Option<u8> = None;
    let mut best_luma = 0i32;
    let mut second_luma = 0i32;
    for (idx, item) in ITEMS.iter().enumerate() {
        let Some(word) = words
            .iter()
            .filter(|w| {
                w.x + w.w / 2.0 < 0.30
                    && crate::ocr_norm::normalize_text(&w.text).contains(item)
            })
            .max_by(|a, b| a.h.total_cmp(&b.h))
        else {
            continue;
        };
        let pad_y = (f64::from(word.h) * 0.6).max(0.010);
        let cy = f64::from(word.y + word.h / 2.0);
        let x0 = (f64::from(word.x) - 0.015).clamp(0.0, 1.0);
        let x1 = (f64::from(word.x + word.w) + 0.015).clamp(0.0, 1.0);
        let y0 = (cy - pad_y).clamp(0.0, 1.0);
        let y1 = (cy + pad_y).clamp(0.0, 1.0);
        let luma = median_luma(frame, x0, x1, y0, y1);
        if luma > best_luma {
            second_luma = best_luma;
            best_luma = luma;
            best = Some(idx as u8);
        } else if luma > second_luma {
            second_luma = luma;
        }
    }
    if best_luma < 120 || best_luma - second_luma < 40 {
        return None;
    }
    best
}

pub(super) fn weekly_difficulty_header(words: &[Word], label: &str) -> bool {
    words.iter().any(|w| {
        w.y + w.h / 2.0 < 0.18
            && crate::ocr_norm::normalize_text(&w.text).contains(label)
    })
}

pub(super) fn weekly_difficulty_grid(v: &BgraView<'_>) -> bool {
    // Classify by long, horizontally uniform bands with gaps between rows.
    // A large white confirmation panel cannot satisfy the single-row shape.
    let mut runs: Vec<(u8, i32)> = Vec::with_capacity(14);
    for k in 18..89 {
        let y = k as f64 / 100.0;
        let classify = |x: f64| {
            let (b, g, r) = v.px((v.w as f64 * x) as usize, (v.h as f64 * y) as usize);
            let lo = b.min(g).min(r);
            let diff = b.max(g).max(r) - lo;
            if lo >= 210 && diff <= 22 { 1 }
            else if (29..=105).contains(&lo) && diff <= 20 { 2 }
            else { 0 }
        };
        let mut colors = [0; 3];
        for x in [0.26, 0.30, 0.35, 0.39, 0.43] {
            colors[classify(x) as usize] += 1;
        }
        let tone = if colors[1] >= 4 { 1 } else if colors[2] >= 4 { 2 } else { 0 };
        match runs.last_mut() {
            Some((last, len)) if *last == tone => *len += 1,
            _ => runs.push((tone, 1)),
        }
    }
    runs.iter().filter(|&&(t, len)| t == 1 && (7..=13).contains(&len)).count() == 1
        && !runs.iter().any(|&(t, len)| t == 1 && len > 13)
        && runs.iter().filter(|&&(t, len)| t == 2 && (6..=13).contains(&len)).count() >= 2
}

pub(crate) fn recompute_weekly_difficulty_focus(frame: &Frame, words: &[Word]) -> Option<u8> {
    detect_weekly_difficulty_focus(&BgraView::from_frame(frame)?, words)
}

/// C# WeeklyBrain.DetectFocusedDifficulty：左列难度词附近的行带中，
/// 白底高亮的平均亮度 > 200 样本最多，标定下限为 400 个 2px 步进样本。
pub(super) fn detect_weekly_difficulty_focus(v: &BgraView<'_>, words: &[Word]) -> Option<u8> {
    // 整页的分类一定需要页首标题；其他场景即使出现难度词，也不扫像素。
    if !weekly_difficulty_header(words, "选择赛事等级")
        && !(weekly_difficulty_header(words, "赛事等级") && weekly_difficulty_grid(v))
    {
        return None;
    }
    let mut rows = [None; crate::match_brain::DIFFICULTIES.len()];
    for word in words.iter().filter(|w| w.x + w.w / 2.0 < 0.25) {
        let text = crate::ocr_norm::normalize_text(&word.text);
        for (idx, difficulty) in crate::match_brain::DIFFICULTIES.iter().enumerate() {
            if rows[idx].is_none() && text.contains(difficulty) {
                rows[idx] = Some(word);
            }
        }
    }
    let mut best = None;
    let mut best_bright = 399;
    for (idx, word) in rows.into_iter().enumerate().filter_map(|(idx, w)| w.map(|w| (idx, w))) {
        let y = f64::from(word.y + word.h / 2.0);
        let (xa, xb, ya, yb) = v.rect(
            f64::from(word.x) - 0.28,
            f64::from(word.x + word.w) + 0.06,
            y - 0.035,
            y + 0.035,
        );
        let mut bright = 0;
        for y in (ya..yb).step_by(2) {
            for x in (xa..xb).step_by(2) {
                let (b, g, r) = v.px(x, y);
                if (u16::from(b) + u16::from(g) + u16::from(r)) / 3 > 200 {
                    bright += 1;
                }
            }
        }
        if bright > best_bright {
            best_bright = bright;
            best = Some(idx as u8);
        }
    }
    best
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeagueDifficultyFocus {
    Row(u8),
    Cancel,
    Confirm,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LeagueDifficultyProbe {
    pub rows: u8,
    pub checked: Option<u8>,
    pub focus: Option<LeagueDifficultyFocus>,
}

impl LeagueDifficultyProbe {
    pub fn shows_row(self, row: u8) -> bool {
        row < 7 && self.rows & (1 << row) != 0
    }
}

pub(super) fn is_difficulty_blue((b, g, r): (u8, u8, u8)) -> bool {
    b > 125 && b.saturating_sub(r) > 43 && g.saturating_sub(r) > 12 && b > g
}

/// The centered list uses a two-edge blue outline on the focused row, a small
/// blue check left of the selected label, and a blue fill on a focused footer
/// button. A bare OCR label, a checkbox, or a single blue streak is not focus.
pub(crate) fn recompute_league_difficulty(frame: &Frame, words: &[Word]) -> LeagueDifficultyProbe {
    BgraView::from_frame(frame)
        .map(|view| detect_league_difficulty(&view, words))
        .unwrap_or_default()
}

pub(super) fn detect_league_difficulty(v: &BgraView<'_>, words: &[Word]) -> LeagueDifficultyProbe {
    let text = |w: &Word| crate::ocr_norm::normalize_text(&w.text);
    let Some(_title) = words.iter().find(|w| {
        (0.25..0.52).contains(&(w.x + w.w / 2.0))
            && (0.06..0.25).contains(&(w.y + w.h / 2.0))
            && text(w).contains("选择赛事等级")
    }) else {
        return LeagueDifficultyProbe::default();
    };
    let mut result = LeagueDifficultyProbe::default();
    let mut focus = Vec::with_capacity(2);
    let mut checked = Vec::with_capacity(2);
    // Normalize each candidate once, then validate rank order independently of OCR order.
    let mut labels = [None; crate::match_brain::DIFFICULTIES.len()];
    for w in words {
        if !(0.245..0.37).contains(&(w.x + w.w / 2.0))
            || !(0.29..0.81).contains(&(w.y + w.h / 2.0))
        {
            continue;
        }
        let t = text(w);
        let rank = match t.as_str() {
            "普通" => Some(2),
            "顶级球员" => Some(4),
            "超级巨星" => Some(5),
            _ => crate::match_brain::DIFFICULTIES.iter().position(|&name| name == t),
        };
        if let Some(idx) = rank {
            if labels[idx].replace(w).is_some() {
                return LeagueDifficultyProbe::default();
            }
        }
    }
    let mut last_y = 0.0f32;
    for (idx, label) in labels.into_iter().enumerate() {
        let Some(w) = label else { continue };
        if w.y + w.h / 2.0 <= last_y + 0.025 {
            return LeagueDifficultyProbe::default();
        }
        last_y = w.y + w.h / 2.0;
        let y = f64::from(last_y);
        let x = f64::from(w.x);
        result.rows |= 1 << idx;

        let (xa, xb, ya, yb) = v.rect(x - 0.034, x - 0.005, y - 0.014, y + 0.014);
        let mut blue = 0;
        let mut samples = 0;
        for yy in (ya..yb).step_by(2) {
            for xx in (xa..xb).step_by(2) {
                blue += usize::from(is_difficulty_blue(v.px(xx, yy)));
                samples += 1;
            }
        }
        if blue >= 8 && blue * 100 >= samples * 7 {
            checked.push(idx as u8);
        }

        let (xa, xb, ya, yb) = v.rect(0.40, 0.64, y - 0.033, y + 0.033);
        let mut first = None;
        for yy in ya..yb {
            let count = (xa..xb).step_by(3).filter(|&xx| is_difficulty_blue(v.px(xx, yy))).count();
            if count < 8 || count * 10 < ((xb - xa).div_ceil(3)) * 7 { continue; }
            let first = *first.get_or_insert(yy);
            if (yy - first) as f64 >= 0.037 * v.h as f64 {
                focus.push(LeagueDifficultyFocus::Row(idx as u8));
                break;
            }
        }
    }
    if result.rows.count_ones() < 2 {
        return LeagueDifficultyProbe::default();
    }
    if let [only] = checked.as_slice() {
        result.checked = Some(*only);
    }
    for (label, lo, hi, kind) in [
        ("取消", 0.26, 0.43, LeagueDifficultyFocus::Cancel),
        ("确认", 0.57, 0.74, LeagueDifficultyFocus::Confirm),
    ] {
        let mut candidates = words.iter().filter(|w| {
            (lo..hi).contains(&(w.x + w.w / 2.0))
                && (0.86..0.99).contains(&(w.y + w.h / 2.0))
                && text(w) == label
        });
        let Some(w) = candidates.next() else { continue };
        if candidates.next().is_some() { continue; }
        let y = f64::from(w.y + w.h / 2.0);
        let x = f64::from(w.x + w.w / 2.0);
        let (xa, xb, ya, yb) = v.rect(x - 0.074, x + 0.074, y - 0.016, y + 0.016);
        let mut blue = 0;
        let mut samples = 0;
        for yy in (ya..yb).step_by(2) {
            for xx in (xa..xb).step_by(3) {
                blue += usize::from(is_difficulty_blue(v.px(xx, yy)));
                samples += 1;
            }
        }
        if blue >= 20 && blue * 100 >= samples * 48 { focus.push(kind); }
    }
    if let [only] = focus.as_slice() {
        result.focus = Some(*only);
    }
    result
}

/// The training filter has one wide white row or one shorter white Done button.
pub(super) fn stud_filter_focus_y(v: &BgraView<'_>, words: &[Word]) -> Option<f32> {
    if v.w < 320 || v.h < 180 || !words.iter().any(|w| {
        (0.16..0.39).contains(&w.x) && w.y < 0.18
            && crate::ocr_norm::normalize_text(&w.text) == "筛选"
    }) { return None; }
    let is_white = |x: f64, y: usize| {
        let (b, g, r) = v.px((x * v.w as f64) as usize, y);
        b.min(g).min(r) >= 225
    };
    let white = |y| {
        let left = [0.36, 0.375, 0.39, 0.405, 0.42]
            .into_iter()
            .filter(|&x| is_white(x, y))
            .count();
        let mid = [0.45, 0.48, 0.50, 0.52, 0.54]
            .into_iter()
            .filter(|&x| is_white(x, y))
            .count();
        let right = [0.56, 0.57, 0.58, 0.59, 0.60, 0.61, 0.62, 0.63, 0.64]
            .into_iter()
            .filter(|&x| is_white(x, y))
            .count();
        left >= 4 && right >= 3 && (left + mid + right) >= 11
    };
    let mut focus = None;
    let mut start = None;
    let lo = (v.h as f64 * 0.14) as usize;
    let hi = (v.h as f64 * 0.98) as usize;
    for y in lo..=hi {
        if y < hi && white(y) {
            start.get_or_insert(y);
        } else if let Some(first) = start.take() {
            let extent = (y - first) as f64 / v.h as f64;
            if (0.026..=0.106).contains(&extent) {
                if focus.is_some() { return None; }
                focus = Some((first + y) as f32 / (2.0 * v.h as f32));
            }
        }
    }
    focus
}

/// Stable sidebar layout: two OCR anchors plus nine neutral buttons.
pub(super) fn stud_player_actions_probes(frame: &Frame, words: &[Word]) -> (bool, bool) {
    let (top, height) = client_vertical_bounds(frame);
    let relative_y = |word: &Word| ((f64::from(word.y + word.h * 0.5) * frame.h as f64) - top) / height;
    let has = |text: &str, lo, hi| words.iter().any(|w| {
        (0.53..0.73).contains(&w.x)
            && (lo..hi).contains(&relative_y(w))
            && crate::ocr_norm::normalize_text(&w.text) == text
    });
    if !has("球员动作", 0.05, 0.17)
        || !(has("等级训练", 0.17, 0.27) || has("能力点分配", 0.23, 0.33)
            || has("技巧训练", 0.30, 0.41))
    {
        return (false, false);
    }
    let Some(v) = BgraView::from_frame(frame) else { return (false, false); };
    if v.w < 320 || v.h < 180 { return (false, false); }
    let fill = |x: f64, y: f64| {
        let (b, g, r) = v.px((x * v.w as f64) as usize, (top + y * height) as usize);
        (r.abs_diff(g) <= 9 && g.abs_diff(b) <= 12).then_some(r)
    };
    let panel = (35..=50).contains(&fill(0.985, 0.42).unwrap_or(0));
    let mut bright = None;
    let mut highlights = 0;
    for (row, y) in [0.217, 0.283, 0.351, 0.418, 0.484, 0.551, 0.619, 0.685, 0.750].into_iter().enumerate() {
        let samples = [0.70, 0.78, 0.89].map(|x| fill(x, y).unwrap_or(0));
        if samples.iter().all(|v| *v >= 220) {
            highlights += 1;
            bright = Some(row);
        } else if !samples.iter().all(|v| (60..=90).contains(v)) {
            return (false, false);
        }
    }
    (panel, panel && highlights == 1 && bright == Some(0))
}

/// 种马技巧训练页 5 个附加技巧槽是否有空槽（蓝色 `+` 像素兜底，C# `StudTrainingBrain.SkillSlotBlueCounts`）。
#[must_use]
pub fn stud_has_empty_skill_slot_pixels(frame: &Frame) -> bool {
    const CENTERS: [(f64, f64); 5] = [
        (0.574, 0.300),
        (0.790, 0.300),
        (0.574, 0.535),
        (0.790, 0.535),
        (0.574, 0.765),
    ];
    let Some(v) = BgraView::from_frame(frame) else {
        return false;
    };
    if v.w < 200 || v.h < 120 {
        return false;
    }
    for (cx, cy) in CENTERS {
        let (xa, xb, ya, yb) = v.rect(cx - 0.056, cx + 0.056, cy - 0.065, cy + 0.065);
        let mut blue = 0usize;
        for y in ya..yb {
            for x in xa..xb {
                let (b, g, r) = v.px(x, y);
                if b > 170 && g > 110 && r < 125 && i32::from(b) - i32::from(r) > 80 {
                    blue += 1;
                }
            }
        }
        let ref_blue = to_reference(blue, v.w as u32, v.h as u32);
        if (25..=2500).contains(&ref_blue) {
            return true;
        }
    }
    false
}

/// 种马培育筛选页是否高亮选中「未完成培育」行（C# `StudTrainingBrain.SelectedRightRowText`）。
#[must_use]
pub fn stud_is_uncompleted_training_selected(frame: &Frame, words: &[Word]) -> bool {
    let Some(v) = BgraView::from_frame(frame) else {
        return false;
    };
    if v.w < 200 || v.h < 120 {
        return false;
    }
    for w in words {
        let cx = f64::from(w.x + w.w / 2.0);
        let cy = f64::from(w.y + w.h / 2.0);
        if cx <= 0.30 || cy <= 0.12 || cy >= 0.90 {
            continue;
        }
        if !crate::ocr_norm::normalize_text(&w.text).contains("未完成培育") {
            continue;
        }
        let y0 = (cy - f64::from(w.h).max(0.02) * 0.4).clamp(0.0, 1.0);
        let y1 = (cy + f64::from(w.h).max(0.02) * 0.4).clamp(0.0, 1.0);
        if median_luma(frame, 0.32, 0.90, y0, y1) > 170 {
            return true;
        }
    }
    false
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeeklySettingsRow { Difficulty, Team, Auto, Flexible }

pub(super) fn weekly_dropdown_focus(v: &BgraView<'_>, words: &[Word]) -> Option<usize> {
    if !words.iter().any(|w| w.x > 0.5 && w.y < 0.18 && w.text.contains("活动设置")) {
        return None;
    }
    let mut rows = 0u8;
    let mut focus = None;
    for word in words {
        let y = word.y + word.h * 0.5;
        // The collapsed value stays white at y=0.25 even while the list is open.
        if !(0.53..0.72).contains(&word.x) || !(0.285..0.66).contains(&y) { continue; }
        let text = crate::ocr_norm::normalize_text(&word.text);
        let Some(idx) = crate::scenarios::DIFFICULTIES.iter().position(|name| *name == text) else { continue };
        rows |= 1 << idx;
        let bright = [0.72, 0.79, 0.86].into_iter().all(|x| {
            let (b, g, r) = v.px((x * v.w as f32) as usize, (y * v.h as f32) as usize);
            b.min(g).min(r) >= 210
        });
        if bright && focus.replace(idx).is_some() { return None; }
    }
    if rows.count_ones() >= 2 { focus } else { None }
}

pub(super) fn weekly_settings_focus(v: &BgraView<'_>, words: &[Word]) -> Option<WeeklySettingsRow> {
    use WeeklySettingsRow::*;
    let cx = |w: &Word| w.x + w.w * 0.5;
    let cy = |w: &Word| w.y + w.h * 0.5;
    if !words.iter().any(|w| cx(w) > 0.52 && cy(w) < 0.19 && w.text.contains("活动设置")) {
        return None;
    }
    let find = |label: &str| {
        let mut found = words.iter().filter(|w| {
            (0.52..=0.83).contains(&cx(w)) && (0.13..=0.78).contains(&cy(w))
                && {
                    let t = crate::ocr_norm::normalize_text(&w.text);
                    t == label || (label == "弹性自动控制" && t.starts_with("弹性") && t.ends_with("动控制"))
                }
        });
        let first = found.next()?;
        found.next().is_none().then_some(cy(first))
    };
    let auto = find("自动控制")?;
    let flexible = find("弹性自动控制")?;
    let pitch = flexible - auto;
    if !(0.065..=0.25).contains(&pitch) { return None; }
    let rows = [(Difficulty, find("赛事等级")), (Team, find("选择的球队")),
        (Auto, Some(auto)), (Flexible, Some(flexible))];
    let mut focused = None;
    let mut gray_rows = 0;
    for (row, y) in rows {
        let Some(y) = y else { continue };
        let fill_y = y + pitch * 0.34;
        let mut white = 0;
        let mut gray = 0;
        for dy in [-0.008, 0.0, 0.008] {
            for x in [0.67, 0.76, 0.85] {
                let (b, g, r) = v.px((x * v.w as f32) as usize, ((fill_y + dy) * v.h as f32) as usize);
                let (hi, lo) = (b.max(g).max(r), b.min(g).min(r));
                white += usize::from(lo >= 205 && hi - lo <= 32);
                gray += usize::from(lo >= 49 && hi <= 121 && hi - lo <= 25);
            }
        }
        if white >= 8 && focused.replace(row).is_some() { return None; }
        gray_rows += usize::from(gray >= 8);
    }
    if gray_rows >= 1 { focused } else { None }
}

// Sample the interiors of the two footer controls, avoiding glyphs and edges.
// Only used together with the reward-track text layout, never to authorize B alone.
