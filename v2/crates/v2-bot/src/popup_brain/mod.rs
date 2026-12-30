//! 弹窗大脑：移植 C# `PopupBrain`（`Core/Bot/Match/PopupBrain.cs`，基线 main v1.2.3）。
//!
//! 决策是纯函数（只读 [`Observation`]，不碰手柄），便于离线单测。
//!
//! # 与 C# 版的对照
//!
//! 保留的决策点（词表与阈值与 C# 一致）：
//! - 按钮扫描：纵带 y 0.30~0.92、横带 x 0.10~0.90、字高 ≥ 0.022、
//!   词芯（去尾部数字残留后）≤ 6 字、按标签去重（只留字高最大的一枚）；
//! - 推进键词：确认/確定/确定/下一步/进行/进入/继续/领取/获取/覆盖/购买/使用/
//!   ok/yes/next/confirm；非推进键词：取消/返回/关闭/稍后/否/离开/退出/
//!   cancel/back/close/no；
//! - 单确认按钮 → [`BotAction::Confirm`]（2026-11-09 夜间事故帧
//!   「物品已送到收件箱 / OK」同款）；
//! - 单枚非推进键（如只读出「取消」）→ [`BotAction::Nothing`]，绝不当成单键
//!   确认弹窗直接按 A（C# `PopupAction::None`，交由调用方兜底）；
//! - 替换物品确认弹窗（标题含「覆盖」+ 屏上有「取消」）→ 上 ×1 再 A
//!   （C# `UpThenConfirm`；两拍由本大脑的待确认状态机拆成连续两轮）；
//! - 掉线重连弹窗（标题「重新连接/重新连线」+ 「重试」，弹窗带内整词，
//!   另有它弹窗反向证据与满屏词数闸）→ 挪一格到「重试」再 A；
//!   文字证据一票通过（[`ReconnectWatch`]）；
//! - 多按钮含取消类词 → **绝不盲快跳**：走 [`CONFIRM_ESCAPE_STREAK`]
//!   节奏（见 [`PopupBrain::decide`]）。
//!
//! # 像素路径（G14，依赖 G01）
//!
//! [`Observation::popup_buttons`] 由引擎每帧从 BGRA 帧算出
//! （[`PopupBrain::find_buttons_with_frame`]：按钮带亮度中位数
//! `BandLuma` + 青蓝填充占比 `AccentShare`）；无像素输入时
//! `popup_buttons` 为空，`decide` 走词路保守路径（多按钮含取消类词
//! 先 [`BotAction::Wait`]（2000ms），3 轮后试一次上移+A，
//! 30 轮后每 5 轮 B 逃生——绝不把 A 落在「取消/关闭」上）。
//!
//! 有像素时只按当前帧确认的推进焦点：
//! - 聚焦推进键（白底亮度 ≥120 且比次高亮 ≥40）→ 直接 A；
//! - 聚焦取消键 → 向推进键挪一格，下一帧重新核对；
//! - 浅色弹窗聚焦青蓝（`AccentShare` ≥0.35、其余 <0.175）→ 直接 A；
//! - 高光读不出 → 等待，不降级为盲按 A。
//!
//! 掉线弹窗版式兜底（`IsDialogPanelOnBlack`）也已接入：
//! 只有版式证据时连续 [`STRUCTURAL_CONFIRM_ROUNDS`]（2）轮成立才动手
//! （[`ReconnectWatch::observe_with_probes`]）。

use crate::{BotAction, Observation};

pub use crate::contracts::PopupButton;

/// HasConfirm 弹窗连续该轮数仍无进展时周期性按 B 逃生
/// （C# `MatchBrain.Types.ConfirmEscapeStreak`，正常奖励弹窗链 9+ 页远到不了该值）。
pub const CONFIRM_ESCAPE_STREAK: u32 = 30;

/// 多按钮取消类弹窗每轮的等待时长（未稳定弹窗 500ms 快速复核，不盲按）。
pub const MULTI_BUTTON_WAIT_MS: u64 = 500;
/// Ordinary, verified confirm buttons keep a fixed post-action dwell (700ms).
pub const ORDINARY_CONFIRM_WAIT_MS: u64 = 700;
pub(crate) const ORDINARY_CONFIRM_RETRY_WAIT_MS: u64 = 5000;

/// Short observation wait for a known dialog whose target is not yet verified.
pub(crate) const VERIFIED_POPUP_RECHECK_MS: u64 = 220;

/// 多按钮取消类弹窗连等这么多轮仍无进展，先试一次上移+A
///（C# 旧规则：取消类字眼一律先上移再 A；无像素帧认不出焦点，
/// 3 轮 Wait 后试一次是折中——盲按 A 之前先挪格，A 落在取消上的概率更低）。
pub const MULTI_BUTTON_TRY_UP_AFTER: u32 = 3;

/// 只有版式证据时要连续几轮都成立才动手（C# `StructuralConfirmRounds`）。
pub const STRUCTURAL_CONFIRM_ROUNDS: u32 = 2;

/// 聚焦按钮的亮度阈值（C# `FocusedButtonLuma` = 120：聚焦白底 230~255，
/// 未聚焦深色 <120；**未在真机帧上标定**）。
pub const FOCUSED_BUTTON_LUMA: i32 = 120;

/// 聚焦按钮与次高亮按钮的最小亮度差（C# `FocusedButtonGap` = 40；
/// **未在真机帧上标定**）。
pub const FOCUSED_GAP: i32 = 40;

const LEAGUE_POINTS_AWARD_TITLE: &str = "收到我的联赛积分";

/// 浅色弹窗聚焦青蓝的填充占比阈值（C# `FocusedAccentShare` = 0.35；
/// **未在真机帧上标定**）。
pub const FOCUSED_ACCENT_SHARE: f32 = 0.35;

/// 浅色弹窗其余按钮的青蓝占比上限（C# `OtherAccentShareMax` = 0.175；
/// **未在真机帧上标定**）。
pub const OTHER_ACCENT_SHARE_MAX: f32 = 0.175;

/// 掉线弹窗版式兜底的 OCR 词数上限（C# `StructuralMaxOcrWords`）。
pub const STRUCTURAL_MAX_OCR_WORDS: usize = 6;

/// 推进键词素（规范化 + 去尾部数字后整词比较）。
const CONFIRM_WORDS: &[&str] = &[
    "确认",
    "確定",
    "确定",
    "下一步",
    "进行",
    "进入",
    "继续",
    "领取",
    "获取",
    "覆盖",
    "购买",
    "使用",
    "ok",
    "yes",
    "next",
    "confirm",
];

/// 非推进键词素：命中这些一律视为「不该按的键」。
const CANCEL_WORDS: &[&str] = &[
    "取消", "返回", "关闭", "稍后", "否", "离开", "退出", "cancel", "back", "close", "no",
];

/// 按钮候选纵向带：按钮在屏幕中部偏下（底栏 B/A 提示在 y>0.92，排除掉；
/// 窗口模式下「活动奖励 / 收件箱」等底部居中 OK/确定 按钮中心可达 y≈0.93，仅居中确认放宽至 0.96）。
const MIN_BUTTON_Y: f32 = 0.30;
const MAX_BUTTON_Y: f32 = 0.92;
const CENTERED_CONFIRM_MAX_BUTTON_Y: f32 = 0.96;
/// 按钮候选横向带：按钮居中，左右边缘的「奖励/条件」面板词不算。
const MIN_BUTTON_X: f32 = 0.10;
const MAX_BUTTON_X: f32 = 0.90;
/// 按钮字高下限（实机按钮词 H≈0.026~0.05，正文 H≈0.02）。
const MIN_BUTTON_H: f32 = 0.022;
/// 按钮词长度上限（「取消比赛」「返回主页」这类正文短语不算按钮）。
const MAX_BUTTON_CHARS: usize = 6;

/// 弹窗文字所在的纵向带（弹窗盖黑整屏后只剩中央这几行字）。
const DIALOG_WORD_MIN_Y: f32 = 0.20;
const DIALOG_WORD_MAX_Y: f32 = 0.85;
/// 弹窗文字的横向带（面板居中；贴边的页眉/页脚词不算）。
const DIALOG_WORD_MIN_X: f32 = 0.18;
const DIALOG_WORD_MAX_X: f32 = 0.82;
/// 标题词长度上限（「要重新连接吗」7 字；整行页眉拼出来的是几十字，不是标题）。
const TITLE_MAX_CHARS: usize = 12;
/// 标题与「重试」之间的最大纵向距离（一枚弹窗的标题/按钮不会跨越半屏）。
const TITLE_RETRY_MAX_GAP: f32 = 0.45;

