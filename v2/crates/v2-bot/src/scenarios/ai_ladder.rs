//! AI 天梯联赛场景（`intlladder`）。
//!
//! 对应 C# `Scenarios/AiLadder/AiLadderScenario.cs` + `AiLadderBrain.cs`，
//! 参考基线 main v1.2.3。流程：
//!
//! ```text
//! 主菜单 → 比赛页（扫格进「eFootball™联赛」）→ 类别选择页（对阵AI类别）
//!   → 组别主页（读组别/实力评分，查停止条件）→ 前往比赛 → 比赛中
//!   → 赛后回组别主页循环
//! ```
//!
//! 停止条件（C# 原样）：
//! - 达到设定组别（`StopAtDivision` 1~10，组别数字越小越高，当前 ≤ 目标即停）；
//! - 达到实力评分（`StopAtRating`，主页读到的真实评分 ≥ 目标即停）；
//! - 完成设定场次（`StopAfterMatches`，记账在引擎，见
//!   [`AiLadderScenario::check_match_stop`]）。
//!
//! 移植口径与缺口：
//! - 界面分类与组别/评分解析用 [`classify_ai_ladder`] / [`parse_division`] /
//!   [`parse_home_rating`]（`AiLadderBrain` 的 OCR 移植；组别数字用
//!   手写解析代替正则，`Observation` 里无正则依赖）；
//! - 比赛页复用 C# 的磁贴焦点与相对位移规划，位移结束后重新观察再按 A；
//! - 识别退化兜底保留：组别主页没被正判、但也没离开本模块时
//!   （无特征 `LeaguePage`），仍按主页流程盲归位开赛；
//! - 比赛内挂机节奏与场次记账只走引擎：比赛中只返回 `IdleTap`。

use v2_core::AppConfig;

use std::time::{Duration, Instant};

use crate::home_guide::ReturnToHomeGuide;
use crate::scenarios::my_league::looks_like_league_home;
use crate::post_match::PostMatchActivityController;
use crate::scenarios::{
    classify_menu, cx, cy, has_ok_button, norm, word_contains, MenuScreen, Seq,
};
use crate::{BotAction, Observation, Scenario};

/// AI 天梯联赛界面（C# `AlScreen`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlScreen {
    /// 非本模块界面。
    None,
    /// eFootball™联赛 类别选择页。
    CategorySelect,
    /// 组别主页。
    DivisionHome,
}

/// 界面分类（C# `AiLadderBrain.Classify` 原样移植）。
/// 判定顺序：组别主页 → 类别选择页。
#[must_use]
pub fn classify_ai_ladder(obs: &Observation) -> AlScreen {
    // 组别主页：「前往比赛」+ 组别特征词组任一。
    if (obs.contains_joined("前往比赛") || obs.contains_joined("前往比賽"))
        && (obs.contains_joined("组别分布")
            || obs.contains_joined("比赛场次")
            || obs.contains_joined("当前积分")
            || parse_division(obs).is_some())
    {
        return AlScreen::DivisionHome;
    }
    // 类别选择页：两卡标题带「类别」后缀。
    if obs.contains_joined("对阵AI类别")
        || obs.contains_joined("对阵玩家类别")
        || obs.contains_joined("AI类别")
        || obs.contains_joined("玩家类别")
    {
        return AlScreen::CategorySelect;
    }
    // 兜底：页面标题「eFootball™联赛」在顶部（y<0.2）。
    let top_title = obs
        .words
        .iter()
        .any(|w| cy(w) < 0.2 && word_contains(w, "联赛"));
    let top_brand = obs
        .words
        .iter()
        .any(|w| cy(w) < 0.2 && norm(&w.text).to_ascii_lowercase().contains("efootball"));
    if top_title && top_brand {
        return AlScreen::CategorySelect;
    }
    AlScreen::None
}

/// 解析组别主页左上角的当前组别（`组别8` → 8；10 最低、1 最高）。
/// 只认「组别+数字」相邻且位置在左上（y<0.22 / x<0.45）的词；
/// 找不到/越界返回 `None`（绝不猜——组别是停止判据，误读会误停）。
/// 对应 C# `AiLadderBrain.ParseDivision`（手写解析，无正则依赖）。
#[must_use]
pub fn parse_division(obs: &Observation) -> Option<i32> {
    let merged = obs.merged_words();
    for w in obs.words.iter().chain(merged.iter()) {
        if cy(w) >= 0.22 || cx(w) >= 0.45 {
            continue;
        }
        let t = norm(&w.text);
        for key in ["组别", "組别", "組別"] {
            if let Some(pos) = t.find(key) {
                let rest = &t[pos + key.len()..];
                let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                if let Ok(d) = digits.parse::<i32>() {
                    if (1..=10).contains(&d) {
                        return Some(d);
                    }
                }
            }
        }
    }
    None
}

/// 从组别主页读「当前实力评分」下方的数值（C# `AiLadderBrain.ParseHomeRating`）。
/// 只认标签正下方近邻（|Δx|<0.08、Δy 0.02~0.12）的千位数字词；
/// 多个候选取最长的（防 `1869` 被读成 `869`）；读不到返回 `None`。
#[must_use]
pub fn parse_home_rating(obs: &Observation) -> Option<i32> {
    if obs.evidence_stale
        || popup_on_top(obs)
        || obs.contains_joined("实力评分保持不变")
    {
        return None;
    }
    const LABEL: &str = "当前实力评分";
    let merged = obs.merged_words();
    let (lx, ly) = obs
        .words
        .iter()
        .chain(merged.iter())
        .find(|w| word_contains(w, LABEL))
        .map(|w| (cx(w), cy(w)))
        .or_else(|| {
            // 按 C# FindLines 补认同行拆开的标签；只取标签碎片的范围，
            // 不让旁边同一排的「当前排名」把锚点拉偏。
            for line in crate::perception::grouped_lines(&obs.words) {
                for (i, first) in line.iter().enumerate() {
                    let mut text = String::new();
                    let (mut right, mut top, mut bottom) =
                        (first.x + first.w, first.y, first.y + first.h);
                    for w in &line[i..] {
                        text.push_str(&norm(&w.text));
                        if !LABEL.starts_with(&text) {
                            break;
                        }
                        right = right.max(w.x + w.w);
                        top = top.min(w.y);
                        bottom = bottom.max(w.y + w.h);
                        if text == LABEL {
                            return Some(((first.x + right) / 2.0, (top + bottom) / 2.0));
                        }
                    }
                }
            }
            None
        })?;
    let mut best: Option<(usize, i32)> = None;
    for w in obs.words.iter().chain(merged.iter()) {
        let dx = (cx(w) - lx).abs();
        let dy = cy(w) - ly;
        if dx >= 0.08 || dy < 0.02 || dy > 0.12 {
            continue;
        }
        let t: String = norm(&w.text).replace([',', '，', ' '], "");
        if t.len() < 3 || t.len() > 7 || !t.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if let Ok(score @ 100..=99999) = t.parse::<i32>() {
            if best.is_none_or(|(len, _)| t.len() > len) {
                best = Some((t.len(), score));
            }
        }
    }
    best.map(|(_, score)| score)
}

/// 组别主页上的盖层弹窗探测（C# `AiLadderScenario.PopupOnTop`）。
#[must_use]
pub fn popup_on_top(obs: &Observation) -> bool {
    obs.contains_joined("下一步") || obs.contains_joined("确认") || has_ok_button(obs)
}

