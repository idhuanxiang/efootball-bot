//! 赛后活动任务页：C# `PostMatchActivity` 的 Rust 移植。
//!
//! 对照基线：`src/EfootballBot/Core/Bot/Scenarios/PostMatchActivity.cs`
//!（371 行）。三场景（MyLeague/Weekly/AiLadder）+ Stud 的 `step` 开头
//! 优先拦截（与 C# `RunOnce` 开头同位置）。
//!
//! # 口径
//!
//! - `Classify` + `ReadAdvanceCount` 先做词路版：整帧 OCR 读不到时放宽位置窗
//!   再重扫一遍（P2-5 的最小可行重试）；C# 的 8 倍裁切重 OCR 依赖像素帧，
//!   `Observation` 里没有帧、引擎也不向场景传帧，裁切版需等帧管线落地——
//!   数字整个并进图标、词里完全丢失时仍读不到，读不到则跳过本轮推进，
//!   与 C# “读不到时保守退出”一致；
//! - 状态机 Idle→Advance→AwaitPopup→Exit→Done（C# `PostMatchActivityController`
//!   同款）：首次 Y 回当前位置仅一次；每轮 ↑→下一步→弹窗 ↑→下一步；
//!   3 帧消失复位；退出 6 轮无效重试、最多留档 2 次（留档是宿主行为，
//!   这里只计数，见 `exit_dumps`）；
//! - C# 一步里连发多键（↑+A）在 Rust 里拆成单拍子状态（`AdvanceUp` /
//!   `AdvanceConfirm` 等），一拍一键，键间等待用 `BotAction::WaitAfter`
//!   的 wait 字段表达（Up 后 250ms，Confirm 后 2200ms，与 C# 同值）。

use crate::{BotAction, Observation};
use crate::scenarios::{cx, cy, word_contains};
use std::time::{Duration, Instant};

// Distinguish free browsing (B / Y) from the post-match A / Y track.
// A YOLO confirm box over a highlighted card is not a footer control.
pub(crate) fn reward_browse(obs: &Observation) -> bool {
    if !obs.probes.back_only_footer || !obs.probes.has_pixels || obs.mostly_black
        || obs.probes.weekly_footer_unlabelled_button || !obs.popup_buttons.is_empty()
        || obs.probes.dialog_panel_on_black || obs.probes.unlabelled_popup_button
        || obs.contains_any(&["下一步", "继续", "确定", "收件箱", "当前位置", "前进步数", "取消", "购买", "消耗"])
        || is_list_or_home_page(obs)
    {
        return false;
    }
    let at = |label: &str, left: f32, right: f32, top: f32, bottom: f32| {
        obs.words.iter().any(|w| (left..right).contains(&cx(w)) && (top..bottom).contains(&cy(w))
            && word_contains(w, label))
    };
    at("返回", 0., 0.26, 0.86, 1.) && at("详情", 0.34, 0.60, 0.86, 1.)
        && at("奖励", 0.70, 0.97, 0.02, 0.17)
        && at("奖励", 0.33, 0.64, 0.20, 0.35) && at("奖励", 0.64, 0.95, 0.20, 0.35)
        && (at("前进", 0., 0.32, 0.20, 0.38) || at("条件", 0., 0.32, 0.20, 0.38))
}

