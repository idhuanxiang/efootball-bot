use super::*;

/// 道具类别（与游戏内「我的联赛物品」页一一对应）。
/// 对应 C# `MyLeagueBrain.MlItemKind`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MlItemKind {
    /// 经验值加成。
    ExpBoost,
    /// 教练强化。
    CoachBoost,
    /// 状态加成。
    ConditionBoost,
}

/// 一个待购道具目标：类别 + 档位（`2x/3x/4x`；`普通+/好+/杰出`；教练强化无档位）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MlItemTarget {
    /// 类别。
    pub kind: MlItemKind,
    /// 档位（教练强化为空）。
    pub level: String,
}

/// 物品页固定行序（C# `MyLeagueBrain.ExpectedItemRow`，用户提供）：
///
/// 第 1~3 行 = 状态加成（普通+/好+/杰出），第 4~6 行 = 经验值加成
///（2x/3x/4x），第 13 行 = 主教练强化。
#[must_use]
pub fn expected_item_row(target: &MlItemTarget) -> i32 {
    match target.kind {
        MlItemKind::ConditionBoost => match target.level.as_str() {
            "好+" => 2,
            "杰出" => 3,
            _ => 1,
        },
        MlItemKind::ExpBoost => match target.level.as_str() {
            "3x" => 5,
            "4x" => 6,
            _ => 4,
        },
        MlItemKind::CoachBoost => 13,
    }
}

/// 目标按物品页行序升序排序（增量下移购买，不回顶）。
/// 对应 C# `MyLeagueBrain.SortByItemRow`。
#[must_use]
pub fn sort_by_item_row(mut targets: Vec<MlItemTarget>) -> Vec<MlItemTarget> {
    targets.sort_by_key(expected_item_row);
    targets
}

/// 档位里的数字位：`"4x"` → 4。
pub(super) fn exp_digit(level: &str) -> Option<i32> {
    level
        .chars()
        .find(|c| c.is_ascii_digit())
        .and_then(|c| c.to_digit(10).map(|d| d as i32))
}

/// 状态档位等级：普通+ 1 / 好+ 2 / 杰出 3。
pub(super) fn condition_rank(level: &str) -> i32 {
    match level {
        "杰出" => 3,
        "好+" => 2,
        _ => 1,
    }
}

/// 主页面板是否已拥有该道具（C# `MyLeagueBrain.IsOwned` 的词级近似：
/// C# 按 OCR 行判，Rust 侧只有词块，按同行邻近词判）。
/// - 经验值：同行「经验值」词带数字位 ≥ 需求档位；
/// - 教练：出现「教练」；
/// - 状态：「状态」行档位 ≥ 需求档位。
#[must_use]
pub fn is_owned(obs: &Observation, target: &MlItemTarget) -> bool {
    match target.kind {
        MlItemKind::ExpBoost => {
            let want = exp_digit(&target.level).unwrap_or(2);
            let has_multiplier = |s: &str| -> bool {
                let n = norm(s).to_ascii_lowercase();
                let chars: Vec<char> = n.chars().collect();
                for i in 0usize..chars.len() {
                    if let Some(d) = chars[i].to_digit(10).map(|v| v as i32) {
                        if d >= want {
                            let prev = i.checked_sub(1).and_then(|j| chars.get(j)).copied();
                            let next = chars.get(i + 1).copied();
                            if matches!(prev, Some('x' | '×'))
                                || matches!(next, Some('x' | '×' | '倍'))
                            {
                                return true;
                            }
                        }
                    }
                }
                false
            };
            obs.words.iter().any(|w| {
                if !word_contains(w, "经验值") {
                    return false;
                }
                has_multiplier(&w.text)
                    || obs.words.iter().any(|w2| {
                        (cy(w2) - cy(w)).abs() < 0.05 && has_multiplier(&w2.text)
                    })
            })
        }
        MlItemKind::CoachBoost => obs.contains_joined("教练"),
        MlItemKind::ConditionBoost => {
            if !obs.contains_joined("状态") {
                return false;
            }
            let want = condition_rank(&target.level);
            ["普通+", "好+", "杰出"]
                .iter()
                .filter(|lv| obs.contains_joined(lv))
                .map(|lv| condition_rank(lv))
                .max()
                .is_some_and(|best| best >= want)
        }
    }
}




