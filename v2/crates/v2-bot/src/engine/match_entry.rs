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
    // Never move first when the ring flickers or a capture session changes.
    last_loading: Option<Instant>,
}

#[derive(Default)]
pub(super) struct EntryWatch {
    pub(super) focus: Option<(Entry, usize)>,
    pub(super) candidate: Option<Entry>,
    pending: Option<Pending>,
    search: Option<Instant>,
    locating: Option<Locating>,
}

struct Locating {
    since: Instant,
    recovered: bool,
    last_wait: Option<&'static str>,
    exit_candidate: Option<PageKind>,
}

impl EntryWatch {
    // Discard image evidence, not the original attempt count or timeout.
    pub(super) fn discard_frame(&mut self) {
        self.focus = None;
        self.candidate = None;
        if let Some(scan) = &mut self.locating { scan.exit_candidate = None; }
    }

    pub(super) fn blocks_retry(&self, action: &BotAction) -> bool {
        self.pending.is_some() && (action.is_back() || (action.is_confirm() && self.candidate.is_none()))
    }

    // Decisions may be vetoed by the input layer. Count only actual key-downs.
    pub(super) fn submitted(&mut self, now: Instant) {
        let Some(entry) = self.candidate.take() else { return };
        self.focus = None;
        self.locating = None;
        let p = self.pending.get_or_insert(Pending {
            entry, first: now, last: now, presses: 0, rearmed: false, last_loading: None,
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
            if let Some(at) = &mut p.last_loading { *at -= elapsed; }
        }
        if let Some(start) = &mut self.search { *start -= elapsed; }
        if let Some(scan) = &mut self.locating { scan.since -= elapsed; }
    }
}

fn hub_header(obs: &Observation) -> bool {
    obs.words.iter().any(|w| w.text.trim() == "比赛" && w.x < 0.20 && w.y < 0.15)
}

// Only the promotional sentence is eligible. A bare SIGN, price, button
// caption or additional instruction must still reach the ordinary guard.
fn random_player_offer(text: &str) -> bool {
    let copy = text.trim().trim_end_matches(['!', '！']).to_ascii_uppercase();
    let mut tokens = copy.split_ascii_whitespace();
    let (Some("SIGN"), Some(count), Some("RANDOM"), Some(noun), None) =
        (tokens.next(), tokens.next(), tokens.next(), tokens.next(), tokens.next())
    else { return false };
    match count {
        "A" | "1" => noun == "PLAYER",
        _ => noun == "PLAYERS" && matches!(count.parse::<u8>(), Ok(2..=99)),
    }
}

fn activity_art(obs: &Observation) -> Option<Vec<usize>> {
    use crate::hub_tiles::HUB_SLOT_RANGES;
    let slot = crate::hub_tiles::visible_tile_slot(obs, "活动")?;
    if input_review::unique_title(obs, slot).as_deref() != Some("活动") { return None; }
    let (left, right) = HUB_SLOT_RANGES[slot];
    let mut pieces: Vec<_> = obs.words.iter().enumerate().filter(|(_, w)| {
        w.x >= left && w.x + w.w <= right && w.y >= 0.46 && w.y + w.h <= 0.64
    }).collect();
    pieces.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
    for (i, &(index, first)) in pieces.iter().enumerate() {
        if !first.text.split_ascii_whitespace().next().is_some_and(|s| s.eq_ignore_ascii_case("sign")) {
            continue;
        }
        let mut line = first.text.clone();
        let mut indices = vec![index];
        let mut end = first.x + first.w;
        for &(j, next) in pieces.iter().skip(i + 1).take(3) {
            if next.x - end > 0.025 { break; }
            if (crate::scenarios::cy(first) - crate::scenarios::cy(next)).abs() > 0.015 { continue; }
            line.push(' ');
            line.push_str(&next.text);
            indices.push(j);
            end = next.x + next.w;
        }
        if random_player_offer(&line) { return Some(indices); }
    }
    None
}

// Match menus often include telemetry in the same OCR box as the temperature.
// Strip only that complete token, never an arbitrary line containing "GPU".
fn gpu_overlay(obs: &Observation, w: &crate::Word) -> bool {
    if !(0.0..0.06).contains(&obs.probes.client_y(w.y + w.h)) { return false; }
    let text = w.text.trim().to_ascii_uppercase();
    let Some(rest) = text.strip_prefix("GPU") else { return false };
    let value = rest.trim();
    if value.is_empty() { return true; }
    let number = value.strip_suffix("°C").or_else(|| value.strip_suffix('℃'));
    number.is_some_and(|n| n.trim().parse::<u8>().is_ok_and(|temp| temp <= 150))
}

// Only called for a verified match menu with a visible Back control.
// The performance overlay may include "GPU", which is not a GP price.
pub(crate) fn verified_hub_promo_back(obs: &Observation) -> bool {
    if !hub_header(obs) || obs.yolo_timed_out || !obs.popup_buttons.is_empty()
        || popup_safety::navigation_spend_prompt(obs)
    {
        return false;
    }
    let Some(indices) = activity_art(obs) else { return false };
    // The adjacent beginner tile advertises its reward below the title.
    // Keep every other occurrence of 签下, including actual dialog text.
    let beginner = crate::hub_tiles::visible_tile_slot(obs, "初出茅庐")
        .filter(|&slot| input_review::unique_title(obs, slot).as_deref() == Some("初出茅庐"))
        .map(|slot| crate::hub_tiles::HUB_SLOT_RANGES[slot]);
    let mut local = obs.clone();
    local.replace_words(obs.words.iter().enumerate().filter(|(i, w)| {
        let caption = beginner.is_some_and(|(left, right)| {
            w.x >= left && w.x + w.w <= right && (0.74..0.85).contains(&crate::scenarios::cy(w))
                && w.text.trim().trim_end_matches('。') == "赢得比赛并签下球员"
        });
        !indices.contains(i) && !caption && !gpu_overlay(obs, w)
    }).map(|(_, w)| w.clone()).collect());
    !local.contains_any(&["确认", "确定", "取消", "是否", "签约", "签下", "GP", "金币", "Confirm", "Proceed"])
        && !dialog_review::protected(&local)
        && popup_safety::sensitive_reason(&local).is_none()
}

fn hub_protected(obs: &Observation) -> bool {
    let mut menu;
    let obs = if obs.words.iter().any(|w| gpu_overlay(obs, w)) {
        menu = obs.clone();
        menu.replace_words(obs.words.iter().filter(|w| !gpu_overlay(obs, w)).cloned().collect());
        &menu
    } else { obs };
    if !dialog_review::protected(obs) { return false; }
    if !obs.probes.has_pixels || obs.yolo_timed_out
        || obs.contains_any(&["确认", "确定", "取消", "是否", "签约", "GP", "金币", "Confirm", "Proceed"])
        || popup_safety::navigation_spend_prompt(obs)
        || !hub_header(obs)
    {
        return true;
    }
    let Some(indices) = activity_art(obs) else { return true };
    let mut review = obs.clone();
    let words = std::mem::take(&mut review.words).into_iter().enumerate()
        .filter_map(|(i, w)| (!indices.contains(&i)).then_some(w)).collect();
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
        if let Some(scan) = &mut self.match_entry.locating { scan.last_wait = Some(detail); }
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
        let loading = obs.probes.loading_veto(true);
        let modal = !obs.popup_buttons.is_empty() || obs.probes.dialog_panel_on_black
            || obs.probes.unlabelled_popup_button;
        let pairing = current && !modal && pairing_text(obs);
        // Pairing is a verified destination even when its loading ring is visible.
        // Retain the original search clock through a transient OCR miss; the
        // loader still vetoes input, including an old page visible underneath.
        if loading && !self.match_active() {
            if pairing && self.match_entry.pending.is_some() {
                self.match_entry.search.get_or_insert(now);
            }
            if let Some(start) = self.match_entry.search {
                if now.duration_since(start) >= Duration::from_secs(90) {
                    return self.entry_fault("配对超过 90 秒仍未核实开赛，已停止输入");
                }
                return self.entry_wait("正在配对，等待开赛画面。");
            }
            // Otherwise an ordinary loading overlay retains the submitted entry
            // until its existing 20/35-second deadline or verified destination.
            if let Some(p) = &mut self.match_entry.pending {
                let age = now.saturating_duration_since(p.first);
                if current && obs.probes.has_pixels && !obs.yolo_timed_out {
                    p.last_loading = Some(now);
                }
                if age >= Duration::from_secs(if p.last_loading.is_some() { 35 } else { 20 }) {
                    return self.entry_fault("比赛入口加载超时，未重复提交，已停止输入");
                }
                return self.entry_wait("比赛入口正在加载，等待加载完成。");
            }
        }
        if self.match_active() || (current && matches!(page, PageKind::MatchStartPage | PageKind::FullTime))
            || Self::confirmed_match_destination(page, obs, fresh)
        {
            self.match_entry = Default::default();
            return None;
        }
        if pairing { self.match_entry.search.get_or_insert(now); }
        if let Some(start) = self.match_entry.search {
            if now.duration_since(start) >= Duration::from_secs(90) {
                return self.entry_fault("配对超过 90 秒仍未核实开赛，已停止输入");
            }
            if !current || pairing || (!modal && matches!(page, PageKind::Unknown | PageKind::LeaguePage | PageKind::Black)) {
                // Only slow repeated, unambiguous pairing polls. Every poll
                // still takes fresh OCR, and the original 90s timeout stands.
                let elapsed = now.saturating_duration_since(start);
                if pairing && obs.probes.has_pixels && !obs.yolo_timed_out
                    && elapsed >= Duration::from_secs(3) && elapsed < Duration::from_secs(89)
                {
                    self.wait_watch.force_read = true;
                    self.entry_reason("match_entry_review", "正在配对，等待开赛画面。");
                    return Some(BotAction::Wait(400));
                }
                return self.entry_wait("正在配对，等待开赛画面。");
            }
            self.match_entry = Default::default();
            return None;
        }
        let pending = self.match_entry.pending.as_ref().map(|p| p.entry);
        let hub = page == PageKind::MatchHub
            || crate::scenarios::classify_menu(obs) == crate::scenarios::MenuScreen::MatchHub;
        // A transient non-hub classification must not renew either the
        // one-shot recovery or the deadline. Keep destination actions independent.
        if let Some(scan) = &mut self.match_entry.locating {
            let exit = (current && obs.probes.has_pixels && !obs.yolo_timed_out && !hub && !modal && !loading
                && !matches!(page, PageKind::Black | PageKind::Unknown | PageKind::HasConfirm
                    | PageKind::PurchaseDialog | PageKind::KeyMatchDialog)).then_some(page);
            if exit.is_some() && scan.exit_candidate == exit {
                self.match_entry.locating = None;
            } else {
                scan.exit_candidate = exit;
            }
        }
        // 纯文字回放沿用场景导航，但不能借此绕过比赛页的敏感操作保护。
        if !obs.probes.has_pixels && pending.is_none() && !(hub && dialog_review::protected(obs)) {
            return None;
        }
        if !hub && pending.is_none() && !obs.contains_joined("前往比赛") {
            return None;
        }
        let weekly = mode == "intlweekly" && frame.scenario.weekly_page() != WkScreen::None;
        if weekly && crate::scenarios::weekly::failed_challenge_home(obs) {
            if !current || obs.probes.loading_veto(true) { return self.entry_wait("复核挑战失败详情。"); }
            self.match_entry = Default::default();
            return None;
        }
        let ladder_page = if mode == "intlladder" { classify_ai_ladder(obs) } else { AlScreen::None };
        let ladder = ladder_page != AlScreen::None;
        let league = mode == "intl" && crate::match_brain::has_my_league_home_layout(obs);
        let home = obs.contains_joined("前往比赛") && (league
            || (weekly && matches!(frame.scenario.weekly_page(), WkScreen::EventHome | WkScreen::TeamEffortHome))
            || ladder_page == AlScreen::DivisionHome);
        let destination = !hub && (modal || !matches!(page, PageKind::Unknown | PageKind::LeaguePage | PageKind::Black)
            || (pending == Some(Entry::Hub) && (weekly || ladder || league))
            || (weekly && !matches!(frame.scenario.weekly_page(), WkScreen::EventHome | WkScreen::TeamEffortHome))
            || ladder_page == AlScreen::CategorySelect
            || crate::match_brain::is_league_season_end(obs));
        if current && !loading && !hub && (destination || home) {
            if modal || !home || pending == Some(Entry::Hub) {
                self.match_entry.pending = None;
            }
            if modal || !home { return None; }
        }
        if let Some(p) = &self.match_entry.pending {
            let delay = match p.entry { Entry::Hub => 3500, Entry::Launch => 5000 };
            let age = now.saturating_duration_since(p.first);
            // During the extra window accept only a destination. An old home
            // flashing back must not get another press or a new deadline.
            if p.last_loading.is_some_and(|at| age < Duration::from_secs(35)
                && (age >= Duration::from_secs(20) || now.saturating_duration_since(at) < Duration::from_secs(1)))
            {
                return self.entry_wait("入口已提交，等待加载后的目标页。");
            }
            if age >= Duration::from_secs(20)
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
            let scan = self.match_entry.locating.get_or_insert(Locating {
                since: now, recovered: false, last_wait: None, exit_candidate: None,
            });
            if now.duration_since(scan.since) >= Duration::from_secs(30) {
                let reason = scan.last_wait.unwrap_or("未进入目标页");
                let recovered = scan.recovered;
                let feedback = self.last_input_receipt().map_or_else(|| "无记录".to_owned(), |r| {
                    let state = |flag| match flag { Some(true) => "是", Some(false) => "否", None => "未知" };
                    format!("序号 {}，已提交={}，代理读取={}，画面变化={}",
                        r.sequence, state(Some(r.submitted)), state(r.proxy_read), state(r.game_changed))
                });
                let focus = obs.focused_hub_slot.map_or_else(|| "未识别".to_owned(), |slot| format!("第 {} 项", slot + 1));
                self.diag_logs.push(format!(
                    "[比赛入口] 目标={target} 焦点={focus} 已重新定位={} 最近等待={reason} 最近按键={feedback}",
                    if recovered { "是" } else { "否" }
                ));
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
            return self.entry_wait(if !current { "比赛入口画面已过期或黑屏，等待新帧。" }
                else if loading { "比赛入口正在加载，等待加载完成。" }
                else if modal { "比赛入口有弹窗遮挡，等待弹窗处理。" }
                else { "比赛入口与球场画面冲突，等待复核。" });
        }
        if !hub && obs.contains_any(&["付款", "支付", "购买", "消耗", "确认兑换", "使用金币", "使用GP", "退出比赛"]) {
            if self.match_entry.pending.is_some() { return self.entry_wait("比赛入口出现其他操作，暂不重试。"); }
            return None;
        }
        let entry = if hub { Entry::Hub } else { Entry::Launch };
        let focus = if hub {
            if !crate::hub_tiles::is_real_match_hub(obs, hub) {
                return self.entry_wait("比赛页卡片标题不足，等待复核。");
            }
            if hub_protected(obs) {
                return self.entry_wait("比赛页检测到敏感操作或其他弹窗，等待复核。");
            }
            let title = obs.focused_hub_slot.and_then(|slot| input_review::unique_title(obs, slot));
            // One non-input recovery during the existing 30s window. Never
            // reset a submitted entry, card-confirmation counter or timer.
            if let Some(scan) = &mut self.match_entry.locating {
                if !scan.recovered && now.duration_since(scan.since) >= Duration::from_secs(12)
                    && (title.is_none() || obs.hub_focus_needs_retry)
                    && obs.probes.has_pixels && !obs.yolo_timed_out && hub_header(obs)
                    && !obs.contains_any(&["确认", "取消", "是否", "签约", "付款"])
                    && !popup_safety::navigation_spend_prompt(obs)
                    && crate::hub_tiles::visible_tile_slot(obs, target)
                        .is_some_and(|s| input_review::unique_title(obs, s).as_deref() == Some(target))
                    && self.scenarios[i].prepare_hub_return()
                {
                    scan.recovered = true;
                    self.static_ocr_pixels = None;
                    self.pending_ui_refresh = true;
                    self.diag_logs.push(format!("[比赛入口] 目标={target}，焦点或标题未核实，重新定位一次，未发送按键"));
                    return self.entry_wait("已清理入口导航，正在重新定位焦点。");
                }
            }
            if obs.hub_focus_needs_retry {
                return self.entry_wait("比赛页高亮边框与卡片位置有冲突，等待复核。");
            }
            let Some(slot) = obs.focused_hub_slot else {
                return self.entry_wait("等待比赛页高亮卡片。");
            };
            let Some(title) = title else {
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