pub(crate) fn is_reward_track(obs: &Observation) -> bool {
    // This track has Y Details, not the old map's Y Current Location.
    // "机会交易" is also printed on its cards and is not an action here.
    if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels
        || !obs.popup_buttons.is_empty() || obs.probes.unlabelled_popup_button
        || obs.probes.dialog_panel_on_black || obs.probes.weekly_footer_unlabelled_button
        || !obs.contains_joined("奖励")
        || obs.contains_any(&["购买", "付款", "取消", "消耗", "前进步数", "当前位置", "活动中心奖励", "收件箱"])
        || crate::post_match::is_popup(obs)
    {
        return false;
    }
    let label_in = |label, x: std::ops::RangeInclusive<f32>, y: std::ops::RangeInclusive<f32>| {
        crate::perception::find_local_label(&obs.words, label, |w| {
            x.contains(&cx(w)) && y.contains(&cy(w))
        }).is_some()
    };
    // OCR often omits the controller glyph, or merges it into the label.
    if !["下一步", "下一步A", "下一步a"].iter().any(|label| {
        label_in(label, 0.80..=0.98, 0.87..=0.99)
    }) {
        return false;
    }
    if label_in("奖励", 0.70..=0.97, 0.02..=0.17) {
        return true;
    }
    if !label_in("详情", 0.34..=0.60, 0.88..=0.98) {
        return false;
    }
    // Card art, item names and the campaign title change each season.
    // Require two distinct progress columns, or one plus a task to its left.
    let progress = |left, right| obs.words.iter().any(|w| {
        (left..right).contains(&cx(w)) && (0.20..=0.35).contains(&cy(w))
            && word_contains(w, "奖励")
            && (word_contains(w, "格子") || word_contains(w, "距离")
                || word_contains(w, "还差") || word_contains(w, "剩余"))
    });
    let middle = progress(0.33, 0.64);
    let right = progress(0.64, 0.95);
    let task = obs.words.iter().any(|w| cx(w) < 0.32 && (0.20..=0.38).contains(&cy(w))
        && (word_contains(w, "前进") || word_contains(w, "条件")));
    (middle && right) || ((middle || right) && task)
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RewardTrackGate {
    fingerprint: Option<u64>,
    attempts: u8,
    last_press: Option<Instant>,
    previous_press: Option<Instant>,
}

fn reward_track_fingerprint(obs: &Observation) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut tokens: Vec<(u8, String)> = Vec::new();
    for w in &obs.words {
        if w.score.is_finite() && w.score < 0.55 {
            continue;
        }
        let norm = crate::ocr_norm::normalize_text(&w.text);
        if norm.is_empty() {
            continue;
        }
        let x = cx(w);
        let y = cy(w);
        let is_keyword = norm.contains("奖励") || norm.contains("格子") || norm.contains("距离")
            || norm.contains("还差") || norm.contains("剩余") || norm.contains("总积分")
            || norm.contains("下一步") || norm.contains("前进") || norm.contains("条件");
        let is_band_number = (0.18..=0.45).contains(&y)
            && norm.chars().any(|c| c.is_ascii_digit())
            && norm.chars().all(|c| c.is_ascii_digit() || matches!(c, ',' | '.' | '+' | '-' | '×' | 'x'));
        if is_keyword || is_band_number {
            let zone = if x < 0.33 { 0 } else if x < 0.66 { 1 } else { 2 };
            tokens.push((zone, norm));
        }
    }
    tokens.sort();
    tokens.dedup();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for item in tokens {
        item.hash(&mut hasher);
    }
    hasher.finish()
}

impl RewardTrackGate {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn pending_within(&self, window: Duration) -> bool {
        self.last_press.is_some_and(|at| at.elapsed() < window)
    }

    #[cfg(test)]
    pub(crate) fn rewind_last_press(&mut self, delta: Duration) {
        if let Some(at) = self.last_press.as_mut() {
            *at -= delta;
        }
    }

    pub(crate) fn reject_last(&mut self) {
        if self.last_press.is_some() {
            self.attempts = self.attempts.saturating_sub(1);
            self.last_press = self.previous_press.take();
        }
    }

    pub(crate) fn advance(
        &mut self,
        obs: &Observation,
        now: Instant,
        logs: &mut Vec<String>,
    ) -> Result<BotAction, &'static str> {
        let fp = reward_track_fingerprint(obs);
        if self.fingerprint != Some(fp) {
            self.fingerprint = Some(fp);
            self.attempts = 0;
            self.last_press = None;
            self.previous_press = None;
        }
        if self.last_press.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(2)) {
            return Ok(BotAction::Wait(220));
        }
        if self.attempts >= 3 {
            return Err("奖励进度页三次确认后仍未离开，已停止按键");
        }
        self.attempts = self.attempts.saturating_add(1);
        self.previous_press = self.last_press;
        self.last_press = Some(now);
        logs.push(format!("[赛后活动] 奖励进度页已核验，按 A 下一步（第 {} 次）", self.attempts));
        Ok(BotAction::Confirm)
    }
}

