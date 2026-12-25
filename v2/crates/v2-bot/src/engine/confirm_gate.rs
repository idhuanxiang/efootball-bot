//! Reusable bounded confirm/retry gate keyed by dialog or page fingerprint.
//!
//! Prevents stale anti-repeat locks across sequential popups while strictly
//! bounding retries on an identical dialog. Pure and time-injectable.
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GateDecision {
    Confirm,
    Wait(u64),
    Exhausted,
}

#[derive(Debug, Clone)]
pub(super) struct ConfirmGate {
    key: Option<u64>,
    attempts: u8,
    max_attempts: u8,
    cooldown: Duration,
    last_press: Option<Instant>,
    require_fresh: bool,
}

impl ConfirmGate {
    #[must_use]
    pub(super) fn new(max_attempts: u8, cooldown: Duration, require_fresh: bool) -> Self {
        Self {
            key: None,
            attempts: 0,
            max_attempts: max_attempts.max(1),
            cooldown,
            last_press: None,
            require_fresh,
        }
    }

    pub(super) fn clear(&mut self) {
        self.key = None;
        self.attempts = 0;
        self.last_press = None;
    }

    #[must_use]
    pub(super) fn attempts(&self) -> u8 {
        self.attempts
    }

    #[must_use]
    pub(super) fn last_press(&self) -> Option<Instant> {
        self.last_press
    }

    /// Evaluate whether the current observation may confirm under `fingerprint`.
    /// Changing `fingerprint` resets the attempt budget automatically.
    pub(super) fn evaluate(
        &mut self,
        fingerprint: u64,
        fresh_ocr: bool,
        now: Instant,
    ) -> GateDecision {
        if self.require_fresh && !fresh_ocr {
            return GateDecision::Wait(120);
        }
        if self.key != Some(fingerprint) {
            self.key = Some(fingerprint);
            self.attempts = 0;
            self.last_press = None;
        }
        if let Some(last) = self.last_press {
            let elapsed = now.saturating_duration_since(last);
            if elapsed < self.cooldown {
                let remaining = self.cooldown.saturating_sub(elapsed).as_millis() as u64;
                return GateDecision::Wait(remaining.clamp(1, 200));
            }
        }
        if self.attempts >= self.max_attempts {
            return GateDecision::Exhausted;
        }
        self.attempts = self.attempts.saturating_add(1);
        self.last_press = Some(now);
        GateDecision::Confirm
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirms_once_waits_cooldown_retries_bounded_and_resets_on_new_fingerprint() {
        let mut gate = ConfirmGate::new(2, Duration::from_millis(1200), true);
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);

        // Stale frame never consumes budget.
        assert_eq!(gate.evaluate(100, false, at(0)), GateDecision::Wait(120));
        assert_eq!(gate.attempts(), 0);

        // First press allowed, subsequent presses within cooldown wait.
        assert_eq!(gate.evaluate(100, true, at(0)), GateDecision::Confirm);
        assert_eq!(gate.attempts(), 1);
        assert!(matches!(gate.evaluate(100, true, at(400)), GateDecision::Wait(_)));
        assert_eq!(gate.attempts(), 1);

        // Second press after cooldown succeeds, then exhausts.
        assert_eq!(gate.evaluate(100, true, at(1200)), GateDecision::Confirm);
        assert_eq!(gate.attempts(), 2);
        assert_eq!(gate.evaluate(100, true, at(2500)), GateDecision::Exhausted);

        // Distinct popup fingerprint immediately gets a fresh budget.
        assert_eq!(gate.evaluate(200, true, at(2600)), GateDecision::Confirm);
        assert_eq!(gate.attempts(), 1);

        // Explicit clear resets completely.
        gate.clear();
        assert_eq!(gate.attempts(), 0);
        assert_eq!(gate.evaluate(200, true, at(2700)), GateDecision::Confirm);
    }

    #[test]
    fn zero_max_attempts_clamps_to_one_and_non_fresh_mode_allows_cached() {
        let mut gate = ConfirmGate::new(0, Duration::from_millis(500), false);
        let t0 = Instant::now();
        assert_eq!(gate.evaluate(1, false, t0), GateDecision::Confirm);
        assert_eq!(
            gate.evaluate(1, false, t0 + Duration::from_millis(600)),
            GateDecision::Exhausted
        );
    }
}