/// 购买流程阶段（C# `MyLeagueScenario.PurchasePhase`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PurchasePhase {
    /// 未介入（未配置/已满足）。
    Idle,
    /// 先按当前高亮定位兑换积分，认不准才走旧路线。
    GoingPoints,
    /// 积分页进入我的联赛物品。
    GoingItems,
    /// 物品页选购。
    Buying,
    /// 购完返回主页（重新判断）。
    Returning,
}

#[derive(Default)]
pub(super) struct HomePurchaseEntry {
    pub(super) seen: u8,
    pub(super) waits: u8,
    pub(super) submitted: bool,
}

impl HomePurchaseEntry {
    pub(super) fn blocked(obs: &Observation) -> bool {
        obs.evidence_stale || obs.mostly_black || obs.probes.dialog_panel_on_black
            || obs.probes.unlabelled_popup_button
            || obs.contains_any(&["取消", "付款确认", "积分不足", "下个赛季"])
            // The empty inventory hint is visible behind real dialogs too.
            // Check every occurrence, including labels split across OCR boxes.
            || obs.normalized_joined().match_indices("使用物品").any(|(pos, _)| {
                !obs.normalized_joined()[pos..].starts_with("使用物品来增强你的球队")
            })
    }

    pub(super) fn step(&mut self, obs: &Observation) -> Option<BotAction> {
        use crate::probes::LeaguePurchaseFocus::*;
        if Self::blocked(obs) {
            return Some(BotAction::Wait(250));
        }
        if !obs.probes.has_pixels && self.seen == 0 && !self.submitted {
            return None;
        }
        let focus = if obs.probes.has_pixels && crate::match_brain::has_my_league_home_layout(obs) {
            obs.probes.league_purchase_focus
        } else {
            None
        };
        if let Some(focus) = focus.filter(|_| !self.submitted) {
            let bit = 1_u8 << (focus as u8);
            if self.seen & bit == 0 {
                self.seen |= bit;
                self.waits = 0;
                return Some(match focus {
                    Points => {
                        self.submitted = true;
                        BotAction::Confirm
                    }
                    Go => BotAction::DpadDown,
                    InfoIcon => BotAction::DpadLeft,
                    // Right can land on Points or Record depending on the UI.
                    // Neither is confirmed until its new highlight is read.
                    Schedule | Info => BotAction::DpadRight,
                    Record | Advice => BotAction::DpadUp,
                });
            }
        }
        self.waits = self.waits.saturating_add(1);
        if self.submitted || self.seen != 0 {
            (self.waits <= if self.submitted { 6 } else { 4 }).then_some(BotAction::Wait(250))
        } else {
            (self.waits <= 1).then_some(BotAction::Wait(250))
        }
    }
}


#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum ItemSkipReason {
    InUse,
    InsufficientPoints,
    PopupBlocked,
    FocusLost,
    MultiplierMissing,
    BoundaryOrNoMove,
}

impl ItemSkipReason {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::InUse => "道具已在用",
            Self::InsufficientPoints => "积分不足",
            Self::PopupBlocked => "弹窗遮挡超时",
            Self::FocusLost => "焦点丢失",
            Self::MultiplierMissing => "倍率文字未核验",
            Self::BoundaryOrNoMove => "已到边界或按键无位移",
        }
    }
}

#[derive(Default)]
pub(super) struct ItemAim {
    pub(super) last_moved_from: Option<i32>,
    pub(super) polls: u8,
    overshoot_corrections: u8,
    stationary_retry_used: bool,
    stationary_frames: u8,
    pub(super) four_x_reacquire_until: Option<Instant>,
    pub(super) skip_reason: Option<ItemSkipReason>,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum ItemStep { Up, Down, Confirm, Wait, Skip }

impl ItemAim {
    pub(super) fn has_target_multiplier_text(obs: &Observation, want: i32) -> bool {
        let has_item_body_ocr = obs.words.iter().any(|w| {
            let cy = w.y + w.h * 0.5;
            (0.17..0.84).contains(&cy) && (0.19..0.85).contains(&w.x)
        });
        if !has_item_body_ocr {
            return true;
        }
        match want {
            4 => obs.contains_any(&["2x", "2X", "2×"]),
            5 => obs.contains_any(&["3x", "3X", "3×"]),
            6 => obs.contains_any(&["4x", "4X", "4×"]),
            _ => true,
        }
    }