pub(crate) fn verified_activity_center_reward(obs: &Observation) -> bool {
    if !crate::screen_predicates::verified_footer_notice(obs)
        || !matches!(obs.popup_buttons.as_slice(), [ok] if ok.is_confirm && ok.label == "ok")
        || obs.contains_joined("取消")
    {
        return false;
    }
    let centered = |w: &crate::Word, lo: f32, hi: f32| {
        (0.34..=0.66).contains(&(w.x + w.w * 0.5))
            && (lo..=hi).contains(&(w.y + w.h * 0.5))
    };
    crate::perception::find_local_label(&obs.words, "活动中心奖励", |w| centered(w, 0.20, 0.33)).is_some()
        && obs.words.iter().any(|w| centered(w, 0.31, 0.44)
            && crate::ocr_norm::normalize_text(&w.text).contains("已发送至收件箱"))
}

/// Reuse the exact v3.2.0 weekly track classifier; only action routing is shared.
pub(crate) fn verified_campaign_progress(obs: &Observation) -> bool {
    obs.contains_joined("奖励")
        && obs.contains_joined("下一步")
        && crate::screen_predicates::is_weekly_reward_track(obs)
}

/// 赛后活动任务页界面类型（`PmScreen`，None = 非该模块界面）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PmScreen {
    /// 不是赛后活动任务页。
    None,
    /// 活动地图主界面（右上「奖励」、右下「下一步」、底部「X 详情 / Y 当前位置」）。
    Map,
    /// 「获取机会交易 ×1?」确认弹窗（覆盖在地图上）。
    Popup,
}

/// 活动列表 / 活动主页特征（卡片奖励栏印着「机会交易」）：弹窗只覆盖在
/// 活动地图上，这些页面出现候选词一律不是弹窗（C# `IsListOrHomePage`）。
fn is_list_or_home_page(obs: &Observation) -> bool {
    obs.contains_joined("结束倒数")
        || obs.contains_joined("结束到数")
        || obs.contains_joined("对阵AI")
        || obs.contains_joined("对阵玩家")
        || obs.contains_joined("活动设置")
        || obs.contains_joined("比赛计划")
        || obs.contains_joined("前往比赛")
}

/// 「机会交易」弹窗判定（C# `IsPopup`）：
/// 「前进步数」单独命中即可；「机会交易」须叠加「获取/消耗/取消」。
#[must_use]
pub fn is_popup(obs: &Observation) -> bool {
    let progress = obs.contains_joined("前进步数");
    let trade = obs.contains_joined("机会交易");
    if !progress && !trade {
        return false;
    }
    if is_list_or_home_page(obs) {
        return false;
    }
    if progress {
        return true;
    }
    obs.contains_joined("获取") || obs.contains_joined("消耗") || obs.contains_joined("取消")
}

/// 活动地图主界面（C# `IsMap`）：「当前位置」为全游戏唯一词（底部 Y 键说明），
/// 再叠加「下一步」或右上「奖励」任一固定元素。弹窗先行判定。
#[must_use]
pub fn is_map(obs: &Observation) -> bool {
    obs.contains_joined("当前位置")
        && (obs.contains_joined("下一步") || obs.contains_joined("奖励"))
}

/// 界面分类（C# `Classify`）：弹窗先于地图。
#[must_use]
pub fn classify(obs: &Observation) -> PmScreen {
    if is_popup(obs) {
        return PmScreen::Popup;
    }
    if is_map(obs) {
        return PmScreen::Map;
    }
    PmScreen::None
}

