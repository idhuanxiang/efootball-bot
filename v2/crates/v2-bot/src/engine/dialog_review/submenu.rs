use super::*;
use super::notice::shared_inbox_heading;

const SUBMENU_SAME_LIMIT: u8 = 3;
const SUBMENU_CHAIN_LIMIT: u8 = 9;
const SUBMENU_LOOP_WINDOW: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct SubmenuRecovery {
    chain: Option<SubmenuChain>,
    pub(super) departure: Option<(&'static str, Instant)>,
    completed: std::collections::VecDeque<SubmenuCompleted>,
    match_progress: Option<(u32, u32)>,
}

struct SubmenuChain {
    last_menu: &'static str,
    last_back: Instant,
    attempts: Vec<(&'static str, Instant, u8)>,
    total_backs: u8,
}

struct SubmenuCompleted {
    menu: &'static str,
    destination: &'static str,
    at: Instant,
    entered_again: bool,
}

impl SubmenuRecovery {
    pub(super) fn sync_match_progress(&mut self, matches: u32, skipped: u32) {
        let progress = (matches, skipped);
        if self.match_progress != Some(progress) {
            *self = Self { match_progress: Some(progress), ..Default::default() };
        }
    }

    pub(super) fn needs_read(&self) -> bool {
        self.departure.is_some() || self.chain.as_ref().is_some_and(|s| s.last_back.elapsed() < Duration::from_secs(3))
    }

    fn prune(&mut self, now: Instant) {
        self.completed.retain(|c| now.saturating_duration_since(c.at) <= SUBMENU_LOOP_WINDOW);
    }

    pub(super) fn observe(&mut self, normal: Option<&'static str>, now: Instant) -> bool {
        // No generic "not the wrong page" reset. Unknown, black, old OCR and
        // transaction/foreground frames invalidate the pending departure.
        let Some(normal) = normal else { self.departure = None; return false; };
        if normal == "比赛中" {
            let recovered = self.chain.is_some();
            self.chain = None;
            self.departure = None;
            self.completed.clear();
            return recovered;
        }
        if self.chain.is_none() { return false; }
        if let Some((_, since)) = self.departure {
            let gap = now.saturating_duration_since(since);
            if gap < Duration::from_millis(150) { return false; }
            if gap <= Duration::from_secs(5) {
                let chain = self.chain.take().expect("pending submenu");
                self.departure = None;
                self.prune(now);
                if self.completed.len() == 12 { self.completed.pop_front(); }
                self.completed.push_back(SubmenuCompleted {
                    menu: chain.attempts.first().map_or(chain.last_menu, |(menu, _, _)| *menu),
                    destination: normal, at: now, entered_again: false,
                });
                return true;
            }
        }
        self.departure = Some((normal, now));
        false
    }

    // Only the actually emitted A on a verified normal business page can
    // establish an A/B recurrence; independent manual revisits don't count.
    pub(super) fn note_confirm(&mut self, normal: &'static str, now: Instant) {
        self.prune(now);
        if self.chain.is_none() {
            if let Some(previous) = self.completed.back_mut().filter(|p| p.destination == normal) {
                previous.entered_again = true;
            }
        }
    }

    pub(super) fn is_reentry_loop(&mut self, menu: &'static str, now: Instant) -> bool {
        self.prune(now);
        self.chain.is_none() && self.completed.iter().any(|entry| {
            entry.menu == menu && self.completed.iter().filter(|c| {
                c.menu == menu && c.destination == entry.destination && c.entered_again
            }).count() >= 3
        })
    }
}

pub(super) fn submenu_normal_anchor(id: &str, obs: &Observation, page: PageKind) -> Option<&'static str> {
    use crate::scenarios::{MenuScreen, classify_menu};
    use crate::scenarios::weekly::{WkScreen, classify_weekly};
    use crate::scenarios::ai_ladder::{AlScreen, classify_ai_ladder};
    use crate::scenarios::stud::{StudScreen, classify_stud};
    if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels || obs.probes.pitch_like
        || obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button
        || !obs.popup_buttons.is_empty() || obs.probes.dialog_panel_on_black
        || matches!(page, PageKind::Black | PageKind::InMatch | PageKind::MatchPause | PageKind::PurchaseDialog | PageKind::PaymentConfirmDialog)
    { return None; }
    let has = |label, left: f32, right: f32, top: f32, bottom: f32| {
        crate::perception::find_local_label(&obs.words, label, |w| {
            (left..right).contains(&crate::scenarios::cx(w))
                && (top..bottom).contains(&crate::scenarios::cy(w)) && w.score.is_finite() && w.score >= 0.70
        }).is_some()
    };
    let label = |text| has(text, 0.0, 1.0, 0.0, 0.98);
    // The genuine league-home points tile is navigation evidence, not a
    // transaction. Its noisy icon can merge with the exact text in OCR.
    // Exclude only that located token for this recovery-cycle bookkeeping.
    let local = if id == "intl" {
        crate::screen_predicates::without_league_home_exchange_tile(obs)
    } else {
        obs.clone()
    };
    if crate::engine::popup_safety::sensitive_reason(&local).is_some() { return None; }
    let menu = classify_menu(obs);
    if menu == MenuScreen::MainMenu && ["比赛", "我的球队", "合约", "商店"].iter().filter(|x|label(**x)).count() >= 3 {
        return Some("游戏主菜单");
    }
    if menu == MenuScreen::MatchHub && crate::hub_tiles::is_real_match_hub(obs,true) && ["我的联赛", "活动", "联赛"].iter().filter(|x|label(**x)).count() >= 2 {
        return Some("比赛入口");
    }
    if id == "intl" && has("前往比赛",0.03,0.42,0.10,0.42) && has("赛程表",0.03,0.52,0.20,0.75)
        && ["兑换积分","赛事信息","比赛记录","赛季纪录","排名"].iter().any(|x|label(*x))
        && classify_weekly(obs) == WkScreen::None && classify_ai_ladder(obs) == AlScreen::None
    { return Some("我的联赛主页"); }
    if id == "intlweekly" {
        match classify_weekly(obs) {
            WkScreen::EventsList if label("对阵AI") && label("对阵玩家") => return Some("每周活动列表"),
            WkScreen::EventHome if label("前往比赛") && (label("主要奖励") || label("活动积分")) => return Some("每周活动主页"),
            _ => {}
        }
    }
    if id == "intlladder" {
        match classify_ai_ladder(obs) {
            AlScreen::CategorySelect if label("对阵AI类别") && label("对阵玩家类别") => return Some("联赛类别"),
            AlScreen::DivisionHome if label("前往比赛") && (label("组别分布") || label("当前积分")) => return Some("排位主页"),
            _ => {}
        }
    }
    match (id,classify_stud(obs)) {
        ("intlstudbuy",StudScreen::ContractHome) if label("合约") && label("普通球员") => Some("合约首页"),
        ("intlstudbuy",StudScreen::ContractPlayerList) if label("普通球员") && label("排序") => Some("普通球员列表"),
        ("intlstudtrain",StudScreen::MyTeamHome) if label("我的球队") && label("球员") => Some("我的球队首页"),
        ("intlstudtrain",StudScreen::SquadList) if label("全部球员") && label("筛选") => Some("全部球员列表"),
        ("intlstud",StudScreen::ContractHome) if label("合约") && label("普通球员") => Some("合约首页"),
        ("intlstud",StudScreen::ContractPlayerList) if label("普通球员") && label("排序") => Some("普通球员列表"),
        ("intlstud",StudScreen::MyTeamHome) if label("我的球队") && label("球员") => Some("我的球队首页"),
        ("intlstud",StudScreen::SquadList) if label("全部球员") && label("筛选") => Some("全部球员列表"),
        _ => None,
    }
}

impl BotEngine {
    pub(in crate::engine) fn stud_departure_intent(&self, obs: &Observation) -> Option<super::StudExit> {
        let id=self.active_scenario_id()?;
        if self.collection_guard || self.match_active || self.session.paused {
            return None;
        }
        let idle_destination = matches!(id,"intl"|"intlweekly"|"intlladder")
            && self.active.is_some_and(|i|self.scenarios[i].permits_unrelated_submenu_exit());
        idle_destination.then(||super::verified_stud_exit(obs)).flatten()
    }

    pub(in crate::engine) fn leave_wrong_submenu(&mut self, obs: &Observation, page: PageKind, fresh: bool, now: Instant) -> Option<BotAction> {
        self.dialog_review.submenu.sync_match_progress(self.matches_done, self.skipped_matches);
        let action = self.leave_wrong_submenu_inner(obs, page, fresh, now);
        if self.dialog_review.submenu.chain.is_some() {
            let normal = if action.is_none() && fresh {
                self.active_scenario_id().and_then(|id| submenu_normal_anchor(id, obs, page))
            } else { None };
            if self.dialog_review.submenu.observe(normal, now) {
                self.diag_logs.push("[导航] 已连续核验正常业务页面，结束本次子菜单恢复周期".into());
            }
        }
        action
    }

    pub(in crate::engine) fn note_submenu_navigation_press(&mut self, obs: &Observation, action: &BotAction, now: Instant) {
        if !action.is_confirm() || self.dialog_review.submenu.completed.is_empty() { return; }
        if let Some(normal) = self.active_scenario_id().and_then(|id| submenu_normal_anchor(id, obs, self.last_page)) {
            self.dialog_review.submenu.note_confirm(normal, now);
        }
    }

    fn leave_wrong_submenu_inner(&mut self, obs: &Observation, page: PageKind, fresh: bool, now: Instant) -> Option<BotAction> {
        let id = self.active_scenario_id()?;
        if let Some(intent)=self.stud_departure_intent(obs) {
            return match intent {
                super::StudExit::Back(_) if matches!(page, PageKind::InMatch | PageKind::MatchPause) => None,
                super::StudExit::Back(menu) if !obs.probes.loading_veto(true) =>
                    self.leave_verified_submenu(obs,menu,fresh,now),
                _ => {
                    self.wait_watch.force_read=true;
                    Some(BotAction::Wait(250))
                }
            };
        }
        // A verified weekly list is off-route for every workshop mode.
        // Handle its selected card's Continue footer before generic dialog
        // arbitration, using the same bounded Back/recheck recovery as the
        // other scenarios. Never take over an outstanding studio transaction.
        if matches!(id, "intlstudbuy" | "intlstudtrain" | "intlstud")
            && !self.collection_guard && !self.match_active
            && !matches!(page, PageKind::InMatch | PageKind::MatchPause | PageKind::PurchaseDialog | PageKind::PaymentConfirmDialog)
            && self.active.is_some_and(|i| !self.scenarios[i].suppress_popup_brain(obs))
            && crate::scenarios::stud::verified_weekly_events_back(obs)
        {
            return self.leave_verified_submenu(obs, "每周活动列表", fresh, now);
        }
        if shared_inbox_heading(obs) && crate::engine::popup_safety::sensitive_reason(obs).is_none()
            && !obs.contains_joined("取消")
        { return None; }
        let league_free = id == "intl" && self.scenarios[self.active?].permits_unrelated_submenu_exit();
        if self.collection_guard || self.match_active || !obs.probes.has_pixels || obs.mostly_black
            || DialogReview::has_next_footer(obs)
            || !matches!(id, "intl" | "intlweekly" | "intlladder" | "intlstudbuy" | "intlstudtrain" | "intlstud")
            || matches!(page, PageKind::InMatch | PageKind::MatchPause | PageKind::PurchaseDialog | PageKind::PaymentConfirmDialog)
        { return None; }
        if id == "intl" && crate::screen_predicates::verified_league_postmatch_next(obs) {
            return None;
        }
        if id == "intl" && crate::screen_predicates::verified_league_overview_back(obs) {
            if obs.probes.loading_veto(true) || protected(obs)
                || crate::engine::popup_safety::sensitive_reason(obs).is_some() {
                return Some(BotAction::Wait(250));
            }
            return self.leave_verified_submenu(obs, "联赛排名总览", fresh, now);
        }
        let ladder_free = id == "intlladder"
            && self.scenarios[self.active?].permits_unrelated_submenu_exit()
            && crate::scenarios::ai_ladder::classify_ai_ladder(obs)
                == crate::scenarios::ai_ladder::AlScreen::None;
        let off_route_free = league_free || ladder_free;

        // A training-material chooser belongs to the independent stud task.
        // In idle league/ladder navigation the only acceptable input is Back.
        // Never move towards a material or treat an apparent YOLO A as permission.
        let label_at = |label, x: std::ops::Range<f32>, y: std::ops::Range<f32>| {
            crate::perception::find_local_label(&obs.words, label, |w| {
                x.contains(&crate::scenarios::cx(w)) && y.contains(&crate::scenarios::cy(w))
            }).is_some()
        };
        if off_route_free && obs.contains_joined("选择要使用的物品")
            && crate::scenarios::stud::classify_stud(obs) == crate::scenarios::stud::StudScreen::SkillItemSelect
            && obs.contains_joined("技巧训练")
            && !obs.probes.unlabelled_popup_button
            && !obs.contains_any(&["付款", "购买", "执行训练课", "删除", "覆盖", "确认", "确定", "重试"])
            && label_at("选择要使用的物品", 0.30..0.70, 0.17..0.36)
            && label_at("选择", 0.25..0.47, 0.42..0.66)
            && label_at("随机", 0.52..0.74, 0.42..0.66)
            && label_at("取消", 0.40..0.60, 0.58..0.85)
            && PopupBrain::button_candidates(obs).iter().all(|b| !b.is_confirm
                && b.label == "取消" && (0.40..0.60).contains(&b.center_x)
                && (0.58..0.85).contains(&b.center_y))
        {
            return self.leave_verified_submenu(obs, "技巧训练物品选择", fresh, now);
        }
        if obs.probes.dialog_panel_on_black || obs.probes.unlabelled_popup_button
            || !obs.popup_buttons.is_empty() || obs.contains_any(&["付款", "购买", "取消", "消耗", "确认", "删除"])
        { return None; }
        let has = |label: &str, top: bool| obs.words.iter().any(|w| {
            let (x, y) = (crate::scenarios::cx(w), crate::scenarios::cy(w));
            x < 0.27 && (if top { y < 0.19 } else { y > 0.86 }) && w.text.trim() == label
        });
        let menu = if has("我的球队", true) && obs.contains_any(&["比赛计划", "自定义球场", "球衣"]) {
            if matches!(id, "intlstudtrain" | "intlstud") { return None; }
            "我的球队"
        } else if has("合约", true) && obs.contains_any(&["特殊球员名单", "组合包", "可自定义物品"]) {
            if matches!(id, "intlstudbuy" | "intlstud") { return None; }
            "合约"
        } else if has("任务", true) && obs.contains_joined("查看") && obs.contains_any(&["活动中心", "登录奖励", "目标"]) {
            "任务"
        } else if matches!(id, "intl" | "intlweekly" | "intlladder")
            && crate::post_match::reward_browse(obs)
        {
            "活动奖励浏览页"
        } else if (id == "intlweekly" || off_route_free) && obs.probes.back_only_footer
            && !obs.probes.weekly_footer_unlabelled_button
            && !obs.contains_any(&["继续", "确定", "收件箱", "下一步", "进入", "前往比赛", "选择球员"])
        {
            // These lists are unrelated to weekly and idle league/ladder
            // navigation. A league swap or purchase never grants permission.
            if has("球员", true) && obs.contains_joined("储备球员") && obs.contains_joined("切换显示") {
                "球员清单"
            } else if has("普通球员", true) && obs.contains_joined("排序") && obs.contains_joined("筛选") {
                "普通球员清单"
            } else if obs.contains_joined("奖励") && obs.contains_joined("接收所有")
                && obs.contains_joined("详情") && obs.contains_any(&["已达成", "即将推出"])
            {
                "活动目标清单"
            } else if has("奖励", true) && obs.words.iter().filter(|w| w.text.contains("代币")).count() >= 3 {
                "奖励清单"
            } else {
                return None;
            }
        } else {
            return None;
        };
        if !has("返回", false) { return None; }
        self.leave_verified_submenu(obs, menu, fresh, now)
    }

    fn leave_verified_submenu(&mut self, obs: &Observation, menu: &'static str, fresh: bool, now: Instant) -> Option<BotAction> {
        let wait = BotAction::Wait(250);
        if !fresh || obs.evidence_stale {
            self.wait_watch.force_read = true;
            return Some(wait);
        }
        if self.dialog_review.submenu.is_reentry_loop(menu, now) {
            self.dialog_review.recoverable_stop = !protected(obs);
            return Some(self.stop_dialog("正常页确认后反复进入同一错误子菜单，已停止按键"));
        }
        let chain = self.dialog_review.submenu.chain.get_or_insert_with(|| SubmenuChain {
            last_menu: menu, last_back: now, attempts: Vec::new(), total_backs: 0,
        });
        let previous = chain.attempts.iter().find(|(m, _, _)| *m == menu).copied();
        if previous.is_some_and(|(_, last, _)| now.saturating_duration_since(last) < Duration::from_secs(2)) {
            return Some(wait);
        }
        if previous.is_some_and(|(_, _, count)| count >= SUBMENU_SAME_LIMIT) || chain.total_backs >= SUBMENU_CHAIN_LIMIT {
            self.dialog_review.recoverable_stop = !obs.mostly_black && !protected(obs);
            return Some(self.stop_dialog("子菜单连续返回后仍未离开，已停止按键"));
        }
        let count = previous.map_or(0, |(_, _, count)| count);
        if let Some(entry) = chain.attempts.iter_mut().find(|(m, _, _)| *m == menu) {
            *entry = (menu, now, count + 1);
        } else {
            chain.attempts.push((menu, now, count + 1));
        }
        chain.last_menu = menu;
        chain.last_back = now;
        chain.total_backs += 1;
        self.dialog_review.current = None;
        self.match_brain.clear_sequence();
        self.popup.clear_regular_dialog();
        self.scenarios[self.active?].clear_dialog_navigation();
        self.diag_logs.push(format!("[导航] 误入{menu}，按 B 返回后重新定位（第 {} 次）", count + 1));
        Some(BotAction::Back.with_wait(450))
    }
}
