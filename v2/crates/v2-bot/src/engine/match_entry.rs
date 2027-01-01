use super::*;
use crate::scenarios::{
    ai_ladder::{classify_ai_ladder, AlScreen},
    weekly::WkScreen,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Entry { Hub, Launch }

struct Pending {
    entry: Entry,
    first: Instant,
    last: Instant,
    presses: u8,
    rearmed: bool,
}

#[derive(Default)]
pub(super) struct EntryWatch {
    pub(super) focus: Option<(Entry, usize)>,
    pub(super) candidate: Option<Entry>,
    pending: Option<Pending>,
    search: Option<Instant>,
    locating: Option<Instant>,
}

impl EntryWatch {
    pub(super) fn blocks_retry(&self, action: &BotAction) -> bool {
        self.pending.is_some() && (action.is_back() || (action.is_confirm() && self.candidate.is_none()))
    }

    // Decisions may be vetoed by the input layer. Count only actual key-downs.
    pub(super) fn submitted(&mut self, now: Instant) {
        let Some(entry) = self.candidate.take() else { return };
        self.focus = None;
        self.locating = None;
        let p = self.pending.get_or_insert(Pending {
            entry, first: now, last: now, presses: 0, rearmed: false,
        });
        p.last = now;
        p.presses += 1;
        p.rearmed = false;
    }

    #[cfg(test)]
    pub(super) fn elapse(&mut self, seconds: u64) {
        let elapsed = Duration::from_secs(seconds);
        if let Some(p) = &mut self.pending {
            p.first -= elapsed;
            p.last -= elapsed;
        }
        if let Some(start) = &mut self.search { *start -= elapsed; }
    }
}

// 仅在已核实的比赛页排除活动卡图内的整句宣传语。保留原帧供弹窗、
// 焦点和输入复核使用，其他词（包括第二处 Sign）仍走完整保护。
fn hub_protected(obs: &Observation) -> bool {
    use crate::hub_tiles::HUB_SLOT_RANGES;
    if !dialog_review::protected(obs) { return false; }
    if !obs.probes.has_pixels || obs.contains_any(&["确认", "确定", "取消", "是否", "签约", "GP"])
        || popup_safety::navigation_spend_prompt(obs)
        || !obs.words.iter().any(|w| w.text.trim() == "比赛" && w.x < 0.20 && w.y < 0.15)
    {
        return true;
    }
    let Some(index) = obs.words.iter().position(|w| {
        w.text.trim().eq_ignore_ascii_case("SIGN 1 RANDOM PLAYER!")
            && w.y >= 0.46 && w.y + w.h <= 0.64
            && HUB_SLOT_RANGES.iter().enumerate().any(|(slot, &(left, right))| {
                w.x >= left && w.x + w.w <= right
                    && input_review::unique_title(obs, slot).as_deref() == Some("活动")
            })
    }) else { return true };
    let mut review = obs.clone();
    let mut words = std::mem::take(&mut review.words);
    words.remove(index);
    review.replace_words(words);
    dialog_review::protected(&review)
}

fn pairing_text(obs: &Observation) -> bool {
    ["配对中", "匹配中", "正在配对", "正在匹配", "寻找对手"]
        .iter().any(|s| obs.contains_joined(s))
}

pub(super) fn weak_transition(obs: &Observation) -> bool {
    if obs.probes.dialog_panel_on_black || obs.probes.unlabelled_popup_button
        || !obs.popup_buttons.is_empty() || crate::match_brain::has_my_league_home_layout(obs)
        || crate::match_brain::is_league_season_end(obs)
    {
        return false;
    }
    pairing_text(obs) || obs.probes.loading_veto(true)
        || (obs.words.len() <= 4 && !obs.contains_any(&["前往比赛", "下个赛季", "跳过比赛"])
            && obs.contains_any(&["跳过", "正在加载", "加载中", "正在结算"]))
}

impl BotEngine {
    // Only actual submissions advance the counter. OCR polls and rejected
    // requests must not appear as new retries in the UI or diagnostics.
    fn entry_reason(&mut self, code: &'static str, detail: &'static str) {
        let target = if self.match_entry.search.is_some() {
            "等待开赛"
        } else if let Some(p) = &self.match_entry.pending {
            match (p.entry, p.presses) {
                (Entry::Launch, 1) => "前往比赛 · 已提交",
                (Entry::Launch, 2) => "前往比赛 · 已重试 1/2",
                (Entry::Launch, _) => "前往比赛 · 已重试 2/2",
                (Entry::Hub, 1) => "比赛入口 · 已提交",
                (Entry::Hub, 2) => "比赛入口 · 已重试 1/2",
                (Entry::Hub, _) => "比赛入口 · 已重试 2/2",
            }
        } else {
            "比赛入口"
        };
        self.last_decision_reason = Some(crate::scenario::DecisionReason::new(code, Some(target), detail));
    }

    fn entry_wait(&mut self, detail: &'static str) -> Option<BotAction> {
        self.wait_watch.force_read = true;
        self.entry_reason("match_entry_review", detail);
        Some(BotAction::Wait(200))
    }

    fn entry_fault(&mut self, message: &'static str) -> Option<BotAction> {
        self.stop_for_fault(message.into());
        self.entry_reason("match_entry_stalled", message);
        Some(BotAction::Nothing)
    }

    pub(super) fn review_match_entry(
        &mut self, frame: &FramePage<'_>, page: PageKind, fresh: bool,
        previous: Option<(Entry, usize)>, now: Instant,
    ) -> Option<BotAction> {
        let i = self.active?;
        let mode = self.scenarios[i].id();
        let target = match mode {
            "intlweekly" => "活动",
            "intl" => "我的联赛",
            "intlladder" => "eFootball联赛",
            _ => return None,
        };
        let obs = frame.obs;
        let current = fresh && !obs.evidence_stale && !obs.mostly_black;
        if self.match_active() || (current && matches!(page, PageKind::MatchStartPage | PageKind::FullTime))
            || Self::confirmed_match_destination(page, obs, fresh)
        {
            self.match_entry = Default::default();
            return None;
        }
        let modal = !obs.popup_buttons.is_empty() || obs.probes.dialog_panel_on_black
            || obs.probes.unlabelled_popup_button;
        let pairing = current && !modal && pairing_text(obs);
        if pairing { self.match_entry.search.get_or_insert(now); }
        if let Some(start) = self.match_entry.search {
            if now.duration_since(start) >= Duration::from_secs(90) {
                return self.entry_fault("配对超过 90 秒仍未核实开赛，已停止输入");
            }
            if !current || pairing || (!modal && matches!(page, PageKind::Unknown | PageKind::LeaguePage | PageKind::Black)) {
                return self.entry_wait("正在配对，等待开赛画面。");
            }
            self.match_entry = Default::default();
            return None;
        }
        let pending = self.match_entry.pending.as_ref().map(|p| p.entry);
        let hub = page == PageKind::MatchHub
            || crate::scenarios::classify_menu(obs) == crate::scenarios::MenuScreen::MatchHub;
        // 纯文字回放沿用场景导航，但不能借此绕过比赛页的敏感操作保护。
        if !obs.probes.has_pixels && pending.is_none() && !(hub && dialog_review::protected(obs)) {
            return None;
        }
        if !hub && pending.is_none() && !obs.contains_joined("前往比赛") {
            if current && !matches!(page, PageKind::Unknown | PageKind::Black) {
                self.match_entry.locating = None;
            }
            return None;
        }
        let weekly = mode == "intlweekly" && frame.scenario.weekly_page() != WkScreen::None;
        if weekly && crate::scenarios::weekly::failed_challenge_home(obs) {
            if !current || obs.probes.loading_veto(true) { return self.entry_wait("复核挑战失败详情。"); }
            self.match_entry = Default::default();
            return None;
        }
        let ladder = mode == "intlladder" && classify_ai_ladder(obs) != AlScreen::None;
        let league = mode == "intl" && crate::match_brain::has_my_league_home_layout(obs);
        let home = obs.contains_joined("前往比赛") && (league
            || (weekly && matches!(frame.scenario.weekly_page(), WkScreen::EventHome | WkScreen::TeamEffortHome))
            || (ladder && classify_ai_ladder(obs) == AlScreen::DivisionHome));
        let loading = obs.probes.loading_veto(true);
        let destination = !hub && (modal || !matches!(page, PageKind::Unknown | PageKind::LeaguePage | PageKind::Black)
            || (pending == Some(Entry::Hub) && (weekly || ladder || league))
            || (weekly && !matches!(frame.scenario.weekly_page(), WkScreen::EventHome | WkScreen::TeamEffortHome))
            || (ladder && classify_ai_ladder(obs) == AlScreen::CategorySelect)
            || crate::match_brain::is_league_season_end(obs));
        if current && !loading && !hub && (destination || home) {
            self.match_entry.locating = None;
            if modal || !home || pending == Some(Entry::Hub) {
                self.match_entry.pending = None;
            }
            if modal || !home { return None; }
        }
        if let Some(p) = &self.match_entry.pending {
            let delay = match p.entry { Entry::Hub => 3500, Entry::Launch => 5000 };
            if now.duration_since(p.first) >= Duration::from_secs(20)
                || (p.presses >= 3 && now.duration_since(p.last) >= Duration::from_millis(delay))
            {
                return self.entry_fault(match p.entry {
                    Entry::Hub => "比赛入口确认后仍未进入目标页，已停止输入",
                    Entry::Launch => "前往比赛确认后仍未核实开赛，已停止输入",
                });
            }
            if !current || !obs.probes.has_pixels || loading || modal
                || now.duration_since(p.last) < Duration::from_millis(delay)
                || (p.entry == Entry::Hub && !hub) || (p.entry == Entry::Launch && !home)
            {
                return self.entry_wait("已按确认，等待目标页或配对画面。");
            }
        }
        if !hub && !home { return None; }
        if hub && pending.is_none() {
            let start = *self.match_entry.locating.get_or_insert(now);
            if now.duration_since(start) >= Duration::from_secs(30) {
                return self.entry_fault("比赛页 30 秒未能稳定定位目标卡片，已停止输入");
            }
        }
        // A verified home may still need a reward check, settings or a queue
        // handoff. Preserve its original first decision and observe only A.
        if !hub && self.match_entry.pending.is_none() {
            if current && !loading && !modal && obs.probes.league_go_match_focused {
                self.match_entry.candidate = Some(Entry::Launch);
            }
            return None;
        }
        if !current || loading || modal || (hub && obs.probes.pitch_like) {
            return self.entry_wait("等待比赛入口的当前画面。");
        }
        if !hub && obs.contains_any(&["付款", "支付", "购买", "消耗", "确认兑换", "使用金币", "使用GP", "退出比赛"]) {
            if self.match_entry.pending.is_some() { return self.entry_wait("比赛入口出现其他操作，暂不重试。"); }
            return None;
        }
        let entry = if hub { Entry::Hub } else { Entry::Launch };
        let focus = if hub {
            if obs.hub_focus_needs_retry || !crate::hub_tiles::is_real_match_hub(obs, hub) {
                return self.entry_wait("比赛页焦点或标题有冲突，等待复核。");
            }
            if hub_protected(obs) {
                return self.entry_wait("比赛页检测到敏感操作或其他弹窗，等待复核。");
            }
            let Some(slot) = obs.focused_hub_slot else {
                return self.entry_wait("等待比赛页高亮卡片。");
            };
            let Some(title) = input_review::unique_title(obs, slot) else {
                return self.entry_wait("等待确认当前高亮卡片标题。");
            };
            (title == target).then_some((entry, slot))
        } else {
            obs.probes.league_go_match_focused.then_some((entry, 0))
        };
        self.match_entry.focus = focus;
        if focus.is_some() && previous != focus {
            return self.entry_wait("复核连续两帧的比赛入口焦点。");
        }
        if let Some(p) = &mut self.match_entry.pending {
            if !p.rearmed {
                if !self.scenarios[i].recheck_match_entry(hub) {
                    return self.entry_wait("等待当前任务重新核实入口。");
                }
                p.rearmed = true;
            }
        }
        self.match_entry.candidate = focus.map(|(e, _)| e);
        None
    }
}