/// 别的弹窗的动作词（掉线弹窗只有「取消/返回/重试」，不含这些）。
const FOREIGN_DIALOG_WORDS: &[&str] = &[
    "单场",
    "连续比赛",
    "确定",
    "确认",
    "进入",
    "继续",
    "开始",
    "下一步",
    "退出",
    "结束",
    "领取",
    "获得",
    "购买",
    "关闭",
    "重来",
    "重新开始",
];
/// 别的弹窗的标题语义（掉线弹窗标题只有「重新连接/重新连线」）。
const FOREIGN_DIALOG_TITLES: &[&str] = &[
    "选择",
    "是否",
    "提示",
    "奖励",
    "失败",
    "成功",
    "注意",
    "请稍候",
];

/// 词块的规范化词芯：繁简归一、去空白与标点、去尾部数字残留（OCR 常把图标读进词尾，如「OK7」「确定2」）。
fn core(text: &str) -> String {
    let norm = crate::ocr_norm::normalize_text(text).to_lowercase();
    let end = norm.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    norm[..end].to_string()
}

/// 词块中心坐标（`Word.x/y` 是左上角，`w/h` 是归一化宽高）。
fn center(word: &crate::Word) -> (f32, f32) {
    (word.x + word.w / 2.0, word.y + word.h / 2.0)
}

/// 词块是否落在弹窗的文字带里（贴边的页眉/页脚、角落提示一律不算）。
fn in_dialog_band(word: &crate::Word) -> bool {
    let (cx, cy) = center(word);
    (DIALOG_WORD_MIN_Y..=DIALOG_WORD_MAX_Y).contains(&cy)
        && (DIALOG_WORD_MIN_X..=DIALOG_WORD_MAX_X).contains(&cx)
}

/// 弹窗大脑：有状态（待确认挪格 + 多按钮连轮计数），决策本身不碰手柄。
#[derive(Debug, Default)]
pub struct PopupBrain {
    /// 上一轮刚挪过格、等本轮按 A 的待确认（C# `UpThenConfirm` /
    /// `DownThenConfirm` 的两拍拆法：单轮只返回一个 [`BotAction`]）。
    pending: Option<Pending>,
    /// 多按钮取消类弹窗的当前签名（按钮标签按 y 排序后拼接）。
    multi_sig: String,
    /// 同一多按钮弹窗连续出现的轮数。
    multi_streak: u32,
    /// 当前多按钮弹窗是否已试过一次上移+A（每枚弹窗只试一次）。
    multi_tried_up: bool,
    /// 高光挪格尝试次数；达到上限后等待，保留 B 逃生节奏。
    reposition_attempts: u32,
    /// Confirmation budget for the current known foreground notice only.
    foreground_notice: Option<ForegroundNotice>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoticeKind {
    RatingSettlement,
    LeaguePointsAward,
    ItemExpired,
    ChallengeComplete,
    ChallengeFailed,
    SeasonEnd,
    InboxDelivery,
}

/// Compare central receipt lines, never the dimmed menu, button, OSD or countdown.
/// Keep only quantities explicitly tied to rewards, not generic changing counters.
pub(crate) fn receipt_text(obs: &Observation, title_y: f32, ok_y: f32) -> Option<String> {
    fn valid_quantity(number: &str) -> bool {
        let mut groups = number.split([',', '，']);
        let first = groups.next().unwrap_or_default();
        !first.is_empty() && (number == first || first.len() <= 3)
            && first.bytes().all(|b| b.is_ascii_digit())
            && groups.all(|g| g.len() == 3 && g.bytes().all(|b| b.is_ascii_digit()))
    }
    if !title_y.is_finite() || !ok_y.is_finite() || title_y >= ok_y { return None; }
    let mut body = String::new();
    let mut rows = 0;
    for line in crate::perception::grouped_lines(&obs.words) {
        let mut raw = String::new();
        for w in line {
            let (x, y) = center(w);
            if !(0.32..=0.68).contains(&x) || y <= title_y + 0.035 || y + 0.043 >= ok_y { continue; }
            if !y.is_finite() || !(0.90..=1.0).contains(&w.score) { return None; }
            raw.push_str(&w.text);
        }
        if raw.is_empty() { continue; }
        // A change in digit width is an OCR variation, not another receipt.
        if raw.contains(['０','１','２','３','４','５','６','７','８','９']) {
            raw = raw.chars().map(|c| match c {
                '０'..='９' => char::from(b'0' + (c as u32 - '０' as u32) as u8),
                _ => c,
            }).collect();
        }
        let mut text = crate::ocr_norm::normalize_text(&raw).to_lowercase();
        // A pure suffix amount ("5 GP") is also a receipt. Canonicalize both
        // word orders so moving the same label cannot shorten the retry timer.
        if text.strip_suffix("gp").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
            let row = raw.trim();
            let Some(number) = row.get(..row.len().saturating_sub(2)).map(str::trim) else { continue; };
            if !valid_quantity(number) { continue; }
            text = format!("gp{}", &text[..text.len()-2]);
            raw = format!("GP {number}");
        }
        if text.contains("倒计时") || text.contains("剩余时间") { continue; }
        // EXP and coins switch order across reward cards. Only an exact
        // quantity can distinguish these cards. "Expires 12" is not EXP.
        let mut card_amount = false;
        if text.contains("金币") || text.contains("exp") {
            let row = raw.trim().to_ascii_lowercase();
            for unit in ["金币", "exp"] {
                let number = row.strip_prefix(unit).map(|s| {
                    let s = s.trim();
                    s.strip_prefix([':', '：']).unwrap_or(s).trim()
                }).or_else(|| row.strip_suffix(unit).map(str::trim));
                if let Some(number) = number.filter(|n| valid_quantity(n)) {
                    text = format!("{unit}{}", number.replace([',', '，'], ""));
                    card_amount = true;
                    break;
                }
            }
            if !card_amount && text.chars().any(|c| c.is_ascii_digit()) { continue; }
        }
        let amount = (card_amount || ["积分", "经验值", "gp", "代币", "奖励数量"].iter().any(|unit| text.contains(unit)))
            && !text.contains("还差") && !text.contains("剩余");
        // A labelled quantity can have a colon. Keep clocks and ambiguous
        // counters out of the receipt, even when another word mentions GP.
        if !card_amount && raw.contains([':', '：']) {
            let mut parts = raw.split([':', '：']);
            let label = parts.next()?.trim();
            let number = parts.next()?.trim();
            // Reject split clocks and broken thousands separators (e.g. 1,00).
            if !amount || !matches!(label, "积分" | "经验值" | "GP" | "gp" | "代币" | "奖励数量")
                || parts.next().is_some() || !valid_quantity(number) {
                continue;
            }
        } else if text.strip_prefix("gp").is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit())) {
            // Normalization would otherwise turn a clock or bad separator into a new reward.
            let raw = raw.trim_start();
            if !raw.get(..2).is_some_and(|prefix| prefix.eq_ignore_ascii_case("gp"))
                || !valid_quantity(raw[2..].trim()) { continue; }
        }
        // A bare number can be a timer or an animated background. For short
        // labelled GP rows keep the amount even when OCR split the label.
        let short_gp = text.strip_prefix("gp").is_some_and(|s| {
            !s.is_empty() && s.len() <= 9 && s.bytes().all(|c| c.is_ascii_digit())
        });
        let value: String = text.chars()
            .filter(|c| c.is_alphabetic() || (amount && c.is_ascii_digit())).take(64).collect();
        if !short_gp && !card_amount && value.chars().count() < 4 { continue; }
        rows += 1;
        if rows > 4 { return None; }
        body.push('|');
        body.push_str(&value);
    }
    (rows > 0).then(|| format!("{rows}{body}"))
}

// A missing or extra OCR line does not prove a different receipt.
pub(crate) fn distinct_receipt(a: &str, b: &str) -> bool {
    a.as_bytes().first() == b.as_bytes().first() && a != b
}

#[derive(Debug)]
struct ForegroundNotice {
    // Restore the previous accepted receipt only if the key never reached the sink.
    reserved: Option<(Option<std::time::Instant>, Option<String>)>,
    waiting: &'static str,
    body: Option<String>,
    candidate: Option<String>,
    kind: NoticeKind,
    last_ok_y: Option<f32>,
    refreshed: bool,
    first_seen: std::time::Instant,
    confirmed_at: Option<std::time::Instant>,
    confirms: u8,
}

impl ForegroundNotice {
    fn limit(&self) -> u8 {
        if self.kind == NoticeKind::ItemExpired { 2 } else { 3 }
    }

    fn expired(&self) -> bool {
        self.first_seen.elapsed() >= std::time::Duration::from_secs(12)
    }

