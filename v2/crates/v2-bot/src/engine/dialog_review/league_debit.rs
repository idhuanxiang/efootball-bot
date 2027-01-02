use super::*;

pub(super) struct LeagueDebitReview {
    price: u32,
    started: Instant,
    moved: Option<Instant>,
    moves: u8,
    submitted: Option<Instant>,
    backed: Option<Instant>,
    backs: u8,
}

impl LeagueDebitReview {
    pub(super) fn reject_submitted(&mut self) {
        self.submitted = None;
    }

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
    pub(in crate::engine) fn clear_league_debit(&mut self) { self.league_debit = None; }
    pub(in crate::engine) fn league_debit_active(&self) -> bool { self.league_debit.is_some() }

    pub(in crate::engine) fn review_league_debit(&mut self, price: u32, focus: Option<bool>, now: Instant) -> BotAction {
        if self.league_debit.as_ref().is_some_and(|review| review.price != price) {
            self.clear_league_debit();
        }
        let action = self.league_debit
            .get_or_insert(LeagueDebitReview {
                price,
                started: now,
                moved: None,
                moves: 0,
                submitted: None,
                backed: None,
                backs: 0,
            })
            .step(focus, now);
        if action.is_confirm() {
            self.pending_confirm = Some(ReservedConfirm::LeagueDebit);
        }
        action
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

#[test]
fn league_debit_rejected_confirm_rolls_back_while_committed_stays_latched() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut review = DialogReview::default();
    assert!(review.review_league_debit(3000, Some(true), at(0)).is_confirm());
    assert!(review.has_pending_confirm());
    // Suppressed/cancelled pre-press rolls back submitted so the next frame can retry.
    review.reject_confirmation();
    assert!(!review.has_pending_confirm());
    assert!(review.review_league_debit(3000, Some(true), at(100)).is_confirm());
    // Committed press stays latched and never double-submits.
    review.commit_confirmation();
    assert!(!review.has_pending_confirm());
    assert_eq!(review.review_league_debit(3000, Some(true), at(200)), BotAction::Wait(150));
    // Subsequent unrelated reject does not undo an already committed debit.
    review.reject_confirmation();
    assert_eq!(review.review_league_debit(3000, Some(true), at(300)), BotAction::Wait(150));
}