/// 读取左侧小图标旁的数字 = 本次可推进次数 x（C# `ReadAdvanceCount` 词路版）。
///
/// 先定位「总积分」行的纵坐标，取其上方 0.02~0.16 那一行的纯数字词
///（图标计数行）；找不到标签时退回固定区域（左上 x<0.35、y 0.17~0.34）。
/// O/0 归一，只接受 1~99；读不到返回 `None`（调用方保守直接退出）。
/// 词中心坐标：`Word.x/y` 是左上角，中心 = 左上 + 宽/高/2。
///
/// P2-5 第二遍：第一遍读不到时放宽位置窗重扫（锚点相对窗 0.20/0.00、固定窗
/// y 0.12~0.38、x<0.45）——数字词在但落在严格窗外时（总积分锚点抖动 /
/// 计数行偏高偏低 / 图标偏右）仍能读到。词路到此为止：数字整个并进图标、
/// 词里完全丢失时，只有 C# 那种裁切左上区（x 0.03..0.20、y 0.22..0.33）
/// 放大 8 倍重 OCR 才救得回来，那需要像素帧，`Observation` 里没有、
/// 引擎也不向场景传帧（`post_match::step` 只拿到 `&Observation`）。
#[must_use]
pub fn read_advance_count(obs: &Observation) -> Option<u32> {
    let total_y = obs.words.iter().find_map(|w| {
        let t: String = w.text.chars().filter(|c| !c.is_whitespace()).collect();
        if t.contains("总积分") {
            Some(w.y + w.h / 2.0)
        } else {
            None
        }
    });
    // 第一遍：严格窗（与 C# `ReadAdvanceCount` 同款）。
    if let Some(v) = scan_count_row(obs, total_y, 0.35, -0.16, -0.02, 0.17, 0.34) {
        return Some(v);
    }
    // 第二遍：放宽位置窗重扫。
    scan_count_row(obs, total_y, 0.45, -0.20, 0.0, 0.12, 0.38)
}

/// 在计数行区域里找纯数字词（取字高最大的一个；O/0 归一，只接受 1~99）。
/// 有「总积分」锚点时只看 `ty+anchor_lo .. ty+anchor_hi`，否则只看固定窗
/// `fixed_lo..=fixed_hi`；`x_max` 限左列。
fn scan_count_row(
    obs: &Observation,
    total_y: Option<f32>,
    x_max: f32,
    anchor_lo: f32,
    anchor_hi: f32,
    fixed_lo: f32,
    fixed_hi: f32,
) -> Option<u32> {
    let mut best: Option<u32> = None;
    let mut best_h = 0.0f32;
    for w in &obs.words {
        let cx = w.x + w.w / 2.0;
        if cx >= x_max {
            continue;
        }
        let cy = w.y + w.h / 2.0;
        if let Some(ty) = total_y {
            if cy <= ty + anchor_lo || cy >= ty + anchor_hi {
                continue;
            }
        } else if cy < fixed_lo || cy > fixed_hi {
            continue;
        }
        if let Some(v) = try_parse_count(&w.text) {
            if w.h > best_h {
                best_h = w.h;
                best = Some(v);
            }
        }
    }
    best
}

/// 从词文本提取 1~2 位纯数字（O/0 归一，忽略图标字符）。
fn try_parse_count(text: &str) -> Option<u32> {
    let t: String = text
        .to_uppercase()
        .replace('O', "0")
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect();
    if t.is_empty() || t.len() > 2 {
        return None;
    }
    let v: u32 = t.parse().ok()?;
    if (1..=99).contains(&v) {
        Some(v)
    } else {
        None
    }
}

/// 赛后活动任务状态机（跨帧，C# `PostMatchActivityController` 同款）。
#[derive(Debug, Default)]
pub struct PostMatchActivityController {
    phase: Phase,
    initial_count: u32,
    remaining: u32,
    steps: u32,
    popup_miss: u32,
    missing: u32,
    exit_retries: u32,
    exit_dumps: u32,
    y_pressed: bool,
    /// Advance 子状态：本轮 ↑ 已按出，下一拍按 A。
    advance_up_done: bool,
    /// AwaitPopup 子状态：弹窗 ↑ 已按出，下一拍按 A。
    popup_up_done: bool,
    popup_settle_polls: u8,
    /// Exit 子状态：→ 已按出，下一拍按 A。
    exit_up_done: bool,
    /// 是否正在处理该界面（供调用方日志/统计用）。
    active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Phase {
    #[default]
    Idle,
    /// 地图上等待执行下一次推进（首次先按一次 Y；子状态见 `advance_up`）。
    Advance,
    /// 已按 ↑+下一步，等待「机会交易」弹窗出现。
    AwaitPopup,
    /// A was proposed; keep map navigation paused until the popup actually leaves.
    AwaitPopupExit,
    /// 退出序列（→ 然后 下一步）尚待执行。
    Exit,
    /// 本轮退出动作已发出，等待离屏。
    Done,
}

impl PostMatchActivityController {
    /// 新建。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 复位。
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// 是否正在处理该界面。
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active
    }

/// 剩余推进次数（测试用）。
    #[must_use]
    pub fn remaining(&self) -> u32 {
        self.remaining
    }

