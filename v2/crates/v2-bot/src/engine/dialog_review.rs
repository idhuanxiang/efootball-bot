//! Verify ordinary foreground choices before a scenario can consume menu input.
//! Purchases, squad changes, match controls and scenario-owned dialogs stay local.
use super::*;
use crate::popup_brain::PopupButton;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReservedConfirm {
    Dialog,
    Campaign,
    Unknown,
}

pub(super) struct DialogReview {
    recoverable_stop: bool,
    current: Option<Notice>,
    submenu: SubmenuRecovery,
    unknown: Option<UnknownPage>,
    track: Option<(Instant, u8)>,
    campaign_kind: Option<CampaignPage>,
    campaign_gate: super::confirm_gate::ConfirmGate,
    pending_confirm: Option<ReservedConfirm>,
    inbox_pending: Option<Instant>,
    league_debit: Option<LeagueDebitReview>,
}

impl Default for DialogReview {
    fn default() -> Self {
        Self {
            recoverable_stop: false,
            current: None,
            submenu: SubmenuRecovery::default(),
            unknown: None,
            track: None,
            campaign_kind: None,
            campaign_gate: super::confirm_gate::ConfirmGate::new(3, Duration::from_secs(2), true),
            pending_confirm: None,
            inbox_pending: None,
            league_debit: None,
        }
    }
}

/// Dedicated EXP debit confirmation. Never queue A after a direction.
struct LeagueDebitReview {
    price: u32,
    started: Instant,
    moved: Option<Instant>,
    moves: u8,
    submitted: Option<Instant>,
    backed: Option<Instant>,
    backs: u8,
}

impl LeagueDebitReview {
    fn back(&mut self, now: Instant) -> BotAction {
        if self.backed.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_millis(1200)) {
            return BotAction::Wait(150);
        }
        if self.backs >= 2 { return BotAction::Nothing; }
        self.backs += 1;
        self.backed = Some(now);
        BotAction::Back.with_wait(1200)
    }

    fn step(&mut self, focus: Option<bool>, now: Instant) -> BotAction {
        // Once recovery sent B, a late highlight must not revive this charge.
        if self.backed.is_some() { return self.back(now); }
        if let Some(at) = self.submitted {
            // A delayed debit must not be submitted twice.
            return if now.saturating_duration_since(at) >= Duration::from_secs(6) {
                self.back(now)
            } else { BotAction::Wait(150) };
        }
        if focus == Some(true) {
            self.submitted = Some(now);
            return BotAction::Confirm.with_wait(2500);
        }
        if now.saturating_duration_since(self.started) >= Duration::from_secs(4) {
            return self.back(now);
        }
        if focus == Some(false) && self.moves < 2
            && self.moved.is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_millis(1200))
        {
            self.moves += 1;
            self.moved = Some(now);
            return BotAction::DpadUp.with_wait(250);
        }
        BotAction::Wait(120)
    }
}

impl DialogReview {
    pub(super) fn clear_league_debit(&mut self) { self.league_debit = None; }
    pub(super) fn league_debit_active(&self) -> bool { self.league_debit.is_some() }

    pub(super) fn review_league_debit(&mut self, price: u32, focus: Option<bool>, now: Instant) -> BotAction {
        if self.league_debit.as_ref().is_some_and(|review| review.price != price) {
            self.clear_league_debit();
        }
        self.league_debit.get_or_insert_with(|| LeagueDebitReview {
            price, started: now, moved: None, moves: 0, submitted: None, backed: None, backs: 0,
        }).step(focus, now)
    }
}

#[test]
fn league_debit_slow_focus_change_is_bounded_and_never_queues_confirm() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    for price in [3000, 6000, 9000] {
        let mut review = DialogReview::default();
        assert_eq!(review.review_league_debit(price, Some(false), at(0)).inner(), &BotAction::DpadUp);
        for ms in [250, 400, 800, 1199] {
            assert_eq!(review.review_league_debit(price, Some(false), at(ms)), BotAction::Wait(120));
        }
        assert_eq!(review.review_league_debit(price, None, at(1200)), BotAction::Wait(120));
        assert!(review.review_league_debit(price, Some(true), at(1500)).is_confirm());
        for ms in [1600, 2400, 4000, 7499] {
            assert_eq!(review.review_league_debit(price, Some(true), at(ms)), BotAction::Wait(150));
        }
        assert!(review.review_league_debit(price, Some(true), at(7500)).is_back());
        assert_eq!(review.review_league_debit(price, Some(true), at(7599)), BotAction::Wait(150));
        assert!(review.review_league_debit(price, Some(true), at(8700)).is_back());
        assert_eq!(review.review_league_debit(price, Some(true), at(9900)), BotAction::Nothing);
        review.clear_league_debit();
        assert_eq!(review.review_league_debit(price, Some(false), at(0)).inner(), &BotAction::DpadUp);
        assert_eq!(review.review_league_debit(price, Some(false), at(1200)).inner(), &BotAction::DpadUp);
        assert_eq!(review.review_league_debit(price, Some(false), at(2400)), BotAction::Wait(120));
        assert!(review.review_league_debit(price, None, at(4000)).is_back());
        assert_eq!(review.review_league_debit(price, Some(true), at(4100)), BotAction::Wait(150));
        review.clear_league_debit();
        assert!(review.review_league_debit(price, Some(true), at(0)).is_confirm());
        // Even a pause must not replay a submitted charge.
        review.pause_reset();
        assert_eq!(review.review_league_debit(price, Some(true), at(100)), BotAction::Wait(150));
    }
}

const SUBMENU_SAME_LIMIT: u8 = 3;
const SUBMENU_CHAIN_LIMIT: u8 = 6;
const SUBMENU_LOOP_WINDOW: Duration = Duration::from_secs(60);