    fn can_submit(&self, pixels: bool) -> bool {
        if self.expired() || self.confirms >= self.limit() { return false; }
        let delay = if self.kind == NoticeKind::ItemExpired { ORDINARY_CONFIRM_WAIT_MS } else { 2000 };
        self.confirmed_at.is_none_or(|at| pixels && at.elapsed() >= std::time::Duration::from_millis(delay))
    }

    // Do not hand a still-visible OK to the ordinary dialog path when only
    // its title drops out. A different title or destination releases it.
    fn missing_title(&self, obs: &Observation) -> bool {
        let [ok] = obs.popup_buttons.as_slice() else { return false; };
        ok.label == "ok" && ok.is_confirm && (0.35..=0.65).contains(&ok.center_x)
            && self.last_ok_y.is_some_and(|y| (y - ok.center_y).abs() <= 0.06)
            && !obs.words.iter().any(|w| {
                let (x, y) = center(w);
                (0.28..=0.72).contains(&x) && y + 0.05 < ok.center_y
                    && w.text.chars().count() >= 4 && !w.text.contains("获取新物品")
                    && !(self.kind == NoticeKind::SeasonEnd
                        && (core(&w.text) == "赛季结束" || PopupBrain::season_body_line(w, ok.center_y)))
                    && !(self.kind == NoticeKind::ChallengeComplete && core(&w.text) == "新的挑战出炉")
                    && !(self.kind == NoticeKind::ChallengeFailed && PopupBrain::in_challenge_body(w, 0.47, ok.center_y))
            })
    }

    fn new(kind: NoticeKind) -> Self {
        Self { reserved: None, waiting: "", kind, body: None, candidate: None, last_ok_y: None, refreshed: false, first_seen: std::time::Instant::now(), confirmed_at: None, confirms: 0 }
    }
}

/// 待确认的种类：下一轮同一弹窗仍在就按 A，否则丢弃。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pending {
    /// 替换弹窗（按钮常漏读「覆盖」）：按标题是否仍在核对。
    Replace(Vec<String>),
    /// 仅文字路径的既有上移兜底，按弹窗签名核对。
    TextOnlyMultiUp(Vec<String>),
}

impl PopupBrain {
    /// 新建（无状态）。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 清掉全部内部状态（换局 / 重新开始挂机时调用，别让上一局的证据串场）。
    pub fn reset(&mut self) {
        self.clear_regular_dialog();
        self.foreground_notice = None;
    }

    /// A recognized non-dialog screen ends an ordinary popup sequence.
    pub(crate) fn clear_regular_dialog(&mut self) {
        self.pending = None;
        self.reset_multi();
    }

    pub(crate) fn clear_foreground_notice(&mut self) {
        self.foreground_notice = None;
    }

    /// 当前多按钮取消类弹窗已连续出现的轮数（测试与日志用）。
    #[must_use]
    pub const fn multi_streak(&self) -> u32 {
        self.multi_streak
    }

    /// 找弹窗上的按钮：按标签去重，同一标签只留字高最大的一枚
    /// （OCR 常把同一按钮读成两枚），按 y 排序。
    #[must_use]
    pub fn find_buttons(obs: &Observation) -> Vec<PopupButton> {
        let mut map: Vec<PopupButton> = Vec::new();
        let merged = obs.merged_words();
        for w in obs.words.iter().chain(merged.iter()) {
            let (cx, cy) = center(w);
            if cy < MIN_BUTTON_Y || cy > CENTERED_CONFIRM_MAX_BUTTON_Y {
                continue;
            }
            if !(MIN_BUTTON_X..=MAX_BUTTON_X).contains(&cx) {
                continue;
            }
            if w.h < MIN_BUTTON_H {
                continue;
            }
            let mut c = core(&w.text);
            if c == "0k" { c = "ok".into(); }
            if c.is_empty() || c.chars().count() > MAX_BUTTON_CHARS {
                continue;
            }
            // Bottom-right advance footer ("下一步" / "继续" / "Next" / "Continue")
            // is owned by next_footer / is_reward_track / MatchBrain, never popup_buttons.
            if cx >= 0.78
                && cy > 0.84
                && matches!(c.as_str(), "下一步" | "继续" | "繼續" | "next" | "continue")
            {
                continue;
            }
            // Exclude the settings panel's B 完成 footer.
            let is_confirm = (c == "完成" && (0.37..=0.63).contains(&cx) && (0.45..=0.81).contains(&cy))
                || CONFIRM_WORDS.contains(&c.as_str())
                || (c == "重试" && find_title_word(obs).is_some() && in_dialog_band(w));
            let is_cancel = CANCEL_WORDS.contains(&c.as_str());
            if !is_confirm && !is_cancel {
                continue;
            }
            let allow_centered_bottom = is_confirm && (0.30..=0.70).contains(&cx);
            if cy > MAX_BUTTON_Y && !allow_centered_bottom {
                continue;
            }
            let hit = PopupButton {
                label: c,
                is_confirm,
                center_x: cx,
                center_y: cy,
                w: w.w,
                h: w.h,
                luma: -1,
                accent: 0.0,
            };
            match map.iter_mut().find(|b| b.label == hit.label) {
                Some(exist) => {
                    if exist.h < hit.h {
                        *exist = hit;
                    }
                }
                None => map.push(hit),
            }
        }
        if obs.probes.dialog_panel_on_black {
            let in_centered_modal = |b: &PopupButton| {
                (0.22..=0.78).contains(&b.center_x) && (0.32..=0.82).contains(&b.center_y)
            };
            if map.iter().any(in_centered_modal) {
                map.retain(|b| b.is_confirm || in_centered_modal(b));
            }
        }
        map.sort_by(|a, b| a.center_y.total_cmp(&b.center_y));
        map
    }

    /// 找弹窗上的按钮并用像素帧补亮度/青蓝探针（G14，引擎 `observe()` 调用）。
    /// 无像素输入时等价于 [`PopupBrain::find_buttons`]（`luma` = -1）。
    #[must_use]
    pub fn find_buttons_with_frame(
        obs: &Observation,
        frame: &v2_vision::Frame,
    ) -> Vec<PopupButton> {
        let mut buttons = Self::find_buttons(obs);
        for b in &mut buttons {
            let word = crate::Word {
                text: b.label.clone(),
                x: b.center_x - b.w.max(0.02) / 2.0,
                y: b.center_y - b.h / 2.0,
                w: b.w.max(0.02),
                h: b.h,
                score: 0.0,
            };
            b.luma = crate::probes::band_luma(frame, &word);
            b.accent = crate::probes::accent_share(frame, &word);
        }
        buttons
    }

    /// Refresh OCR button labels and the independent missing-button cue on the same frame.
    pub(crate) fn observe_buttons(obs: &mut Observation, frame: &v2_vision::Frame) {
        let buttons = Self::find_buttons_with_frame(obs, frame);
        obs.probes.unlabelled_popup_button = !obs.evidence_stale && !obs.mostly_black
            && buttons.len() == 1 && buttons[0].is_confirm
            && crate::probes::popup_has_unlabelled_button(frame, buttons[0].center_x, buttons[0].center_y);
        obs.probes.weekly_footer_unlabelled_button = !obs.evidence_stale && !obs.mostly_black
            && matches!(buttons.as_slice(), [button] if button.is_confirm
                && (0.43..=0.57).contains(&button.center_x)
                && crate::probes::weekly_footer_has_unlabelled_button(frame, button.center_x, button.center_y));
        obs.popup_buttons = buttons;
    }

    /// 高光聚焦的那枚按钮（C# `PopupBrain.Focused`）：
    /// 亮度最高的那枚 ≥ [`FOCUSED_BUTTON_LUMA`]（120）且比次高亮
    /// 高 ≥ [`FOCUSED_GAP`]（40）；否则 `None`（高光读不出）。
    #[must_use]
    pub fn focused_button(buttons: &[PopupButton]) -> Option<&PopupButton> {
        let mut best: Option<&PopupButton> = None;
        let mut second = -1i32;
        for b in buttons {
            if b.luma < 0 {
                continue;
            }
            match best {
                None => best = Some(b),
                Some(cur) => {
                    if b.luma > cur.luma {
                        second = cur.luma;
                        best = Some(b);
                    } else if b.luma > second {
                        second = b.luma;
                    }
                }
            }
        }
        let best = best?;
        if (best.luma >= FOCUSED_BUTTON_LUMA && second < FOCUSED_BUTTON_LUMA)
            || (best.luma - second >= FOCUSED_GAP)
        {
            Some(best)
        } else {
            None
        }
    }