/// 菜单侧流程阶段（C# `AiLadderScenario.AlPhase`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AlPhase {
    /// 屏幕驱动导航：主菜单→比赛页→类别选择→组别主页。
    Flow,
    /// 组别主页：读组别/查停止条件 → A 前往比赛循环。
    Home,
}

/// 比赛页卡行中「eFootball™联赛」卡槽位（0 起；C# `HubStartSlot = 2`）。
pub const HUB_START_SLOT: i32 = 2;
const HUB_TARGET: &str = "eFootball联赛";
const HUB_RELOCATE_LIMIT: i32 = 4;
const HUB_MOVE_SETTLE_MS: u64 = 350;
const HUB_CONFIRM_SETTLE_MS: u64 = 1500;

/// AI 天梯联赛场景。
pub struct AiLadderScenario {
    seq: Seq,
    phase: AlPhase,
    attempts: i32,
    category_attempts: u32,
    hub_try: i32,
    hub_entry_rounds: u8,
    hub_rechecks: i32,
    hub_round: i32,
    hub_ocr_pinned: Option<i32>,
    hub_next_slot: Option<i32>,
    home_round: i32,
    promotion: Option<(i32, crate::probes::LadderSkipFocus, Instant)>,
    promotion_since: Option<Instant>,
    promotion_notice: Option<(bool, Instant)>,
    division_logged: i32,
    last_division: Option<i32>,
    last_rating: Option<i32>,
    stop_requested: bool,
    /// Only observed match/division/rating targets permit queue handoff.
    goal_reached: bool,
    /// 请求停机的原因（人话，引擎停机瞬间取走写日志/前端）。
    stop_reason: Option<String>,
    last_screen: MenuScreen,
    last_al: AlScreen,
    streak: i32,
    /// 赛后活动任务页状态机（G06：step 开头优先拦截）。
    pm: PostMatchActivityController,
    /// 启动引导（G07：停在别的模块页时 B 收敛回主菜单/比赛页）。
    guide: ReturnToHomeGuide,
    /// 待发动作队列创建时的界面（B8 守卫：排空期间分类变了就清队列交回决策）。
    seq_screen: Option<(AlScreen, MenuScreen)>,
    /// 场景自定义日志行（经 `take_pending_logs` 交给宿主入环）。
    logs: Vec<String>,
    /// 上次写进日志的界面组合（界面变化时记一条）。
    logged_screen: Option<(AlScreen, MenuScreen, bool)>,
    /// 上次界面日志时间（同界面每 3s 补一条，卡住时能看出停在哪）。
    screen_log_at: Instant,
    /// 最近一次见到赛前页（`MatchStartPage`）的时刻，用于放行开赛前无文字过场跳过。
    last_match_start_at: Option<Instant>,
}

impl AiLadderScenario {
    /// 新建。
    #[must_use]
    pub fn new() -> Self {
        Self {
            seq: Seq::new(),
            phase: AlPhase::Flow,
            attempts: 0,
            category_attempts: 0,
            hub_try: 0,
            hub_entry_rounds: 0,
            hub_rechecks: 0,
            hub_round: 0,
            hub_ocr_pinned: None,
            hub_next_slot: None,
            home_round: 0,
            promotion: None,
            promotion_since: None,
            promotion_notice: None,
            division_logged: 0,
            last_division: None,
            last_rating: None,
            stop_requested: false,
            goal_reached: false,
            stop_reason: None,
            last_screen: MenuScreen::Unknown,
            last_al: AlScreen::None,
            streak: 0,
            pm: PostMatchActivityController::new(),
            guide: ReturnToHomeGuide::new(),
            seq_screen: None,
            logs: Vec::new(),
            logged_screen: None,
            screen_log_at: Instant::now(),
            last_match_start_at: None,
        }
    }

    /// 是否正停在天梯菜单（组别主页）——P1-4 钩子的天梯侧实现（P1-19 一并落地）。
    ///
    /// 只有 [`classify_ai_ladder`] 判出 [`AlScreen::DivisionHome`] 才算菜单；
    /// 类别选择页、对方阵容页等其它 `LeaguePage` 都不算，引擎不得因此清
    /// 「须见菜单」门（C# 只在 `DivisionHome` 调 `MarkAtMenu`）。
    /// 固有方法本体；`impl Scenario` 里同名 trait 方法用
    /// `Self::is_at_menu(self, obs)` 委托到这里，与其它边信道同款写法。
    #[must_use]
    /// 是否在天梯自己的菜单页（C# `MarkAtMenu` 同款：组别主页 **或** 类别选择页
    /// 都算菜单；只认本模块的正判，不认 `LeaguePage` 兜底——对方阵容页同样
    /// 印着“前往比赛”，词路分不清主页与阵容页，见 P1-4/P1-19）。
    pub fn is_at_menu(&self, obs: &Observation) -> bool {
        matches!(
            classify_ai_ladder(obs),
            AlScreen::DivisionHome | AlScreen::CategorySelect
        )
    }

    /// 是否应停止挂机（达到设定组别/评分，或场次达标）。
    #[must_use]
    pub fn should_stop(&self) -> bool {
        self.stop_requested
    }

    /// 最近读到的当前组别（主页左上角）。
    #[must_use]
    pub fn last_division(&self) -> Option<i32> {
        self.last_division
    }

    /// 最近读到的当前实力评分（组别主页）。
    #[must_use]
    pub fn last_rating(&self) -> Option<i32> {
        self.last_rating
    }

    /// 场次停止判定（纯判定，记账在引擎）：`StopAfterMatches` 达标即请求停止。
    pub fn check_match_stop(&mut self, matches_done: i32, cfg: &AppConfig) -> bool {
        // A late side-channel count must not relabel an already-failed
        // promotion as successful task completion.
        if self.stop_requested { return true; }
        if cfg.ai_ladder.stop_after_matches > 0 && matches_done >= cfg.ai_ladder.stop_after_matches
        {
            self.stop_requested = true;
            self.goal_reached = true;
            self.stop_reason = Some(format!(
                "已完成 {matches_done} 场，达到设定的 {} 场上限，自动停止挂机",
                cfg.ai_ladder.stop_after_matches
            ));
        }
        self.stop_requested
    }

    /// 停机原因（人话）。`None` = 没有需要解释的原因。
    #[must_use]
    pub fn stop_reason(&self) -> Option<String> {
        self.stop_reason.clone()
    }

    fn set_phase(&mut self, phase: AlPhase) {
        self.phase = phase;
        self.attempts = 0;
    }

    /// 类别选择页：左移归位「对阵AI类别」后 A 进组别主页
    ///（C# `HandleCategoryAsync`）。
    fn handle_category(&mut self) -> BotAction {
        if self.streak < 1 {
            return BotAction::Wait(800);
        }
        if self.category_attempts >= 5 {
            self.category_attempts = 0;
            return BotAction::Back;
        }
        self.category_attempts += 1;
        self.seq.push_n(BotAction::DpadLeft, 2);
        self.seq.push(BotAction::Confirm);
        // 乐观进入主页阶段：A 后的组别主页在识别退化机器上可能认不出，
        // Home 阶段对无特征 LeaguePage 页按盲归位配方开赛。
        self.hub_try = 0;
        self.hub_round = 0;
        self.hub_next_slot = None;
        self.set_phase(AlPhase::Home);
        self.seq.next().unwrap_or(BotAction::Nothing)
    }