    pub(super) fn step(&mut self, obs: &Observation, want: i32) -> ItemStep {
        // Only consecutive fresh views of the same row justify a second tap.
        // Keep the overall wait budget independent of that evidence.
        let stationary = std::mem::take(&mut self.stationary_frames);
        if obs.evidence_stale || obs.mostly_black {
            return ItemStep::Wait;
        }
        if obs.contains_joined("积分不足")
            || obs.contains_joined("点数不足")
            || obs.contains_joined("余额不足")
            || obs.contains_joined("insufficient")
        {
            self.skip_reason = Some(ItemSkipReason::InsufficientPoints);
            return ItemStep::Skip;
        }
        if obs.probes.has_pixels
            && !obs.probes.dialog_panel_on_black
            && !obs.probes.unlabelled_popup_button
        {
            if let Some(pick) = obs.probes.league_item_focus.filter(|p| p.row == want) {
                if pick.in_use {
                    self.skip_reason = Some(ItemSkipReason::InUse);
                    return ItemStep::Skip;
                }
                if (want == 6 && obs.probes.league_item_reread_row == Some(want))
                    || Self::has_target_multiplier_text(obs, want)
                {
                    return ItemStep::Confirm;
                }
            }
            let row = obs
                .probes
                .league_item_focus
                .map(|p| p.row)
                .or(obs.probes.league_item_directional_row);
            if let Some(row) = row.filter(|row| *row != want) {
                let closer = self
                    .last_moved_from
                    .is_none_or(|from| row.abs_diff(want) < from.abs_diff(want));
                let overshoot = self.overshoot_corrections < 1
                    && self
                        .last_moved_from
                        .is_some_and(|from| (from < want && row > want) || (from > want && row < want));
                // Do not give up on the target because one navigation tap
                // made no progress. Retry only after the normal fresh-frame
                // wait budget proves that the same non-target row still owns
                // focus. No retry on a lost focus, overlay, or overshoot.
                if self.last_moved_from == Some(row) {
                    self.stationary_frames = stationary.saturating_add(1);
                }
                if !self.stationary_retry_used && self.stationary_frames >= 5 {
                    self.stationary_retry_used = true;
                    self.polls = 0;
                    return if row < want { ItemStep::Down } else { ItemStep::Up };
                }
                if closer || overshoot {
                    if overshoot && !closer {
                        self.overshoot_corrections += 1;
                    }
                    self.last_moved_from = Some(row);
                    self.polls = 0;
                    return if row < want {
                        ItemStep::Down
                    } else {
                        ItemStep::Up
                    };
                }
            }
        }
        self.polls = self.polls.saturating_add(1);
        // The first frame after entering the list can also lack a readable
        // focus. Use the same bounded, input-free review as after scrolling.
        if self.polls > 4
            && want == 6
            && obs.probes.has_pixels
            && !obs.probes.dialog_panel_on_black
            && !obs.probes.unlabelled_popup_button
            && obs.probes.league_item_focus.is_none()
            && obs.probes.league_item_directional_row.is_none()
        {
            let until = self.four_x_reacquire_until.get_or_insert_with(|| {
                Instant::now() + Duration::from_millis(2000)
            });
            if Instant::now() < *until {
                return ItemStep::Wait;
            }
        }
        if self.polls <= 4 {
            ItemStep::Wait
        } else {
            self.skip_reason = Some(
                if obs.probes.dialog_panel_on_black || obs.probes.unlabelled_popup_button {
                    ItemSkipReason::PopupBlocked
                } else if obs.probes.league_item_focus.is_some_and(|p| p.row == want) {
                    ItemSkipReason::MultiplierMissing
                } else if obs.probes.league_item_focus.is_none()
                    && obs.probes.league_item_directional_row.is_none()
                {
                    ItemSkipReason::FocusLost
                } else {
                    ItemSkipReason::BoundaryOrNoMove
                },
            );
            ItemStep::Skip
        }
    }
}


/// A flick is only an attempt after the unobstructed home panel settles.
#[derive(Default)]
pub(super) struct PanelReview {
    pub(super) pending_since: Option<Instant>,
    pub(super) failures: u8,
    pub(super) unreadable: u8,
    multiplier_misses: u8,
    pub(super) fallback_started: bool,
    pub(super) skip_unreadable: bool,
    pub(super) verified: bool,
}

impl PanelReview {
    pub(super) fn interrupt(&mut self) {
        self.pending_since = None;
        self.unreadable = 0;
    }