    /// 浅色弹窗的青蓝聚焦按钮（C# `FocusedAccent`）：至少 2 枚有效按钮且全员 luma ≥ 120，
    /// 恰有 1 枚按钮 `accent` ≥ 0.35（可为确认或取消）且其余按钮均 luma ≥ 200 且 `accent` < 0.175。
    #[must_use]
    pub fn accent_focused_button(buttons: &[PopupButton]) -> Option<&PopupButton> {
        if buttons.len() < 2 || !buttons.iter().all(|b| b.luma >= FOCUSED_BUTTON_LUMA) {
            return None;
        }
        let lit: Vec<&PopupButton> = buttons
            .iter()
            .filter(|b| b.accent >= FOCUSED_ACCENT_SHARE)
            .collect();
        if lit.len() != 1 {
            return None;
        }
        let best = lit[0];
        let others_ok = buttons
            .iter()
            .filter(|b| !std::ptr::eq(*b, best))
            .all(|b| b.luma >= 200 && b.accent < OTHER_ACCENT_SHARE_MAX);
        if others_ok {
            Some(best)
        } else {
            None
        }
    }

    /// 按钮列表的可读摘要（日志用，与 C# `Describe` 同格式）。
    #[must_use]
    pub fn describe(buttons: &[PopupButton]) -> String {
        buttons
            .iter()
            .map(|b| {
                format!(
                    "{}{}@y{:.2}",
                    b.label,
                    if b.is_confirm { "·推进" } else { "·取消" },
                    b.center_y
                )
            })
            .collect::<Vec<_>>()
            .join(" / ")
    }

    /// 是不是「要覆盖目前的物品吗？」这类替换确认弹窗。
    /// 收紧的三条闸（C# `IsReplaceDialog`）：① 词必须落在弹窗文字带内；
    /// ② 同屏必须读到「取消」按钮词；③ 词必须是这句标题的说法
    /// （含 目前/物品/吗）或按钮整词「覆盖」，单看「覆盖」二字不算。
    #[must_use]
    pub fn is_replace_dialog(obs: &Observation) -> bool {
        if !obs.contains_joined("取消") {
            return false;
        }
        let merged = obs.merged_words();
        for w in obs.words.iter().chain(merged.iter()) {
            if !in_dialog_band(w) {
                continue;
            }
            let t = core(&w.text);
            if t.is_empty() || t.chars().count() > TITLE_MAX_CHARS {
                continue;
            }
            if !t.contains("覆盖") {
                continue;
            }
            if t.contains("目前") || t.contains("物品") || t.contains('吗') || t == "覆盖" {
                return true;
            }
        }
        false
    }

    /// 是不是掉线重连弹窗（文字证据：弹窗带里的标题整词 + 「重试」整词）。
    #[must_use]
    pub fn is_reconnect_dialog(obs: &Observation) -> bool {
        let title = find_title_word(obs);
        let retry = title.as_ref().and_then(|_| find_retry_word(obs));
        if let (Some(t), Some(r)) = (title, retry) {
            if (t.1 - r.1).abs() <= TITLE_RETRY_MAX_GAP {
                return true;
            }
        }
        // 读到了别的弹窗的字：这是场景层该处理的弹窗，不是掉线弹窗。
        if looks_like_other_dialog(obs) {
            return false;
        }
        // 满屏字却没读出「标题 + 重试」：画面还完整，不是盖黑整屏的系统弹窗。
        if obs.word_count() > STRUCTURAL_MAX_OCR_WORDS {
            return false;
        }
        // 无像素帧：版式兜底（黑底居中面板）无法判定。
        false
    }

    /// Ordinary controls only. A direction never queues a later confirmation.
    pub(crate) fn ordinary_choice(obs: &Observation, buttons: &[PopupButton], require_pair: bool) -> BotAction {
        let wait = BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
        if obs.evidence_stale || obs.mostly_black || obs.probes.unlabelled_popup_button
            || obs.probes.weekly_footer_unlabelled_button { return wait; }
        match buttons {
            [only] if only.is_confirm && !require_pair && !obs.contains_joined("取消") => BotAction::Confirm,
            [a, b] if a.is_confirm != b.is_confirm => {
                let (target, other) = if a.is_confirm { (a, b) } else { (b, a) };
                Self::decide_verified_pair(obs, &target.label, &other.label, 0)
            }
            [_, _, ..] if buttons.iter().all(|b| b.luma >= 0) => {
                let focus = Self::accent_focused_button(buttons).or_else(|| Self::focused_button(buttons));
                if focus.is_some_and(|b| b.is_confirm) { BotAction::Confirm }
                else if buttons.iter().filter(|b| b.is_confirm).count() == 1 {
                    Self::decide_verified_replay_dialog(obs)
                } else { wait }
            }
            _ => wait,
        }
    }

    /// 双按钮回放框只在本帧确认焦点后发 A；模糊时不走通用盲确认兜底。
    pub(crate) fn decide_verified_replay_dialog(obs: &Observation) -> BotAction {
        let buttons = &obs.popup_buttons;
        if buttons.len() < 2 || buttons.iter().any(|button| button.luma < 0) {
            return BotAction::Wait(MULTI_BUTTON_WAIT_MS);
        }
        let mut confirmations = buttons.iter().filter(|button| button.is_confirm);
        let Some(target) = confirmations.next() else {
            return BotAction::Wait(MULTI_BUTTON_WAIT_MS);
        };
        if confirmations.next().is_some() {
            return BotAction::Wait(MULTI_BUTTON_WAIT_MS);
        }
        let focused =
            Self::accent_focused_button(buttons).or_else(|| Self::focused_button(buttons));
        if focused.is_some_and(|button| button.is_confirm) {
            return BotAction::Confirm.with_wait(ORDINARY_CONFIRM_WAIT_MS);
        }
        // 焦点在别的按钮时，先挪格；下一帧重新确认，不排队 A。
        if let Some(from) = focused {
            let dx = target.center_x - from.center_x;
            let dy = target.center_y - from.center_y;
            if dx.abs().max(dy.abs()) < 0.02 {
                return BotAction::Wait(MULTI_BUTTON_WAIT_MS);
            }
            let direction = if dx.abs() > dy.abs() {
                if dx > 0.0 {
                    BotAction::DpadRight
                } else {
                    BotAction::DpadLeft
                }
            } else if dy > 0.0 {
                BotAction::DpadDown
            } else {
                BotAction::DpadUp
            };
            return direction.with_wait(250);
        }
        BotAction::Wait(MULTI_BUTTON_WAIT_MS)
    }

    /// 弹窗决策：单按钮 → A；多按钮含取消类词 → 有像素时走高光判据
    /// （G14），无像素时走 Wait 节奏（见模块文档）；
    /// 认不出按钮 → [`BotAction::Nothing`]（调用方按原逻辑处理）。
    pub fn decide(&mut self, obs: &Observation) -> BotAction {
        self.decide_with_buttons(obs, &Self::button_candidates(obs))
    }