    /// Flow 阶段（C# `HandleAlAsync` 的 `AlPhase.Flow` 分支）。
    /// 返回 `Some(action)` = 已接管本轮，`None` = 交通用流程。
    fn handle_flow(
        &mut self,
        al: AlScreen,
        ml: MenuScreen,
        obs: &Observation,
    ) -> Option<BotAction> {
        match al {
            AlScreen::CategorySelect => return Some(self.handle_category()),
            AlScreen::DivisionHome => {
                self.hub_try = 0;
                self.hub_rechecks = 0;
                self.hub_round = 0;
                self.home_round = 0;
                self.hub_next_slot = None;
                self.set_phase(AlPhase::Home);
                return Some(BotAction::Wait(700));
            }
            AlScreen::None => {}
        }
        match ml {
            MenuScreen::MainMenu => {
                if self.streak >= 20 && (self.streak - 20) % 5 == 0 {
                    return Some(BotAction::Back);
                }
                Some(self.seq.enter_match_from_main_menu(obs))
            }
            MenuScreen::MatchHub => {
                if self.streak >= 20 && (self.streak - 20) % 5 == 0 {
                    return Some(BotAction::Back);
                }
                if self.hub_try >= 4 {
                    self.hub_round += 1;
                    if self.hub_round > 2 {
                        self.hub_try = 0;
                        self.hub_round = 0;
                        self.hub_next_slot = None;
                        return Some(BotAction::Wait(30000));
                    }
                    self.hub_try = 0;
                    self.hub_next_slot = None;
                    return Some(BotAction::Back);
                }
                if self.hub_next_slot.is_none() && self.hub_try == 0 && self.streak == 0 {
                    return Some(BotAction::Wait(500));
                }
                // 优先复用 C# 的一次位移规划。方向键按计划发完，A 不进这组队列：
                // 卡片增减会让离屏估算失准，等焦点动画完成再用新观察确认目标。
                if self.hub_next_slot.is_none() && self.hub_try == 0 {
                    if let Some(action) = self.try_hub_relative_move(obs) {
                        return Some(action);
                    }
                }
                let ocr_slot = if self.hub_next_slot.is_none() {
                    crate::hub_tiles::find_tile_offset(obs, HUB_TARGET)
                } else {
                    None
                };
                let slot = if let Some(forced) = self.hub_next_slot.take() {
                    self.hub_ocr_pinned = None;
                    forced
                } else if let Some(slot) = ocr_slot {
                    self.hub_ocr_pinned = Some(slot as i32);
                    slot as i32
                } else {
                    // OCR 读不全时回退固定扫描（读不到就不瞎猜）。
                    self.hub_ocr_pinned = None;
                    (HUB_START_SLOT + self.hub_try) % 4
                };
                self.seq.push_n(BotAction::DpadLeft, 6);
                if slot > 0 {
                    self.seq.push_n(BotAction::DpadRight, slot as usize);
                }
                self.seq.push(BotAction::Confirm.with_wait(HUB_CONFIRM_SETTLE_MS));
                self.hub_try += 1;
                self.seq.next()
            }
            _ => None,
        }
    }

    fn try_hub_relative_move(&mut self, obs: &Observation) -> Option<BotAction> {
        let plan = crate::hub_tiles::plan_c_one_shot_move(obs, obs.focused_hub_slot, HUB_TARGET);
        if let Some(plan) = &plan {
            if plan.target_visible && plan.delta == 0 && plan.focused_title == HUB_TARGET {
                self.hub_try += 1;
                self.hub_rechecks = 0;
                self.hub_ocr_pinned = None;
                return Some(BotAction::Confirm.with_wait(HUB_CONFIRM_SETTLE_MS));
            }
        }

        if plan.is_none() && self.hub_rechecks == 0 {
            return None; // C# 的低证据入口：找不到一次位移方案时仍可启动原兜底。
        }
        if self.hub_rechecks >= HUB_RELOCATE_LIMIT {
            self.hub_rechecks = 0;
            // 重新进入比赛页，不将未核验的位移降级成盲按 A。
            return Some(BotAction::Back.with_wait(2500));
        }
        self.hub_rechecks += 1;
        let Some(plan) = plan.filter(|plan| plan.delta != 0) else {
            return Some(BotAction::Wait(HUB_MOVE_SETTLE_MS));
        };

        let count = plan.delta.unsigned_abs() as usize;
        let (dir, label) = if plan.delta < 0 {
            (BotAction::DpadLeft, "左")
        } else {
            (BotAction::DpadRight, "右")
        };
        self.logs.push(format!(
            "[AI天梯] 比赛页：从「{}」向{label}×{count}定位「eFootball™联赛」（目标可见={}），移动后复核",
            plan.focused_title, plan.target_visible
        ));
        self.seq.push_n(dir.clone(), count - 1);
        self.seq.push(dir.with_wait(HUB_MOVE_SETTLE_MS));
        self.seq.next()
    }

    /// Home 阶段（C# `HandleAlAsync` 的 `AlPhase.Home` 分支）。
    /// 返回 `Some(action)` = 已接管本轮，`None` = 交通用流程。
    fn handle_home(
        &mut self,
        al: AlScreen,
        ml: MenuScreen,
        obs: &Observation,
        cfg: &AppConfig,
    ) -> Option<BotAction> {
        // 已按 A 离开主页（开赛链/比赛中/赛后弹窗链）：交共享流程。
        let on_home = al == AlScreen::DivisionHome;
        if !on_home && !(al == AlScreen::None && ml == MenuScreen::LeaguePage) {
            self.set_phase(AlPhase::Flow);
            return None;
        }
        if on_home {
            self.home_round = 0;
            self.category_attempts = 0;
        }
        // 盖层弹窗：先 A 清掉，绝不在弹窗上盲归位。
        if popup_on_top(obs) {
            self.attempts += 1;
            if self.attempts > 10 {
                self.set_phase(AlPhase::Flow);
                self.hub_try = 0;
                return Some(BotAction::Back);
            }
            return Some(BotAction::Confirm);
        }
        if self.streak < 1 {
            return Some(BotAction::Wait(800));
        }
        let division = parse_division(obs);
        // 组 4+ 没有实力评分。先排除无评分组，再允许评分触发停止。
        let no_rating = division.or(self.last_division).is_some_and(|div| (4..=10).contains(&div));
        if on_home && !obs.evidence_stale {
            if no_rating {
                self.last_rating = None;
            } else if let Some(rating) = parse_home_rating(obs) {
                self.last_rating = Some(rating);
                let stop_rating = cfg.ai_ladder.stop_at_rating;
                if stop_rating > 0 && rating >= stop_rating {
                    self.stop_requested = true;
                    self.goal_reached = true;
                    self.stop_reason = Some(format!(
                        "当前实力评分 {rating}，已达到设定的 {stop_rating}，自动停止挂机"
                    ));
                    return Some(BotAction::Nothing);
                }
            }
        }
        // 组别检测：达到设定组别（含更高组别）即停。
        if let Some(div) = division.filter(|_| on_home && !obs.evidence_stale) {
            if div != self.division_logged {
                self.division_logged = div;
                self.last_division = Some(div);
            }
            let stop_at = cfg.ai_ladder.stop_at_division;
            if (1..=10).contains(&stop_at) && div <= stop_at {
                self.stop_requested = true;
                self.goal_reached = true;
                self.stop_reason =
                    Some(format!("当前已到组别 {div}，达到设定的组别 {stop_at}，自动停止挂机"));
                return Some(BotAction::Nothing);
            }
        }
        self.attempts += 1;
        if self.attempts > 5 {
            self.home_round += 1;
            if self.home_round > 3 {
                self.home_round = 0;
                self.hub_try = 0;
                self.set_phase(AlPhase::Flow);
                return Some(BotAction::Wait(30000));
            }
            self.set_phase(AlPhase::Flow);
            self.hub_try = 0;
            return Some(BotAction::Back);
        }
        if !on_home || !Seq::current_menu(obs) {
            return Some(BotAction::Wait(350));
        }
        if self.attempts == 1 && Self::launch_target(obs) {
            return Some(BotAction::Confirm);
        }
        Some(self.seq.align_launch(4, 6))
    }