    /// 每轮调用：命中活动地图/弹窗时执行一步并返回动作；
    /// 未命中时返回 `None`（屏幕消失 3 帧后自动复位）。
    /// 推进次数 x 只在首次进入地图时读一次。
    pub fn step(&mut self, obs: &Observation, auto_advance: bool) -> Option<BotAction> {
        let screen = classify(obs);
        if screen == PmScreen::None {
            if self.phase != Phase::Idle {
                self.missing += 1;
                if self.missing >= 3 {
                    self.reset();
                }
            }
            return None;
        }
        self.missing = 0;
        self.active = true;

        // ---- 新一轮：首次进入地图/弹窗 ----
        if self.phase == Phase::Idle {
            if screen == PmScreen::Popup {
                // 半途接管恰好落在弹窗上：当作需要清掉的弹窗处理，清完走退出。
                self.phase = Phase::AwaitPopup;
                // 子状态：本拍已按 ↑，下拍按 A（见 AwaitPopup 分支）。
                self.popup_up_done = true;
                return Some(BotAction::WaitAfter(Box::new(BotAction::DpadUp), 250));
            }
            if !auto_advance {
                self.phase = Phase::Exit;
                self.exit_up_done = false;
            } else {
                match read_advance_count(obs) {
                    Some(x) if x > 0 => {
                        self.initial_count = x;
                        self.remaining = x;
                        self.steps = 0;
                        self.popup_miss = 0;
                        self.exit_retries = 0;
                        self.y_pressed = false;
                        self.phase = Phase::Advance;
                        self.advance_up_done = false;
                    }
                    _ => {
                        // 读数失败（易误判项）：保守直接退出，绝不盲猜次数。
                        self.phase = Phase::Exit;
                        self.exit_up_done = false;
                    }
                }
            }
        }

        match self.phase {
            Phase::Advance => {
                if self.remaining > 0 && self.steps < self.initial_count + 2 {
                    self.popup_miss = 0;
                    if !self.y_pressed {
                        self.y_pressed = true;
                        return Some(BotAction::WaitAfter(Box::new(BotAction::PressY), 1500));
                    }
                    if !self.advance_up_done {
                        self.advance_up_done = true;
                        return Some(BotAction::WaitAfter(Box::new(BotAction::DpadUp), 250));
                    }
                    self.advance_up_done = false;
                    self.steps += 1;
                    self.phase = Phase::AwaitPopup;
                    self.popup_up_done = false;
                    return Some(BotAction::WaitAfter(Box::new(BotAction::Confirm), 2200));
                }
                self.phase = Phase::Exit;
                self.exit_up_done = false;
                self.exit_step()
            }
            Phase::AwaitPopup => {
                if screen == PmScreen::Popup {
                    if !self.popup_up_done {
                        self.popup_up_done = true;
                        return Some(BotAction::WaitAfter(Box::new(BotAction::DpadUp), 250));
                    }
                    self.popup_up_done = false;
                    self.phase = Phase::AwaitPopupExit;
                    self.popup_settle_polls = 0;
                    return Some(BotAction::WaitAfter(Box::new(BotAction::Confirm), 2200));
                }
                // 按了下一步却没等到弹窗（次数读多/该格无交易）：短暂重试后视为本步已消费。
                self.popup_miss += 1;
                if self.popup_miss <= 1 {
                    return Some(BotAction::Wait(1200));
                }
                self.remaining = self.remaining.saturating_sub(1);
                self.phase = Phase::Advance;
                self.advance_up_done = false;
                Some(BotAction::Wait(1000))
            }
            Phase::AwaitPopupExit => {
                if obs.evidence_stale || obs.mostly_black {
                    return Some(BotAction::Wait(500));
                }
                if screen == PmScreen::Popup {
                    self.popup_settle_polls = self.popup_settle_polls.saturating_add(1);
                    if self.popup_settle_polls == 4 || self.popup_settle_polls == 7 {
                        return Some(BotAction::Back.with_wait(1200));
                    }
                    if self.popup_settle_polls >= 10 {
                        self.reset();
                        return None;
                    }
                    return Some(BotAction::Wait(500));
                }
                if self.popup_settle_polls >= 4 {
                    // Returning after the one-shot B does not prove advancement.
                    self.phase = Phase::Exit;
                    self.exit_up_done = false;
                } else {
                    self.remaining = self.remaining.saturating_sub(1);
                    self.phase = Phase::Advance;
                    self.advance_up_done = false;
                }
                self.step(obs, auto_advance)
            }
            Phase::Exit => self.exit_step(),
            Phase::Done => {
                // 退出动作已发出：等待画面切走。长时间仍在地图重试退出。
                self.exit_retries += 1;
                if self.exit_retries > 6 {
                    self.exit_retries = 0;
                    if self.exit_dumps < 2 {
                        self.exit_dumps += 1;
                    }
                    self.phase = Phase::Exit;
                    self.exit_up_done = false;
                    return self.exit_step();
                }
                Some(BotAction::Wait(1500))
            }
            Phase::Idle => None,
        }
    }