    /// Use the same-frame pixel-enriched buttons when available. Text-only
    /// observations still use the same OCR word extraction as before.
    pub(crate) fn button_candidates(obs: &Observation) -> std::borrow::Cow<'_, [PopupButton]> {
        if obs.popup_buttons.is_empty() {
            std::borrow::Cow::Owned(Self::find_buttons(obs))
        } else {
            std::borrow::Cow::Borrowed(&obs.popup_buttons)
        }
    }

    pub(crate) fn decide_with_buttons(&mut self, obs: &Observation, buttons: &[PopupButton]) -> BotAction {
        if obs.evidence_stale || obs.mostly_black {
            self.clear_regular_dialog();
            return BotAction::Wait(MULTI_BUTTON_WAIT_MS);
        }
        let sig = buttons
            .iter()
            .map(|b| b.label.as_str())
            .collect::<Vec<_>>()
            .join("|");

        let has_pixels = obs.probes.has_pixels || buttons.iter().any(|b| b.luma >= 0);
        let has_confirm = buttons.iter().any(|b| b.is_confirm);
        let has_cancel = buttons.iter().any(|b| !b.is_confirm);
        let replace_dialog = Self::is_replace_dialog(obs);
        let mut dialog_text = std::cell::OnceCell::new();
        // A pending confirmation belongs to this modal, not just these labels.
        if let Some(pending) = self.pending.take() {
            let now = dialog_text.get_or_init(|| crate::match_brain::MatchBrain::dialog_sequence_text(obs));
            match pending {
                Pending::Replace(before) if replace_dialog && before == *now => {
                    return BotAction::Confirm;
                }
                Pending::TextOnlyMultiUp(before)
                    if !has_pixels && has_confirm && has_cancel && before == *now
                        && sig == self.multi_sig && !self.multi_sig.is_empty() =>
                {
                    return BotAction::Confirm.with_wait(ORDINARY_CONFIRM_WAIT_MS);
                }
                _ => self.reset_multi(),
            }
        }

        // 替换物品确认弹窗：版式固定（覆盖在上、取消在下），不靠按钮 OCR，
        // 只认标题里的「覆盖」→ 上 ×1 再 A。
        if replace_dialog {
            let identity = dialog_text.take()
                .unwrap_or_else(|| crate::match_brain::MatchBrain::dialog_sequence_text(obs));
            if !identity.is_empty() {
                self.pending = Some(Pending::Replace(identity));
            }
            self.reset_multi();
            return BotAction::DpadUp;
        }

        if buttons.is_empty() {
            self.reset_multi();
            return BotAction::Nothing;
        }
        if buttons.len() == 1 {
            self.reset_multi();
            if buttons[0].is_confirm {
                if obs.probes.unlabelled_popup_button {
                    // One OCR label is not proof of one button. Don't enqueue A
                    // or B until current-frame evidence identifies the choices.
                    return BotAction::Wait(MULTI_BUTTON_WAIT_MS);
                }
                return BotAction::Confirm.with_wait(ORDINARY_CONFIRM_WAIT_MS);
            }
            // 仅识别到非推进键（疑似双按钮漏读推进词），绝不盲按 A。
            return BotAction::Nothing;
        }

        if !has_cancel {
            // 全是推进键：没有按错的风险，直接 A。
            self.reset_multi();
            return BotAction::Confirm.with_wait(ORDINARY_CONFIRM_WAIT_MS);
        }
        // 同一弹窗连轮计数：放到像素分支前累计，保证像素路径卡死时也能触发 30 轮 Back 逃生。
        if sig == self.multi_sig {
            self.multi_streak += 1;
        } else {
            self.multi_sig = sig;
            self.multi_streak = 1;
            self.multi_tried_up = false;
            self.reposition_attempts = 0;
        }
        if self.multi_streak >= CONFIRM_ESCAPE_STREAK
            && (self.multi_streak - CONFIRM_ESCAPE_STREAK).is_multiple_of(5)
        {
            // C# `PeriodicBackAction`：B 逃生后等 2400ms。
            return BotAction::Back.with_wait(2400);
        }
        // A real frame must verify the confirm focus. Repositioning never queues A.
        if has_pixels {
            self.multi_tried_up = true;
            if has_confirm && buttons.iter().all(|button| button.luma >= 0) {
                let focused =
                    Self::accent_focused_button(buttons).or_else(|| Self::focused_button(buttons));
                if focused.is_some_and(|button| button.is_confirm) {
                    self.reset_multi();
                    return BotAction::Confirm.with_wait(ORDINARY_CONFIRM_WAIT_MS);
                }
                if let (Some(from), Some(target)) = (focused, buttons.iter().find(|b| b.is_confirm)) {
                    let dx = target.center_x - from.center_x;
                    let dy = target.center_y - from.center_y;
                    if self.reposition_attempts < 2 && dx.abs().max(dy.abs()) >= 0.02 {
                        self.reposition_attempts += 1;
                        let direction = if dx.abs() > dy.abs() {
                            if dx > 0.0 { BotAction::DpadRight } else { BotAction::DpadLeft }
                        } else if dy > 0.0 {
                            BotAction::DpadDown
                        } else {
                            BotAction::DpadUp
                        };
                        return direction.with_wait(250);
                    }
                }
            }
            return BotAction::Wait(MULTI_BUTTON_WAIT_MS);
        }
        // 多按钮含取消类词：无像素帧认不出焦点，绝不盲快跳。
        // 先等 `MULTI_BUTTON_TRY_UP_AFTER` 轮，再试一次上移+A；无效则继续等，
        // 到 CONFIRM_ESCAPE_STREAK 仍无进展 → 每 5 轮 B 逃生（见上方检查）。
        if has_confirm && !self.multi_tried_up && self.multi_streak > MULTI_BUTTON_TRY_UP_AFTER {
            let identity = dialog_text.take()
                .unwrap_or_else(|| crate::match_brain::MatchBrain::dialog_sequence_text(obs));
            if !identity.is_empty() {
                self.multi_tried_up = true;
                self.pending = Some(Pending::TextOnlyMultiUp(identity));
                return BotAction::DpadUp.with_wait(250);
            }
        }
        BotAction::Wait(MULTI_BUTTON_WAIT_MS)
    }

    pub(crate) fn foreground_notice_pending(&self) -> bool {
        self.foreground_notice.is_some()
    }

    pub(crate) fn finish_notice_input(&mut self, submitted: bool) {
        let Some(n) = self.foreground_notice.as_mut() else { return; };
        if let Some((time, body)) = n.reserved.take() {
            if !submitted {
                n.confirmed_at = time;
                n.body = body;
                n.confirms = n.confirms.saturating_sub(1);
                n.waiting = "确认未送到手柄，等待新画面复核";
            }
        }
    }

    pub(crate) fn notice_wait(&self) -> &'static str {
        self.foreground_notice.as_ref().map_or("", |n| n.waiting)
    }

    pub(crate) fn take_notice_refresh(&mut self) -> bool {
        let Some(n) = self.foreground_notice.as_mut() else { return false; };
        let delay = if n.confirms == 0 { 2 } else { 4 };
        if n.refreshed || n.first_seen.elapsed() < std::time::Duration::from_secs(delay) || n.expired() {
            return false;
        }
        n.refreshed = true;
        true
    }

    pub(crate) fn notice_status(&self) -> Option<(&'static str, u8, u8, bool)> {
        let notice = self.foreground_notice.as_ref()?;
        let title = match notice.kind {
            NoticeKind::LeaguePointsAward => "收到我的联赛积分",
            NoticeKind::ChallengeComplete => "挑战已完成",
            NoticeKind::ChallengeFailed => "挑战失败",
            NoticeKind::SeasonEnd => "赛季结束",
            NoticeKind::InboxDelivery => "物品已送到收件箱",
            NoticeKind::ItemExpired => "物品已过期",
            NoticeKind::RatingSettlement => "实力评分结算",
        };
        Some((title, notice.confirms, notice.limit(), notice.expired()))
    }

    /// Exact single-button overlays own input before the background can move.
    pub(crate) fn arbitrate_foreground_notice(
        &mut self,
        obs: &Observation,
        fresh_ocr: bool,
        allow_league_points: bool,
        allow_white_rating: bool,
    ) -> Option<BotAction> {
        self.arbitrate_notice_scoped(obs, fresh_ocr, allow_league_points, allow_white_rating, false)
    }

    // Stud navigation may dismiss only the two exact league challenge receipts.
    pub(crate) fn arbitrate_challenge_notice(&mut self, obs: &Observation, fresh_ocr: bool) -> Option<BotAction> {
        self.arbitrate_notice_scoped(obs, fresh_ocr, true, false, true)
    }

    fn arbitrate_notice_scoped(&mut self, obs: &Observation, fresh_ocr: bool,
        allow_league_points: bool, allow_white_rating: bool, challenge_only: bool,
    ) -> Option<BotAction> {
        let wait = BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
        if obs.evidence_stale || obs.mostly_black || !fresh_ocr {
            if let Some(n) = self.foreground_notice.as_mut() { n.candidate = None; }
            return self.foreground_notice_pending().then_some(wait);
        }
        let white_rating = allow_white_rating && Self::has_white_rating_ok(obs);
        // A dim/fading rating receipt still owns this frame, but cannot
        // authorize A until the current OK is actually bright.
        let rating_layout = if allow_white_rating { Self::ladder_rating_score_y(obs) } else { None };
        let current = if challenge_only { Self::challenge_notice(obs) }
            else { Self::current_known_notice(obs, allow_league_points, white_rating, rating_layout) };
        let Some((kind, title_y)) = current else {
            if let Some(n) = self.foreground_notice.as_mut() { n.candidate = None; }
            if let Some(n) = self.foreground_notice.as_mut().filter(|n| n.missing_title(obs)) {
                n.waiting = "标题暂时缺失，等待完整画面";
                return Some(wait);
            }
            // A new frame belongs to its current page, not to the previous dialog.
            self.foreground_notice = None;
            return None;
        };
        if self.foreground_notice.as_ref().is_none_or(|notice| notice.kind != kind) {
            self.foreground_notice = Some(ForegroundNotice::new(kind));
        }
        // These receipts only own one OK. Never reinterpret a purchase,
        // replacement or a partly read choice as a receipt.
        let state = self.foreground_notice.as_mut().expect("current notice");
        state.waiting = "等待唯一可识别的 OK 按钮";
        let previous = state.candidate.take();
        let [ok] = obs.popup_buttons.as_slice() else { return Some(wait); };
        state.waiting = "按钮不完整、位置异常或存在其他选项";
        if ok.label != "ok" || !ok.is_confirm || obs.probes.unlabelled_popup_button
            || obs.probes.weekly_footer_unlabelled_button
            || !(0.35..=0.65).contains(&ok.center_x)
            || !(0.025..=0.42).contains(&(ok.center_y - title_y))
        { return Some(wait); }
        state.waiting = "涉及消费或敏感操作，已拦截";
        if obs.contains_any(&["取消", "购买", "支付", "付款", "使用金币", "消耗", "消耗GP", "使用GP", "删除", "覆盖",
                "使用物品", "解约", "出售", "重置", "退出比赛", "离开比赛", "放弃"])
            || crate::screen_predicates::has_non_home_exchange(obs)
        {
            return Some(wait);
        }
        state.waiting = "等待通知关闭或重试间隔结束";
        state.last_ok_y = Some(ok.center_y);
        if state.expired() || state.confirms >= state.limit() { return Some(wait); }
        let highlighted = ok.luma >= FOCUSED_BUTTON_LUMA && ok.accent >= FOCUSED_ACCENT_SHARE;
        let verified = match kind {
            NoticeKind::SeasonEnd => obs.probes.has_pixels && highlighted
                && (0.68..=0.84).contains(&ok.center_y)
                && Self::has_challenge_message(obs, title_y, ok.center_y)
                && !obs.contains_any(&["花费", "扣除", "签约", "签下", "抽取", "是否"])
                && obs.words.iter().any(|w| Self::season_body_line(w, ok.center_y)
                    && Self::in_challenge_body(w, title_y, ok.center_y)),
            NoticeKind::ChallengeComplete | NoticeKind::InboxDelivery => obs.probes.has_pixels
                && highlighted && (0.68..=0.84).contains(&ok.center_y),
            NoticeKind::ChallengeFailed => obs.probes.has_pixels && highlighted
                && (0.68..=0.84).contains(&ok.center_y)
                && Self::has_challenge_message(obs, title_y, ok.center_y),
            NoticeKind::RatingSettlement => white_rating || (rating_layout.is_none() && highlighted),
            NoticeKind::LeaguePointsAward => (0.70..=0.89).contains(&ok.center_y)
                && (ok.luma >= 220 || (obs.probes.has_pixels && highlighted)),
            NoticeKind::ItemExpired => obs.probes.has_pixels && highlighted
                && Self::expiry_message(obs, title_y, ok.center_y),
        };
        if verified {
            // Rating changes/animations are one receipt, not successive rewards.
            let body = if kind == NoticeKind::RatingSettlement { None } else {
                receipt_text(obs, title_y, ok.center_y)
            };
            // A heading-only first frame may gain a body while waiting for
            // the game. Save it without shortening the original cooldown.
            if state.confirmed_at.is_some() && state.body.is_none()
                && obs.probes.has_pixels && !obs.yolo_timed_out
            {
                state.body = body.clone();
            }
            let changed = obs.probes.has_pixels && !obs.yolo_timed_out
                && !obs.contains_any(&["签约", "抽取", "扣除", "花费", "训练课", "重试"])
                && state.body.as_deref().zip(body.as_deref()).is_some_and(|(a,b)| distinct_receipt(a,b));
            if changed && previous != body {
                state.waiting = "正文发生变化，正在核实下一条通知";
                state.candidate = body;
                return Some(wait);
            }
            if !changed && !state.can_submit(obs.probes.has_pixels) { return Some(wait); }
            // Content can shorten the retry delay but never replenish the session budget.
            state.reserved = Some((state.confirmed_at, state.body.clone()));
            if body.is_some() { state.body = body; }
            let now = std::time::Instant::now();
            state.confirmed_at = Some(now);
            state.confirms += 1;
            return Some(BotAction::Confirm.with_wait(ORDINARY_CONFIRM_WAIT_MS));
        }
        state.waiting = if !highlighted && crate::visual_signals::focus_agrees(obs) {
            "已定位 OK，等待按钮高亮与画面一致"
        } else if !highlighted { "等待 OK 高亮" } else { "等待完整正文及按钮位置复核" };
        Some(wait)
    }

    // Keep the exact expiry title, lit single OK and item context. The text can
    // be split by OCR or rephrased, but it must not present a transaction.
    fn expiry_message(obs: &Observation, title: f32, ok: f32) -> bool {
        if crate::engine::popup_safety::sensitive_reason(obs).is_some()
            || obs.contains_any(&["确认", "是否", "扣除", "签下", "重试", "续约", "费用"])
        { return false; }
        let text: String = crate::perception::grouped_lines(&obs.words).into_iter()
            .flatten().filter(|w| {
                let (x,y) = center(w);
                (0.28..=0.72).contains(&x) && y > title + 0.02 && y + 0.02 < ok
            }).map(|w| crate::ocr_norm::normalize_text(&w.text)).collect();
        text.contains("新物品") && text.contains("比赛")
    }

    fn current_known_notice(obs: &Observation, allow_league_points: bool, white_rating: bool, rating_layout: Option<f32>) -> Option<(NoticeKind, f32)> {
        (if allow_league_points {
            Self::challenge_notice(obs)
                .or_else(|| Self::season_end_title(obs).map(|y| (NoticeKind::SeasonEnd, y)))
                .or_else(|| Self::centered_notice_title_y(obs, "物品已送到收件箱")
                    .map(|y| (NoticeKind::InboxDelivery, y)))
                .or_else(|| Self::centered_notice_title_y(obs, "物品已过期").map(|y| (NoticeKind::ItemExpired, y)))
                .or_else(|| Self::centered_notice_title_y(obs, LEAGUE_POINTS_AWARD_TITLE)
                    .map(|y| (NoticeKind::LeaguePointsAward, y)))
        } else { None }).or_else(|| rating_layout
            .or_else(|| Self::centered_notice_title_y(obs, "实力评分保持不变"))
            .or_else(|| {
                if !white_rating { return None; }
                // Tiny sometimes clips the final character from this exact line.
                obs.words.iter().find_map(|word| {
                    let (x, y) = center(word);
                    ((0.35..=0.65).contains(&x) && (0.57..=0.68).contains(&y)
                        && core(&word.text) == "实力评分保持不").then_some(y)
                })
            })
            .map(|y| (NoticeKind::RatingSettlement, y)))
    }

    fn in_challenge_body(w: &crate::Word, title_y: f32, ok_y: f32) -> bool {
        let (x, y) = center(w);
        (0.25..=0.75).contains(&x) && (0.57..=0.70).contains(&y)
            && title_y + 0.025 < y && y + 0.025 < ok_y
    }

    // The notice can announce a new challenge or season results. Verify the
    // message area without depending on exact wording or OCR segmentation.
    fn has_challenge_message(obs: &Observation, title_y: f32, ok_y: f32) -> bool {
        if crate::engine::popup_safety::sensitive_reason(obs).is_some()
            || obs.contains_any(&["签约", "签下", "抽取", "扣除", "训练课", "重试", "是否"])
        {
            return false;
        }
        obs.words.iter()
            .filter(|w| Self::in_challenge_body(w, title_y, ok_y))
            .flat_map(|w| w.text.chars())
            .filter(|c| c.is_alphabetic())
            .nth(2).is_some()
    }

    fn season_body_line(w: &crate::Word, ok_y: f32) -> bool {
        let (x, row) = center(w);
        if !(0.25..=0.75).contains(&x) || !(0.57..=0.70).contains(&row) || row + 0.025 >= ok_y {
            return false;
        }
        let text = core(&w.text);
        ["本赛季", "联赛积分", "排名第", "找到快乐"].iter().any(|s| text.contains(s))
    }

    // The naked home tile also reads 赛季结束. Only a centered heading and
    // a separate line of standings text can take priority over that tile.
    pub(crate) fn season_end_title(obs: &Observation) -> Option<f32> {
        let y = Self::centered_notice_title_y(obs, "赛季结束")?;
        if !(0.49..=0.63).contains(&y) { return None; }
        let body = obs.words.iter().any(|word| {
            (0.045..=0.15).contains(&(center(word).1 - y)) && Self::season_body_line(word, 1.0)
        });
        body.then_some(y)
    }

    fn challenge_notice(obs: &Observation) -> Option<(NoticeKind, f32)> {
        let done = Self::centered_notice_title_y(obs, "挑战已完成")
            .filter(|y| (0.47..=0.63).contains(y));
        let failed = Self::centered_notice_title_y(obs, "挑战失败")
            .filter(|y| (0.47..=0.63).contains(y));
        match (done, failed) {
            (Some(y), None) => Some((NoticeKind::ChallengeComplete, y)),
            (None, Some(y)) => Some((NoticeKind::ChallengeFailed, y)),
            _ => None,
        }
    }

    pub(crate) fn is_challenge_notice(obs: &Observation) -> bool {
        Self::challenge_notice(obs).is_some()
    }

    pub(crate) fn challenge_notice_pending(&self) -> bool {
        self.foreground_notice.as_ref().is_some_and(|n|
            matches!(n.kind, NoticeKind::ChallengeComplete | NoticeKind::ChallengeFailed))
    }

    // The AI ladder rating receipt has a white OK, not a blue-filled choice.
    // Require the text and white pixels to agree with a single detected button.
    fn has_white_rating_ok(obs: &Observation) -> bool {
        Self::has_rating_ok_geometry(obs)
            && matches!(obs.popup_buttons.as_slice(), [ok] if ok.luma >= 235)
    }

    fn has_rating_ok_geometry(obs: &Observation) -> bool {
        let [ok] = obs.popup_buttons.as_slice() else { return false; };
        if !obs.probes.has_pixels || obs.probes.unlabelled_popup_button
            || obs.probes.weekly_footer_unlabelled_button
            || ok.label != "ok" || !ok.is_confirm
            || !(0.42..=0.58).contains(&ok.center_x)
            || !(0.71..=0.83).contains(&ok.center_y)
            || obs.words.iter().any(|w| {
                let (x, y) = center(w);
                (0.20..=0.80).contains(&x) && (0.68..=0.88).contains(&y)
                    && CANCEL_WORDS.contains(&core(&w.text).as_str())
            })
        {
            return false;
        }
        let mut buttons = obs.detects.iter().filter(|d| {
            matches!(d.c, crate::match_brain::CLASS_BTN_CONFIRM | crate::match_brain::CLASS_BUTTON_FOCUSED)
                && d.s >= 0.55
                && (0.66..=0.89).contains(&(d.y + d.h * 0.5))
        });
        matches!((buttons.next(), buttons.next()), (Some(d), None)
            if (0.24..=0.44).contains(&d.w) && (0.04..=0.12).contains(&d.h)
                && (ok.center_x - (d.x + d.w * 0.5)).abs() <= 0.04
                && (ok.center_y - (d.y + d.h * 0.5)).abs() <= 0.025)
    }

    // A rating receipt is foreground evidence, unlike the dates/scores of
    // the dimmed ladder menu. The change message can be absent, animated or
    // phrased differently. Verify its geometry, score and actual OK instead.
    // This is only used for the AI ladder; no generic single-button shortcut.
    pub(crate) fn verified_ladder_rating_layout(obs: &Observation) -> bool {
        Self::ladder_rating_score_y(obs).is_some()
    }

    fn ladder_rating_score_y(obs: &Observation) -> Option<f32> {
        if obs.evidence_stale || obs.mostly_black || obs.probes.pitch_like
            || !Self::has_rating_ok_geometry(obs)
            || crate::engine::popup_safety::sensitive_reason(obs).is_some()
        { return None; }
        let ok = &obs.popup_buttons[0];
        let panel = obs.detects.iter().find(|d| {
            d.c == crate::match_brain::CLASS_POPUP_PANEL && d.s >= 0.55
                && (0.48..=0.72).contains(&d.w) && (0.55..=0.87).contains(&d.h)
                && (0.44..=0.56).contains(&(d.x + d.w * 0.5))
                && d.y < 0.26 && d.y + d.h > ok.center_y + 0.035
        })?;
        let tier_header = obs.words.iter().any(|w| {
            let (x,y) = center(w);
            let text = crate::ocr_norm::normalize_text(&w.text).to_lowercase();
            x < 0.27 && y < 0.16 && w.score >= 0.65
                && (text.contains("组别") || text.contains("組別") || text.contains("division"))
        });
        let left_anchor = |labels: &[&str]| obs.words.iter().any(|w| {
            let (x,y) = center(w);
            let text = crate::ocr_norm::normalize_text(&w.text).to_lowercase();
            x < panel.x && (0.19..=0.88).contains(&y) && w.score >= 0.65
                && labels.iter().any(|s| text.contains(s))
        });
        let anchors = [left_anchor(&["前往比赛", "前往比賽", "tomatch"]),
            left_anchor(&["比赛历史", "比賽歷史", "matchhistory"]),
            left_anchor(&["排名", "ranking"]), left_anchor(&["建议", "建議", "advice"])]
            .into_iter().filter(|matched| *matched).count();
        if !tier_header || anchors < 2 { return None; }
        obs.words.iter().find_map(|w| {
            let (x,y) = center(w);
            let numeric = w.text.chars().all(|c| c.is_ascii_digit() || matches!(c, ',' | '，' | ' '));
            let digits = w.text.chars().filter(char::is_ascii_digit).count();
            (numeric && (3..=5).contains(&digits) && w.score >= 0.85
                && (0.35..=0.65).contains(&x) && (0.40..=0.69).contains(&y)
                && w.h >= 0.065 && w.w >= 0.045 && y + 0.045 < ok.center_y)
                .then_some(y)
        })
    }

    pub(crate) fn is_current_known_notice(
        obs: &Observation, allow_league_points: bool, allow_white_rating: bool,
    ) -> bool {
        let rating_layout = if allow_white_rating { Self::ladder_rating_score_y(obs) } else { None };
        Self::current_known_notice(obs, allow_league_points,
            allow_white_rating && Self::has_white_rating_ok(obs), rating_layout).is_some()
    }

    pub(crate) fn is_league_points_award(obs: &Observation) -> bool {
        Self::centered_notice_title_y(obs, LEAGUE_POINTS_AWARD_TITLE).is_some()
    }

    fn centered_notice_title_y(obs: &Observation, title: &str) -> Option<f32> {
        if !obs.contains_joined(title) {
            return None;
        }
        crate::perception::grouped_lines(&obs.words)
            .iter()
            .find_map(|line| {
                let central: Vec<_> = line.iter().copied().filter(|word| {
                    let (x, y) = center(word);
                    (0.25..=0.75).contains(&x) && (0.26..=0.68).contains(&y)
                }).collect();
                let text: String = central.iter().map(|word| core(&word.text)).collect();
                if !text.contains(title) {
                    return None;
                }
                central.first().map(|word| center(word).1)
            })
    }

    /// Key-match and reconnect dialogs must prove both button roles and the
    /// current highlight. A movement never queues a confirmation.
    pub(crate) fn decide_verified_pair(
        obs: &Observation, confirm: &str, cancel: &str, after_confirm_ms: u64,
    ) -> BotAction {
        let wait = BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
        if obs.evidence_stale || obs.mostly_black || obs.probes.unlabelled_popup_button {
            return wait;
        }
        let mut relevant = obs.popup_buttons.iter().filter(|b| b.label == confirm || b.label == cancel);
        let (Some(a), Some(b), None) = (relevant.next(), relevant.next(), relevant.next()) else {
            return wait;
        };
        let (target, other) = if a.label == confirm && b.label == cancel { (a, b) }
            else if b.label == confirm && a.label == cancel { (b, a) }
            else { return wait };
        if target.luma < 0 || other.luma < 0 {
            return wait;
        }
        let pair = [target.clone(), other.clone()];
        let focused = Self::accent_focused_button(&pair).or_else(|| {
            // For dark dialogs only. A white non-focused button can be
            // brighter than a blue button on a light dialog.
            (target.accent < OTHER_ACCENT_SHARE_MAX && other.accent < OTHER_ACCENT_SHARE_MAX
                && target.luma.min(other.luma) < FOCUSED_BUTTON_LUMA)
                .then(|| Self::focused_button(&pair)).flatten()
        });
        let Some(focused) = focused else { return wait };
        if focused.label == confirm {
            return BotAction::Confirm.with_wait(after_confirm_ms);
        }
        let dx = target.center_x - other.center_x;
        let dy = target.center_y - other.center_y;
        if dx.abs().max(dy.abs()) < 0.02_f32.max(target.h).max(other.h) {
            return wait;
        }
        let direction = if dx.abs() > dy.abs() {
            if dx > 0.0 { BotAction::DpadRight } else { BotAction::DpadLeft }
        } else if dy > 0.0 { BotAction::DpadDown } else { BotAction::DpadUp };
        direction.with_wait(250)
    }

    pub(crate) fn decide_key_match_dialog(obs: &Observation) -> BotAction {
        // The one-button advance notice is a distinct, verified layout.
        // Never treat the fixed-difficulty dialog as single-button when OCR
        // drops its Cancel label.
        if !obs.evidence_stale && !obs.mostly_black && !obs.probes.unlabelled_popup_button
            && crate::match_brain::has_key_match_announcement_title(obs)
            && matches!(obs.popup_buttons.as_slice(), [ok] if ok.label == "ok"
                && ok.luma >= FOCUSED_BUTTON_LUMA && ok.accent >= FOCUSED_ACCENT_SHARE)
        {
            return BotAction::Confirm.with_wait(2500);
        }
        Self::decide_verified_pair(obs, "ok", "取消", 2500)
    }

    pub fn decide_reconnect(&mut self, obs: &Observation) -> BotAction {
        // Geometry alone cannot authorize a retry or movement. The exact
        // reconnect buttons must both be readable on the current frame.
        if !Self::is_reconnect_dialog(obs) {
            return BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
        }
        Self::decide_verified_pair(obs, "重试", "取消", 1200)
    }

    fn reset_multi(&mut self) {
        self.multi_sig.clear();
        self.multi_streak = 0;
        self.multi_tried_up = false;
        self.reposition_attempts = 0;
    }
}