    fn launch_target(obs: &Observation) -> bool {
        // Only use the white-card probe on layouts with a measured upper-left label.
        !obs.probes.has_pixels || crate::probes::league_home_button(&obs.words, "前往比赛").is_none()
            || obs.probes.league_go_match_focused
    }
}

impl Default for AiLadderScenario {
    fn default() -> Self {
        Self::new()
    }
}

impl Scenario for AiLadderScenario {
    fn priority_control(&mut self, obs: &Observation, cfg: &AppConfig) -> Option<BotAction> {
        use crate::probes::LadderSkipFocus::*;
        let settings = &cfg.ai_ladder;
        if !settings.auto_skip_division || self.stop_requested {
            self.promotion_since = None;
            self.promotion_notice = None;
            self.promotion = None;
            return None;
        }
        let wait = Some(BotAction::Wait(220));
        if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels {
            if self.promotion.is_some_and(|(_, focus, sent)| focus == Approve
                && sent.elapsed() >= Duration::from_secs(15)) {
                self.stop_requested = true;
                self.stop_reason = Some("提前晋级已提交但未核实结果，已保留当前画面".into());
                return Some(BotAction::Nothing);
            }
            return self.promotion.and(wait);
        }
        // Two different receipts may appear back-to-back. Only handle them
        // after this scenario submitted the skip, never from a background title.
        if let Some((approved_division, Approve, sent)) = self.promotion {
            let new_round = obs.contains_joined("新的一轮开始了");
            if sent.elapsed() < Duration::from_secs(15)
                && (new_round || obs.contains_joined("已升级至组别"))
                && !obs.contains_any(&["取消", "支付", "购买", "覆盖", "消耗", "放弃", "删除"])
                && obs.words.iter().filter(|w| w.text.trim().eq_ignore_ascii_case("ok")
                    && (0.44..0.56).contains(&cx(w)) && (0.53..0.81).contains(&cy(w))).count() == 1
                && !obs.probes.unlabelled_popup_button && obs.popup_buttons.len() <= 1
            {
                if self.promotion_notice.is_some_and(|(last, at)| last == new_round
                    && at.elapsed() < Duration::from_millis(1500)) {
                    return wait;
                }
                self.promotion_notice = Some((new_round, Instant::now()));
                return Some(BotAction::Confirm.with_wait(350));
            }
            // Approval is a one-shot submission. Wait through unchanged or
            // partially-read dialogs; a fresh home with a new division (or an
            // observed promotion receipt) is required before navigating again.
            if classify_ai_ladder(obs) == AlScreen::DivisionHome && Seq::current_menu(obs)
                && !popup_on_top(obs) && !obs.contains_joined("跳过剩余比赛")
                && !obs.contains_joined("结束本轮前往下一轮")
                && parse_division(obs).is_some_and(|div| div < approved_division
                    || self.promotion_notice.is_some()) {
                self.promotion = None;
                self.promotion_since = None;
                self.promotion_notice = None;
                return None;
            }
            if sent.elapsed() >= Duration::from_secs(15) {
                self.stop_requested = true;
                self.stop_reason = Some("提前晋级已提交但未核实结果，已保留当前画面".into());
                return Some(BotAction::Nothing);
            }
            return wait;
        }
        let dialog = obs.contains_joined("跳过剩余比赛") || obs.contains_joined("结束本轮前往下一轮");
        let home = classify_ai_ladder(obs) == AlScreen::DivisionHome;
        let button = obs.words.iter().any(|w| w.text.trim() == "跳过"
            && (0.39..0.48).contains(&cx(w)) && (0.19..0.31).contains(&cy(w)));
        if !dialog && (!home || !button || popup_on_top(obs)) {
            self.promotion_since = None;
            self.promotion = None;
            return None;
        }
        if self.promotion_since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(15) {
            self.stop_requested = true;
            self.stop_reason = Some("提前晋级未能核实组别、焦点或下一页，已保留当前画面".into());
            return Some(BotAction::Nothing);
        }
        let Some(div) = parse_division(obs) else {
            return if dialog || self.promotion.is_some() { wait } else { None };
        };
        if !(4..=10).contains(&div) || (1..=10).contains(&settings.stop_at_division) && div <= settings.stop_at_division {
            self.promotion = None;
            return if dialog { wait } else { None };
        }
        if obs.contains_any(&["购买", "支付", "消耗", "覆盖", "放弃", "退出比赛"]) {
            return wait;
        }
        let Some(focus) = obs.probes.ladder_skip_focus else {
            // An unrelated focus (e.g. history) needs normal home alignment.
            return if dialog || self.promotion.is_some() { wait } else { None };
        };
        let action = match focus {
            Cancel | Approve if dialog && obs.contains_joined("取消") => {
                if focus == Cancel { BotAction::DpadUp } else { BotAction::Confirm }
            }
            Match | Info | Skip if !dialog && !obs.contains_joined("取消")
                && Seq::current_menu(obs) && obs.contains_joined("当前积分") => {
                if focus == Skip { BotAction::Confirm } else { BotAction::DpadRight }
            }
            _ => return wait,
        };
        if let Some((previous, last, at)) = self.promotion {
            if previous == div && last == focus && at.elapsed() < Duration::from_millis(1300) {
                return wait;
            }
        }
        self.seq.clear();
        self.set_phase(AlPhase::Home);
        self.last_division = Some(div);
        self.division_logged = div;
        self.last_rating = None;
        self.promotion_notice = None;
        self.promotion = Some((div, focus, Instant::now()));
        let message = match focus {
            Match | Info => "向右定位跳过按钮",
            Skip => "打开跳过剩余比赛提示",
            Cancel => "向上选择跳过",
            Approve => "确认跳过剩余比赛",
        };
        self.logs.push(format!("[AI排位] 组别 {div} 提前晋级 · {message}"));
        Some(action.with_wait(350))
    }