    pub(super) fn needs_frame(&self) -> bool {
        self.pending_since.is_some() || self.unreadable > 0 || matches!(self.multiplier_misses, 1 | 2)
    }
}


impl MyLeagueScenario {
    /// 按配置生成待购道具清单（C# `EnsureConfiguredItems`，按行序排序）。
    pub(super) fn configured_items(cfg: &AppConfig) -> Vec<MlItemTarget> {
        let c = &cfg.my_league;
        let mut targets = Vec::new();
        if c.buy_exp_boost {
            targets.push(MlItemTarget {
                kind: MlItemKind::ExpBoost,
                level: c.exp_boost_level.clone(),
            });
        }
        if c.buy_coach_boost {
            targets.push(MlItemTarget {
                kind: MlItemKind::CoachBoost,
                level: String::new(),
            });
        }
        if c.buy_condition_boost {
            targets.push(MlItemTarget {
                kind: MlItemKind::ConditionBoost,
                level: c.condition_level.clone(),
            });
        }
        sort_by_item_row(targets)
    }


    /// 主页面板核验（C# `EvaluatePanelAsync`；G17：调用前先由
    /// `handle_purchase` 做 `RsFlick(Left)` 收回面板）：
    /// 全部已拥有 → 满足，正常开赛；缺项 → 进 `GoingPoints`；
    /// 重验超 2 次仍缺 → 本场放弃核验（下场自动重试）。
    /// 返回 `Some(action)` = 本轮已处理。
    pub(super) fn evaluate_panel(&mut self, obs: &Observation, targets: &[MlItemTarget]) -> Option<BotAction> {
        let missing: Vec<_> = targets.iter()
            .filter(|t| !self.unverified_items.contains(t) && !is_owned(obs, t)).collect();
        if missing.is_empty() {
            self.purchase_satisfied = true;
            self.phase = PurchasePhase::Idle;
            self.nav_attempts = 0;
            self.panel = PanelReview::default();
            self.panel_switch_attempts = 0;
            return Some(BotAction::Wait(300));
        }
        if self.verify_retries >= 2 {
            self.verify_retries += 1;
            self.purchase_satisfied = true;
            self.phase = PurchasePhase::Idle;
            self.nav_attempts = 0;
            return Some(BotAction::Wait(300));
        }
        self.verify_retries += 1;
        self.attempted_items.clear();
        self.phase = PurchasePhase::GoingPoints;
        self.home_purchase_entry = HomePurchaseEntry::default();
        self.nav_attempts = 0;
        Some(BotAction::Wait(1200))
    }

    pub(super) fn review_exp_panel(&mut self, obs: &Observation, targets: &[MlItemTarget], exp: &MlItemTarget, now: Instant) -> BotAction {
        if obs.evidence_stale {
            return BotAction::Wait(200);
        }
        if !Seq::current_menu(obs) || HomePurchaseEntry::blocked(obs)
            || !obs.popup_buttons.is_empty() || has_ok_button(obs)
        {
            self.panel.interrupt();
            return BotAction::Wait(200);
        }
        let items = obs.contains_joined("使用的物品");
        let challenge = obs.contains_joined("挑战");
        if items && !challenge {
            self.panel.interrupt();
            self.panel.failures = 0;
            let observed = ["4x", "3x", "2x"].into_iter().find(|level| {
                is_owned(obs, &MlItemTarget { kind: MlItemKind::ExpBoost, level: (*level).into() })
            });
            if exp.level == "4x" && observed.is_none()
                && !obs.words.iter().any(|w| w.text.trim() == "无")
                && !obs.contains_joined("没有正在使用的物品")
            {
                // 面板标题可见不代表倍率已读清。两次新帧后复用列表核对及防重复购买保护。
                self.panel.multiplier_misses += 1;
                if self.panel.multiplier_misses < 3 {
                    return BotAction::Wait(200);
                }
                return self.fallback_exp_panel(obs, exp);
            }
            self.panel.multiplier_misses = 0;
            let observed = observed.unwrap_or("未读到倍率");
            let action = self.evaluate_panel(obs, targets);
            self.panel.verified = is_owned(obs, exp);
            let outcome = if self.phase == PurchasePhase::GoingPoints {
                "进入积分页核对缺项"
            } else if self.panel.verified {
                "经验加成已满足"
            } else {
                "未能确认，本场不重复购买"
            };
            self.logs.push(format!("[我的联赛] 物品面板目标 {}，识别结果 {observed}，{outcome}", exp.level));
            return if self.purchase_satisfied { BotAction::RsFlickLeft } else { action.unwrap_or(BotAction::Wait(300)) };
        }

        if let Some(sent) = self.panel.pending_since {
            if now.saturating_duration_since(sent) < PANEL_SETTLE {
                return BotAction::Wait(180);
            }
            self.panel.pending_since = None;
            self.panel.failures += 1;
        }
        if challenge && !items && self.panel.failures < 2 {
            self.panel.unreadable = 0;
            self.panel.pending_since = Some(now);
            return BotAction::RsFlickRight;
        }
        self.panel.unreadable += 1;
        if self.panel.failures < 2 && self.panel.unreadable < 3 {
            return BotAction::Wait(220);
        }
        self.panel.interrupt();
        self.fallback_exp_panel(obs, exp)
    }