/// 弹窗标题整词：落在弹窗纵带/横带、长度 ≤ 12 字、命中
/// 「重新连接 / 重新连线」，或同一行里同时有「重新」与「连接/连线」。
/// 返回 `(词, 中心 y)`；候选多枚取字高最大的一枚。
fn find_title_word(obs: &Observation) -> Option<(crate::Word, f32)> {
    let mut best: Option<(crate::Word, f32, f32)> = None;
    let merged = obs.merged_words();
    for w in obs.words.iter().chain(merged.iter()) {
        if !in_dialog_band(w) {
            continue;
        }
        let t = core(&w.text);
        if t.is_empty() || t.chars().count() > TITLE_MAX_CHARS {
            continue;
        }
        let hit = t.contains("重新连接")
            || t.contains("重新连线")
            || (t.contains("重新") && (t.contains("连接") || t.contains("连线")));
        if !hit {
            continue;
        }
        let (_, cy) = center(w);
        if best.as_ref().is_none_or(|b| w.h > b.2) {
            best = Some((w.clone(), cy, w.h));
        }
    }
    best.map(|(w, cy, _)| (w, cy))
}

/// 「重试」整词（词尾 OCR 数字残留忽略）：只认整词，长短语里的「重试」不算按钮。
fn find_retry_word(obs: &Observation) -> Option<(crate::Word, f32)> {
    find_dialog_word(obs, "重试")
}