    fn menu_wait_reason(&self, obs: &Observation) -> Option<&'static str> {
        if !self.seq.is_empty() { return None; }
        match classify_ai_ladder(obs) {
            AlScreen::CategorySelect => Some("天梯类别定位"),
            AlScreen::DivisionHome => Some("天梯组别主页定位"),
            AlScreen::None if self.phase == AlPhase::Flow && matches!(classify_menu(obs), MenuScreen::MainMenu | MenuScreen::MatchHub) => Some("天梯入口定位"),
            _ => None,
        }
    }

    fn prepare_hub_return(&mut self) -> bool {
        if self.phase != AlPhase::Flow {
            return false;
        }
        self.hub_try = 0;
        self.hub_rechecks = 0;
        self.hub_entry_rounds = 0;
        self.hub_next_slot = None;
        self.hub_ocr_pinned = None;
        self.seq.clear();
        true
    }

    fn ui_ocr_request(&self, obs: &Observation, _cfg: &AppConfig) -> Option<crate::ui_ocr::UiOcrRequest> {
        use crate::ui_ocr::UiOcrRequest;
        match classify_ai_ladder(obs) {
            AlScreen::DivisionHome if !popup_on_top(obs) && parse_division(obs).is_none() =>
                Some(UiOcrRequest::Division),
            AlScreen::CategorySelect if !popup_on_top(obs)
                && !obs.contains_joined("对阵AI类别") && !obs.contains_joined("AI类别") =>
                Some(UiOcrRequest::AiCategory),
            AlScreen::None if classify_menu(obs) == MenuScreen::MatchHub =>
                UiOcrRequest::hub(obs, HUB_TARGET),
            _ => None,
        }
    }

    fn accepts_ui_ocr(&self, before: &Observation, after: &Observation) -> bool {
        classify_ai_ladder(before) == classify_ai_ladder(after)
    }

    fn id(&self) -> &'static str {
        "intlladder"
    }

    fn prepare_activity_reward(&mut self) -> bool {
        self.seq.clear();
        self.seq_screen = None;
        true
    }

    fn reset(&mut self) {
        *self = Self::new();
    }

    fn take_pending_logs(&mut self) -> Vec<String> {
        std::mem::take(&mut self.logs)
    }

    // 引擎级弹窗大脑让路：当前帧是周活动/我的联赛/锦标赛这类**别的模块残留页**时，
    // 那页的「继续 / 进入 / 领取」字高与位置都落在弹窗按钮带内，PopupBrain 会当成
    // 单键确认弹窗一路静默按 A（用户实机 2026-12-05：停在周活动页启动天梯，20 秒
    // 一步没动，日志只有一条 WaitAfter(Confirm, 2000)），启动引导的 B 永远轮不到。
    fn wants_fresh_ocr(&self) -> bool {
        self.promotion.is_some() || self.seq.wants_launch_ocr() || self.seq.wants_main_menu_ocr()
    }

    fn permits_unrelated_submenu_exit(&self) -> bool {
        self.phase == AlPhase::Flow && self.seq.is_empty()
            && self.hub_try == 0 && self.hub_entry_rounds == 0
            && !self.pm.is_active() && !self.stop_requested
    }

    fn clear_dialog_navigation(&mut self) {
        self.seq.clear();
        self.seq_screen = None;
    }

    fn suppress_popup_brain(&self, obs: &Observation) -> bool {
        // 只认「别的模块」的证据；天梯自己的组别/类别页（组别分布、当前实力评分）
        // 不算——那些页上的奖励/满级弹窗仍要弹窗大脑处理。
        let weekly = crate::match_brain::has_weekly_evidence(obs)
            || crate::scenarios::weekly::is_weekly_only(
                crate::scenarios::weekly::classify_weekly(obs),
            );
        let my_league = looks_like_league_home(obs)
            || obs.contains_joined("整体实力")
            || obs.contains_joined("我的联赛物品")
            || obs.contains_joined("种马")
            || obs.contains_joined("我的联赛积分");
        weekly || my_league || (self.phase == AlPhase::Flow && self.hub_try > 0 && self.seq.is_empty())
    }

    // M2 遗留边信道：委托给固有方法（`Self::…` 调固有方法，避免递归）。
    fn should_stop(&self) -> bool {
        Self::should_stop(self)
    }

    // P1-4/P1-19：天梯菜单认领（只有组别主页算菜单）。
    fn is_at_menu(&self, obs: &Observation) -> bool {
        Self::is_at_menu(self, obs)
    }

    fn stop_reason(&self) -> Option<String> {
        Self::stop_reason(self)
    }

    fn goal_completed(&self) -> bool {
        self.stop_requested && self.goal_reached
    }

    fn check_match_stop(
        &mut self,
        matches_done: i32,
        _key_matches_done: i32,
        cfg: &AppConfig,
    ) -> bool {
        Self::check_match_stop(self, matches_done, cfg)
    }

    // G23：Notifier 事件源——组别/评分从本场景状态回填，有就填，
    // 没有填空串/0，不编造。
    fn division(&self) -> String {
        self.last_division
            .map(|d| format!("Division {d}"))
            .unwrap_or_default()
    }

    // O1：数值版组别（与 `division()` 同源，宿主不再解析展示串）。
    fn division_number(&self) -> u32 {
        self.last_division.map(|d| d.max(0) as u32).unwrap_or(0)
    }

    fn rating(&self) -> u32 {
        self.last_rating.map(|r| r.max(0) as u32).unwrap_or(0)
    }

    fn step(&mut self, obs: &Observation, cfg: &AppConfig) -> BotAction {
        if let Some(action) = self.seq.dismiss_startup_overlay(obs) {
            return action;
        }
        let al = classify_ai_ladder(obs);
        // 周活动板块页特征（Flow 扫格误入、启动时停在该页都要 B 退回）。
        // 词表直接复用共享决策那份（C# `MatchBrain.HasWeeklyEvidence`）：
        // 「对阵AI」单独成立，且周活动自己的分类命中也算——原来只认自拼的
        // 「页签 且 卡名」组合，OCR 读残一个字就漏判。用户实机在这个页启动
        // 天梯，场景判成“自己页面”放行、共享决策判 HasConfirm 后一直按 A，
        // 20 秒一步没动（日志只有一条 WaitAfter(Confirm, 2000)）。
        let wk_here = crate::match_brain::has_weekly_evidence(obs)
            || crate::scenarios::weekly::is_weekly_only(
                crate::scenarios::weekly::classify_weekly(obs),
            );
        let wk_home_words = wk_here;
        let ml = if al == AlScreen::None {
            classify_menu(obs)
        } else {
            MenuScreen::Unknown
        };
        // 引擎已统一拦截陈旧证据；独立调用场景时也不推进比赛页动作队列。
        if obs.evidence_stale
            && (ml == MenuScreen::MatchHub || self.last_screen == MenuScreen::MatchHub)
        {
            return BotAction::Wait(HUB_MOVE_SETTLE_MS);
        }
        self.seq.reset_main_menu_on_exit(ml);
        if let Some(action) = self.seq.wait_for_match_hub() {
            return action;
        }
        if ml != MenuScreen::MatchHub {
            self.hub_rechecks = 0;
        }
        // 诊断日志：界面变化或每 3s 一条（放在 pm 之前，任何拦截都能看见）。
        // 2026-12-05 实机卡在周活动页时日志里只有一条 `WaitAfter(Confirm, 2000)`，
        // 完全看不出它把画面认成了什么、读到了哪些词。
        let cn_words = obs
            .words
            .iter()
            .filter(|w| w.text.chars().any(|c| c >= '\u{2E80}'))
            .count();
        if self.logged_screen != Some((al, ml, wk_here))
            || self.screen_log_at.elapsed() >= Duration::from_secs(3)
        {
            self.logged_screen = Some((al, ml, wk_here));
            self.screen_log_at = Instant::now();
            let mut words: Vec<&str> = obs.words.iter().map(|w| w.text.as_str()).collect();
            words.truncate(12);
            self.logs.push(format!(
                "[AI天梯] 界面={al:?}/{ml:?} · 周活动证据={wk_here} · 词{cn_words}={}",
                words.join("|")
            ));
        }
        if self.phase == AlPhase::Flow && self.hub_try > 0 && self.seq.is_empty() {
            let at_hub = crate::hub_tiles::is_real_match_hub(obs, ml == MenuScreen::MatchHub);
            let destination = ml == MenuScreen::MainMenu || al != AlScreen::None;
            let wrong_page = !destination && (wk_here
                    || looks_like_league_home(obs)
                    || super::weekly::is_tournament_page(obs)
                    || matches!(
                        ml,
                        MenuScreen::LeaguePage | MenuScreen::PointsPage | MenuScreen::ItemList
                    ));
            if let Some(action) = Seq::verify_hub_entry(
                obs, &mut self.hub_entry_rounds, at_hub, destination, wrong_page,
            ) {
                if action.is_back() {
                    if let Some(pinned) = self.hub_ocr_pinned.take() {
                        self.hub_next_slot = Some((pinned + 1) % 4);
                    }
                    self.logs.push(format!("[AI天梯] 进卡后未到类别页或组别主页（{ml:?}），按 B 退回重定位"));
                }
                return action;
            }
        }
        if ml == MenuScreen::MatchStartPage {
            self.last_match_start_at = Some(Instant::now());
        } else if matches!(
            ml,
            MenuScreen::InMatch
                | MenuScreen::FullTime
                | MenuScreen::LeaguePage
                | MenuScreen::MainMenu
                | MenuScreen::MatchHub
        ) || matches!(al, AlScreen::DivisionHome | AlScreen::CategorySelect)
        {
            self.last_match_start_at = None;
        }
        // 一个中文都读不到（加载黑屏/过场/只剩性能浮层）：分类不可信，等一拍。
        // 标题画面除外——它本来就只有「eFootball」这类 ASCII 词，等下去会
        // 挡住引擎层的 TitleGrace（3 分钟内见过比赛流程要等 30s 宽限）。
        if cn_words == 0 && super::needs_nonblank_frame(ml, obs) {
            let has_skip_detect = obs.detects.iter().any(|d| {
                d.c == crate::match_brain::CLASS_SKIP_PROMPT
                    && d.s >= 0.35
                    && d.x >= 0.72
                    && d.y >= 0.82
            });
            let pre_kickoff_cutscene = ml == MenuScreen::Unknown
                && self
                    .last_match_start_at
                    .is_some_and(|t| t.elapsed() <= Duration::from_secs(60))
                && obs.probes.has_pixels
                && !obs.mostly_black
                && !obs.evidence_stale
                && !obs.probes.dialog_panel_on_black
                && !obs.probes.unlabelled_popup_button
                && !obs.probes.corner_loading_spinner
                && obs.popup_buttons.is_empty();
            if pre_kickoff_cutscene {
                self.logs.push(format!(
                    "[天梯] 赛前过场放行快跳（motion_mad={:.1} motion={} skip_detect={has_skip_detect}）",
                    obs.probes.cutscene_motion_mad,
                    obs.probes.pre_match_cutscene_motion
                ));
                return BotAction::Nothing;
            }
            return BotAction::Wait(600);
        }
        // G06：赛后活动任务页优先拦截（与 C# `RunOnce` 开头同位置）。
        if let Some(a) = self
            .pm
            .step(obs, cfg.post_match_activity.auto_advance_weekly_tasks)
        {
            return a;
        }
        // G07：启动引导——停在别的模块页时 B 收敛回主菜单/比赛页；
        // 共用比赛流程界面立即放行（`wk_home_words` 是已算好的周活动残留证据）。
        // 注意：`LeagueSquadPage` 不在共用比赛流程里——它是联赛模块的站位页，
        // 对本场景是“其他模块残留页”，必须进引导（C# `IsSharedMatchFlow` 含它
        // 是因为联赛模块的换人巡逻用它；联赛模块那边它是本模块页，本就跳过）。
        let shared_flow = matches!(
            ml,
            MenuScreen::MatchStartPage
                | MenuScreen::InMatch
                | MenuScreen::FullTime
                | MenuScreen::DifficultyPage
                | MenuScreen::HasConfirm
                | MenuScreen::KeyMatchDialog
        );
        // 强证据：周活动页分类/活动卡、我的联赛自有页。命中时压过「共用流程
        // 放行」，否则这些页面被判 HasConfirm 时会直接按 A 乱走。
        let other_strong = wk_home_words
            || (ml == MenuScreen::LeaguePage && looks_like_league_home(obs))
            || ml == MenuScreen::PointsPage
            || ml == MenuScreen::ItemList;
        let attempts_before = self.guide.escape_attempts();
        if self.hub_try == 0 {
            if let Some(a) = self.guide.step(
                ml == MenuScreen::MainMenu,
                al != AlScreen::None,
                other_strong
                    || ml == MenuScreen::LeagueSquadPage
                    || obs.contains_joined("整体实力")
                    || obs.contains_joined("我的联赛物品")
                    || obs.contains_joined("种马"),
                ml == MenuScreen::MatchHub
                    && (crate::hub_tiles::is_real_match_hub(obs, true)
                        || crate::hub_tiles::visible_tile_slot(obs, "eFootball联赛").is_some()),
                shared_flow && !other_strong,
            ) {
                if self.guide.escape_attempts() != attempts_before {
                    self.logs.push(format!(
                        "[AI天梯] 检测到其他模块残留页，按 B 返回上级菜单（{}/6）· 界面={al:?}/{ml:?} 周活动={wk_here}",
                        self.guide.escape_attempts()
                    ));
                }
                return a;
            }
        }
        // 待发动作队列先排空，但每拍核对分类（B8）：排队期间界面变了
        // （如已按 A 离开当前页），剩下的键不再属于当前界面，清掉交回决策。
        if !self.seq.is_empty() {
            if let Some(prev) = self.seq_screen {
                if prev != (al, ml)
                    && !(prev.1 == MenuScreen::MainMenu && ml == MenuScreen::Unknown)
                {
                    self.seq.clear();
                }
            }
            if !self.seq.guard_page(obs, 0) {
                self.seq_screen = Some((al, ml));
            } else {
                if self.seq.reached_launch(obs) {
                    return BotAction::Wait(100);
                }
                if let Some(a) = self.seq.next() {
                    return a;
                }
            }
        }
        if let Some(action) = self.seq.finish_launch(obs, || {
            self.seq_screen == Some((al, ml)) && al == AlScreen::DivisionHome
                && !popup_on_top(obs) && Self::launch_target(obs)
        }) {
            return action;
        }
        self.seq_screen = Some((al, ml));
        let screen_name = (al, ml);
        if screen_name == (self.last_al, self.last_screen) {
            self.streak += 1;
        } else {
            self.streak = 0;
            self.last_al = al;
            self.last_screen = ml;
            self.attempts = 0;
        }
        let handled = match self.phase {
            AlPhase::Flow => self.handle_flow(al, ml, obs),
            AlPhase::Home => self.handle_home(al, ml, obs, cfg),
        };
        if let Some(a) = handled {
            return a;
        }
        // 通用流程（比赛中/终场/弹窗/起始页/标题画面）。
        match ml {
            // B1：比赛中不回 IdleTap，交给 MatchBrain（见 MyLeague 同款注释）。
            MenuScreen::InMatch => BotAction::Nothing,
            MenuScreen::FullTime => BotAction::Confirm,
            MenuScreen::HasConfirm => BotAction::Nothing,
            // B6：关键比赛弹窗与购买确认弹窗交给 MatchBrain 的专属处理
            //（Up+Confirm），本场景盲按 A 会落在取消上。
            MenuScreen::KeyMatchDialog | MenuScreen::PurchaseDialog => BotAction::Nothing,
            MenuScreen::MatchStartPage => BotAction::Confirm,
            // G04：暂停菜单不无条件按 B——交还 MatchBrain（见 MyLeague B4）。
            MenuScreen::MatchPause => BotAction::Nothing,
            // G16：标题画面宽限改走引擎/共享层统一逻辑（`TitleGrace`）；
            // 本场景只交还 Nothing。
            MenuScreen::TitleScreen => BotAction::Nothing,
            // 认不出 / 停在别的模块页：同样**不接管**，交共享决策逃生
            //（C# 的 `HandleAlAsync` 返回 null → `MatchBrain.Decide`）。
            // 这里原来一律 Wait(1500)：误入我的联赛/活动页或画面认不出时，
            // 场景既不推进也不退出，挂机就卡在这一屏。
            _ => BotAction::Nothing,
        }
    }
}