    fn fallback_exp_panel(&mut self, obs: &Observation, exp: &MlItemTarget) -> BotAction {
        if self.panel.fallback_started || self.attempted_items.contains(exp) || self.unverified_items.contains(exp) {
            // The list already made a decision this match. Never submit a second purchase
            // solely because the home panel could not be read after returning.
            self.logs.push(format!("[我的联赛] {} 面板仍不可读，已尝试列表核对，本场不重复购买，继续比赛", exp.level));
            self.panel.skip_unreadable = true;
            return BotAction::RsFlickLeft;
        }
        if !crate::match_brain::has_my_league_home_layout(obs)
            && obs.probes.league_purchase_focus.is_none()
        {
            // Never start blind shop navigation on a partial screen.
            self.logs.push("[我的联赛] 未能核实主页布局，本场跳过道具核对，不执行购买".into());
            self.panel.skip_unreadable = true;
            return BotAction::Wait(300);
        }
        self.logs.push(format!("[我的联赛] 面板未核实 {}，转到物品列表检查使用状态", exp.level));
        self.panel.fallback_started = true;
        self.phase = PurchasePhase::GoingPoints;
        self.home_purchase_entry = HomePurchaseEntry::default();
        self.nav_attempts = 0;
        BotAction::Wait(300)
    }