    /// 退出序列：→ 然后 下一步（拆成两拍：右移 → 确认）。
    fn exit_step(&mut self) -> Option<BotAction> {
        if !self.exit_up_done {
            self.exit_up_done = true;
            return Some(BotAction::WaitAfter(Box::new(BotAction::DpadRight), 250));
        }
        self.exit_up_done = false;
        self.phase = Phase::Done;
        Some(BotAction::WaitAfter(Box::new(BotAction::Confirm), 2200))
    }
}

// ---------------------------------------------------------------------------
// 单测
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Word;

    fn w(text: &str, x: f32, y: f32) -> Word {
        Word {
            text: text.to_string(),
            x,
            y,
            w: 0.1,
            h: 0.03,
            score: 0.9,
        }
    }

    fn obs(words: Vec<Word>) -> Observation {
        Observation {
            words,
            ..Default::default()
        }
    }

    fn map_obs() -> Observation {
        obs(vec![
            w("当前位置", 0.5, 0.9),
            w("下一步", 0.85, 0.9),
            w("奖励", 0.85, 0.1),
        ])
    }

    fn popup_obs() -> Observation {
        obs(vec![
            w("前进步数", 0.5, 0.4),
            w("获取", 0.5, 0.6),
            w("取消", 0.6, 0.6),
        ])
    }

    #[test]
    fn classify_map_popup_and_list_veto() {
        assert_eq!(classify(&map_obs()), PmScreen::Map);
        assert_eq!(classify(&popup_obs()), PmScreen::Popup);
        // 活动列表页印着「机会交易」也不是弹窗。
        let list = obs(vec![
            w("机会交易", 0.5, 0.5),
            w("获取", 0.5, 0.6),
            w("对阵AI", 0.3, 0.3),
        ]);
        assert_eq!(classify(&list), PmScreen::None);
        // 只有「当前位置」没有下一步/奖励：不是地图。
        let bare = obs(vec![w("当前位置", 0.5, 0.9)]);
        assert_eq!(classify(&bare), PmScreen::None);
    }

    #[test]
    fn read_advance_count_from_total_row() {
        // 「总积分」行 y≈0.40，计数行在其上方 0.02~0.16（y≈0.30）。
        let o = obs(vec![
            w("总积分", 0.1, 0.40),
            w("3", 0.10, 0.30),
            w("其他", 0.5, 0.30),
        ]);
        assert_eq!(read_advance_count(&o), Some(3));
        // 无总积分行：退回固定区域 x<0.35、y 0.17~0.34。
        let o2 = obs(vec![w("5", 0.10, 0.25)]);
        assert_eq!(read_advance_count(&o2), Some(5));
        // 0 / 超范围不接受。
        let o3 = obs(vec![w("0", 0.10, 0.25)]);
        assert_eq!(read_advance_count(&o3), None);
        let o4 = obs(vec![w("123", 0.10, 0.25)]);
        assert_eq!(read_advance_count(&o4), None);
    }

    #[test]
    fn read_advance_count_loose_window_retry() {
        // P2-5 第二遍：无总积分锚点、计数词在严格窗外（y=0.15）→ 放宽窗读到。
        let o = obs(vec![w("4", 0.10, 0.15)]);
        assert_eq!(read_advance_count(&o), Some(4));
        // 图标偏右（cx=0.40）：严格窗 x<0.35 漏掉，放宽窗 x<0.45 读到。
        let o2 = obs(vec![w("6", 0.35, 0.25)]);
        assert_eq!(read_advance_count(&o2), Some(6));
        // 有锚点：计数行贴在总积分行正上方（ty-0.02 以内）也读到。
        let o3 = obs(vec![w("总积分", 0.1, 0.40), w("2", 0.10, 0.385)]);
        assert_eq!(read_advance_count(&o3), Some(2));
        // 放宽窗外仍读不到。
        let o4 = obs(vec![w("7", 0.10, 0.05)]);
        assert_eq!(read_advance_count(&o4), None);
    }

    #[test]
    fn controller_loose_count_advances() {
        // P2-5：计数词只在放宽窗里（y=0.15）也能推进，不再直接退出。
        let mut c = PostMatchActivityController::new();
        let mut map = map_obs();
        map.words.push(w("2", 0.10, 0.15));
        assert_eq!(
            c.step(&map, true),
            Some(BotAction::WaitAfter(Box::new(BotAction::PressY), 1500))
        );
        assert_eq!(c.remaining(), 2);
    }

    #[test]
    fn controller_auto_advance_full_cycle() {
        let mut c = PostMatchActivityController::new();
        // 地图 + 计数 2：首次 Y，↑，A → 等弹窗。
        let mut map = map_obs();
        map.words.push(w("2", 0.10, 0.25));
        map.words.push(w("总积分", 0.10, 0.40));
        assert_eq!(
            c.step(&map, true),
            Some(BotAction::WaitAfter(Box::new(BotAction::PressY), 1500))
        );
        assert_eq!(
            c.step(&map, true),
            Some(BotAction::WaitAfter(Box::new(BotAction::DpadUp), 250))
        );
        assert_eq!(
            c.step(&map, true),
            Some(BotAction::WaitAfter(Box::new(BotAction::Confirm), 2200))
        );
        // 弹窗：↑，A → 剩余 1。
        assert_eq!(
            c.step(&popup_obs(), true),
            Some(BotAction::WaitAfter(Box::new(BotAction::DpadUp), 250))
        );
        assert_eq!(
            c.step(&popup_obs(), true),
            Some(BotAction::WaitAfter(Box::new(BotAction::Confirm), 2200))
        );
        assert_eq!(c.remaining(), 2, "a proposed A is not evidence of advancement");
        for _ in 0..3 {
            assert_eq!(c.step(&popup_obs(), true), Some(BotAction::Wait(500)));
        }
        assert_eq!(c.remaining(), 2);
        // 第二轮：Y 不再按（仅一次），↑，A → 等弹窗；两次无弹窗 → 本步消费。
        assert_eq!(
            c.step(&map, true),
            Some(BotAction::WaitAfter(Box::new(BotAction::DpadUp), 250))
        );
        assert_eq!(c.remaining(), 1);
        assert_eq!(
            c.step(&map, true),
            Some(BotAction::WaitAfter(Box::new(BotAction::Confirm), 2200))
        );
        assert_eq!(c.step(&map, true), Some(BotAction::Wait(1200)));
        assert_eq!(c.step(&map, true), Some(BotAction::Wait(1000)));
        assert_eq!(c.remaining(), 0);
        // 剩余 0 → 退出：→，A。
        assert_eq!(
            c.step(&map, true),
            Some(BotAction::WaitAfter(Box::new(BotAction::DpadRight), 250))
        );
        assert_eq!(
            c.step(&map, true),
            Some(BotAction::WaitAfter(Box::new(BotAction::Confirm), 2200))
        );
        // Done：等画面切走。
        assert_eq!(c.step(&map, true), Some(BotAction::Wait(1500)));
    }

    #[test]
    fn controller_no_auto_advance_exits_directly() {
        let mut c = PostMatchActivityController::new();
        let map = map_obs();
        assert_eq!(
            c.step(&map, false),
            Some(BotAction::WaitAfter(Box::new(BotAction::DpadRight), 250))
        );
        assert_eq!(
            c.step(&map, false),
            Some(BotAction::WaitAfter(Box::new(BotAction::Confirm), 2200))
        );
    }

    #[test]
    fn controller_unreadable_count_exits_directly() {
        let mut c = PostMatchActivityController::new();
        let map = map_obs(); // 无计数词。
        assert_eq!(
            c.step(&map, true),
            Some(BotAction::WaitAfter(Box::new(BotAction::DpadRight), 250))
        );
    }

    #[test]
    fn controller_missing_three_frames_resets() {
        let mut c = PostMatchActivityController::new();
        let map = map_obs();
        assert!(c.step(&map, false).is_some());
        let empty = obs(vec![]);
        assert_eq!(c.step(&empty, false), None);
        assert_eq!(c.step(&empty, false), None);
        assert_eq!(c.step(&empty, false), None);
        assert!(!c.is_active());
        // 复位后重新进入地图：重新走退出序列。
        assert_eq!(
            c.step(&map, false),
            Some(BotAction::WaitAfter(Box::new(BotAction::DpadRight), 250))
        );
    }

    #[test]
    fn controller_popup_midway_clears_then_exits() {
        let mut c = PostMatchActivityController::new();
        assert_eq!(
            c.step(&popup_obs(), true),
            Some(BotAction::WaitAfter(Box::new(BotAction::DpadUp), 250))
        );
        assert_eq!(
            c.step(&popup_obs(), true),
            Some(BotAction::WaitAfter(Box::new(BotAction::Confirm), 2200))
        );
        // 清完弹窗 → 退出。
        assert_eq!(
            c.step(&map_obs(), true),
            Some(BotAction::WaitAfter(Box::new(BotAction::DpadRight), 250))
        );
    }

    #[test]
    fn reward_track_gate_separates_tracks_and_rolls_back_unsubmitted_confirm() {
        let mut gate = RewardTrackGate::default();
        let mut logs = Vec::new();
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);

        let track_a = obs(vec![w("奖励", 0.8, 0.08), w("剩余2格子", 0.4, 0.25), w("下一步", 0.9, 0.92)]);
        let track_b = obs(vec![w("奖励", 0.8, 0.08), w("剩余5格子", 0.4, 0.25), w("下一步", 0.9, 0.92)]);

        // First press then reject_last (unsubmitted): next immediate attempt is allowed and count stays 1.
        assert!(gate.advance(&track_a, at(0), &mut logs).unwrap().is_confirm());
        gate.reject_last();
        assert!(gate.advance(&track_a, at(100), &mut logs).unwrap().is_confirm());
        assert_eq!(gate.advance(&track_a, at(500), &mut logs).unwrap(), BotAction::Wait(220));
        assert!(gate.advance(&track_a, at(2200), &mut logs).unwrap().is_confirm());
        assert!(gate.advance(&track_a, at(4300), &mut logs).unwrap().is_confirm());
        assert!(gate.advance(&track_a, at(6400), &mut logs).is_err());

        // Distinct reward track immediately gets a fresh budget.
        assert!(gate.advance(&track_b, at(6500), &mut logs).unwrap().is_confirm());

        // Word-order swap and 1px jitter keep identical fingerprint.
        let j1 = obs(vec![w("奖励", 0.79, 0.08), w("下一步", 0.89, 0.92), w("2", 0.45, 0.25)]);
        let j2 = obs(vec![w("2", 0.46, 0.251), w("下一步", 0.90, 0.92), w("奖励", 0.80, 0.08)]);
        assert_eq!(reward_track_fingerprint(&j1), reward_track_fingerprint(&j2));

        // Split numeric count change produces distinct fingerprint.
        let j3 = obs(vec![w("奖励", 0.79, 0.08), w("下一步", 0.89, 0.92), w("5", 0.45, 0.25)]);
        assert_ne!(reward_track_fingerprint(&j1), reward_track_fingerprint(&j3));
    }
}