fn find_dialog_word(obs: &Observation, want: &str) -> Option<(crate::Word, f32)> {
    let mut best: Option<(crate::Word, f32, f32)> = None;
    let merged = obs.merged_words();
    for w in obs.words.iter().chain(merged.iter()) {
        if !in_dialog_band(w) {
            continue;
        }
        if core(&w.text) != want {
            continue;
        }
        let (_, cy) = center(w);
        if best.as_ref().is_none_or(|b| w.h > b.2) {
            best = Some((w.clone(), cy, w.h));
        }
    }
    best.map(|(w, cy, _)| (w, cy))
}

/// 弹窗带里是否读到了「别的弹窗」的字：动作词或标题语义。
/// 命中即说明这一屏是场景层自己的弹窗，不是掉线弹窗。
/// 掉线弹窗自己的词先被排除，不会自伤。
fn looks_like_other_dialog(obs: &Observation) -> bool {
    let merged = obs.merged_words();
    for w in obs.words.iter().chain(merged.iter()) {
        if !in_dialog_band(w) {
            continue;
        }
        let t = core(&w.text);
        if t.is_empty() || t.chars().count() > TITLE_MAX_CHARS {
            continue;
        }
        if t.contains("重试")
            || t.contains("重新连接")
            || t.contains("重新连线")
            || (t.contains("重新") && (t.contains("连接") || t.contains("连线")))
        {
            continue;
        }
        if FOREIGN_DIALOG_WORDS.iter().any(|k| t.contains(k)) {
            return true;
        }
        if FOREIGN_DIALOG_TITLES.iter().any(|k| t.contains(k)) {
            return true;
        }
    }
    false
}