#[derive(Default)]
struct SubmenuRecovery {
    chain: Option<SubmenuChain>,
    departure: Option<(&'static str, Instant)>,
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
    fn sync_match_progress(&mut self, matches: u32, skipped: u32) {
        let progress = (matches, skipped);
        if self.match_progress != Some(progress) {
            *self = Self { match_progress: Some(progress), ..Default::default() };
        }
    }

    fn needs_read(&self) -> bool {
        self.departure.is_some() || self.chain.as_ref().is_some_and(|s| s.last_back.elapsed() < Duration::from_secs(3))
    }

    fn prune(&mut self, now: Instant) {
        self.completed.retain(|c| now.saturating_duration_since(c.at) <= SUBMENU_LOOP_WINDOW);
    }

    fn observe(&mut self, normal: Option<&'static str>, now: Instant) -> bool {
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
    fn note_confirm(&mut self, normal: &'static str, now: Instant) {
        self.prune(now);
        if self.chain.is_none() {
            if let Some(previous) = self.completed.back_mut().filter(|p| p.destination == normal) {
                previous.entered_again = true;
            }
        }
    }

    fn is_reentry_loop(&mut self, menu: &'static str, now: Instant) -> bool {
        self.prune(now);
        self.chain.is_none() && self.completed.iter().any(|entry| {
            entry.menu == menu && self.completed.iter().filter(|c| {
                c.menu == menu && c.destination == entry.destination && c.entered_again
            }).count() >= 3
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CampaignPage {
    Reward,
    Track,
}

impl CampaignPage {
    fn label(self) -> &'static str {
        match self {
            Self::Reward => "活动中心奖励",
            Self::Track => "奖励进度页",
        }
    }
}

const UNKNOWN_FOOTER_PAGE_TRANSITION_LIMIT: u8 = 6;

#[derive(Default)]
struct UnknownPage {
    since: Option<Instant>,
    refreshed: bool,
    confirms: u8,
    last_press: Option<Instant>,
    previous_press: Option<Instant>,
    backed: bool,
    reopened: bool,
    page_sig: Vec<String>,
    page_transitions: u8,
}

/// Stable foreground fingerprint for post-match campaign reward/progress pages.
/// Excludes low-confidence OCR, background noise outside the foreground band,
/// and common static button captions so distinct consecutive rewards reset
/// the per-reward retry budget while identical rewards remain strictly bounded.
fn campaign_fingerprint(kind: CampaignPage, obs: &Observation) -> u64 {
    let mut tokens: Vec<String> = obs
        .words
        .iter()
        .filter(|w| w.score.is_finite() && w.score >= 0.85)
        .filter(|w| {
            let cx = crate::scenarios::cx(w);
            let cy = crate::scenarios::cy(w);
            (0.16..=0.84).contains(&cx) && (0.14..=0.82).contains(&cy)
        })
        .filter_map(|w| {
            let norm: String = crate::ocr_norm::normalize_text(&w.text)
                .chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(|c| c.to_lowercase())
                .collect();
            if norm.is_empty()
                || matches!(
                    norm.as_str(),
                    "ok" | "next" | "continue" | "确定" | "确认" | "下一步" | "继续" | "活动中心奖励"
                )
            {
                return None;
            }
            Some(norm)
        })
        .collect();
    tokens.sort();
    tokens.dedup();
    // FNV-1a 64-bit hash over kind + sorted foreground tokens.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let feed = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    feed(&mut h, &[kind as u8]);
    for tok in tokens {
        feed(&mut h, tok.as_bytes());
        feed(&mut h, &[0xff]);
    }
    h
}

fn unknown_page_signature(obs: &Observation) -> Vec<String> {
    let mut tokens: Vec<String> = obs
        .words
        .iter()
        .filter(|w| w.score.is_finite() && w.score >= 0.85)
        .filter(|w| (0.08..=0.84).contains(&crate::scenarios::cy(w)))
        .filter_map(|w| {
            let norm: String = crate::ocr_norm::normalize_text(&w.text)
                .chars()
                .filter(|c| c.is_alphabetic())
                .flat_map(|c| c.to_lowercase())
                .collect();
            (norm.chars().count() >= 2).then_some(norm)
        })
        .collect();
    tokens.sort();
    tokens.dedup();
    tokens
}

fn unknown_page_changed(prev: &[String], cur: &[String]) -> bool {
    if prev.is_empty() || cur.is_empty() {
        return false;
    }
    let mut i = 0;
    let mut j = 0;
    let mut shared = 0usize;
    while i < prev.len() && j < cur.len() {
        match prev[i].cmp(&cur[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                shared += 1;
                i += 1;
                j += 1;
            }
        }
    }
    shared * 100 < prev.len().min(cur.len()) * 35
}

// Short headings (e.g. two Chinese glyphs) on a dimmed hub used to lose
// to the background. Require an independent, visibly focused acknowledgement.
// A card caption, model box or button colour alone never authorizes a key.
pub(super) fn compact_heading(obs: &Observation) -> Option<&crate::Word> {
    let [ok] = obs.popup_buttons.as_slice() else { return None; };
    if !ok.is_confirm || !matches!(ok.label.as_str(), "ok" | "确定" | "确认")
        || !(0.44..=0.56).contains(&ok.center_x) || !(0.50..=0.90).contains(&ok.center_y)
        || ok.luma < 120 || !(0.35..=1.).contains(&ok.accent)
        || !obs.probes.has_pixels || obs.probes.pitch_like || obs.probes.corner_loading_spinner
        || obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button
        || obs.probes.blue_advance_button || obs.mostly_black || obs.evidence_stale
        || !label_score(obs, ok).is_some_and(|s| (0.90..=1.).contains(&s))
        || obs.contains_any(&["取消", "下单", "扣除", "签下", "签约", "抽取", "花费", "放弃", "是否", "不可撤销"])
        || protected(obs) || !matches!(super::popup_safety::classify_generic_popup(obs),
            super::popup_safety::PopupSafety::Safe)
    { return None; }
    obs.words.iter().filter(|w| {
        let y = crate::scenarios::cy(w);
        (0.90..=1.).contains(&w.score) && (0.40..=0.60).contains(&crate::scenarios::cx(w))
            && (0.16..0.53).contains(&y) && y + 0.08 < ok.center_y
            && (2..=3).contains(&w.text.chars().count()) && w.h >= 0.032
            && w.text.chars().all(char::is_alphabetic)
    }).max_by(|a, b| a.h.total_cmp(&b.h))
}

// A stable line inside the dialog distinguishes consecutive receipts with
// identical headings. Ignore counters, low confidence and background labels.
fn receipt_body(obs: &Observation, button: &PopupButton) -> Option<String> {
    if button.label != "ok" || obs.popup_buttons.len() != 1 || (button.luma < 190 && !(button.luma >= 120 && button.accent >= 0.35))
        || !label_score(obs, button).is_some_and(|s| s.is_finite() && s >= 0.85) {
        return None;
    }
    let heading = receipt_heading(obs, button)?;
    let title_y = obs.words.iter().filter(|w| (0.28..=0.72).contains(&crate::scenarios::cx(w))
        && crate::ocr_norm::normalize_text(&w.text) == heading)
        .map(crate::scenarios::cy).min_by(f32::total_cmp)?;
    crate::popup_brain::receipt_text(obs, title_y, button.center_y)
}

struct Notice {
    body: Option<String>,
    label: String,
    compact: bool,
    title: Option<String>,
    center: (f32, f32),
    paired: bool,
    cancel: Option<PopupButton>,
    cancel_review_at: Option<Instant>,
    since: Instant,
    blackout: Option<Instant>,
    loading: Duration,
    missing: bool,
    weak_read: bool,
    last_move: Option<Instant>,
    last_confirm: Option<Instant>,
    previous_confirm: Option<Instant>,
    moves: u8,
    confirms: u8,
    chain_confirms: u8,
    conflict: Option<String>,
    refreshed: bool,
    reopened: bool,
    last_pixels: Option<u64>,
    still_since: Instant,
}

impl DialogReview {
    // The feedback package records this alongside actual pad submission and
    // the next observed frame. Do not copy arbitrary recognized text into it.
    pub(super) fn decision_detail(&self, action: &BotAction, obs: &Observation, fresh: bool) -> &'static str {
        if action.is_confirm() { return "已核验确认项，等待按键后的新画面。"; }
        if matches!(action.inner(), BotAction::DpadLeft | BotAction::DpadRight
            | BotAction::DpadUp | BotAction::DpadDown) {
            return "焦点在其他选项，先移动，下一帧再核验确认项。";
        }
        if !fresh || obs.evidence_stale || obs.mostly_black { return "等待弹窗的新画面，未沿用旧焦点。"; }
        if obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button {
            return "仍有未识别选项，暂不确认，等待重新识别。";
        }
        if let Some(n) = &self.current {
            if n.conflict.is_some() { return "弹窗内容已变化，等待第二次识别确认。"; }
            if n.paired && obs.popup_buttons.len() < 2 { return "双按钮弹窗缺少选项，等待复核。"; }
            if n.weak_read { return "按钮识别置信度偏低，等待下一帧复核。"; }
            if n.confirms >= 3 { return "已达到同一弹窗的确认次数上限，等待画面变化。"; }
            if n.last_confirm.is_some() { return "已尝试确认，等待弹窗消失或出现新提示。"; }
            if n.last_move.is_some() { return "已尝试移动焦点，尚未确认目标高亮。"; }
        }
        "等待确认按钮或焦点清晰可见。"
    }

    pub(super) fn clear_pending_confirm(&mut self) {
        self.pending_confirm = None;
    }

    pub(super) fn has_pending_confirm(&self) -> bool {
        self.pending_confirm.is_some()
    }

    pub(super) fn commit_confirmation(&mut self) {
        self.pending_confirm = None;
    }

    // A cancelled or rejected A press must not consume a receipt, campaign, or unknown-page retry.
    // Keep the original deadline and the previous successful press time.
    pub(super) fn reject_confirmation(&mut self) {
        match self.pending_confirm.take() {
            Some(ReservedConfirm::Campaign) => {
                self.campaign_gate.reject_last();
            }
            Some(ReservedConfirm::Unknown) => {
                if let Some(u) = &mut self.unknown {
                    if u.last_press.is_some() {
                        u.confirms = u.confirms.saturating_sub(1);
                        u.last_press = u.previous_press.take();
                    }
                }
            }
            Some(ReservedConfirm::Dialog) | None => {
                if let Some(n) = &mut self.current {
                    if n.last_confirm.is_some() {
                        n.confirms = n.confirms.saturating_sub(1);
                        n.chain_confirms = n.chain_confirms.saturating_sub(1);
                        n.last_confirm = n.previous_confirm.take();
                    }
                }
            }
        }
    }

    pub(super) fn clear_unknown(&mut self) { self.unknown = None; }

    pub(super) fn has_next_footer(obs: &Observation) -> bool {
        obs.probes.blue_advance_button && obs.words.iter().any(|w| {
            crate::scenarios::cx(w) >= 0.78 && crate::scenarios::cy(w) > 0.84
                && matches!(w.text.trim(), "下一步" | "下一步A" | "下一步a" | "继续" | "完成")
        })
    }

    pub(super) fn clear_campaign(&mut self) {
        self.campaign_kind = None;
        self.campaign_gate.clear();
    }

    pub(super) fn needs_read(&self) -> bool {
        self.league_debit.is_some() || self.inbox_pending.is_some() || self.submenu.needs_read() || self.current.is_some() || self.track.is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(3))
            || (self.campaign_kind.is_some() && self.campaign_gate.last_press().is_some_and(|at| at.elapsed() < Duration::from_secs(3)))
    }

    pub(super) fn loading(&mut self, now: Instant) {
        self.unknown = None;
        self.invalidate_frame();
        if let Some(n) = &mut self.current {
            n.blackout.get_or_insert(now);
        }
    }

    pub(super) fn pause_reset(&mut self) {
        let mut submenu = std::mem::take(&mut self.submenu);
        submenu.departure = None;
        let league_debit = self.league_debit.take();
        *self = Self { submenu, league_debit, ..Default::default() };
    }

    pub(super) fn invalidate_frame(&mut self) {
        self.submenu.departure = None;
        if let Some(current) = &mut self.current {
            current.conflict = None;
            current.missing = false;
            current.weak_read = false;
            current.last_pixels = None;
        }
    }
}

pub(super) fn protected(obs: &Observation) -> bool {
    obs.probes.pitch_like || obs.contains_any(&[
        "付款", "支付", "购买", "使用金币", "覆盖", "消耗", "消耗GP", "兑换", "使用物品", "使用的物品", "删除",
        "退出比赛", "换人", "合约", "重新开始", "使用GP", "重试",
        "执行训练课", "选择要使用的物品", "解约", "出售", "重置", "离开比赛",
    ]) || (obs.contains_joined("放弃") && !super::popup_safety::is_previous_match_abandoned_notice(obs))
        || super::popup_safety::has_sensitive_english(obs).is_some()
        || crate::match_brain::is_difficulty_choice(obs)
        || crate::match_brain::is_game_settings_dialog(obs)
        || crate::post_match::is_popup(obs) || crate::post_match::is_map(obs)
        || PopupBrain::is_replace_dialog(obs)
}

pub(super) fn ordinary(b: &PopupButton) -> bool {
    b.is_confirm && matches!(b.label.as_str(), "ok" | "确认" | "确定" | "確定" | "confirm" | "下一步" | "继续" | "完成" | "next")
        && (0.24..=0.76).contains(&b.center_x) && (0.38..=0.96).contains(&b.center_y)
}

pub(super) fn label_score(obs: &Observation, button: &PopupButton) -> Option<f32> {
    obs.words.iter().find(|w| {
        (crate::scenarios::cx(w) - button.center_x).abs() < 0.012
            && (crate::scenarios::cy(w) - button.center_y).abs() < 0.012
    }).map(|w| w.score)
}

pub(super) fn title(obs: &Observation, button: &PopupButton) -> Option<String> {
    obs.words.iter().filter(|w| (0.28..=0.72).contains(&crate::scenarios::cx(w))
        && (0.12..0.53).contains(&crate::scenarios::cy(w))
        && crate::scenarios::cy(w) + 0.05 < button.center_y && w.text.chars().count() >= 4)
        .max_by(|a, b| a.h.total_cmp(&b.h))
        .map(|w| crate::ocr_norm::normalize_text(&w.text))
}

fn receipt_heading(obs: &Observation, button: &PopupButton) -> Option<String> {
    title(obs, button).or_else(|| compact_heading(obs).map(|w| crate::ocr_norm::normalize_text(&w.text)))
}

// The background of this purple full-screen receipt can still contain a
// complete activity/league menu. Do not let those words own the input.
// Reuse the weekly footer contract (single current highlighted control,
// independent geometry, sibling detection and sensitive-word protection).
fn shared_inbox_heading(obs: &Observation) -> bool {
    let at = |word: &crate::Word, low: f32, high: f32| {
        (0.40..=0.60).contains(&crate::scenarios::cx(word))
            && (low..=high).contains(&crate::scenarios::cy(word))
            && word.score.is_finite() && word.score >= 0.70
    };
    crate::perception::find_local_label(&obs.words, "活动奖励", |w| at(w, 0.16, 0.27)).is_some()
        && crate::perception::find_local_label(&obs.words, "奖励已发送至收件箱", |w| at(w, 0.28, 0.42)).is_some()
}

// Preserve all semantic safety vetoes except the one positively located,
// exactly named dim background navigation label. A phrase containing an
// added operation, split/mixed words, or an unverified pixel cannot use it.
fn shared_inbox_safe(obs: &Observation) -> bool {
    if obs.contains_joined("取消") || crate::engine::popup_safety::sensitive_reason(obs).is_some() {
        return false;
    }
    if !protected(obs) { return true; }
    if !obs.probes.activity_inbox_overlay || !obs.probes.activity_inbox_dim_points {
        return false;
    }
    let words: Vec<_> = obs.words.iter().filter(|w| {
        !(crate::ocr_norm::normalize_text(&w.text) == "兑换积分"
            && (0.36..=0.50).contains(&crate::scenarios::cx(w))
            && (0.35..=0.42).contains(&crate::scenarios::cy(w)))
    }).cloned().collect();
    if words.len() == obs.words.len() { return false; }
    let mut local = obs.clone();
    local.replace_words(words);
    !protected(&local) && crate::engine::popup_safety::sensitive_reason(&local).is_none()
}

fn verified_shared_inbox_receipt(obs: &Observation) -> bool {
    if !shared_inbox_heading(obs) || obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels
        || obs.probes.pitch_like || obs.probes.unlabelled_popup_button
        || obs.probes.weekly_footer_unlabelled_button || !shared_inbox_safe(obs)
    { return false; }
    let [ok] = obs.popup_buttons.as_slice() else { return false; };
    if !ok.is_confirm || !matches!(ok.label.as_str(), "ok" | "确认" | "确定" | "確定" | "confirm")
        || !(0.43..=0.57).contains(&ok.center_x) || !(0.88..=0.96).contains(&ok.center_y)
        || (ok.luma < crate::popup_brain::FOCUSED_BUTTON_LUMA
            && ok.accent < crate::popup_brain::FOCUSED_ACCENT_SHARE)
    { return false; }
    // The older generic footer verifier rejects extra side text and a busy
    // whole frame. Only this exact visual overlay may relax those two
    // generic layout restrictions, never the independent sibling/safety guards.
    crate::scenarios::weekly::verified_footer_notice(obs) || obs.probes.activity_inbox_overlay
}

// Older My League receipt has a center modal with a blue OK, not a
// full-screen footer. Its title/body are arranged in the opposite order.
fn verified_league_inbox_panel(obs: &Observation) -> bool {
    if obs.evidence_stale || obs.mostly_black || !obs.probes.has_pixels
        || obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button
        || protected(obs) || obs.contains_joined("取消")
        || crate::engine::popup_safety::sensitive_reason(obs).is_some()
    { return false; }
    let [ok] = obs.popup_buttons.as_slice() else { return false; };
    if !ok.is_confirm || !matches!(ok.label.as_str(), "ok" | "确认" | "确定" | "確定" | "confirm")
        || !(0.43..=0.57).contains(&ok.center_x) || !(0.72..=0.85).contains(&ok.center_y)
        || (ok.luma < crate::popup_brain::FOCUSED_BUTTON_LUMA
            && ok.accent < crate::popup_brain::FOCUSED_ACCENT_SHARE)
    { return false; }
    let centered = |w: &crate::Word, low: f32, high: f32| {
        (0.36..=0.64).contains(&crate::scenarios::cx(w))
            && (low..=high).contains(&crate::scenarios::cy(w))
            && w.score.is_finite() && w.score >= 0.70
    };
    crate::perception::find_local_label(&obs.words, "物品已送到收件箱", |w| centered(w, 0.49, 0.62))
        .is_some_and(|t| t.right-t.left >= 0.12)
        && crate::perception::find_local_label(&obs.words, "我的联赛奖励", |w| centered(w, 0.62, 0.73)).is_some()
        && !obs.words.iter().any(|w| {
            let (x,y)=(crate::scenarios::cx(w),crate::scenarios::cy(w));
            (0.12..=0.88).contains(&x) && (y-ok.center_y).abs() <= 0.045
                && (x-ok.center_x).abs() >= 0.06
        })
}

fn submenu_normal_anchor(id: &str, obs: &Observation, page: PageKind) -> Option<&'static str> {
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
    let mut local = obs.clone();
    if id == "intl" {
        local.replace_words(obs.words.iter().filter(|w| {
            !(crate::ocr_norm::normalize_text(&w.text)=="兑换积分"
                && (0.36..=0.50).contains(&crate::scenarios::cx(w))
                && (0.35..=0.42).contains(&crate::scenarios::cy(w)))
        }).cloned().collect());
    }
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
    // A task may intentionally enter its own submenu. Only leave unrelated
    // top-level card grids, never a player detail, transaction or match.
    pub(super) fn leave_wrong_submenu(&mut self, obs: &Observation, page: PageKind, fresh: bool, now: Instant) -> Option<BotAction> {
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

    pub(super) fn note_submenu_navigation_press(&mut self, obs: &Observation, action: &BotAction, now: Instant) {
        if !action.is_confirm() || self.dialog_review.submenu.completed.is_empty() { return; }
        if let Some(normal) = self.active_scenario_id().and_then(|id| submenu_normal_anchor(id, obs, self.last_page)) {
            self.dialog_review.submenu.note_confirm(normal, now);
        }
    }

    fn leave_wrong_submenu_inner(&mut self, obs: &Observation, page: PageKind, fresh: bool, now: Instant) -> Option<BotAction> {
        let id = self.active_scenario_id()?;
        if shared_inbox_heading(obs) && crate::engine::popup_safety::sensitive_reason(obs).is_none()
            && !obs.contains_joined("取消")
        { return None; }
        let league_free = id == "intl" && self.scenarios[self.active?].permits_unrelated_submenu_exit();
        if self.collection_guard || self.match_active || !obs.probes.has_pixels || obs.mostly_black
            || DialogReview::has_next_footer(obs)
            || !matches!(id, "intl" | "intlweekly" | "intlladder" | "intlstudbuy" | "intlstudtrain" | "intlstud")
            || matches!(page, PageKind::InMatch | PageKind::MatchPause | PageKind::PurchaseDialog | PageKind::PaymentConfirmDialog)
        { return None; }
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

    // Called only after the active scenario and foreground dialogs decline a frame.
    pub(super) fn review_unknown_menu(&mut self, obs: &Observation, fresh: bool, now: Instant) -> Option<BotAction> {
        let next = DialogReview::has_next_footer(obs);
        // Only extend navigation on the three shared tasks. A detector class
        // or an ambiguous caption (including "skip") is never sufficient.
        let shared = matches!(self.active_scenario_id(), Some("intl" | "intlweekly" | "intlladder"));
        let next = next || (shared && obs.probes.blue_advance_button
            && obs.words.iter().any(|w| (0.93..=1.).contains(&w.score)
                && crate::scenarios::cx(w) >= 0.78 && crate::scenarios::cy(w) > 0.84
                && matches!(w.text.trim().to_ascii_lowercase().as_str(), "next" | "continue" | "繼續")));
        if self.collection_guard || self.match_active || (!next && self.match_brain.in_match_recently())
            || !obs.probes.has_pixels || !matches!(self.active_scenario_id()?, "intl" | "intlweekly" | "intlladder" | "intlstudbuy" | "intlstudtrain" | "intlstud")
            || crate::match_brain::has_live_match_hud(obs) || (!next && crate::match_brain::is_settlement_evidence(obs))
            || obs.probes.pitch_like || obs.mostly_black
        { return None; }
        let state = self.dialog_review.unknown.get_or_insert_with(Default::default);
        if fresh && !obs.evidence_stale && next {
            let cur_sig = unknown_page_signature(obs);
            if !cur_sig.is_empty() {
                if state.page_sig.is_empty() {
                    state.page_sig = cur_sig;
                } else if state.confirms > 0
                    && state.page_transitions < UNKNOWN_FOOTER_PAGE_TRANSITION_LIMIT
                    && unknown_page_changed(&state.page_sig, &cur_sig)
                {
                    state.page_transitions += 1;
                    let transitions = state.page_transitions;
                    *state = UnknownPage {
                        since: Some(now),
                        page_sig: cur_sig,
                        page_transitions: transitions,
                        ..Default::default()
                    };
                    self.diag_logs.push(format!(
                        "[导航] 未知页底栏确认后已切换到新画面（第 {} 页），重置本页推进预算",
                        transitions + 1
                    ));
                }
            }
        }
        let age = now.saturating_duration_since(*state.since.get_or_insert(now));
        if age >= Duration::from_secs(30) {
            self.dialog_review.recoverable_stop = fresh && !obs.evidence_stale && next
                && state.confirms > 0 && !protected(obs) && obs.popup_buttons.is_empty()
                && !obs.probes.dialog_panel_on_black && !obs.probes.unlabelled_popup_button
                && !obs.probes.weekly_footer_unlabelled_button && !obs.contains_any(&["取消", "退出", "确认", "确定"]);
            return Some(self.stop_dialog("未知页面持续 30 秒未推进，已请求保存诊断信息"));
        }
        if age >= Duration::from_secs(20) && !state.reopened && !self.cfg.dry_run {
            state.reopened = true;
            self.progress.reopen_pending = true;
            self.diag_logs.push("[导航] 未知页面持续 20 秒，请求重建捕获".into());
        }
        if age >= Duration::from_secs(1) && !state.refreshed {
            state.refreshed = true;
            self.wait_watch.force_read = true;
        }
        // Wake early while waiting for a verified footer transition. Keep
        // the two-second input cooldown even when recognition runs faster.
        let verifying = state.last_press.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(2));
        let wait = BotAction::Wait(if verifying { VERIFIED_POPUP_RECHECK_MS } else { 350 });
        if !fresh || obs.evidence_stale || protected(obs) || !obs.popup_buttons.is_empty()
            || obs.probes.corner_loading_spinner
            || super::popup_safety::sensitive_reason(obs).is_some()
            || super::popup_safety::has_sensitive_english(obs).is_some()
            || obs.contains_any(&["跳过", "跳過", "扣除", "签下", "抽取", "是否"])
            || obs.words.iter().any(|w| {
                let lower = w.text.trim().to_ascii_lowercase();
                lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|tok| tok == "skip")
            })
            || obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button
            || obs.probes.dialog_panel_on_black || obs.contains_any(&["取消", "确认", "确定", "退出", "结束比赛"])
            || verifying
        { return Some(wait); }
        let back = || obs.words.iter().any(|w| {
            let x = crate::scenarios::cx(w);
            crate::scenarios::cy(w) > 0.84 && x < 0.28 && (matches!(w.text.trim(), "返回" | "B返回")
                || (shared && obs.probes.back_only_footer && (0.93..=1.).contains(&w.score)
                    && w.text.trim().eq_ignore_ascii_case("back")))
        });
        let action = if !state.backed && state.confirms < 2 && age < Duration::from_secs(8)
            && next {
            state.confirms += 1;
            state.previous_press = state.last_press;
            self.dialog_review.pending_confirm = Some(ReservedConfirm::Unknown);
            BotAction::Confirm
        } else if !state.backed && age >= Duration::from_secs(8) && back() {
            state.backed = true;
            BotAction::Back
        } else { return Some(wait); };
        state.last_press = Some(now);
        self.dialog_review.current = None;
        self.match_brain.clear_sequence();
        self.scenarios[self.active?].clear_dialog_navigation();
        self.diag_logs.push(format!("[导航] 未知页底栏命中 {action:?}，等待画面变化"));
        Some(action.with_wait(if next && !state.backed { VERIFIED_POPUP_RECHECK_MS } else { 350 }))
    }

    // One crop per dialog. Old coordinates can locate a missing sibling but
    // only the current text and current pixel probes can authorize a move.
    /// Independently reread a weak OK on the exact league receipt, from the
    /// current blue control only. No other popup inherits this ROI authority.
    pub(super) fn review_league_inbox_ok(&mut self, obs: &mut Observation, frame: &v2_vision::Frame, vision: &mut v2_vision::Vision) {
        if !verified_league_inbox_panel(obs)
            || vision.ocr_tier() != v2_core::config::OcrModelTier::Tiny
        { return; }
        let ok = &obs.popup_buttons[0];
        let Some((index, word)) = obs.words.iter().enumerate().find(|(_,w)| {
            (crate::scenarios::cx(w)-ok.center_x).abs()<0.012
                && (crate::scenarios::cy(w)-ok.center_y).abs()<0.012
                && w.text.trim().eq_ignore_ascii_case("OK")
                && (0.55..0.85).contains(&w.score)
        }) else { return; };
        if word.w <= 0.0 || word.h <= 0.0 { return; }
        let px = (word.w * 0.18).clamp(0.002,0.006);
        let py = (word.h * 0.15).clamp(0.002,0.006);
        let region = crate::match_numbers::Region {
            x0: (word.x-px).max(0.0), y0: (word.y-py).max(0.0),
            x1: (word.x+word.w+px).min(1.0), y1: (word.y+word.h+py).min(1.0),
        };
        let Some(crop) = region.crop_line(frame) else { return; };
        let start=Instant::now();
        let reread=vision.review_tiny_line(&crop);
        self.add_roi_ocr_cost(start.elapsed());
        let Some(confirmed)=reread.filter(|w|w.score.is_finite() && w.score>=0.90 && w.text.trim().eq_ignore_ascii_case("OK")) else { return; };
        let mut words=obs.words.clone();
        words[index].score=confirmed.score;
        let reviewed=Self::enrich_fragment_ocr(obs,frame,words);
        if verified_league_inbox_panel(&reviewed) {
            *obs=reviewed;
        }
    }

    pub(super) fn review_cancel(&mut self, obs: &mut Observation, frame: &v2_vision::Frame, vision: &mut v2_vision::Vision) {
        let allow_retry = matches!(self.active_scenario_id(), Some("intl" | "intlweekly" | "intlladder"));
        let Some(prior) = self.dialog_review.current.as_mut() else { return };
        let [target] = obs.popup_buttons.as_slice() else { return };
        if prior.cancel.is_none() || !ordinary(target) || obs.evidence_stale || obs.mostly_black
            || prior.label != target.label || (prior.center.0 - target.center_x).abs() > 0.025
            || (prior.center.1 - target.center_y).abs() > 0.025 || protected(obs)
            || prior.title != title(obs, target) || vision.ocr_tier() != v2_core::config::OcrModelTier::Tiny
        { return; }
        if prior.cancel_review_at.is_some_and(|t| t.elapsed() < Duration::from_millis(500)) {
            return;
        }
        let Some(c) = prior.cancel.clone() else { return };
        // Follow a small translation of the visible sibling during a transition.
        let x = c.center_x + (target.center_x - prior.center.0) - c.w * 0.5;
        let y = c.center_y + (target.center_y - prior.center.1) - c.h * 0.5;
        if x < 0.0 || y < 0.0 || x + c.w > 1.0 || y + c.h > 1.0 { return; }
        if obs.words.iter().any(|w| (crate::scenarios::cx(w) - (x + c.w * 0.5)).abs() < c.w * 0.5
            && (crate::scenarios::cy(w) - (y + c.h * 0.5)).abs() < c.h * 0.5) { return; }
        let px = (c.w * 0.12).clamp(0.003, 0.009);
        let py = (c.h * 0.16).clamp(0.003, 0.009);
        let roi = crate::match_numbers::Region {
            x0: (x - px).max(0.0), y0: (y - py).max(0.0),
            x1: (x + c.w + px).min(1.0), y1: (y + c.h + py).min(1.0),
        };
        let Some(crop) = roi.crop_line(frame) else { return };
        let start = Instant::now();
        // A clipped crop is not an OCR attempt. One retry may use a later
        // frame, never the previous label as proof of the current focus.
        if !allow_retry || prior.cancel_review_at.is_some() {
            prior.cancel = None;
        } else {
            prior.cancel_review_at = Some(start);
        }
        let result = vision.review_tiny_line(&crop);
        self.add_roi_ocr_cost(start.elapsed());
        if let Some(mut word) = result.filter(|w| w.score >= 0.9 && w.text.trim() == "取消") {
            (word.x, word.y, word.w, word.h) = (x, y, c.w, c.h);
            let mut words = obs.words.clone();
            words.push(word);
            let reviewed = Self::enrich_fragment_ocr(obs, frame, words);
            if reviewed.popup_buttons.len() == 2 && !reviewed.probes.unlabelled_popup_button
                && reviewed.popup_buttons.iter().any(|b| b.label == "取消")
                && reviewed.popup_buttons.iter().any(|b| b.label == target.label)
            {
                *obs = reviewed;
                if let Some(n) = &mut self.dialog_review.current { n.cancel = None; }
                self.diag_logs.push("[弹窗复核] Small 已在当前画面补读取消键".into());
            }
        }
    }

    /// Supervisor may restart the game only after a verified navigation stall.
    pub fn queue_navigation_stalled(&self) -> bool {
        self.session.stopped && !self.match_active() && self.dialog_review.recoverable_stop
    }

    /// Mark a stop as eligible for bounded queue navigation recovery only when
    /// fresh, non-sensitive, non-match evidence confirms a stuck menu screen.
    pub(super) fn mark_recoverable_navigation_stop(&mut self, obs: &Observation) {
        self.dialog_review.recoverable_stop = !self.match_active()
            && !self.collection_guard
            && obs.probes.has_pixels
            && !obs.mostly_black
            && !obs.evidence_stale
            && !obs.probes.pitch_like
            && !obs.probes.dialog_panel_on_black
            && !obs.probes.unlabelled_popup_button
            && !obs.probes.weekly_footer_unlabelled_button
            && obs.popup_buttons.is_empty()
            && !protected(obs)
            && !obs.contains_any(&[
                "购买", "消耗", "付款", "支付", "取消", "删除", "退出", "确认", "确定",
            ]);
    }

    pub(super) fn stop_dialog(&mut self, reason: &str) -> BotAction {
        if let Some(n) = &self.dialog_review.current {
            self.diag_logs.push(format!(
                "[弹窗诊断] 目标={} 双按钮={} 移焦={} 确认={} 累计确认={} 黑屏={}ms 已请求重建={} 最后状态={}",
                n.label, n.paired, n.moves, n.confirms, n.chain_confirms, n.loading.as_millis(), n.reopened,
                if n.conflict.is_some() { "弹窗变化待复核" } else if n.missing { "按钮消失待复核" }
                else if n.weak_read { "按钮文字置信度偏低" } else if n.confirms > 0 { "按键后未确认推进" }
                else { "等待焦点" }));
        } else if let Some(u) = &self.dialog_review.unknown {
            self.diag_logs.push(format!("[导航诊断] 未知页确认={} 切页={} 已返回={} 已刷新={} 已请求重建={}",
                u.confirms, u.page_transitions, u.backed, u.refreshed, u.reopened));
        }
        self.stop_for_fault(reason.to_owned());
        self.diag_logs.push(format!("[弹窗复核] {reason}"));
        BotAction::Nothing
    }

    /// The two shared post-match campaign pages have one owner and one retry
    /// budget. A verified switch from OK to Next starts a new budget; missing
    /// OCR, stale evidence or a loading frame do not.
    pub(super) fn review_campaign(
        &mut self, obs: &Observation, page: PageKind, fresh: bool, now: Instant,
    ) -> Option<BotAction> {
        if self.collection_guard || !matches!(self.active_scenario_id(), Some("intl" | "intlladder")) {
            self.dialog_review.clear_campaign();
            return None;
        }
        if matches!(page, PageKind::DifficultyPage | PageKind::PurchaseDialog
            | PageKind::PaymentConfirmDialog | PageKind::MatchPause)
        {
            if fresh && !obs.evidence_stale && !obs.mostly_black {
                self.dialog_review.clear_campaign();
            }
            return None;
        }
        let wait = BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
        let kind = if crate::post_match::verified_activity_center_reward(obs) {
            Some(CampaignPage::Reward)
        } else if crate::post_match::verified_campaign_progress(obs) {
            Some(CampaignPage::Track)
        } else {
            None
        };
        if !fresh || obs.evidence_stale || obs.mostly_black {
            return (kind.is_some() || self.dialog_review.campaign_kind.is_some()).then_some(wait);
        }
        let Some(kind) = kind else {
            // Don't mistake dimmed background text for the next page if the
            // activity reward heading or reward footer is still visible.
            let previous = self.dialog_review.campaign_kind;
            let still_campaign = previous.is_some_and(|previous| match previous {
                CampaignPage::Reward => obs.contains_joined("活动中心奖励"),
                CampaignPage::Track => obs.contains_joined("奖励")
                    && crate::perception::find_local_label(&obs.words, "下一步", |w| {
                        (0.80..=0.98).contains(&crate::scenarios::cx(w))
                            && (0.87..=0.99).contains(&crate::scenarios::cy(w))
                    }).is_some(),
            });
            if still_campaign && obs.popup_buttons.iter().any(ordinary)
                && !obs.contains_joined("活动中心奖励")
            {
                self.dialog_review.clear_campaign();
                return None;
            }
            if still_campaign {
                let kind = previous.expect("pending campaign page");
                if self.dialog_review.campaign_gate.last_press()
                    .is_some_and(|last| now.saturating_duration_since(last) >= Duration::from_secs(8))
                {
                    return Some(self.stop_dialog(&format!("{}未能重新核验，已停止继续按键", kind.label())));
                }
                return Some(wait);
            }
            if !matches!(page, PageKind::Unknown | PageKind::HasConfirm | PageKind::Black | PageKind::Watermark) {
                self.dialog_review.clear_campaign();
            }
            return None;
        };
        if !self.scenarios[self.active?].prepare_activity_reward() { return None; }
        let fp = campaign_fingerprint(kind, obs);
        match self.dialog_review.campaign_gate.evaluate(fp, fresh, now) {
            super::confirm_gate::GateDecision::Wait(_) => return Some(wait),
            super::confirm_gate::GateDecision::Exhausted => {
                self.dialog_review.recoverable_stop = !obs.contains_any(&["购买", "消耗", "付款", "取消", "删除"]);
                return Some(self.stop_dialog(&format!("{}三次确认后仍未离开，已停止按键", kind.label())));
            }
            super::confirm_gate::GateDecision::Confirm => {}
        }
        let attempt = self.dialog_review.campaign_gate.attempts();
        self.dialog_review.current = None;
        self.dialog_review.campaign_kind = Some(kind);
        self.dialog_review.pending_confirm = Some(ReservedConfirm::Campaign);
        self.match_brain.clear_sequence();
        self.popup.clear_regular_dialog();
        self.diag_logs.push(format!("[赛后活动] {}已核验，按 A（第 {} 次）", kind.label(), attempt));
        Some(BotAction::Confirm.with_wait(VERIFIED_POPUP_RECHECK_MS))
    }

    pub(super) fn review_foreground_notice(
        &mut self, obs: &Observation, page: PageKind, fresh: bool,
    ) -> Option<BotAction> {
        let active = self.active_scenario_id()?;
        if self.collection_guard { return None; }
        let action = if matches!(active, "intlstudbuy" | "intlstudtrain" | "intlstud") {
            if !matches!(page, PageKind::LeaguePage | PageKind::HasConfirm | PageKind::Unknown
                | PageKind::MatchHub | PageKind::MainMenu)
                || (!PopupBrain::is_challenge_notice(obs) && !self.popup.challenge_notice_pending())
                || protected(obs) || self.scenarios[self.active?].suppress_popup_brain(obs)
                || !self.scenarios[self.active?].prepare_activity_reward()
            { return None; }
            self.popup.arbitrate_challenge_notice(obs, fresh)?
        } else {
            if !matches!(active, "intl" | "intlladder") { return None; }
            self.popup.arbitrate_foreground_notice(
                obs, fresh, active == "intl", active == "intlladder" && page == PageKind::HasConfirm,
            )?
        };
        let (title, attempts, limit, expired) = self.popup.notice_status()?;
        if fresh && !obs.evidence_stale && !obs.mostly_black {
            self.dialog_review.current = None;
            self.popup.clear_regular_dialog();
            if expired {
                self.diagnostic_reason("foreground_notice_timeout", "前景通知持续未消失，停止输入并保存诊断。");
                let reason = self.popup.notice_wait();
                return Some(self.stop_dialog(&format!("{title}：12 秒内未能关闭，已尝试确认 {attempts} 次 · {reason}")));
            }
            if self.popup.take_notice_refresh() {
                self.wait_watch.force_read = true;
                self.diag_logs.push(format!("[弹窗复核] {title} 仍在，强制重新识别"));
            }
        }
        if action.is_confirm() {
            self.diag_logs.push(format!("[弹窗复核] {title}：高亮 OK，尝试确认 {attempts}/{limit}"));
        }
        self.foreground_notice_confirm_this_tick = action.is_confirm();
        let detail = if action.is_confirm() {
            "已识别唯一高亮 OK，准备确认。"
        } else if attempts >= limit {
            "通知确认次数已达上限，等待通知消失。"
        } else if !fresh || obs.evidence_stale || obs.mostly_black {
            "等待通知的新画面，未沿用旧按钮。"
        } else {
            self.popup.notice_wait()
        };
        self.last_decision_reason = Some(crate::scenario::DecisionReason::new(
            "foreground_notice_review", Some(title), detail,
        ));
        Some(action)
    }

    pub(super) fn review_dialog(
        &mut self, frame: &FramePage<'_>, page: PageKind, fresh: bool, now: Instant,
    ) -> Option<BotAction> {
        use crate::scenarios::weekly::WkScreen;
        if fresh && !frame.obs.evidence_stale && !shared_inbox_heading(frame.obs) {
            self.dialog_review.inbox_pending = None;
        }
        let active = self.active_scenario_id()?;
        if !matches!(active, "intl" | "intlweekly" | "intlladder") { return None; }
        // Card captions and the intro's Enter / Details belong to navigation,
        // even when OCR only found one highlighted caption.
        let shared_receipt = (matches!(active, "intl" | "intlladder" | "intlweekly")
            && shared_inbox_heading(frame.obs)
            && (active != "intlweekly" || !crate::scenarios::weekly::verified_footer_notice(frame.obs)))
            || verified_league_inbox_panel(frame.obs);
        if !shared_receipt && (matches!(frame.scenario.weekly_page(), WkScreen::EventsList | WkScreen::EventIntro)
            || (active == "intlweekly" && crate::scenarios::weekly::is_intro_detail_panel(frame.obs)))
        {
            self.dialog_review.current = None;
            return None;
        }
        self.review_dialog_controls(frame, page, fresh, now)
    }

    pub(super) fn review_dialog_controls(
        &mut self, frame: &FramePage<'_>, page: PageKind, fresh: bool, now: Instant,
    ) -> Option<BotAction> {
        if self.collection_guard { return None; }
        let obs = frame.obs;
        let active = self.scenarios[self.active?].id();
        let wait = BotAction::Wait(VERIFIED_POPUP_RECHECK_MS);
        // A dimmed menu can outrank HasConfirm. Only a centered, titled
        // foreground control may preempt it. Scenario-owned dialogs still win.
        let compact = matches!(active, "intl" | "intlweekly" | "intlladder")
            && !self.match_active && !crate::match_brain::has_live_match_hud(obs) && compact_heading(obs).is_some();
        let centered = compact || obs.popup_buttons.iter().any(|button| ordinary(button)
            && (0.46..=0.96).contains(&button.center_y)
            && (obs.popup_buttons.len() > 1 || (0.38..=0.62).contains(&button.center_x))
            && title(obs, button).is_some());
        let safe_receipt_page = !matches!(page, PageKind::PurchaseDialog | PageKind::PaymentConfirmDialog
                | PageKind::DifficultyPage | PageKind::KeyMatchDialog | PageKind::MatchPause)
            && !crate::match_brain::has_live_match_hud(obs);
        let panel_receipt = verified_league_inbox_panel(obs) && safe_receipt_page;
        let shared_activity = matches!(active, "intl" | "intlladder" | "intlweekly")
            && (active != "intlweekly" || !crate::scenarios::weekly::verified_footer_notice(obs))
            && safe_receipt_page && shared_inbox_heading(obs);
        let activity_receipt = shared_activity && verified_shared_inbox_receipt(obs);
        if shared_activity && !activity_receipt
            && !obs.contains_joined("取消") && crate::engine::popup_safety::sensitive_reason(obs).is_none()
        {
            let since = *self.dialog_review.inbox_pending.get_or_insert(now);
            self.wait_watch.force_read = true;
            if now.saturating_duration_since(since) >= Duration::from_secs(8) {
                return Some(self.stop_dialog("活动奖励标题已识别，但未能核实唯一确认控件，已停止按键"));
            }
            return Some(wait);
        }
        if fresh { self.dialog_review.inbox_pending = None; }
        let shared_receipt = activity_receipt || (matches!(active, "intl" | "intlweekly" | "intlladder") && panel_receipt);
        let stud_mode = matches!(active, "intlstudbuy" | "intlstudtrain" | "intlstud");
        let stud_points = stud_mode
            && crate::scenarios::weekly::is_verified_activity_points_award(obs)
            && !protected(obs) && !obs.contains_joined("取消")
            && !obs.probes.weekly_footer_unlabelled_button
            && crate::engine::popup_safety::sensitive_reason(obs).is_none()
            && !matches!(page, PageKind::PurchaseDialog | PageKind::PaymentConfirmDialog
                | PageKind::DifficultyPage | PageKind::KeyMatchDialog | PageKind::MatchPause)
            && !crate::match_brain::has_live_match_hud(obs);
        let stud_receipt = stud_mode && (stud_points || panel_receipt);
        if stud_receipt {
            if !fresh { self.wait_watch.force_read = true; return Some(wait); }
            // The active stud task alone knows whether it is awaiting a real
            // purchase/training result. Never use an unrelated receipt there.
            if !self.scenarios[self.active?].prepare_activity_reward() { return None; }
        }
        // With the same foreground control still present, a missing short
        // heading is neither a return to the hub nor a second confirmation.
        // Keep the original timeout even if OCR alternates indefinitely.
        let interrupted_compact = !centered && !stud_mode && safe_receipt_page
            && self.dialog_review.current.as_ref().is_some_and(|n| n.compact && !n.paired
                && matches!(obs.popup_buttons.as_slice(), [b] if b.label == n.label
                    && (b.center_x - n.center.0).abs() < 0.04
                    && (b.center_y - n.center.1).abs() < 0.04));
        let overlay = shared_receipt || stud_receipt || ((centered || interrupted_compact) && matches!(page, PageKind::MainMenu | PageKind::MatchHub
            | PageKind::LeaguePage | PageKind::PointsPage | PageKind::FullTime));
        if !overlay && !matches!(page, PageKind::HasConfirm | PageKind::Unknown) {
            if fresh {
                self.dialog_review.current = None;
                if !matches!(page, PageKind::Black) { self.dialog_review.track = None; }
            }
            return None;
        }
        // Weekly also validates a pending receipt -> track transition itself.
        if !matches!(active, "intlweekly" | "intl" | "intlladder")
            && crate::post_match::verified_campaign_progress(obs)
        {
            if !fresh { return Some(wait); }
            self.dialog_review.current = None;
            self.match_brain.clear_sequence();
            self.popup.clear_regular_dialog();
            return Some(crate::post_match::advance_reward_track(
                &mut self.dialog_review.track, now, &mut self.diag_logs,
            ).unwrap_or_else(|reason| self.stop_dialog(reason)));
        }
        // This league-owned receipt must beat residual-page recovery even if
        // OCR also sees dimmed event cues behind it.
        let league_receipt = matches!(active, "intl" | "intlweekly" | "intlladder")
            && crate::perception::find_local_label(&obs.words, "我的联赛奖励", |w| {
                (0.35..=0.65).contains(&crate::scenarios::cx(w))
                    && (0.16..=0.38).contains(&crate::scenarios::cy(w))
            }).is_some()
            && obs.words.iter().any(|w| {
                (0.35..=0.65).contains(&crate::scenarios::cx(w))
                    && (0.25..=0.49).contains(&crate::scenarios::cy(w))
                    && crate::ocr_norm::normalize_text(&w.text).contains("已发送至收件")
            });
        let suppressed = !league_receipt && !(active == "intlweekly" && (panel_receipt || activity_receipt))
            && self.active.is_some_and(|i| self.scenarios[i].suppress_popup_on_frame(&frame.scenario));
        // A late result dialog can still expose weekly/ladder words underneath.
        // Reuse the task's yield check so purchases and swaps keep ownership.
        let shared = matches!(active, "intl" | "intlweekly" | "intlladder");
        let late_result = centered && matches!(active, "intl" | "intlladder")
            && !obs.contains_joined("收件箱");
        if shared_receipt && !fresh {
            self.wait_watch.force_read = true;
            return Some(wait);
        }
        if !obs.probes.has_pixels || (protected(obs) && !activity_receipt)
            || (shared && !shared_receipt && super::popup_safety::sensitive_reason(obs).is_some())
            || (suppressed && !((shared_receipt || late_result) && self.scenarios[self.active?].prepare_activity_reward()))
        {
            if fresh { self.dialog_review.current = None; }
            return None;
        }
        let buttons = &obs.popup_buttons;
        if let Some(prior) = &mut self.dialog_review.current {
            if let Some(start) = prior.blackout.take() {
                prior.loading = (prior.loading + now.saturating_duration_since(start)).min(Duration::from_secs(30));
                self.diag_logs.push(format!("[弹窗复核] 加载结束，累计扣除黑屏 {}ms，重新核验焦点", prior.loading.as_millis()));
                return Some(wait);
            }
            let elapsed = now.saturating_duration_since(prior.since).saturating_sub(prior.loading);
            if fresh && buttons.is_empty() && !obs.words.is_empty() && !obs.probes.dialog_panel_on_black && !obs.probes.unlabelled_popup_button {
                if !prior.missing {
                    prior.missing = true;
                    prior.conflict = None;
                    prior.weak_read = false;
                    return Some(wait);
                }
                self.dialog_review.current = None;
                return None;
            }
            if elapsed >= Duration::from_secs(8) {
                self.dialog_review.recoverable_stop = fresh && !obs.evidence_stale && !obs.mostly_black
                    && !prior.paired && prior.confirms > 0 && !obs.contains_joined("取消")
                    && !obs.probes.unlabelled_popup_button && !obs.probes.weekly_footer_unlabelled_button
                    && matches!(buttons.as_slice(), [only] if ordinary(only) && only.label == "ok"
                        && label_score(obs, only).is_some_and(|s| s.is_finite() && s >= 0.85));
                return Some(self.stop_dialog("弹窗 8 秒内未确认推进，已停止继续按键"));
            }
            if fresh && prior.last_pixels != self.last_ocr_frame {
                prior.last_pixels = self.last_ocr_frame;
                prior.still_since = now;
            }
            // An animated overlay at the first refresh can freeze afterwards.
            let late_freeze = prior.refreshed && !prior.reopened && fresh
                && prior.last_pixels.is_some() && elapsed >= Duration::from_secs(6)
                && now.saturating_duration_since(prior.still_since) >= Duration::from_secs(2);
            if (!prior.refreshed || late_freeze) && !self.cfg.dry_run && !self.match_active
                && elapsed >= Duration::from_secs(4)
            {
                prior.refreshed = true;
                self.wait_watch.force_read = true;
                // Animated overlays can persist for seconds on slow machines.
                // Reopen only for missing evidence or a stationary capture.
                if fresh && prior.last_pixels.is_some()
                    && now.saturating_duration_since(prior.still_since) < Duration::from_secs(2)
                {
                    self.diag_logs.push("[弹窗复核] 画面仍变化，保留捕获并重新识别".into());
                } else {
                    self.progress.reopen_pending = true;
                    prior.reopened = true;
                    self.diag_logs.push("[弹窗复核] 画面静止或缺少新识别，请求重建捕获".into());
                }
                return Some(wait);
            }
            prior.missing = false;
            if interrupted_compact || !fresh || buttons.is_empty() || obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button {
                prior.conflict = None;
                prior.weak_read = false;
                return Some(wait);
            }
        }
        if league_receipt && (!fresh || obs.contains_joined("取消")
            || !crate::scenarios::weekly::verified_footer_notice(obs)
            || !matches!(buttons.as_slice(), [ok] if ok.label == "ok" && ok.is_confirm))
        {
            return Some(wait);
        }
        let (target, other) = match buttons.as_slice() {
            [only] if ordinary(only) => (only, None),
            [_, _, ..] if buttons.iter().any(ordinary)
                && buttons.iter().filter(|b| b.is_confirm).all(ordinary) => {
                let target = buttons.iter().find(|b| b.is_confirm)?;
                (target, buttons.iter().find(|b| !b.is_confirm))
            }
            _ => {
                self.dialog_review.invalidate_frame();
                return self.dialog_review.current.is_some().then_some(wait);
            }
        };
        let incomplete = obs.probes.unlabelled_popup_button || obs.probes.weekly_footer_unlabelled_button
            || (other.is_none() && obs.contains_joined("取消"));
        // A first incomplete reading previously returned before starting the
        // recovery clock. Never treat a cached frame as a new dialog.
        if !fresh || obs.evidence_stale || obs.mostly_black
            || (incomplete && (self.dialog_review.current.is_some() || !shared))
        {
            self.wait_watch.force_read = true;
            return Some(wait);
        }
        let heading = if stud_points { Some("获得的活动积分".to_owned()) }
            else if panel_receipt { Some("我的联赛奖励".to_owned()) }
            else if activity_receipt { Some("活动奖励".to_owned()) }
            else if compact { receipt_heading(obs, target) }
            else { title(obs, target) };
        // The exact foreground receipt body is fixed; changing dimmed
        // background lines are not new copies of the same OK.
        let body = if activity_receipt { None } else { receipt_body(obs, target) };
        let mut chain_confirms = 0;
        if let Some(prior) = &mut self.dialog_review.current {
            // One missing option never converts a pair to a single confirmation.
            // Losing only the heading is not a new receipt. Leave the original
            // timeout and retry budget intact for a strongly read single OK.
            let missing_heading = heading.is_none() && prior.title.is_some()
                && !prior.paired && prior.last_confirm.is_some() && buttons.len() == 1
                && target.label == "ok" && label_score(obs, target)
                    .is_some_and(|s| s.is_finite() && s >= 0.85);
            // A late heading on the same OK is not a new receipt.
            if prior.title.is_none() && heading.is_some() && !prior.paired && buttons.len() == 1
                && target.label == "ok" && prior.label == target.label
                && (target.center_x - prior.center.0).abs() <= 0.06
                && (target.center_y - prior.center.1).abs() <= 0.06 {
                prior.title = heading.clone();
            }
            let new_body = prior.last_confirm.is_some() && !prior.paired && prior.title == heading
                && heading.is_some() && prior.body.as_ref().zip(body.as_ref()).is_some_and(|(a,b)| crate::popup_brain::distinct_receipt(a,b));
            let changed = new_body || prior.label != target.label || (prior.title != heading && !missing_heading)
                || (target.center_x - prior.center.0).abs() > 0.06
                || (target.center_y - prior.center.1).abs() > 0.06;
            if changed {
                prior.weak_read = false;
                // Consecutive receipts can share a title or lose it during the
                // transition. Require a different button location AND two
                // matching reads before starting a new single-button budget.
                let moved_ok = prior.last_confirm.is_some() && !prior.paired
                    && buttons.len() == 1 && target.label == "ok"
                    && (target.center_y - prior.center.1).abs() > 0.12
                    && label_score(obs, target).is_some_and(|s| s.is_finite() && s >= 0.85);
                let new = if let Some(title) = heading.as_ref().filter(|t| Some(*t) != prior.title.as_ref()) {
                    title.clone()
                } else if new_body {
                    format!("body:{:?}", body)
                } else if moved_ok {
                    format!("ok@{:.0}", target.center_y * 20.0)
                } else {
                    prior.conflict = None;
                    return Some(wait);
                };
                if prior.paired && buttons.len() == 1 && prior.last_confirm.is_none() { return Some(wait); }
                if prior.conflict.as_ref() != Some(&new) {
                    prior.conflict = Some(new);
                    self.wait_watch.force_read = true;
                    return Some(wait);
                }
                chain_confirms = prior.chain_confirms;
                self.dialog_review.current = None;
            } else {
                prior.conflict = None;
                if prior.paired && buttons.len() < 2 { return Some(wait); }
            }
        }
        let prior = self.dialog_review.current.get_or_insert_with(|| Notice {
            body, compact, label: target.label.clone(), title: heading, center: (target.center_x, target.center_y),
            paired: buttons.len() > 1, cancel: other.cloned(), cancel_review_at: None, since: now, last_move: None, last_confirm: None, previous_confirm: None,
            blackout: None, loading: Duration::ZERO, missing: false, weak_read: false,
            last_pixels: self.last_ocr_frame, still_since: now, reopened: false,
            moves: 0, confirms: 0, chain_confirms, conflict: None, refreshed: false,
        });
        if incomplete {
            self.wait_watch.force_read = true;
            self.diag_logs.push(format!("[弹窗复核] 首帧选项不完整，等待新画面，已读按钮数={}", buttons.len()));
            return Some(wait);
        }
        if !prior.paired && buttons.len() > 1 { prior.cancel = other.cloned(); prior.paired = true; }
        let score = label_score(obs, target);
        if score.is_some_and(|s| !s.is_finite() || s < 0.55) {
            prior.weak_read = false;
            return Some(wait);
        }
        if score.is_some_and(|s| s < 0.85) && !prior.weak_read {
            prior.weak_read = true;
            return Some(wait);
        }
        prior.weak_read = false;
        if prior.last_confirm.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(2))
            || prior.confirms >= 3 { return Some(wait); }
        let action = PopupBrain::ordinary_choice(obs, buttons, prior.paired);
        if action.is_confirm() {
            self.scenarios[self.active?].clear_dialog_navigation();
            // Changing titles or alternating button positions cannot reset the chain.
            if prior.chain_confirms >= 8 {
                return Some(self.stop_dialog("连续确认 8 次仍未离开弹窗，已停止并保留诊断"));
            }
            prior.chain_confirms += 1;
            prior.confirms += 1;
            prior.previous_confirm = prior.last_confirm;
            prior.last_confirm = Some(now);
            self.dialog_review.pending_confirm = Some(ReservedConfirm::Dialog);
            self.popup.clear_regular_dialog();
            self.match_brain.clear_sequence();
            let confidence = score.map_or_else(|| "未知".into(), |s| format!("{:.0}%", s * 100.0));
            self.diag_logs.push(format!("[弹窗复核] 确认项已高亮，按 A（第 {} 次） 目标={} 置信度={confidence} 位置=({:.3},{:.3}) 亮度={} 高亮占比={:.2}",
                prior.confirms, target.label, target.center_x, target.center_y, target.luma, target.accent));
            return Some(action.with_wait(VERIFIED_POPUP_RECHECK_MS));
        }
        if matches!(action.inner(), BotAction::DpadUp | BotAction::DpadDown | BotAction::DpadLeft | BotAction::DpadRight)
            && prior.moves < 2 && prior.last_move.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(700))
        {
            self.scenarios[self.active?].clear_dialog_navigation();
            self.match_brain.clear_sequence();
            prior.moves += 1;
            prior.last_move = Some(now);
            self.diag_logs.push(format!("[弹窗复核] 移动焦点 {action:?}，等待新画面"));
            return Some(action);
        }
        Some(wait)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_replay_reward_browse_respects_actions_and_stud() {
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        let sample = || {
            let mut o = Observation { words: [
                ("条件", 0.07, 0.25), ("奖励", 0.76, 0.06), ("小型奖励", 0.4, 0.25),
                ("主要奖励", 0.68, 0.25), ("详情", 0.41, 0.91), ("返回", 0.07, 0.91),
            ].into_iter().map(|(t, x, y)| crate::Word {
                text: t.into(), x, y, w: 0.04, h: 0.03, score: 0.98,
            }).collect(), ..Default::default() };
            o.probes.has_pixels = true;
            o.probes.back_only_footer = true;
            o
        };
        let now = Instant::now();
        let page = PageKind::HasConfirm;
        for id in ["intlstudbuy", "intlstudtrain"] {
            assert!(e.set_active(id));
            assert!(e.leave_wrong_submenu(&sample(), page, true, now).is_none());
        }
        assert!(e.set_active("intlweekly"));
        for t in ["下一步", "消耗", "收件箱", "对阵玩家"] {
            let mut o = sample();
            o.words[0].text.push_str(t);
            assert!(e.leave_wrong_submenu(&o, page, true, now).is_none());
        }
        let mut o = sample();
        o.probes.back_only_footer = false;
        assert!(e.leave_wrong_submenu(&o, page, true, now).is_none());
        let o = sample();
        assert!(e.leave_wrong_submenu(&o, PageKind::PurchaseDialog, true, now).is_none());
        assert!(matches!(e.leave_wrong_submenu(&o, page, false, now), Some(BotAction::Wait(_))));
        assert_eq!(e.leave_wrong_submenu(&o, page, true, now), Some(BotAction::Back.with_wait(450)));
        assert!(matches!(e.leave_wrong_submenu(&o, page, true, now), Some(BotAction::Wait(_))));
    }

    fn league_residual_frame(words: &[(&str, f32, f32)]) -> Observation {
        let mut obs = Observation { words: words.iter().map(|(text,x,y)| crate::Word {
            text: (*text).into(), x: *x, y: *y, w: 0.04, h: 0.03, score: 0.98,
        }).collect(), ..Default::default() };
        obs.probes.has_pixels = true;
        obs.probes.back_only_footer = true;
        obs
    }

    #[test]
    fn release_replay_league_unrelated_list_recovery_without_yolo() {
        let mut roster = league_residual_frame(&[
            ("球员", 0.08, 0.08), ("储备球员", 0.72, 0.12), ("切换显示", 0.48, 0.9),
            ("返回", 0.08, 0.91),
        ]);
        let contracts = league_residual_frame(&[
            ("普通球员", 0.08, 0.08), ("排序", 0.52, 0.9), ("筛选", 0.74, 0.9),
            ("返回", 0.08, 0.91),
        ]);
        let reward = league_residual_frame(&[
            ("奖励", 0.08, 0.08), ("随机技巧代币", 0.2, 0.42), ("随机技巧代币", 0.2, 0.55),
            ("选择技巧代币", 0.2, 0.7), ("返回", 0.08, 0.91),
        ]);
        for yolo in [false, true] {
            if yolo {
                roster.detects.push(crate::Detect {
                    c: 2, s: 0.95, x: 0.42, y: 0.71, w: 0.08, h: 0.06,
                });
            }
            let mut e=BotEngine::new(AppConfig { dry_run: true, ..Default::default() });
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active("intl"));
            for obs in [&roster, &contracts, &reward] {
                assert!(e.tick(obs).is_back());
                assert!(matches!(e.tick(obs), BotAction::Wait(_)));
            }
            // Other modules keep the player selection page.
            for id in ["intlstudbuy", "intlstudtrain", "intlswaptest"] {
                assert!(e.set_active(id));
                assert!(e.leave_wrong_submenu(&roster, PageKind::Unknown, true, Instant::now()).is_none());
            }
        }
    }