    /// 道具购买状态机（C# `HandlePurchaseAsync` 移植；RsFlick 步骤见模块文档）。
    /// 返回 `Some(action)` = 已介入，`None` = 交正常流程。
    pub(super) fn handle_purchase(
        &mut self,
        screen: MenuScreen,
        obs: &Observation,
        cfg: &AppConfig,
    ) -> Option<BotAction> {
        let targets = Self::configured_items(cfg);
        if targets.is_empty() || self.purchase_satisfied {
            return None;
        }
        // 「积分不足」弹窗后本场跳过核验直接开赛，不再反复进店空转。
        if self.insufficient_points {
            return None;
        }
        // Resume an open shop only with a verified row. Never re-arm while returning.
        if screen == MenuScreen::ItemList
            && (self.phase == PurchasePhase::GoingItems
                || (matches!(self.phase, PurchasePhase::Idle | PurchasePhase::GoingPoints)
                    && self.mode_id == "intl"
                    && (crate::match_brain::has_item_list_focus(obs)
                        || crate::match_brain::has_league_item_list_layout(obs))))
        {
            self.phase = PurchasePhase::Buying;
            self.nav_attempts = 0;
            self.item_aim = ItemAim::default();
        }
        match self.phase {
            PurchasePhase::Idle => {
                if screen != MenuScreen::LeaguePage || !obs.contains_joined("前往比赛") {
                    return None;
                }
                if let Some(exp) = targets.iter().find(|t| t.kind == MlItemKind::ExpBoost && self.mode_id == "intl") {
                    if self.panel.skip_unreadable {
                        return None;
                    }
                    return Some(self.review_exp_panel(obs, &targets, exp, Instant::now()));
                }
                if obs.contains_joined("使用的物品") {
                    let res = self.evaluate_panel(obs, &targets);
                    if self.purchase_satisfied {
                        return Some(BotAction::RsFlickLeft);
                    }
                    return res;
                }
                // G17：面板是「挑战」时 `RsFlick(Right)` 切换面板（C# 两次）；
                // 两次都切不过去则 `RsFlick(Left)` 收回，下场回主页再试。
                if obs.contains_joined("挑战") {
                    if self.panel_switch_attempts < 2 {
                        self.panel_switch_attempts += 1;
                        return Some(BotAction::RsFlickRight);
                    }
                    self.purchase_satisfied = true; // Optional panel check exhausted for this match.
                    return Some(BotAction::RsFlickLeft);
                }
                // 面板读不出：不介入，正常开赛（下场回主页再试）。
                None
            }
            PurchasePhase::GoingPoints => {
                if screen == MenuScreen::PointsPage {
                    self.phase = PurchasePhase::GoingItems;
                    self.nav_attempts = 0;
                    self.points_entry = PointsEntry::new(cfg);
                    return self.points_entry.step(obs).or(Some(BotAction::Wait(300)));
                }
                if screen != MenuScreen::LeaguePage {
                    self.nav_attempts += 1;
                    if self.nav_attempts > 4 {
                        self.phase = PurchasePhase::Idle;
                        self.nav_attempts = 0;
                        return Some(BotAction::Back);
                    }
                    return None;
                }
                if self.nav_attempts == 0 || self.home_purchase_entry.submitted {
                    if let Some(action) = self.home_purchase_entry.step(obs) {
                        return Some(action);
                    }
                    if self.home_purchase_entry.submitted {
                        self.logs.push("[我的联赛] 已确认兑换积分高亮，但未核验进页；本轮不重复按 A".into());
                        self.phase = PurchasePhase::Idle;
                        self.purchase_satisfied = true;
                        return Some(BotAction::Wait(250));
                    }
                    self.logs.push("[我的联赛] 兑换积分焦点未核验，改走原导航路线".into());
                }
                if self.nav_attempts >= 4 {
                    self.phase = PurchasePhase::Idle;
                    self.nav_attempts = 0;
                    return None;
                }
                self.nav_attempts += 1;
                // 盲归位序列：先回左上「前往比赛」（左×4+上×6），再 下×2 → 右 → 上×2 → A。
                self.seq.push_n(BotAction::DpadLeft, 4);
                self.seq.push_n(BotAction::DpadUp, 6);
                self.seq.push_n(BotAction::DpadDown, 2);
                self.seq.push(BotAction::DpadRight);
                self.seq.push_n(BotAction::DpadUp, 2);
                self.seq.push(BotAction::Confirm);
                self.seq.next()
            }
            PurchasePhase::GoingItems => {
                if screen != MenuScreen::PointsPage {
                    self.nav_attempts += 1;
                    if self.nav_attempts > 3 {
                        self.phase = PurchasePhase::Idle;
                        self.nav_attempts = 0;
                        return None;
                    }
                    return None;
                }
                if let Some(action) = self.points_entry.step(obs) { return Some(action); }
                let reason = if self.points_entry.submitted { "确认后未见物品列表" }
                    else if self.points_entry.moved { "右移后未确认物品高亮" }
                    else { "未识别到积分页焦点" };
                self.logs.push(format!("[我的联赛] {reason}，跳过本场道具购买"));
                self.phase = PurchasePhase::Returning;
                self.purchase_satisfied = true;
                self.nav_attempts = 0;
                Some(BotAction::Back)
            }
            PurchasePhase::Buying => {
                if let Some(deadline) = self.item_dialog_deadline {
                    let is_dialog = screen == MenuScreen::PurchaseDialog
                        || (screen == MenuScreen::HasConfirm
                            && (obs.contains_joined("使用物品")
                                || obs.contains_joined("消耗我的联赛积分")));
                    if is_dialog && !obs.evidence_stale && !obs.mostly_black {
                        self.item_dialog_deadline = None;
                    } else if Instant::now() < deadline {
                        // The list can still be visible after A. Do not mark the item
                        // attempted or send B while the game's dialog is opening.
                        return Some(BotAction::Wait(100));
                    } else {
                        // Preserve the existing bounded recovery if the dialog
                        // never opens; do not submit A a second time.
                        self.item_dialog_deadline = None;
                    }
                }
                // 「积分不足」弹窗：本场关弹窗回主页后跳过核验直接开赛，
                // 不再反复进店空转。
                if matches!(screen, MenuScreen::PurchaseDialog | MenuScreen::HasConfirm)
                    && (obs.contains_joined("积分不足") || obs.contains_joined("insufficient"))
                {
                    self.insufficient_points = true;
                    self.phase = PurchasePhase::Idle;
                    self.pending_target = None;
                    return Some(BotAction::Back);
                }
                if screen == MenuScreen::PurchaseDialog || screen == MenuScreen::HasConfirm {
                    // 确认弹窗交给通用推进（按 A）。
                    return None;
                }
                if screen != MenuScreen::ItemList {
                    return None;
                }
                // 本轮不立即重复尝试同一项；回主页的原有面板核验判断实际拥有状态。
                if let Some(done) = self.pending_target.take() {
                    self.attempted_items.insert(done);
                }
                let next = targets.iter().find(|t| !self.attempted_items.contains(t)
                    && !self.unverified_items.contains(t)).cloned();
                let Some(target) = next else {
                    self.phase = PurchasePhase::Returning;
                    return Some(BotAction::Back);
                };
                // OCR「使用中」同行预检：该类同档已在用 → 跳过购买。
                let in_use_same_line = obs.words.iter().any(|uw| {
                    word_contains(uw, "使用中")
                        && obs.words.iter().any(|kw| {
                            (cy(kw) - cy(uw)).abs() < 0.04
                                && match target.kind {
                                    MlItemKind::ExpBoost => {
                                        word_contains(kw, "经验值")
                                            && (target.level.is_empty()
                                                || obs.words.iter().any(|tw| {
                                                    (cy(tw) - cy(uw)).abs() < 0.04
                                                        && norm(&tw.text)
                                                            .eq_ignore_ascii_case(&target.level)
                                                }))
                                    }
                                    MlItemKind::CoachBoost => word_contains(kw, "教练"),
                                    MlItemKind::ConditionBoost => word_contains(kw, "状态"),
                                }
                        })
                });
                if in_use_same_line {
                    self.attempted_items.insert(target);
                    self.item_aim = ItemAim::default();
                    return Some(BotAction::Wait(300));
                }
                let want_row = expected_item_row(&target);
                match self.item_aim.step(obs, want_row) {
                    ItemStep::Up => Some(BotAction::DpadUp),
                    ItemStep::Down => Some(BotAction::DpadDown),
                    ItemStep::Confirm => {
                        self.pending_target = Some(target);
                        self.item_dialog_deadline = Some(Instant::now() + Duration::from_secs(2));
                        self.item_aim = ItemAim::default();
                        Some(BotAction::Confirm)
                    }
                    ItemStep::Wait => {
                        // Review the first animation frame promptly, then back off
                        // on a stationary row. Keep the original four-poll budget.
                        let delay = match (self.item_aim.last_moved_from, self.item_aim.polls) {
                            (Some(_), 1) => 80,
                            (_, 3..) => 160,
                            _ => 120,
                        };
                        Some(BotAction::Wait(delay))
                    }
                    ItemStep::Skip => {
                        let reason = self.item_aim.skip_reason;
                        if reason == Some(ItemSkipReason::InsufficientPoints) {
                            self.insufficient_points = true;
                            self.logs.push("[我的联赛] 检测到积分不足，跳过物品购买".into());
                        } else if reason == Some(ItemSkipReason::InUse) {
                            self.logs.push("[我的联赛] 道具已在用，跳过本项".into());
                        } else {
                            self.logs.push(format!(
                                "[我的联赛] 未核验第 {want_row} 行（{}），最后移动起点 {:?}，本场不再重进查找该项",
                                reason.map_or("未知原因", ItemSkipReason::label),
                                self.item_aim.last_moved_from
                            ));
                            self.item_miss = true;
                            self.unverified_items.insert(target.clone());
                        }
                        self.attempted_items.insert(target);
                        self.item_aim = ItemAim::default();
                        Some(BotAction::Wait(250))
                    }
                }
            }
            PurchasePhase::Returning => {
                if screen == MenuScreen::LeaguePage && obs.contains_joined("前往比赛") {
                    self.phase = PurchasePhase::Idle;
                    self.nav_attempts = 0;
                    return Some(BotAction::Wait(600));
                }
                self.nav_attempts += 1;
                if self.nav_attempts > 5 {
                    self.phase = PurchasePhase::Idle;
                    self.nav_attempts = 0;
                    return None;
                }
                Some(BotAction::Back)
            }
        }
    }

}