/// 掉线弹窗这一轮该做什么（C# `ReconnectVerdict`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconnectVerdict {
    /// 没看到掉线弹窗（或画面满是别页文字，压根不是盖黑整屏的弹窗）。
    None,
    /// 只有版式证据、还没连成两轮：本轮不动手，等下一轮确认。
    /// 无像素帧时到不了这一档（保留给像素接入后）。
    Pending,
    /// 证据够了，该按「重试」。
    Act,
}

const STRUCTURAL_MAX_ACT_ROUNDS: u32 = 6;
const STRUCTURAL_MAX_PENDING_ROUNDS: u32 = 6;
const STRUCTURAL_CLEAR_RESET_ROUNDS: u32 = 3;

/// 掉线弹窗的连轮判定（引擎每轮观察一次）：文字证据一票通过；
/// 只有版式证据时要连续 [`STRUCTURAL_CONFIRM_ROUNDS`] 轮都成立才动手。
/// 无像素帧时版式路径不启用，`observe` 只认文字证据。
#[derive(Debug, Default)]
pub struct ReconnectWatch {
    structural_hits: u32,
    structural_act_rounds: u32,
    structural_pending_rounds: u32,
    structural_clear_streak: u32,
}

impl ReconnectWatch {
    /// 新建。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 看一轮。返回 `(裁决, 文字证据)`：`text_evidence` 为 true 说明本轮
    /// 是靠画面文字认出来的，false 说明是靠版式兜底。
    pub fn observe(&mut self, obs: &Observation) -> (ReconnectVerdict, bool) {
        self.observe_with_probes(obs, &crate::probes::ScreenProbes::default())
    }

    /// 看一轮（带像素探针，G14）：文字证据一票通过；只有版式证据
    /// （`dialog_panel_on_black` + 词数 ≤ 6 + 无别的弹窗字）时连续
    /// [`STRUCTURAL_CONFIRM_ROUNDS`]（2）轮成立才动手。
    pub fn observe_with_probes(
        &mut self,
        obs: &Observation,
        probes: &crate::probes::ScreenProbes,
    ) -> (ReconnectVerdict, bool) {
        if PopupBrain::is_reconnect_dialog(obs) {
            self.structural_hits = 0;
            self.structural_act_rounds = 0;
            self.structural_pending_rounds = 0;
            self.structural_clear_streak = 0;
            return (ReconnectVerdict::Act, true);
        }
        let structural = probes.has_pixels
            && probes.dialog_panel_on_black
            && obs.word_count() <= STRUCTURAL_MAX_OCR_WORDS
            && !looks_like_other_dialog(obs);
        if structural {
            self.structural_clear_streak = 0;
            self.structural_hits += 1;
            if self.structural_hits >= STRUCTURAL_CONFIRM_ROUNDS {
                self.structural_act_rounds = self.structural_act_rounds.saturating_add(1);
                if self.structural_act_rounds <= STRUCTURAL_MAX_ACT_ROUNDS {
                    return (ReconnectVerdict::Act, false);
                }
                return (ReconnectVerdict::None, false);
            }
            self.structural_pending_rounds = self.structural_pending_rounds.saturating_add(1);
            if self.structural_pending_rounds <= STRUCTURAL_MAX_PENDING_ROUNDS {
                return (ReconnectVerdict::Pending, false);
            }
            return (ReconnectVerdict::None, false);
        }
        self.structural_hits = 0;
        self.structural_clear_streak = self.structural_clear_streak.saturating_add(1);
        if self.structural_clear_streak >= STRUCTURAL_CLEAR_RESET_ROUNDS
            || (!probes.dialog_panel_on_black && obs.word_count() > STRUCTURAL_MAX_OCR_WORDS)
        {
            self.structural_act_rounds = 0;
            self.structural_pending_rounds = 0;
        }
        (ReconnectVerdict::None, false)
    }

    /// 清零（重新开始挂机 / 换局时调用，别让上一局的版式证据串场）。
    pub fn reset(&mut self) {
        self.structural_hits = 0;
        self.structural_act_rounds = 0;
        self.structural_pending_rounds = 0;
        self.structural_clear_streak = 0;
    }

    /// 当前连续版式命中轮数（日志与测试用；无像素帧时恒为 0）。
    #[must_use]
    pub const fn structural_hits(&self) -> u32 {
        self.structural_hits
    }
}

#[cfg(test)]
mod tests;