    #[test]
    fn release_replay_league_residual_skill_chooser_never_moves_or_confirms() {
        let mut obs=league_residual_frame(&[
            ("技巧训练", 0.08, 0.10), ("选择要使用的物品", 0.39, 0.26),
            ("选择", 0.35, 0.55), ("随机", 0.61, 0.55), ("取消", 0.47, 0.71),
        ]);
        obs.probes.back_only_footer = false;
        obs.probes.dialog_panel_on_black = true;
        obs.detects.push(crate::Detect { c: 2, s: 0.97, x: 0.32, y: 0.38, w: 0.24, h: 0.24 });
        let mut e=BotEngine::new(AppConfig { dry_run: true, ..Default::default() });
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));
        let now=Instant::now();
        // A distinct foreground modal may keep dimmed training words, but
        // its own confirm/transaction control must retain precedence.
        for label in ["OK", "确认", "购买"] {
            let mut nested = obs.clone();
            nested.words.push(crate::Word { text: label.into(), x: 0.47, y: 0.66, w: 0.05, h: 0.04, score: 0.98 });
            nested.popup_buttons.push(PopupButton { label: label.to_lowercase(), is_confirm: true,
                center_x: 0.49, center_y: 0.68, w: 0.05, h: 0.04, luma: 240, accent: 0.8 });
            assert!(e.leave_wrong_submenu(&nested, PageKind::HasConfirm, true, now).is_none());
        }
        assert!(e.tick(&obs).is_back());
        assert!(matches!(e.leave_wrong_submenu(&obs, PageKind::HasConfirm, false, now), Some(BotAction::Wait(_))));
        for seconds in [3, 6] {
            assert!(e.leave_wrong_submenu(&obs, PageKind::HasConfirm, true, now + Duration::from_secs(seconds)).unwrap().is_back());
        }
        assert_eq!(e.leave_wrong_submenu(&obs, PageKind::HasConfirm, true, now + Duration::from_secs(9)), Some(BotAction::Nothing));
        assert!(e.is_stopped());
        assert!(e.set_active("intlstudtrain"));
        assert!(e.leave_wrong_submenu(&obs, PageKind::HasConfirm, true, now).is_none());
    }

    #[test]
    fn release_replay_ladder_off_route_list_and_chooser_recovery() {
        let roster = league_residual_frame(&[
            ("球员", 0.08, 0.08), ("储备球员", 0.72, 0.12), ("切换显示", 0.48, 0.9), ("返回", 0.08, 0.91),
        ]);
        let contracts = league_residual_frame(&[
            ("普通球员", 0.08, 0.08), ("排序", 0.52, 0.9), ("筛选", 0.74, 0.9), ("返回", 0.08, 0.91),
        ]);
        let rewards = league_residual_frame(&[
            ("奖励", 0.08, 0.08), ("随机技巧代币", 0.2, 0.42), ("随机技巧代币", 0.2, 0.55),
            ("选择技巧代币", 0.2, 0.7), ("返回", 0.08, 0.91),
        ]);
        let mut chooser = league_residual_frame(&[
            ("技巧训练", 0.08, 0.10), ("选择要使用的物品", 0.39, 0.26),
            ("选择", 0.35, 0.55), ("随机", 0.61, 0.55), ("取消", 0.47, 0.71),
        ]);
        chooser.probes.back_only_footer = false;
        for yolo in [false, true] {
            let mut e=BotEngine::new(AppConfig { dry_run: true, ..Default::default() });
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active("intlladder"));
            for original in [&roster, &contracts, &rewards, &chooser] {
                let mut frame = original.clone();
                if yolo { frame.detects.push(crate::Detect { c: 2, s: 0.97, x: 0.32, y: 0.38, w: 0.24, h: 0.24 }); }
                assert!(e.tick(&frame).is_back());
                assert!(matches!(e.tick(&frame), BotAction::Wait(_)));
            }
            let now=Instant::now();
            // Even overlapping list labels must never steal a positively
            // identified ladder category or division home.
            let mut category = roster.clone();
            let mut words = category.words.clone();
            words.push(crate::Word { text: "对阵AI类别".into(), x: 0.4, y: 0.20, w: 0.1, h: 0.04, score: 0.99 });
            category.replace_words(words);
            assert_eq!(crate::scenarios::ai_ladder::classify_ai_ladder(&category), crate::scenarios::ai_ladder::AlScreen::CategorySelect);
            assert!(e.leave_wrong_submenu(&category, PageKind::Unknown, true, now).is_none());
            let mut home = rewards.clone();
            let mut words = home.words.clone();
            words.extend([
                crate::Word { text: "前往比赛".into(), x: 0.1, y: 0.23, w: 0.1, h: 0.04, score: 0.99 },
                crate::Word { text: "组别分布".into(), x: 0.55, y: 0.6, w: 0.1, h: 0.04, score: 0.99 },
            ]);
            home.replace_words(words);
            assert_eq!(crate::scenarios::ai_ladder::classify_ai_ladder(&home), crate::scenarios::ai_ladder::AlScreen::DivisionHome);
            assert!(e.leave_wrong_submenu(&home, PageKind::Unknown, true, now).is_none());
            assert!(matches!(e.leave_wrong_submenu(&roster, PageKind::Unknown, false, now), Some(BotAction::Wait(_))));
            assert!(e.leave_wrong_submenu(&chooser, PageKind::InMatch, true, now).is_none());
            e.match_active = true;
            assert!(e.leave_wrong_submenu(&roster, PageKind::Unknown, true, now).is_none());
        }
    }

    fn p0_activity_inbox(background: &[(&str, f32, f32)]) -> Observation {
        let mut o = league_residual_frame(background);
        let mut words = o.words.clone();
        words.extend([
            crate::Word { text: "活动奖励".into(), x: 0.44, y: 0.20, w: 0.12, h: 0.052, score: 0.98 },
            crate::Word { text: "奖励已发送至收件箱。".into(), x: 0.43, y: 0.30, w: 0.14, h: 0.031, score: 0.98 },
            crate::Word { text: "OK".into(), x: 0.48, y: 0.91, w: 0.04, h: 0.03, score: 0.98 },
        ]);
        o.replace_words(words);
        o.probes.back_only_footer = false;
        o.popup_buttons = PopupBrain::find_buttons(&o);
        assert_eq!(o.popup_buttons.len(),1);
        o.popup_buttons[0].luma=255;
        o
    }

    #[test]
    fn release_replay_p0_activity_inbox_preempts_residual_background() {
        let weekly = p0_activity_inbox(&[("对阵AI", 0.1, 0.07), ("巡回活动", 0.1, 0.25)]);
        let league = p0_activity_inbox(&[("前往比赛", 0.12, 0.25), ("比赛记录", 0.12, 0.40), ("赛程表", 0.13, 0.60)]);
        for mode in ["intl", "intlweekly", "intlladder", "intlstudbuy", "intlstudtrain"] {
            for original in [&weekly, &league] {
                for yolo in [0,2,4] {
                    let mut e=BotEngine::new(AppConfig { dry_run: true, ..Default::default() });
                    for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
                    assert!(e.set_active(mode));
                    let mut obs=original.clone();
                    if yolo != 0 {
                        obs.detects.push(crate::Detect { c:yolo, s:0.95, x:0.12, y:0.25, w:0.12, h:0.08 });
                    }
                    let action=e.tick(&obs);
                    assert!(action.is_confirm(), "{mode} yolo={yolo} {:?}: {action:?}", crate::scenarios::weekly::classify_weekly(&obs));
                }
            }
        }
    }

    fn p0_wrong_roster() -> Observation {
        league_residual_frame(&[
            ("球员", 0.08, 0.08), ("储备球员", 0.72, 0.12), ("切换显示", 0.48, 0.9),
            ("返回", 0.08, 0.91),
        ])
    }

    fn p0_league_home() -> Observation {
        let mut o=league_residual_frame(&[
            ("前往比赛",0.12,0.24),("比赛记录",0.12,0.40),("赛程表",0.18,0.55),("排名",0.60,0.54),
            ("返回",0.08,0.91),
        ]);
        o.probes.back_only_footer=false;
        o
    }

    #[test]
    fn release_replay_p0_submenu_success_starts_a_new_cycle() {
        let mut e=BotEngine::new(AppConfig { dry_run:true, ..Default::default() });
        for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
        assert!(e.set_active("intl"));
        let now=Instant::now();
        let wrong=p0_wrong_roster();
        let home=p0_league_home();
        for cycle in 0..5 {
            let start=now+Duration::from_secs(120*cycle);
            assert_eq!(e.leave_wrong_submenu(&wrong, PageKind::Unknown,true,start),Some(BotAction::Back.with_wait(450)), "independent cycle {cycle}");
            assert!(e.leave_wrong_submenu(&home,PageKind::LeaguePage,true,start+Duration::from_secs(1)).is_none());
            assert!(e.leave_wrong_submenu(&home,PageKind::LeaguePage,true,start+Duration::from_secs(2)).is_none());
        }
        assert!(!e.is_stopped());
    }

    #[test]
    fn release_replay_p0_submenu_alternating_unresolved_pages_are_bounded() {
        let mut e=BotEngine::new(AppConfig { dry_run:true, ..Default::default() });
        for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
        assert!(e.set_active("intl"));
        let now=Instant::now();
        let roster=p0_wrong_roster();
        let contracts=league_residual_frame(&[
            ("普通球员", 0.08, 0.08), ("排序", 0.52, 0.9), ("筛选", 0.74, 0.9), ("返回", 0.08, 0.91),
        ]);
        for n in 0..7 {
            let obs=if n%2==0 { &roster } else { &contracts };
            let action=e.leave_wrong_submenu(obs,PageKind::Unknown,true,now+Duration::from_secs(3*n));
            if n<6 { assert!(action.is_some_and(|a|a.is_back())); }
            else { assert_eq!(action,Some(BotAction::Nothing)); }
        }
        assert!(e.is_stopped());
    }

    #[test]
    fn release_replay_p0_submenu_uncertain_departures_preserve_same_page_budget() {
        let mut e=BotEngine::new(AppConfig { dry_run:true, ..Default::default() });
        for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
        assert!(e.set_active("intl"));
        let now=Instant::now();
        let wrong=p0_wrong_roster();
        let home=p0_league_home();
        let mut black=Observation::default();
        black.mostly_black=true;
        let unknown=league_residual_frame(&[("加载",0.40,0.40)]);
        let mut low=home.clone();
        let mut words=low.words.clone();
        for w in &mut words {w.score=0.40;}
        low.replace_words(words);
        for cycle in 0..3 {
            let start=now+Duration::from_secs(4*cycle);
            assert!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,start).unwrap().is_back());
            // One good read cannot be joined to a later one across any
            // unverified intermediate frame.
            assert!(e.leave_wrong_submenu(&home,PageKind::LeaguePage,true,start+Duration::from_millis(450)).is_none());
            for (i, (obs,page,fresh)) in [
                (&black,PageKind::Black,true), (&unknown,PageKind::Unknown,true),
                (&low,PageKind::LeaguePage,true), (&home,PageKind::LeaguePage,false),
            ].into_iter().enumerate() {
                assert!(e.leave_wrong_submenu(obs,page,fresh,start+Duration::from_millis(650+200*i as u64)).is_none());
            }
            assert!(matches!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,start+Duration::from_secs(1)),Some(BotAction::Wait(_))));
        }
        assert_eq!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,now+Duration::from_secs(12)),Some(BotAction::Nothing));
        assert!(e.is_stopped());
    }

    #[test]
    fn release_replay_p0_submenu_confirmed_ab_reentry_still_bounded() {
        let mut e=BotEngine::new(AppConfig { dry_run:true, ..Default::default() });
        for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
        assert!(e.set_active("intl"));
        let now=Instant::now();
        let wrong=p0_wrong_roster();
        let home=p0_league_home();
        for cycle in 0..3 {
            let start=now+Duration::from_secs(4*cycle);
            assert!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,start).unwrap().is_back());
            assert!(e.leave_wrong_submenu(&home,PageKind::LeaguePage,true,start+Duration::from_secs(1)).is_none());
            assert!(e.leave_wrong_submenu(&home,PageKind::LeaguePage,true,start+Duration::from_secs(2)).is_none());
            e.last_page=PageKind::LeaguePage;
            // Simulate the actual measured key-down hook; no real controller.
            e.note_submenu_navigation_press(&home,&BotAction::Confirm,start+Duration::from_secs(3));
        }
        assert_eq!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,now+Duration::from_secs(12)),Some(BotAction::Nothing));
        assert!(e.is_stopped());
    }

    #[test]
    fn release_replay_p0_submenu_pause_preserves_budget_and_task_switch_resets() {
        let mut e=BotEngine::new(AppConfig { dry_run:true, ..Default::default() });
        for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
        assert!(e.set_active("intl"));
        let now=Instant::now();
        let wrong=p0_wrong_roster();
        for i in 0..3 {
            assert!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,now+Duration::from_secs(3*i)).unwrap().is_back());
        }
        e.set_paused(true);
        e.set_paused(false);
        assert_eq!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,now+Duration::from_secs(9)),Some(BotAction::Nothing));
        assert!(e.is_stopped());
        assert!(e.set_active("intlladder"));
        assert_eq!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,now+Duration::from_secs(10)),Some(BotAction::Back.with_wait(450)));
        e.reset_session();
        assert_eq!(e.leave_wrong_submenu(&wrong,PageKind::Unknown,true,now+Duration::from_secs(11)),Some(BotAction::Back.with_wait(450)));
    }

    #[test]
    fn release_replay_p0_activity_inbox_retains_cooldown_and_rejects_sensitive() {
        let mut e=BotEngine::new(AppConfig { dry_run:true, ..Default::default() });
        for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
        let at=Instant::now();
        let receipt=p0_activity_inbox(&[("对阵AI",0.1,0.07),("巡回活动",0.1,0.25)]);
        for mode in ["intl","intlladder"] {
            assert!(e.set_active(mode));
            let frame=FramePage::for_scenario(&receipt,Some(mode));
            assert!(e.review_dialog(&frame,PageKind::Unknown,true,at).unwrap().is_confirm());
            assert!(!e.review_dialog(&frame,PageKind::Unknown,false,at+Duration::from_millis(220)).unwrap().is_confirm());
            assert!(!e.review_dialog(&frame,PageKind::Unknown,true,at+Duration::from_millis(440)).unwrap().is_confirm());
            let mut next=receipt.clone();
            let mut words=next.words.clone();
            words[2].text="比赛结算通知".into();
            words[3].text="奖励已领取".into();
            // New ordinary notification without the residual activity text.
            words.drain(0..2);
            next.replace_words(words);
            let next_frame=FramePage::for_scenario(&next,Some(mode));
            assert!(!e.review_dialog(&next_frame,PageKind::Unknown,true,at+Duration::from_millis(660)).unwrap().is_confirm());
            assert!(e.review_dialog(&next_frame,PageKind::Unknown,true,at+Duration::from_millis(880)).unwrap().is_confirm());
            for word in ["取消","购买","消耗GP","覆盖","删除","付款确认"] {
                let mut bad=receipt.clone();
                let mut words=bad.words.clone();
                words.push(crate::Word{text:word.into(),x:0.4,y:0.5,w:0.1,h:0.03,score:0.98});
                bad.replace_words(words);
                assert!(!verified_shared_inbox_receipt(&bad), "{word}");
            }
            let mut bad=receipt.clone();
            bad.probes.weekly_footer_unlabelled_button=true;
            assert!(!verified_shared_inbox_receipt(&bad));
        }
    }

    #[test]
    fn release_replay_p0_stud_idle_activity_points_and_inbox_hold_same_receipt() {
        let mut points = league_residual_frame(&[
            ("前往比赛",0.15,0.25),("胜场积分",0.76,0.25),("OK",0.48,0.71),
        ]);
        let mut words=points.words.clone();
        words.push(crate::Word{text:"获得的活动积分".into(),x:0.40,y:0.50,w:0.20,h:0.06,score:0.98});
        words.push(crate::Word{text:"2030".into(),x:0.36,y:0.25,w:0.27,h:0.20,score:0.98});
        points.replace_words(words);
        points.probes.back_only_footer=false;
        points.popup_buttons=PopupBrain::find_buttons(&points);
        assert_eq!(points.popup_buttons.len(),1);
        points.popup_buttons[0].luma=255;
        let inbox=p0_activity_inbox(&[("对阵AI",0.1,0.07),("巡回活动",0.1,0.25)]);
        for mode in ["intlstudbuy","intlstudtrain","intlweekly"] {
            for original in [&points,&inbox] {
                for model in [false,true] {
                    let mut e=BotEngine::new(AppConfig { dry_run:true, ..Default::default() });
                    for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
                    assert!(e.set_active(mode));
                    let mut frame=original.clone();
                    if model { frame.detects.push(crate::Detect{c:2,s:0.95,x:0.1,y:0.2,w:0.15,h:0.08}); }
                    assert!(e.tick(&frame).is_confirm(), "{mode} first receipt: {:?}", crate::scenarios::stud::classify_stud(&frame));
                    assert!(!e.tick(&frame).is_confirm(), "{mode} unchanged old frame");
                    frame.evidence_stale=true;
                    assert!(!e.tick(&frame).is_confirm(), "{mode} stale old frame");
                }
            }
        }
    }

    #[test]
    fn release_replay_p0_league_inbox_center_panel_receipt() {
        let mut obs=league_residual_frame(&[
            ("前往比赛",0.1,0.24),("赛程表",0.1,0.4),("最近5场比赛",0.81,0.2),
            ("我的联赛奖励",0.46,0.67),("OK",0.48,0.77),
        ]);
        obs.probes.back_only_footer=false;
        let mut words=obs.words.clone();
        words.push(crate::Word { text:"物品已送到收件箱".into(),x:0.39,y:0.52,w:0.22,h:0.055,score:0.98 });
        obs.replace_words(words);
        obs.popup_buttons=PopupBrain::find_buttons(&obs);
        assert_eq!(obs.popup_buttons.len(),1);
        obs.popup_buttons[0].luma=170;
        obs.popup_buttons[0].accent=0.9;
        assert!(verified_league_inbox_panel(&obs));
        for mode in ["intl","intlweekly","intlladder","intlstudbuy","intlstudtrain"] {
            let mut e=BotEngine::new(AppConfig{dry_run:true,..Default::default()});
            for scenario in crate::scenarios::all_scenarios() {e.register(scenario);}
            assert!(e.set_active(mode));
            assert!(e.tick(&obs).is_confirm(),"{mode}");
            assert!(!e.tick(&obs).is_confirm(),"{mode} old frame");
            let mut bad=obs.clone();
            let mut words=bad.words.clone();
            words.push(crate::Word{text:"购买".into(),x:0.45,y:0.66,w:0.08,h:0.035,score:0.98});
            bad.replace_words(words);
            assert!(!verified_league_inbox_panel(&bad));
        }
    }

    #[test]
    fn release_replay_p0_submenu_real_league_home_destination_both_ocr_tiers() {
        use v2_core::config::OcrModelTier;
        use v2_vision::{load_image_bgra, Ep, Frame, Vision, VisionOptions};
        let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let path=root.join("tests/EfootballBot.Tests/TestData/user_focus_go.png");
        let (bgra,w,h)=load_image_bgra(&path).expect("load real league home");
        let frame=Frame{bgra,w,h,stride:w*4,dbg:"user_focus_go".into()};
        for tier in [OcrModelTier::Tiny,OcrModelTier::Small] {
            let mut e=BotEngine::new(AppConfig{ocr_tier:tier,dry_run:true,..Default::default()});
            for scenario in crate::scenarios::all_scenarios(){e.register(scenario);}
            assert!(e.set_active("intl"));
            let mut vision=Vision::from_models_dir(root.join("src/EfootballBot/models"),Ep::Cpu,VisionOptions{tier,..Default::default()}).unwrap();
            let mut obs=e.observe(&frame,&mut vision).unwrap();
            for classification in [PageKind::LeaguePage,PageKind::Unknown,PageKind::HasConfirm] {
                assert_eq!(submenu_normal_anchor("intl",&obs,classification),Some("我的联赛主页"),"{tier:?} {classification:?} words={:?} probes={:?} weekly={:?} ladder={:?} buttons={:?}",obs.words,obs.probes,crate::scenarios::weekly::classify_weekly(&obs),crate::scenarios::ai_ladder::classify_ai_ladder(&obs),obs.popup_buttons);
            }
            obs.detects.clear(); // coarse YOLO classification is not departure evidence.
            assert_eq!(submenu_normal_anchor("intl",&obs,PageKind::Unknown),Some("我的联赛主页"),"{tier:?} no YOLO");
            obs.evidence_stale=true;
            assert_eq!(submenu_normal_anchor("intl",&obs,PageKind::LeaguePage),None);
        }
    }

    #[test]
    fn release_replay_p0_inbox_dim_background_is_not_transaction_authority() {
        let mut receipt=p0_activity_inbox(&[
            ("前往比赛",0.12,0.24),("排名",0.36,0.21),("比赛记录",0.60,0.21),
            ("赛程表",0.13,0.38),("兑换积分",0.40,0.36),("赛事信息",0.12,0.76),
            ("最近5场比赛",0.81,0.2),("期间",0.82,0.5),("进度",0.8,0.55),
            ("建议",0.4,0.76),("挑战",0.66,0.34),("设置",0.30,0.93),("返回",0.10,0.93),
        ]);
        assert!(receipt.words.len()>12 && protected(&receipt));
        receipt.probes.activity_inbox_overlay=true;
        receipt.probes.activity_inbox_dim_points=true;
        assert!(verified_shared_inbox_receipt(&receipt));
        receipt.detects.extend([
            crate::Detect{c:1,s:0.97,x:0.08,y:0.08,w:0.14,h:0.13},
            crate::Detect{c:2,s:0.97,x:0.12,y:0.21,w:0.14,h:0.08},
            crate::Detect{c:crate::match_brain::CLASS_MAIN_MENU,s:0.97,x:0.32,y:0.63,w:0.25,h:0.2},
        ]);
        for mode in ["intl","intlweekly","intlladder"] {
            let mut e=BotEngine::new(AppConfig{dry_run:true,..Default::default()});
            for s in crate::scenarios::all_scenarios(){e.register(s);}
            assert!(e.set_active(mode));
            assert!(e.tick(&receipt).is_confirm(),"{mode}");
            let mut noisy=receipt.clone();
            let mut words=noisy.words.clone();
            words.push(crate::Word{text:"有未读赛事信息".into(),x:0.42,y:0.80,w:0.12,h:0.03,score:0.98});
            noisy.replace_words(words);
            assert!(!e.tick(&noisy).is_confirm(), "{mode} same foreground despite new background text");
            assert!(e.set_active(mode));
            noisy.probes.activity_inbox_overlay=false;
            noisy.probes.activity_inbox_dim_points=false;
            assert!(matches!(e.tick(&noisy),BotAction::Wait(_)), "{mode} uncertain foreground must not Back");
        }
        let mut unsafe_receipt=receipt.clone();
        let mut words=unsafe_receipt.words.clone();
        let word=words.iter_mut().find(|w|w.text=="兑换积分").unwrap();
        word.text="兑换积分后删除记录".into();
        unsafe_receipt.replace_words(words);
        assert!(!verified_shared_inbox_receipt(&unsafe_receipt));
        let mut unverified=receipt.clone();
        unverified.probes.activity_inbox_dim_points=false;
        assert!(!verified_shared_inbox_receipt(&unverified));
        let mut unlabelled=receipt.clone();
        unlabelled.probes.weekly_footer_unlabelled_button=true;
        assert!(!verified_shared_inbox_receipt(&unlabelled));
    }

    fn campaign_samples() -> (Observation, Observation) {
        let word = |text: &str, x, y, w, h| crate::Word {
            text: text.into(), x, y, w, h, score: 0.98,
        };
        let mut reward = Observation { words: vec![
            word("活动中心奖励", 0.40, 0.21, 0.20, 0.05),
            word("奖励已发送至收件箱。", 0.41, 0.32, 0.18, 0.025),
            word("OK", 0.48, 0.914, 0.04, 0.032),
        ], ..Default::default() };
        reward.probes.has_pixels = true;
        reward.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.50, center_y: 0.93,
            w: 0.04, h: 0.032, luma: 240, accent: 0.0,
        });
        let mut track = Observation { words: vec![
            word("奖励", 0.76, 0.06, 0.08, 0.03),
            word("下一步", 0.87, 0.91, 0.06, 0.035),
        ], ..Default::default() };
        track.probes.has_pixels = true;
        (reward, track)
    }

    #[test]
    fn release_replay_handoff_handles_late_league_notice_without_spending() {
        for (label, sensitive, confirm) in [
            ("挑战已完成", "", true), ("挑战失败", "", true), ("物品已送到收件箱", "", true),
            ("挑战失败", "付款", false), ("挑战失败", "取消", false),
            ("挑战已完成", "消耗", false), ("挑战已完成", "覆盖目前的物品", false),
            ("挑战已完成", "扣除", false), ("挑战已完成", "签约", false),
        ] {
            let mut cfg = AppConfig::default();
            cfg.my_league.stop_after_matches = 1;
            let mut e = BotEngine::new(cfg);
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active("intl"));
            e.enable_queue_return();
            e.note_match_done(false);
            let _ = e.poll_side_channels();
            assert!(e.queue_return.is_some());
            let mut o = league_residual_frame(&[(label,0.48,0.54), ("OK",0.48,0.75), (sensitive,0.4,0.65)]);
            if label == "挑战失败" {
                let mut words = o.words.clone(); words.push(crate::Word { text: "新的挑战出炉".into(), x: 0.43, y: 0.63, w: 0.14, h: 0.02, score: 0.98 }); o.replace_words(words);
            }
            o.probes.back_only_footer = false;
            o.popup_buttons = PopupBrain::find_buttons(&o);
            assert_eq!(o.popup_buttons.len(), if sensitive == "取消" { 2 } else { 1 });
            for button in &mut o.popup_buttons { button.luma = 170; button.accent = 0.9; }
            let now = Instant::now();
            let page = PageKind::LeaguePage;
            assert!(!e.review_queue_return(&o,page,false,now).is_confirm());
            o.yolo_timed_out = true;
            assert!(!e.review_queue_return(&o,page,true,now).is_confirm());
            o.yolo_timed_out = false;
            assert_eq!(e.review_queue_return(&o,page,true,now).is_confirm(),confirm,"{label} {sensitive}");
            assert!(!e.review_queue_return(&o,page,true,now).is_confirm());
        }
    }

    #[test]
    fn release_replay_queue_needs_the_same_destination_after_rebind() {
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intlweekly"));
        e.queue_return = Some(queue_return::QueueReturn::for_chain("intlweekly".into(), "intl".into()));
        let mut hub = Observation::default();
        hub.probes.has_pixels = true;
        hub.replace_words(["我的联赛", "活动", "返回"].into_iter().zip([(0.25,0.45),(0.55,0.45),(0.08,0.9)])
            .map(|(s,(x,y))| crate::Word { text:s.into(), x,y,w:0.12,h:0.04,score:0.99 }).collect());
        assert!(crate::hub_tiles::is_real_match_hub(&hub, true));
        let mut main = Observation::default();
        main.probes.has_pixels = true;
        main.replace_words(vec![crate::Word { text:"主菜单".into(),x:0.08,y:0.1,w:0.1,h:0.04,score:0.99 }]);
        let at = Instant::now();
        for (i, obs, page) in [(0,&main,PageKind::MainMenu),(1,&hub,PageKind::MatchHub),(2,&hub,PageKind::MatchHub)] {
            if i == 2 { e.capture_rebound(); }
            assert!(matches!(e.review_queue_return(obs,page,true,at + Duration::from_millis(i*400)), BotAction::Wait(_)));
            assert_eq!(e.active_scenario_id(), Some("intlweekly"));
        }
        e.review_queue_return(&hub,PageKind::MatchHub,true,at + Duration::from_millis(1200));
        assert_eq!(e.active_scenario_id(), Some("intl"));
    }

    #[test]
    fn release_replay_queue_returns_only_on_fresh_safe_frames() {
        let mut cfg = AppConfig::default();
        cfg.my_league.stop_after_matches = 1;
        let mut e = BotEngine::new(cfg);
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));
        e.enable_queue_return();
        e.session.stopped = true;
        let _ = e.poll_side_channels();
        assert!(e.session.stopped && e.queue_return.is_none());
        e.reset_session();
        e.enable_queue_return();
        e.note_match_done(false);
        assert!(e.task_completed());
        let _ = e.poll_side_channels();
        assert!(!e.session.stopped && e.queue_return.is_some());
        let at = Instant::now();
        let mut o = campaign_samples().0;
        o.words[0].text = "比赛结果通知".into();
        o.words.truncate(1);
        o.words.push(crate::Word { text:"OK".into(), x:0.48,y:0.914,w:0.04,h:0.032,score:0.99 });
        let run = |e: &mut BotEngine, o: &Observation, page, fresh, ms| {
            e.review_queue_return(o, page, fresh, at + Duration::from_millis(ms))
        };
        assert!(!run(&mut e,&o,PageKind::HasConfirm,false,0).is_confirm());
        assert!(run(&mut e,&o,PageKind::HasConfirm,true,100).is_confirm());
        assert!(!run(&mut e,&o,PageKind::HasConfirm,true,200).is_confirm());
        o.words[0].text = "第二项奖励".into();
        assert!(run(&mut e,&o,PageKind::HasConfirm,true,1200).is_confirm());
        o.replace_words(vec![crate::Word{text:"确认购买".into(),x:0.4,y:0.2,w:0.2,h:0.04,score:0.99},o.words[1].clone()]);
        assert!(!run(&mut e,&o,PageKind::HasConfirm,true,2400).is_confirm());
        o.popup_buttons.clear();
        o.replace_words(vec![crate::Word{text:"返回".into(),x:0.08,y:0.9,w:0.1,h:0.04,score:0.99}]);
        assert_eq!(run(&mut e,&o,PageKind::LeaguePage,true,2700),BotAction::Back);
        let (reward, track) = campaign_samples();
        assert!(run(&mut e,&reward,PageKind::HasConfirm,true,3900).is_confirm());
        assert!(run(&mut e,&track,PageKind::Unknown,true,5100).is_confirm());
        let _ = run(&mut e,&o,PageKind::MainMenu,true,6300);
        assert!(!e.session.stopped);
        let _ = run(&mut e,&o,PageKind::MainMenu,true,6700);
        assert!(e.session.stopped && e.last_page == PageKind::MainMenu);
        e.reset_session();
        assert!(e.queue_return.is_none() && !e.return_after_goal);
        e.queue_return = Some(queue_return::QueueReturn::default());
        let _ = run(&mut e,&o,PageKind::Unknown,false,15000);
        assert!(e.session.stopped && e.last_page == PageKind::Unknown);
        assert!(e.take_failure_dump_request());
        assert!(!e.take_failure_dump_request());
    }

    #[test]
    fn release_replay_queue_return_backs_out_of_weekly_events_list_with_continue_button() {
        let word = |text: &str, x, y| crate::Word {
            text: text.into(), x, y, w: 0.1, h: 0.04, score: 0.99,
        };
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intlweekly"));
        e.queue_return = Some(queue_return::QueueReturn::default());
        let at = Instant::now();

        // 1. Weekly EventsList with focused card's "继续" CTA (HasConfirm + popup_buttons len 1)
        let mut weekly = Observation::default();
        weekly.probes.has_pixels = true;
        weekly.replace_words(vec![
            word("对阵AI", 0.35, 0.06),
            word("巡回活动", 0.15, 0.24),
            word("继续", 0.14, 0.80),
            word("返回", 0.08, 0.90),
        ]);
        weekly.popup_buttons.push(crate::popup_brain::PopupButton {
            label: "继续".into(),
            is_confirm: true,
            center_x: 0.19,
            center_y: 0.82,
            w: 0.1,
            h: 0.04,
            luma: 245,
            accent: 0.0,
        });
        assert_eq!(e.review_queue_return(&weekly, PageKind::HasConfirm, true, at), BotAction::Back);

        // 2. MyLeague LeaguePage with permanent "兑换积分" tile
        let mut league = Observation::default();
        league.probes.has_pixels = true;
        league.replace_words(vec![
            word("前往比赛", 0.12, 0.24),
            word("兑换积分", 0.40, 0.36),
            word("返回", 0.08, 0.90),
        ]);
        assert_eq!(
            e.review_queue_return(&league, PageKind::LeaguePage, true, at + Duration::from_millis(1100)),
            BotAction::Back
        );

        // 3. Stud ContractHome with "合约" header
        let mut contract = Observation::default();
        contract.probes.has_pixels = true;
        contract.replace_words(vec![
            word("合约", 0.06, 0.05),
            word("特殊球员名单", 0.15, 0.45),
            word("普通球员", 0.65, 0.45),
            word("返回", 0.08, 0.90),
        ]);
        assert_eq!(
            e.review_queue_return(&contract, PageKind::Unknown, true, at + Duration::from_millis(2200)),
            BotAction::Back
        );

        // 4. Purchase modal with "确认购买" must NEVER press Back or Confirm
        let mut purchase = Observation::default();
        purchase.probes.has_pixels = true;
        purchase.replace_words(vec![
            word("确认购买", 0.40, 0.20),
            word("确认", 0.45, 0.60),
            word("返回", 0.08, 0.90),
        ]);
        purchase.popup_buttons.push(crate::popup_brain::PopupButton {
            label: "确认".into(),
            is_confirm: true,
            center_x: 0.50,
            center_y: 0.62,
            w: 0.1,
            h: 0.04,
            luma: 245,
            accent: 0.0,
        });
        assert!(matches!(
            e.review_queue_return(&purchase, PageKind::HasConfirm, true, at + Duration::from_millis(3300)),
            BotAction::Wait(_)
        ));
    }

    #[test]
    fn seamless_chain_switches_directly_on_match_hub_without_main_menu() {
        let word = |text: &str, x, y| crate::Word {
            text: text.into(), x, y, w: 0.12, h: 0.04, score: 0.99,
        };
        let mut cfg = AppConfig::default();
        cfg.my_league.stop_after_matches = 1;
        let mut e = BotEngine::new(cfg);
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intlweekly"));
        e.set_queue_chain(vec!["intl".into()]);
        e.session.stopped = true;
        e.session.task_completed = true;
        let out = e.poll_side_channels();
        assert!(!out.stop_requested && !e.session.stopped && e.queue_return.is_some());

        let mut hub = Observation::default();
        hub.probes.has_pixels = true;
        hub.replace_words(vec![
            word("我的联赛", 0.25, 0.45),
            word("活动", 0.55, 0.45),
            word("返回", 0.08, 0.90),
        ]);
        assert!(crate::hub_tiles::is_real_match_hub(&hub, true));
        let at = Instant::now();
        // First clean MatchHub frame confirms presence without pressing Back.
        assert!(matches!(e.review_queue_return(&hub, PageKind::MatchHub, true, at), BotAction::Wait(_)));
        // Second clean MatchHub frame hot-switches directly to `intl`.
        let action = e.review_queue_return(&hub, PageKind::MatchHub, true, at + Duration::from_millis(400));
        assert!(matches!(action, BotAction::Wait(_)));
        assert_eq!(e.active_scenario_id(), Some("intl"));
        assert!(!e.session.stopped && !e.session.task_completed && e.queue_return.is_none());
        assert_eq!(e.task_counts(), (0, 0));
        let handoff = e.poll_side_channels();
        assert_eq!(handoff.queue_task_completed.as_deref(), Some("intlweekly"));
        assert_eq!(handoff.handoff_switched.as_deref(), Some("intl"));
    }

    #[test]
    fn seamless_chain_league_to_ladder_backs_only_to_match_hub() {
        let word = |text: &str, x, y| crate::Word {
            text: text.into(), x, y, w: 0.12, h: 0.04, score: 0.99,
        };
        let mut cfg = AppConfig::default();
        cfg.my_league.stop_after_matches = 1;
        let mut e = BotEngine::new(cfg);
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));
        e.set_queue_chain(vec!["intlladder".into()]);
        e.note_match_done(false);
        assert!(e.task_completed());
        let _ = e.poll_side_channels();
        assert!(e.queue_return.is_some());

        let at = Instant::now();
        let mut league = Observation::default();
        league.probes.has_pixels = true;
        league.replace_words(vec![
            word("前往比赛", 0.12, 0.24),
            word("返回", 0.08, 0.90),
        ]);
        assert_eq!(e.review_queue_return(&league, PageKind::LeaguePage, true, at), BotAction::Back);

        let mut hub = Observation::default();
        hub.probes.has_pixels = true;
        hub.replace_words(vec![
            word("我的联赛", 0.25, 0.45),
            word("eFootball联赛", 0.55, 0.45),
            word("返回", 0.08, 0.90),
        ]);
        assert!(matches!(e.review_queue_return(&hub, PageKind::MatchHub, true, at + Duration::from_millis(1000)), BotAction::Wait(_)));
        let _ = e.review_queue_return(&hub, PageKind::MatchHub, true, at + Duration::from_millis(1400));
        assert_eq!(e.active_scenario_id(), Some("intlladder"));
        assert!(!e.session.stopped && !e.session.task_completed);
    }

    #[test]
    fn seamless_chain_match_to_stud_and_stud_to_match_uses_main_menu() {
        let word = |text: &str, x, y| crate::Word {
            text: text.into(), x, y, w: 0.12, h: 0.04, score: 0.99,
        };
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        // Match → Stud: must back out from MatchHub to MainMenu.
        assert!(e.set_active("intl"));
        e.set_queue_chain(vec!["intlstudtrain".into()]);
        e.session.stopped = true;
        e.session.task_completed = true;
        let _ = e.poll_side_channels();
        let at = Instant::now();
        let mut hub = Observation::default();
        hub.probes.has_pixels = true;
        hub.replace_words(vec![
            word("我的联赛", 0.25, 0.45),
            word("活动", 0.55, 0.45),
            word("返回", 0.08, 0.90),
        ]);
        assert_eq!(e.review_queue_return(&hub, PageKind::MatchHub, true, at), BotAction::Back);
        let mut main = Observation::default();
        main.probes.has_pixels = true;
        main.replace_words(vec![word("比赛", 0.15, 0.85), word("我的球队", 0.45, 0.85), word("合约", 0.65, 0.85)]);
        assert!(matches!(e.review_queue_return(&main, PageKind::MainMenu, true, at + Duration::from_millis(1100)), BotAction::Wait(_)));
        let _ = e.review_queue_return(&main, PageKind::MainMenu, true, at + Duration::from_millis(1500));
        assert_eq!(e.active_scenario_id(), Some("intlstudtrain"));
        let out = e.poll_side_channels();
        assert_eq!(out.queue_task_completed.as_deref(), Some("intl"));
        assert_eq!(out.handoff_switched.as_deref(), Some("intlstudtrain"));

        // Stud → Match: also enters queue_return and hands off on MainMenu.
        e.set_queue_chain(vec!["intlweekly".into()]);
        e.session.stopped = true;
        e.session.task_completed = true;
        let _ = e.poll_side_channels();
        assert!(e.queue_return.is_some());
        let mut my_team = Observation::default();
        my_team.probes.has_pixels = true;
        my_team.replace_words(vec![
            word("我的球队", 0.08, 0.06),
            word("比赛计划", 0.20, 0.45),
            word("球员", 0.45, 0.45),
            word("球衣", 0.70, 0.45),
            word("返回", 0.08, 0.90),
        ]);
        assert_eq!(e.review_queue_return(&my_team, PageKind::Unknown, true, at + Duration::from_millis(2600)), BotAction::Back);
        assert!(matches!(e.review_queue_return(&main, PageKind::MainMenu, true, at + Duration::from_millis(3700)), BotAction::Wait(_)));
        let _ = e.review_queue_return(&main, PageKind::MainMenu, true, at + Duration::from_millis(4100));
        assert_eq!(e.active_scenario_id(), Some("intlweekly"));
        let out = e.poll_side_channels();
        assert_eq!(out.queue_task_completed.as_deref(), Some("intlstudtrain"));
        assert_eq!(out.handoff_switched.as_deref(), Some("intlweekly"));
    }

    #[test]
    fn seamless_chain_timeout_falls_back_cleanly_preserving_task_completed() {
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intlweekly"));
        e.set_queue_chain(vec!["intl".into()]);
        e.session.stopped = true;
        e.session.task_completed = true;
        let _ = e.poll_side_channels();
        assert!(e.queue_return.is_some());
        let at = Instant::now();
        let o = Observation::default();
        // At 15s (above legacy 12s, below chain 35s) still waiting.
        assert!(matches!(e.review_queue_return(&o, PageKind::Unknown, false, at + Duration::from_secs(15)), BotAction::Wait(_)));
        assert!(!e.session.stopped && e.queue_return.is_some());
        // At 36s falls back cleanly with task_completed preserved and dump requested.
        let _ = e.review_queue_return(&o, PageKind::Unknown, false, at + Duration::from_secs(36));
        assert!(e.session.stopped && e.task_completed() && e.queue_return.is_none());
        assert_eq!(e.last_page_kind(), PageKind::Unknown);
        assert!(e.take_failure_dump_request());
    }

    #[test]
    fn release_replay_480_short_notice_chain_and_rejected_input() {
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));
        let start = Instant::now();
        let sample = |body: &str| {
            let mut o = league_residual_frame(&[("通知",0.48,0.31), (body,0.48,0.54), ("OK",0.48,0.7)]);
            o.words[0].h = 0.05;
            o.probes.back_only_footer = false;
            o.popup_buttons = PopupBrain::find_buttons(&o);
            o.popup_buttons[0].luma = 152;
            o.popup_buttons[0].accent = 0.80;
            o
        };
        let run = |e: &mut BotEngine, obs: &Observation, ms, fresh| {
            let f = FramePage::for_scenario(obs, Some("intl"));
            e.review_dialog(&f, PageKind::LeaguePage, fresh, start + Duration::from_millis(ms))
        };
        let old = sample("奖励数量：10");
        assert!(run(&mut e,&old,0,true).unwrap().is_confirm());
        e.dialog_review.reject_confirmation();
        assert_eq!(e.dialog_review.current.as_ref().unwrap().chain_confirms, 0);
        assert!(run(&mut e,&old,100,true).unwrap().is_confirm());
        let mut missing = old.clone();
        missing.replace_words(vec![old.words[2].clone()]);
        assert!(matches!(run(&mut e,&missing,150,true), Some(BotAction::Wait(_))));
        assert_eq!(e.dialog_review.current.as_ref().unwrap().confirms,1);
        let next = sample("奖励数量：20");
        for (ms, o, fresh) in [(210,&old,true),(310,&next,true),(400,&next,false),
                (520,&next,true),(650,&old,true),(710,&next,true)] {
            assert!(matches!(run(&mut e,o,ms,fresh), Some(BotAction::Wait(_))));
        }
        assert!(run(&mut e,&next,900,true).unwrap().is_confirm());
        assert_eq!(e.dialog_review.current.as_ref().unwrap().chain_confirms, 2);
        for danger in ["使用物品", "覆盖", "取消", "花费", "抽取", "付款", "签下", "扣除", "购买"] {
            assert!(compact_heading(&sample(danger)).is_none());
        }
        let mut o = old.clone();
        o.probes.unlabelled_popup_button = true;
        assert!(compact_heading(&o).is_none());
        o.probes.unlabelled_popup_button = false;
        o.popup_buttons[0].accent = 0.;
        assert!(compact_heading(&o).is_none());
    }

    #[test]
    fn release_replay_480_unknown_footer_needs_fresh_safe_caption() {
        let now = Instant::now();
        for (caption, extra, blue, allowed) in [("Next","",true,true),("繼續","",true,true),
            ("Next","",false,false),("Next","Buy",true,false),("下一步","跳过",true,false),
            ("Continue","付款",true,false),("Skip","",true,false)] {
            let mut e = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active("intlweekly"));
            let mut obs = league_residual_frame(&[(caption,0.87,0.91),(extra,0.39,0.5)]);
            obs.probes.back_only_footer = false;
            obs.probes.blue_advance_button = blue;
            assert!(!e.review_unknown_menu(&obs,false,now).is_some_and(|a| a.is_confirm()));
            assert_eq!(e.review_unknown_menu(&obs,true,now).is_some_and(|a| a.is_confirm()), allowed, "{caption}/{extra}");
            assert!(!e.review_unknown_menu(&obs,true,now + Duration::from_millis(100)).is_some_and(|a| a.is_confirm()));
        }
    }

    #[test]
    fn release_replay_late_dialog_over_foreign_menu_preempts_back() {
        let word = |text: &str, x, y| crate::Word {
            text: text.into(), x, y, w: 0.1, h: 0.04, score: 0.99,
        };
        for id in ["intl", "intlladder"] {
            let mut engine = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { engine.register(s); }
            assert!(engine.set_active(id));
            let mut screen = Observation::default();
            screen.probes.has_pixels = true;
            screen.replace_words(vec![word("前往比赛", 0.08, 0.22), word("我的联赛", 0.08, 0.1)]);
            engine.tick(&screen);
            for (idx, (name, label)) in [("比赛结束通知", "OK"), ("任务完成通知", "确定"), ("奖励领取成功", "继续")].into_iter().enumerate() {
                screen.replace_words(vec![word("巡回活动", 0.08, 0.18), word(name, 0.45, 0.34), word(label, 0.45, 0.65)]);
                screen.popup_buttons = PopupBrain::find_buttons(&screen);
                assert!(crate::scenarios::my_league::is_weekly_residual(&screen));
                let first = engine.tick(&screen);
                let action = if idx > 0 && matches!(first, BotAction::Wait(_)) { engine.tick(&screen) } else { first };
                assert!(action.is_confirm(), "{id} {name} {action:?}");
                assert!(!engine.tick(&screen).is_confirm());
            }
            screen.replace_words(vec![word("巡回活动", 0.08, 0.18), word("下一步", 0.85, 0.91)]);
            screen.popup_buttons.clear();
            screen.probes.blue_advance_button = true;
            let action = engine.tick(&screen);
            assert!(action.is_confirm(), "{id} {action:?}");
            assert!(!engine.tick(&screen).is_confirm());
        }
    }

    #[test]
    fn release_replay_unknown_footer_retries_then_relocates_and_stops() {
        let mut e = BotEngine::new(AppConfig::default());
        e.cfg.dry_run = false;
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intlweekly"));
        let (_, mut o) = campaign_samples();
        o.words.remove(0);
        o.probes.blue_advance_button = true;
        let start = Instant::now();
        let run = |e: &mut BotEngine, obs: &Observation, secs| {
            e.review_unknown_menu(obs, true, start + Duration::from_secs(secs)).unwrap()
        };
        let first = run(&mut e, &o, 0);
        assert!(first.is_confirm());
        assert_eq!(first.wait_ms(), VERIFIED_POPUP_RECHECK_MS);
        assert_eq!(run(&mut e, &o, 1), BotAction::Wait(VERIFIED_POPUP_RECHECK_MS));
        assert!(run(&mut e, &o, 3).is_confirm());
        assert!(!run(&mut e, &o, 6).is_confirm());
        o.words.push(crate::Word { text: "返回".into(), x: 0.05, y: 0.93, w: 0.08, h: 0.03, score: 0.98 });
        assert!(run(&mut e, &o, 8).is_back());
        assert!(matches!(run(&mut e, &o, 12), BotAction::Wait(_)));
        assert!(matches!(run(&mut e, &o, 20), BotAction::Wait(_)));
        assert!(e.take_capture_reopen_request());
        assert!(matches!(run(&mut e, &o, 24), BotAction::Wait(_)));
        assert!(!e.take_capture_reopen_request());
        assert_eq!(run(&mut e, &o, 30), BotAction::Nothing);
        assert!(e.queue_navigation_stalled());
        assert!(e.is_stopped() && e.session.failure_dump_requested);
    }

    #[test]
    fn unknown_footer_resets_budget_on_verified_next_page_after_confirm() {
        let mut e = BotEngine::new(AppConfig::default());
        e.cfg.dry_run = false;
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));

        let make_footer_obs = |words: &[(&str, f32, f32)]| -> Observation {
            let mut o = Observation::default();
            o.probes.has_pixels = true;
            o.probes.blue_advance_button = true;
            for &(text, x, y) in words {
                o.words.push(crate::Word { text: text.into(), x, y, w: 0.12, h: 0.03, score: 0.98 });
            }
            o.words.push(crate::Word { text: "下一步".into(), x: 0.88, y: 0.92, w: 0.08, h: 0.03, score: 0.98 });
            o
        };

        let exp_anim = make_footer_obs(&[
            ("经验值", 0.12, 0.15),
            ("Giuliano Simeone", 0.20, 0.24),
            ("Erling Haaland", 0.65, 0.24),
        ]);
        let exp_done = make_footer_obs(&[
            ("经验值", 0.12, 0.15),
            ("Giuliano Simeone", 0.20, 0.24),
            ("Erling Haaland", 0.65, 0.24),
            ("加成", 0.20, 0.30),
        ]);
        let mut loading = Observation::default();
        loading.probes.has_pixels = true;
        let matchday = make_footer_obs(&[
            ("FPS 120 CPU 79 C", 0.40, 0.02),
            ("比赛日22", 0.48, 0.18),
            ("Albacete BN", 0.35, 0.26),
            ("Sabadell AB", 0.65, 0.26),
            ("Granada RB", 0.35, 0.36),
            ("Madrid Chamartin B", 0.65, 0.36),
        ]);

        let start = Instant::now();
        let run = |e: &mut BotEngine, obs: &Observation, secs| {
            e.review_unknown_menu(obs, true, start + Duration::from_secs(secs)).unwrap()
        };
        assert!(run(&mut e, &exp_anim, 0).is_confirm());
        // Same screen after animation completes (high word overlap): no reset, uses 2nd confirm.
        assert!(run(&mut e, &exp_done, 3).is_confirm());
        assert!(!run(&mut e, &exp_done, 6).is_confirm());
        // Empty transition frame does not reset.
        assert!(!run(&mut e, &loading, 7).is_confirm());
        // New post-match results table screen: resets budget and immediately presses A.
        assert!(run(&mut e, &matchday, 8).is_confirm());
        assert_eq!(e.dialog_review.unknown.as_ref().unwrap().page_transitions, 1);
    }

    #[test]
    fn unknown_footer_caps_chained_page_transitions_and_still_stops() {
        let mut e = BotEngine::new(AppConfig::default());
        e.cfg.dry_run = false;
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));

        let page = |label_a: &str, label_b: &str| -> Observation {
            let mut o = Observation::default();
            o.probes.has_pixels = true;
            o.probes.blue_advance_button = true;
            o.words.push(crate::Word { text: label_a.into(), x: 0.30, y: 0.30, w: 0.14, h: 0.03, score: 0.98 });
            o.words.push(crate::Word { text: label_b.into(), x: 0.60, y: 0.30, w: 0.14, h: 0.03, score: 0.98 });
            o.words.push(crate::Word { text: "下一步".into(), x: 0.88, y: 0.92, w: 0.08, h: 0.03, score: 0.98 });
            o
        };
        let a = page("AlphaPage", "ScoreBoardOne");
        let b = page("BetaPage", "RankingTableTwo");
        let start = Instant::now();
        let mut t = 0u64;
        for i in 0..=UNKNOWN_FOOTER_PAGE_TRANSITION_LIMIT {
            let cur = if i % 2 == 0 { &a } else { &b };
            let act = e.review_unknown_menu(cur, true, start + Duration::from_secs(t)).unwrap();
            assert!(act.is_confirm(), "expected confirm at transition {i}");
            t += 3;
        }
        assert_eq!(e.dialog_review.unknown.as_ref().unwrap().page_transitions, UNKNOWN_FOOTER_PAGE_TRANSITION_LIMIT);
        // After hitting transition cap, alternating pages must NOT reset budget anymore.
        let extra_cur = if (UNKNOWN_FOOTER_PAGE_TRANSITION_LIMIT + 1) % 2 == 0 { &a } else { &b };
        assert!(e.review_unknown_menu(extra_cur, true, start + Duration::from_secs(t)).unwrap().is_confirm());
        assert!(!e.review_unknown_menu(extra_cur, true, start + Duration::from_secs(t + 3)).unwrap().is_confirm());
        let stop_at = t + 30;
        assert_eq!(e.review_unknown_menu(extra_cur, true, start + Duration::from_secs(stop_at)).unwrap(), BotAction::Nothing);
        assert!(e.is_stopped() && e.session.failure_dump_requested);
    }

    #[test]
    fn shared_campaign_has_a_fresh_three_press_budget_per_verified_page() {
        for mode in ["intl", "intlladder"] {
            let mut e = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active(mode));
            let (reward, track) = campaign_samples();
            let now = Instant::now();
            let run = |e: &mut BotEngine, obs, page, fresh, ms| {
                e.review_campaign(obs, page, fresh, now + Duration::from_millis(ms))
            };
            assert!(run(&mut e, &reward, PageKind::HasConfirm, true, 0).unwrap().is_confirm());
            assert!(!run(&mut e, &reward, PageKind::HasConfirm, true, 1999).unwrap().is_confirm());
            let mut ambiguous = reward.clone();
            ambiguous.probes.unlabelled_popup_button = true;
            assert!(!run(&mut e, &ambiguous, PageKind::HasConfirm, true, 2000).unwrap().is_confirm());
            assert!(run(&mut e, &reward, PageKind::HasConfirm, true, 2100).unwrap().is_confirm());
            assert!(!run(&mut e, &track, PageKind::CampaignGridPage, false, 2300).unwrap().is_confirm());
            assert_eq!(e.dialog_review.campaign_gate.attempts(), 2);
            assert!(run(&mut e, &track, PageKind::CampaignGridPage, true, 2400).unwrap().is_confirm());
            assert_eq!(e.dialog_review.campaign_gate.attempts(), 1);
            assert!(run(&mut e, &track, PageKind::HasConfirm, true, 4400).unwrap().is_confirm());
            assert!(run(&mut e, &track, PageKind::Unknown, true, 6400).unwrap().is_confirm());
            assert_eq!(run(&mut e, &track, PageKind::HasConfirm, true, 8400), Some(BotAction::Nothing));
            assert!(e.is_stopped());
            assert!(e.take_failure_dump_request());
        }
    }

    #[test]
    fn shared_campaign_is_routed_through_engine_without_grabbing_other_pages() {
        for mode in ["intl", "intlladder"] {
            let mut e = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active(mode));
            let (reward, track) = campaign_samples();
            assert!(e.tick(&reward).is_confirm(), "{mode}");
            assert!(!e.tick(&reward).is_confirm(), "{mode}");
            assert!(e.tick(&track).is_confirm(), "{mode}");
            assert!(!e.tick(&track).is_confirm(), "{mode}");
            let mut results = track.clone();
            results.replace_words(track.words.iter().filter(|w| w.text == "下一步").cloned().collect());
            assert!(e.review_campaign(&results, PageKind::HasConfirm, true, Instant::now()).is_none());
            assert!(e.review_campaign(&track, PageKind::DifficultyPage, true, Instant::now()).is_none());
            assert!(e.dialog_review.campaign_kind.is_none());
        }
    }

    #[test]
    fn release_replay_stud_league_challenge_receipts_are_navigation_only() {
        for id in ["intlstudbuy", "intlstudtrain", "intlstud"] {
            let mut e = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active(id));
            let mut o = league_residual_frame(&[
                ("挑战失败",0.48,0.54), ("新的挑战出炉",0.44,0.64), ("OK",0.48,0.75)
            ]);
            o.probes.back_only_footer = false;
            o.popup_buttons = PopupBrain::find_buttons(&o);
            assert_eq!(o.popup_buttons.len(),1);
            o.popup_buttons[0].luma=170;
            o.popup_buttons[0].accent=0.9;
            let safe = e.review_foreground_notice(&o, PageKind::LeaguePage, true);
            assert!(safe.is_some_and(|a| a.is_confirm()), "{id}");
            assert!(!e.review_foreground_notice(&o, PageKind::LeaguePage, true).unwrap().is_confirm());
            // A payment screen cannot be taken by the league receipt branch.
            assert!(e.review_foreground_notice(&o, PageKind::PaymentConfirmDialog, true).is_none());
        }
    }

    #[test]
    fn release_replay_stud_tasks_skip_shared_dialog_and_receipt_recovery() {
        for id in ["intlstudbuy", "intlstudtrain"] {
            let mut e = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active(id));
            let mut o = Observation::default();
            o.probes.has_pixels = true;
            o.replace_words(vec![crate::Word {
                text: "实力评分保持不变".into(), x: 0.4, y: 0.44, w: 0.2, h: 0.03, score: 1.0,
            }]);
            o.popup_buttons.push(PopupButton {
                label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.75,
                w: 0.05, h: 0.03, luma: 141, accent: 0.94,
            });
            let frame = FramePage::for_scenario(&o, Some(id));
            assert!(e.review_foreground_notice(&o, PageKind::HasConfirm, true).is_none());
            assert!(e.review_dialog(&frame, PageKind::HasConfirm, true, Instant::now()).is_none());
            assert!(!e.popup.foreground_notice_pending() && !e.dialog_review.needs_read());
        }
    }

    #[test]
    fn release_replay_weekly_card_and_intro_keep_navigation_ownership() {
        use crate::probes::{WeeklyIntroFocus, WeeklyListFocus};
        use crate::scenarios::weekly::WkScreen;
        let word = |s: &str, x, y| crate::Word {
            text: s.into(), x, y, w: 0.05, h: 0.035, score: 0.99,
        };
        for focus in [WeeklyListFocus::AiCard, WeeklyListFocus::PlayersCard] {
            for count in [1, 3] {
                let mut obs = Observation::default();
                obs.probes.has_pixels = true;
                obs.probes.weekly_list_focus = focus;
                let mut words = vec![word("对阵AI", 0.37, 0.06), word("对阵玩家", 0.57, 0.06),
                    word("挑战活动", 0.42, 0.24), word("返回", 0.08, 0.92)];
                for x in [0.47, 0.17, 0.77].into_iter().take(count) {
                    words.push(word("继续", x, 0.78));
                }
                obs.replace_words(words);
                obs.popup_buttons = PopupBrain::find_buttons(&obs);
                assert!(!obs.popup_buttons.is_empty());
                obs.popup_buttons[0].luma = 255;
                obs.popup_buttons[0].accent = 0.9;
                let mut e = BotEngine::new(AppConfig::default());
                for s in crate::scenarios::all_scenarios() { e.register(s); }
                assert!(e.set_active("intlweekly"));
                let frame = FramePage::for_scenario(&obs, Some("intlweekly"));
                assert_eq!(frame.scenario.weekly_page(), WkScreen::EventsList);
                assert!(e.review_dialog(&frame, PageKind::HasConfirm, true, Instant::now()).is_none());
                if focus == WeeklyListFocus::PlayersCard { assert!(!e.tick(&obs).is_confirm()); }
                obs.replace_words(vec![word("进入", 0.23, 0.68), word("详情", 0.23, 0.80)]);
                obs.popup_buttons = PopupBrain::find_buttons(&obs);
                obs.probes.weekly_list_focus = WeeklyListFocus::Unknown;
                for f in [WeeklyIntroFocus::Detail, WeeklyIntroFocus::Enter] {
                    obs.probes.weekly_intro_focus = f;
                    let frame = FramePage::for_scenario(&obs, Some("intlweekly"));
                    assert_eq!(frame.scenario.weekly_page(), WkScreen::EventIntro);
                    assert!(e.review_dialog(&frame, PageKind::HasConfirm, true, Instant::now()).is_none());
                }
            }
        }
    }

    #[test]
    fn weekly_card_continue_is_not_a_dialog_in_league_or_ai_ladder() {
        use crate::probes::WeeklyListFocus;
        use crate::scenarios::weekly::WkScreen;

        let mut list = Observation::default();
        list.probes.has_pixels = true;
        list.probes.weekly_list_focus = WeeklyListFocus::AiCard;
        list.probes.weekly_card_green_checks = [true, true, true, false];
        let word = |label: &str, x, y| crate::Word {
            text: label.into(), x, y, w: 0.045, h: 0.029, score: 1.0,
        };
        list.replace_words(vec![
            word("对阵AI", 0.37, 0.06),
            word("对阵玩家", 0.57, 0.06),
            word("巡回活动", 0.46, 0.26),
            word("继续", 0.472, 0.781),
            word("返回", 0.10, 0.90),
        ]);
        list.popup_buttons.push(PopupButton {
            label: "继续".into(), is_confirm: true, center_x: 0.494, center_y: 0.796,
            w: 0.045, h: 0.029, luma: 41, accent: 0.02,
        });
        for mode in ["intl", "intlladder"] {
            let mut engine = BotEngine::new(AppConfig::default());
            for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
            assert!(engine.set_active(mode));
            let frame = FramePage::for_scenario(&list, Some(mode));
            assert_eq!(frame.scenario.weekly_page(), WkScreen::EventsList);
            for page in [PageKind::Unknown, PageKind::HasConfirm] {
                assert!(engine.review_dialog(&frame, page, true, Instant::now()).is_none(), "{mode}");
            }
            assert!(!engine.tick(&list).is_confirm(), "{mode}");
        }
    }

    #[test]
    fn league_reward_receipt_preempts_weekly_residual_but_not_unsafe_choices() {
        for mode in ["intl", "intlweekly", "intlladder"] {
            let mut e = BotEngine::new(AppConfig::default());
            for s in crate::scenarios::all_scenarios() { e.register(s); }
            assert!(e.set_active(mode));
            let word = |text: &str, x, y, w, h| crate::Word {
                text: text.into(), x, y, w, h, score: 0.97,
            };
            let mut obs = Observation { words: vec![
                word("我的联赛奖励", 0.41, 0.21, 0.17, 0.05),
                word("奖励已发送至收件箱。", 0.42, 0.32, 0.16, 0.025),
                word("巡回活动", 0.10, 0.45, 0.10, 0.03),
                word("OK", 0.48, 0.914, 0.04, 0.032),
            ], ..Default::default() };
            obs.probes.has_pixels = true;
            obs.popup_buttons.push(PopupButton {
                label: "ok".into(), is_confirm: true, center_x: 0.50, center_y: 0.93,
                w: 0.04, h: 0.032, luma: 240, accent: 0.0,
            });
            assert!(crate::scenarios::my_league::is_weekly_residual(&obs));
            let now = Instant::now();
            let run = |e: &mut BotEngine, obs: &Observation, fresh, ms| {
                e.review_dialog(&FramePage::for_scenario(obs, Some(mode)),
                    PageKind::HasConfirm, fresh, now + Duration::from_millis(ms))
            };
            let mut extra = obs.clone();
            extra.probes.weekly_footer_unlabelled_button = true;
            assert_eq!(run(&mut e, &extra, true, 0), Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS)));
            extra = obs.clone();
            extra.popup_buttons[0].luma = 50;
            assert_eq!(run(&mut e, &extra, true, 30), Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS)));
            assert_eq!(run(&mut e, &obs, false, 60), Some(BotAction::Wait(VERIFIED_POPUP_RECHECK_MS)));
            assert!(run(&mut e, &obs, true, 220).unwrap().is_confirm());
            assert!(!run(&mut e, &obs, true, 440).unwrap().is_confirm());
            let mut words = obs.words.clone();
            words[0].text = "其他奖励".into();
            obs.replace_words(words);
            if mode == "intl" { assert_eq!(run(&mut e, &obs, true, 660), None); }
        }
    }

    #[test]
    fn release_replay_distinct_body_needs_two_reads_and_ignores_counters() {
        let mut e = BotEngine::new(AppConfig::default());
        for s in crate::scenarios::all_scenarios() { e.register(s); }
        assert!(e.set_active("intl"));
        let now = Instant::now();
        let mut obs = campaign_samples().0;
        obs.words[0].text = "活动通知".into();
        obs.words[1].y = 0.57;
        for (ms, body, expected) in [(0,"完成挑战任务1",true),(220,"完成挑战任务2",false),
            (440,"完成挑战任务2",false),(660,"已领取活动奖励",false),(880,"已领取活动奖励",true)] {
            let mut words = obs.words.clone();
            words[1].text = body.into();
            obs.replace_words(words);
            let frame = FramePage::for_scenario(&obs, Some("intl"));
            let action = e.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_millis(ms));
            assert_eq!(action.is_some_and(|a| a.is_confirm()), expected, "at {ms}");
        }
        assert_eq!(e.dialog_review.current.as_ref().unwrap().chain_confirms, 2);
    }

    #[test]
    fn release_replay_late_title_does_not_reset_ok_cooldown() {
        let mut e = BotEngine::new(AppConfig::default());
        for scenario in crate::scenarios::all_scenarios() { e.register(scenario); }
        assert!(e.set_active("intl"));
        let now = Instant::now();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
            w: 0.06, h: 0.03, luma: 240, accent: 0.0,
        });
        obs.words.push(crate::Word { text: "OK".into(), x: 0.47, y: 0.635, w: 0.06, h: 0.03, score: 0.95 });
        for (ms, confirm) in [(0, true), (220, false), (440, false), (2000, true), (8100, false)] {
            if ms == 220 { obs.words.push(crate::Word { text: "活动通知".into(), x: 0.4, y: 0.25, w: 0.2, h: 0.05, score: 0.95 }); }
            let frame = FramePage::for_scenario(&obs, Some("intl"));
            let action = e.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_millis(ms));
            assert_eq!(action.unwrap().is_confirm(), confirm);
        }
        assert!(e.queue_navigation_stalled());
    }

    #[test]
    fn release_replay_missing_heading_keeps_original_retry_budget() {
        let mut engine = BotEngine::new(AppConfig::default());
        for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
        assert!(engine.set_active("intl"));
        let now = Instant::now();
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
            w: 0.06, h: 0.03, luma: 240, accent: 0.0,
        });
        obs.words.push(crate::Word { text: "OK".into(), x: 0.47, y: 0.635, w: 0.06, h: 0.03, score: 0.95 });
        obs.words.push(crate::Word { text: "活动通知".into(), x: 0.4, y: 0.25, w: 0.2, h: 0.05, score: 0.95 });
        for (ms, confirm) in [(0, true), (220, false), (2000, true), (2220, false)] {
            if ms == 220 { obs.words.pop(); }
            let frame = FramePage::for_scenario(&obs, Some("intl"));
            let action = engine.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_millis(ms));
            assert_eq!(action.unwrap().is_confirm(), confirm);
        }
        assert_eq!(engine.dialog_review.current.as_ref().unwrap().confirms, 2);
    }

    #[test]
    fn release_replay_two_untitled_receipts_require_distinct_verified_buttons() {
        let mut engine = BotEngine::new(AppConfig::default());
        for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
        assert!(engine.set_active("intl"));
        let now = Instant::now();
        let mut run = |y: f32, ms| {
            let mut obs = Observation::default();
            obs.probes.has_pixels = true;
            obs.words.push(crate::Word { text: "OK".into(), x: 0.47, y: y - 0.015, w: 0.06, h: 0.03, score: 0.95 });
            obs.popup_buttons.push(PopupButton {
                label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: y,
                w: 0.06, h: 0.03, luma: 240, accent: 0.0,
            });
            let frame = FramePage::for_scenario(&obs, Some("intl"));
            engine.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_millis(ms)).unwrap()
        };
        assert!(run(0.65, 0).is_confirm());
        assert!(!run(0.65, 220).is_confirm());
        assert!(!run(0.91, 440).is_confirm());
        assert!(run(0.91, 660).is_confirm());
        assert!(!run(0.91, 880).is_confirm());
        for i in 0..7 {
            let y = if i % 2 == 0 { 0.65 } else { 0.91 };
            assert!(!run(y, 1100 + i * 440).is_confirm());
            assert_eq!(run(y, 1320 + i * 440).is_confirm(), i < 6);
        }
        assert!(engine.is_stopped() && engine.session.failure_dump_requested);
    }

    #[test]
    fn release_replay_ordinary_popup_survives_ocr_dropout_and_slow_black_transition() {
        let mut engine = BotEngine::new(AppConfig::default());
        for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
        assert!(engine.set_active("intl"));
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.words.push(crate::Word { text: "OK".into(), x: 0.47, y: 0.635, w: 0.06, h: 0.03, score: 0.70 });
        obs.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
            w: 0.06, h: 0.03, luma: 240, accent: 0.0,
        });
        let now = Instant::now();
        let run = |engine: &mut BotEngine, o: &Observation, ms| {
            let frame = FramePage::for_scenario(o, Some("intl"));
            engine.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_millis(ms)).unwrap()
        };
        assert!(!run(&mut engine, &obs, 0).is_confirm());
        assert!(run(&mut engine, &obs, 220).is_confirm());
        let mut missed = obs.clone();
        missed.popup_buttons.clear();
        assert!(!run(&mut engine, &missed, 440).is_confirm());
        assert!(!run(&mut engine, &obs, 660).is_confirm());
        engine.dialog_review.loading(now + Duration::from_secs(1));
        engine.dialog_review.loading(now + Duration::from_secs(6));
        assert!(!run(&mut engine, &obs, 13000).is_confirm());
        assert!(!engine.is_stopped());
        assert!(!run(&mut engine, &obs, 13220).is_confirm());
        assert!(run(&mut engine, &obs, 13440).is_confirm());
        assert_eq!(engine.dialog_review.current.as_ref().unwrap().confirms, 2);
        assert_eq!(run(&mut engine, &obs, 20000), BotAction::Nothing);
        assert!(engine.is_stopped() && engine.session.failure_dump_requested);
    }

    #[test]
    fn release_replay_dialog_refresh_distinguishes_frozen_and_animated_frames() {
        for changed in [true, false] {
            let mut engine = BotEngine::new(AppConfig::default());
            engine.cfg.dry_run = false;
            for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
            assert!(engine.set_active("intl"));
            let mut obs = Observation::default();
            obs.probes.has_pixels = true;
            obs.popup_buttons.push(PopupButton {
                label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
                w: 0.06, h: 0.03, luma: 240, accent: 0.0,
            });
            let now = Instant::now();
            let frame = FramePage::for_scenario(&obs, Some("intl"));
            engine.last_ocr_frame = Some(1);
            assert!(engine.review_dialog(&frame, PageKind::HasConfirm, true, now).unwrap().is_confirm());
            if changed { engine.last_ocr_frame = Some(2); }
            let action = engine.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_secs(4));
            assert!(matches!(action, Some(BotAction::Wait(_))));
            assert_eq!(engine.take_capture_reopen_request(), !changed);
            if changed {
                for sec in [6, 7] {
                    engine.review_dialog(&frame, PageKind::HasConfirm, true, now + Duration::from_secs(sec));
                    assert_eq!(engine.take_capture_reopen_request(), sec == 6);
                }
            }
            assert!(engine.wait_watch.force_read);
        }
    }

    #[test]
    fn release_replay_unread_sibling_on_first_frame_has_a_deadline() {
        let mut engine = BotEngine::new(AppConfig::default());
        engine.register(Box::new(crate::scenarios::MyLeagueScenario::new()));
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.probes.unlabelled_popup_button = true;
        obs.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
            w: 0.06, h: 0.03, luma: 240, accent: 0.8,
        });
        let now = Instant::now();
        let run = |e: &mut BotEngine, o: &Observation, ms, fresh| {
            e.review_dialog(&FramePage::for_scenario(o, Some("intl")), PageKind::HasConfirm,
                fresh, now + Duration::from_millis(ms)).unwrap()
        };
        assert!(matches!(run(&mut engine, &obs, 0, false), BotAction::Wait(_)));
        assert!(engine.dialog_review.current.is_none());
        assert!(engine.dialog_review.decision_detail(&BotAction::Wait(220), &obs, true).contains("未识别选项"));
        assert!(matches!(run(&mut engine, &obs, 200, true), BotAction::Wait(_)));
        assert!(matches!(run(&mut engine, &obs, 4300, true), BotAction::Wait(_)));
        assert!(engine.take_capture_reopen_request());
        assert!(matches!(run(&mut engine, &obs, 6000, true), BotAction::Wait(_)));
        assert!(!engine.take_capture_reopen_request());
        assert_eq!(run(&mut engine, &obs, 8300, true), BotAction::Nothing);
        assert!(engine.is_stopped() && engine.session.failure_dump_requested);
        let mut recovered = BotEngine::new(AppConfig::default());
        recovered.register(Box::new(crate::scenarios::MyLeagueScenario::new()));
        assert!(!run(&mut recovered, &obs, 0, true).is_confirm());
        obs.probes.unlabelled_popup_button = false;
        assert!(run(&mut recovered, &obs, 250, true).is_confirm());
    }

    #[test]
    fn ordinary_popup_reopens_once_then_stops_without_blind_input() {
        let mut engine = BotEngine::new(AppConfig::default());
        engine.cfg.dry_run = false;
        for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
        assert!(engine.set_active("intl"));
        let mut obs = Observation::default();
        obs.probes.has_pixels = true;
        obs.popup_buttons.push(PopupButton {
            label: "ok".into(), is_confirm: true, center_x: 0.5, center_y: 0.65,
            w: 0.06, h: 0.03, luma: 240, accent: 0.0,
        });
        let now = Instant::now();
        let frame = FramePage::for_scenario(&obs, Some("intl"));
        let run = |engine: &mut BotEngine, secs| {
            engine.review_dialog(&frame, PageKind::HasConfirm, secs == 0, now + Duration::from_secs(secs)).unwrap()
        };
        assert!(run(&mut engine, 0).is_confirm());
        assert!(!run(&mut engine, 4).is_confirm());
        assert!(engine.take_capture_reopen_request());
        assert!(!run(&mut engine, 6).is_confirm());
        assert!(!engine.take_capture_reopen_request());
        assert_eq!(run(&mut engine, 8), BotAction::Nothing);
        assert!(engine.is_stopped() && engine.session.failure_dump_requested);
        assert!(!engine.queue_navigation_stalled());
    }

    #[test]
    fn unknown_menu_blocks_english_sensitive_phrases_for_all_scenarios() {
        for task in ["intl", "intlweekly", "intlladder", "intlstudtrain", "intlstudbuy"] {
            for phrase in ["Buy now", "Purchase now", "Pay 100 GP", "Cancel order", "Exit match"] {
                let mut engine = BotEngine::new(AppConfig::default());
                for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
                assert!(engine.set_active(task));
                let mut obs = Observation::default();
                obs.probes.has_pixels = true;
                obs.probes.blue_advance_button = true;
                obs.words.push(crate::Word {
                    text: "下一步".into(), x: 0.84, y: 0.90, w: 0.08, h: 0.04, score: 0.98,
                });
                obs.words.push(crate::Word {
                    text: phrase.into(), x: 0.35, y: 0.40, w: 0.30, h: 0.05, score: 0.98,
                });
                let action = engine.review_unknown_menu(&obs, true, Instant::now());
                assert!(
                    !action.as_ref().is_some_and(|a| a.is_confirm()),
                    "task {task} must NOT confirm on {phrase:?}, got {action:?}"
                );
            }
        }
    }

    #[test]
    fn campaign_distinct_rewards_reset_budget_and_rejected_confirm_rolls_back() {
        let mut engine = BotEngine::new(AppConfig::default());
        for scenario in crate::scenarios::all_scenarios() { engine.register(scenario); }
        assert!(engine.set_active("intl"));
        let t0 = Instant::now();
        let make_reward = |body: &str| {
            let mut obs = Observation::default();
            obs.probes.has_pixels = true;
            obs.words.push(crate::Word {
                text: "活动中心奖励".into(), x: 0.40, y: 0.24, w: 0.20, h: 0.05, score: 0.98,
            });
            obs.words.push(crate::Word {
                text: "奖励已发送至收件箱".into(), x: 0.38, y: 0.35, w: 0.24, h: 0.05, score: 0.98,
            });
            obs.words.push(crate::Word {
                text: body.into(), x: 0.38, y: 0.50, w: 0.24, h: 0.05, score: 0.98,
            });
            obs.words.push(crate::Word {
                text: "OK".into(), x: 0.47, y: 0.90, w: 0.06, h: 0.04, score: 0.98,
            });
            obs.popup_buttons.push(PopupButton {
                label: "ok".into(), is_confirm: true, center_x: 0.50, center_y: 0.92,
                w: 0.06, h: 0.04, luma: 240, accent: 0.8,
            });
            obs
        };
        // Four consecutive distinct rewards must all confirm without exhausting the 3-attempt cap.
        for (i, body) in ["GP 5000", "GP 10000", "EXP 4000", "金币 50"].iter().enumerate() {
            let obs = make_reward(body);
            let now = t0 + Duration::from_secs(i as u64 * 3);
            let action = engine.review_campaign(&obs, PageKind::HasConfirm, true, now);
            assert!(
                action.as_ref().is_some_and(|a| a.is_confirm()),
                "distinct reward #{i} ({body}) should confirm, got {action:?}"
            );
            assert!(engine.dialog_review.has_pending_confirm());
            engine.dialog_review.commit_confirmation();
        }
        // Rejected confirm on the 4th reward must not consume retry budget.
        let obs4 = make_reward("金币 50");
        assert_eq!(engine.dialog_review.campaign_gate.attempts(), 1);
        let retry1 = engine.review_campaign(&obs4, PageKind::HasConfirm, true, t0 + Duration::from_secs(12));
        assert!(retry1.is_some_and(|a| a.is_confirm()));
        assert_eq!(engine.dialog_review.campaign_gate.attempts(), 2);
        engine.dialog_review.reject_confirmation();
        assert_eq!(engine.dialog_review.campaign_gate.attempts(), 1);
        // Same reward confirms twice more (attempts 2, 3), then exhausts on the 4th.
        assert!(engine.review_campaign(&obs4, PageKind::HasConfirm, true, t0 + Duration::from_secs(13)).is_some_and(|a| a.is_confirm()));
        assert!(engine.review_campaign(&obs4, PageKind::HasConfirm, true, t0 + Duration::from_secs(16)).is_some_and(|a| a.is_confirm()));
        assert_eq!(
            engine.review_campaign(&obs4, PageKind::HasConfirm, true, t0 + Duration::from_secs(19)),
            Some(BotAction::Nothing)
        );
        assert!(engine.is_stopped());
    }
}