// ---------------------------------------------------------------------------
// 单测（P1-19：is_at_menu 钩子）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Detect, Word};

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

    fn obs(words: Vec<Word>, detects: Vec<Detect>) -> Observation {
        Observation {
            words,
            detects,
            ..Default::default()
        }
    }

    #[test]
    fn ladder_off_route_requires_idle_flow_and_no_pending_owner() {
        let mut scenario = AiLadderScenario::new();
        assert!(scenario.permits_unrelated_submenu_exit());
        scenario.phase = AlPhase::Home;
        assert!(!scenario.permits_unrelated_submenu_exit());
        scenario.phase = AlPhase::Flow;
        scenario.seq.push(BotAction::Confirm);
        assert!(!scenario.permits_unrelated_submenu_exit());
        scenario.seq.clear();
        scenario.hub_try = 1;
        assert!(!scenario.permits_unrelated_submenu_exit());
        scenario.hub_try = 0;
        scenario.hub_entry_rounds = 1;
        assert!(!scenario.permits_unrelated_submenu_exit());
        scenario.hub_entry_rounds = 0;
        scenario.stop_requested = true;
        assert!(!scenario.permits_unrelated_submenu_exit());
        scenario.stop_requested = false;
        let map = obs(vec![w("当前位置", 0.5, 0.9), w("下一步", 0.85, 0.9), w("奖励", 0.85, 0.1)], vec![]);
        assert!(scenario.pm.step(&map, true).is_some());
        assert!(scenario.pm.is_active());
        assert!(!scenario.permits_unrelated_submenu_exit());
    }

    #[test]
    fn ladder_home_needs_verified_focus_on_the_upper_left_card() {
        let mut scenario = AiLadderScenario::new();
        scenario.set_phase(AlPhase::Home);
        let mut frame = obs(vec![w("前往比赛", 0.10, 0.23), w("组别分布", 0.55, 0.6)], vec![]);
        frame.probes.has_pixels = true;
        let cfg = AppConfig::default();
        for _ in 0..13 {
            assert!(!scenario.step(&frame, &cfg).is_confirm());
        }
        frame.probes.league_go_match_focused = true;
        assert!(matches!(scenario.step(&frame, &cfg), BotAction::Wait(_)));
        assert!(scenario.wants_fresh_ocr());
        assert!(scenario.step(&frame, &cfg).is_confirm());
    }

    #[test]
    fn release_replay_ladder_skip_requires_current_division_and_button() {
        use crate::probes::LadderSkipFocus::*;
        let mut cfg = AppConfig::default();
        let mut s = AiLadderScenario::new();
        let mut o = obs(vec![w("组别7",0.1,0.1), w("前往比赛",0.1,0.2),
            w("当前积分",0.6,0.2), w("跳过",0.38,0.24)], vec![]);
        o.probes.has_pixels = true;
        o.probes.ladder_skip_focus = Some(Match);
        assert_eq!(s.priority_control(&o,&cfg), None);
        cfg.ai_ladder.auto_skip_division = true;
        cfg.ai_ladder.stop_at_division = 7;
        assert_eq!(s.priority_control(&o,&cfg), None);
        cfg.ai_ladder.stop_at_division = 3;
        for div in 1..=10 {
            o.replace_words(vec![w(&format!("组别{div}"),0.1,0.1), w("前往比赛",0.1,0.2),
                w("当前积分",0.6,0.2), w("跳过",0.38,0.24)]);
            let action = s.priority_control(&o,&cfg);
            if div < 4 { assert_eq!(action,None); } else {
                assert_eq!(action,Some(BotAction::DpadRight.with_wait(350)));
                assert_eq!(s.priority_control(&o,&cfg),Some(BotAction::Wait(220)));
            }
        }
        o.probes.ladder_skip_focus = Some(Skip);
        o.evidence_stale = true;
        assert_eq!(s.priority_control(&o,&cfg), Some(BotAction::Wait(220)));
        o.evidence_stale = false;
        o.replace_words(vec![w("组别7",0.1,0.1),w("前往比赛",0.1,0.2),w("当前积分",0.6,0.2),
            w("你可以跳过剩余的比赛",0.6,0.3)]);
        assert_eq!(s.priority_control(&o,&cfg),None);
        cfg.ai_ladder.stop_at_division = 7;
        s.streak = 2;
        assert_eq!(s.handle_home(AlScreen::DivisionHome, MenuScreen::Unknown, &o, &cfg), Some(BotAction::Nothing));
        assert!(s.stop_requested);
        s.reset();
        cfg.ai_ladder.stop_at_division = 3;
        o.replace_words(vec![w("组别7",0.1,0.1),w("跳过剩余比赛",0.4,0.3),w("取消",0.45,0.62)]);
        o.probes.ladder_skip_focus = Some(Cancel);
        assert_eq!(s.priority_control(&o,&cfg),Some(BotAction::DpadUp.with_wait(350)));
        o.probes.ladder_skip_focus = None;
        assert_eq!(s.priority_control(&o,&cfg),Some(BotAction::Wait(220)));
        o.probes.ladder_skip_focus = Some(Approve);
        assert_eq!(s.priority_control(&o,&cfg),Some(BotAction::Confirm.with_wait(350)));
    }

    #[test]
    fn release_replay_ladder_promotion_failure_is_not_a_goal_or_repeated_approval() {
        use crate::probes::LadderSkipFocus::*;
        let mut cfg = AppConfig::default();
        cfg.ai_ladder.auto_skip_division = true;
        cfg.ai_ladder.stop_at_division = 3;
        let mut s = AiLadderScenario::new();
        let mut o = obs(vec![w("组别7",0.1,0.1),w("跳过剩余比赛",0.4,0.3),w("取消",0.45,0.62)], vec![]);
        o.probes.has_pixels = true;
        o.probes.ladder_skip_focus = Some(Approve);
        assert_eq!(s.priority_control(&o,&cfg),Some(BotAction::Confirm.with_wait(350)));
        s.promotion = Some((7, Approve, Instant::now() - Duration::from_secs(2)));
        assert_eq!(s.priority_control(&o,&cfg),Some(BotAction::Wait(220)));
        let mut unknown = obs(vec![], vec![]);
        unknown.probes.has_pixels = true;
        assert_eq!(s.priority_control(&unknown,&cfg),Some(BotAction::Wait(220)));
        s.promotion = Some((7, Approve, Instant::now() - Duration::from_secs(16)));
        assert_eq!(s.priority_control(&o,&cfg),Some(BotAction::Nothing));
        assert!(s.should_stop());
        assert!(!s.goal_completed(), "verification failure must not advance the task queue");
        cfg.ai_ladder.stop_after_matches = 2;
        assert!(s.check_match_stop(2,&cfg) && !s.goal_completed(), "late match count cannot relabel failure");
        s.reset();
        s.promotion_since = Some(Instant::now() - Duration::from_secs(16));
        assert_eq!(s.priority_control(&o,&cfg),Some(BotAction::Nothing));
        assert!(s.should_stop() && !s.goal_completed());
        s.reset();
        cfg.ai_ladder.stop_after_matches = 2;
        assert!(s.check_match_stop(2,&cfg) && s.goal_completed());
        s.reset();
        s.streak = 2;
        let home = obs(vec![w("组别3",0.10,0.10), w("前往比赛",0.1,0.2),
            w("当前积分",0.6,0.2)],vec![]);
        assert_eq!(s.handle_home(AlScreen::DivisionHome, MenuScreen::Unknown, &home, &cfg), Some(BotAction::Nothing));
        assert!(s.goal_completed());
    }

    #[test]
    fn generic_league_page_does_not_stop_on_division_like_text() {
        let mut scenario = AiLadderScenario::new();
        scenario.streak = 1;
        let mut cfg = AppConfig::default();
        cfg.ai_ladder.stop_at_division = 3;
        let frame = obs(vec![w("组别3", 0.12, 0.12)], vec![]);
        assert_eq!(scenario.handle_home(AlScreen::None, MenuScreen::LeaguePage, &frame, &cfg), Some(BotAction::Wait(350)));
        assert!(!scenario.stop_requested);
        assert_eq!(scenario.last_division, None);
    }

    #[test]
    fn rating_joins_split_label_and_digits_but_not_neighboring_rank() {
        let narrow = |text, x, y, width| Word { w: width, ..w(text, x, y) };
        let frame = obs(vec![
            narrow("当前", 0.28, 0.4, 0.02),
            narrow("实力评分", 0.34, 0.4, 0.04),
            w("当前排名", 0.48, 0.4),
            narrow("1", 0.31, 0.46, 0.01),
            narrow("869", 0.322, 0.46, 0.03),
            narrow("12345", 0.48, 0.46, 0.06),
        ], vec![]);
        assert_eq!(parse_home_rating(&frame), Some(1869));
    }

    #[test]
    fn rating_only_updates_from_fresh_group_home_and_skips_unrated_groups() {
        let mut cfg = AppConfig::default();
        cfg.ai_ladder.stop_at_rating = 1800;
        let frame = obs(vec![
            w("组别3", 0.12, 0.12),
            w("当前实力评分", 0.3, 0.4),
            w("1869", 0.3, 0.46),
        ], vec![]);
        for (screen, stale, modal, div, expected_rating) in [
            (AlScreen::None, false, false, "组别3", Some(1700)),
            (AlScreen::DivisionHome, true, false, "组别3", Some(1700)),
            (AlScreen::DivisionHome, false, true, "组别3", Some(1700)),
            (AlScreen::DivisionHome, false, false, "组别4", None),
            (AlScreen::DivisionHome, false, false, "组别3", Some(1869)),
        ] {
            let mut scenario = AiLadderScenario::new();
            scenario.streak = 1;
            scenario.last_rating = Some(1700);
            let mut frame = frame.clone();
            frame.evidence_stale = stale;
            frame.words[0].text = div.to_string();
            if modal {
                frame.words.push(w("实力评分保持不变", 0.5, 0.3));
            }
            scenario.handle_home(screen, MenuScreen::LeaguePage, &frame, &cfg);
            assert_eq!(scenario.last_rating(), expected_rating);
            assert_eq!(scenario.stop_requested, expected_rating == Some(1869));
            assert_eq!(scenario.goal_completed(), expected_rating == Some(1869));
        }
    }

    fn hub_observation(tiles: &[(&str, f32)], focused: Option<usize>) -> Observation {
        Observation {
            focused_hub_slot: focused,
            words: std::iter::once(w("比赛", 0.11, 0.12))
                .chain(tiles.iter().map(|(title, x)| w(title, *x, 0.50)))
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn visible_hub_target_batches_moves_then_requires_current_focus() {
        let mut scenario = AiLadderScenario::new();
        let mut hub = hub_observation(
            &[("锦标赛", 0.11), ("活动", 0.42), ("eFootball™联赛", 0.72)],
            Some(0),
        );
        assert_eq!(classify_menu(&hub), MenuScreen::MatchHub);
        // Already at the real hub; skip startup guide and the initial settling frame.
        scenario.last_screen = MenuScreen::MatchHub;
        let cfg = AppConfig::default();
        assert_eq!(scenario.step(&hub, &cfg), BotAction::DpadRight);
        hub.evidence_stale = true;
        assert_eq!(scenario.step(&hub, &cfg), BotAction::Wait(HUB_MOVE_SETTLE_MS));
        hub.evidence_stale = false;
        assert_eq!(
            scenario.step(&hub, &cfg),
            BotAction::DpadRight.with_wait(HUB_MOVE_SETTLE_MS)
        );
        hub.focused_hub_slot = Some(2);
        assert_eq!(
            scenario.step(&hub, &cfg),
            BotAction::Confirm.with_wait(HUB_CONFIRM_SETTLE_MS)
        );
    }

    #[test]
    fn offscreen_hub_plan_moves_left_without_blind_confirm_on_missing_focus() {
        let mut scenario = AiLadderScenario::new();
        let hub = hub_observation(&[("初出茅庐", 0.42), ("我的联赛", 0.72)], Some(2));
        assert_eq!(scenario.try_hub_relative_move(&hub), Some(BotAction::DpadLeft));
        assert_eq!(
            scenario.seq.next(),
            Some(BotAction::DpadLeft.with_wait(HUB_MOVE_SETTLE_MS))
        );
        let no_focus = hub_observation(&[("活动", 0.42), ("eFootball联赛", 0.72)], None);
        for _ in 1..HUB_RELOCATE_LIMIT {
            assert_eq!(
                scenario.try_hub_relative_move(&no_focus),
                Some(BotAction::Wait(HUB_MOVE_SETTLE_MS))
            );
        }
        assert_eq!(
            scenario.try_hub_relative_move(&no_focus),
            Some(BotAction::Back.with_wait(2500))
        );
    }

    #[test]
    fn is_at_menu_on_division_home_and_category_select() {
        let s = AiLadderScenario::new();
        // 组别主页：前往比赛 + 组别特征词 → 菜单。
        let home = obs(
            vec![
                w("前往比赛", 0.45, 0.88),
                w("组别分布", 0.2, 0.20),
                w("当前积分", 0.2, 0.30),
            ],
            vec![],
        );
        assert!(s.is_at_menu(&home));
        // 对方阵容页：前往比赛 + btn_confirm，无组别特征词 → 不是菜单。
        let lineup = obs(
            vec![w("前往比赛", 0.45, 0.88), w("对方阵容", 0.4, 0.10)],
            vec![Detect {
                c: 2,
                s: 0.9,
                x: 0.45,
                y: 0.88,
                w: 0.12,
                h: 0.05,
            }],
        );
        assert!(!s.is_at_menu(&lineup));
        // 类别选择页 → 也是菜单（C# `MarkAtMenu` 对组别主页与类别页都调）。
        let category = obs(vec![w("对阵AI类别", 0.3, 0.4)], vec![]);
        assert!(s.is_at_menu(&category));
    }
}
