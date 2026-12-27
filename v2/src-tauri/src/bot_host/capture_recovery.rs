//! Bounded capture recovery policy. Opening a backend is not a frame test.
use std::{
    io, thread,
    time::{Duration, Instant},
};

/// Evaluate the poll and the frame under one tracker lock. No frame and
/// continuous black have different recovery paths and cannot both win.
pub(super) fn capture_health(
    tracker: &mut crate::frame_ring::StaleTracker,
    now: Instant,
    (polled, black): (bool, Option<bool>),
    rebind: bool,
    compat: bool,
    verifying: bool,
) -> (bool, bool, Duration) {
    // No capture was possible while the worker was running inference.
    // Start the silence timer at completion only for an actual healthy poll.
    if !rebind && (!polled || black == Some(false)) {
        tracker.note_frame(now);
    }
    let timeout = tracker.recovery_budget(compat, verifying);
    let stale = tracker.is_stale(now);
    (stale, !stale && tracker.has_persistent_black(timeout), timeout)
}

// Startup and rebind share the same readiness rule. A rejected observation
// still owns its sequence, so that a later poll of the same OCR result cannot
// recreate the stability baseline using a different live window size.
pub(super) type ResizeSample = Option<(u64, Option<(i32, i32)>)>;

// Once the target changes, the old session may no longer feed controller
// decisions, even if this attempt began as a non-destructive menu probe.
pub(super) fn requires_rebind(pending: bool, current: isize, found: Option<isize>) -> bool {
    pending || found.is_some_and(|hwnd| hwnd != current)
}

pub(super) fn ready_to_resize(sample: &mut ResizeSample, seq: u64, page: v2_bot::match_brain::PageKind, size: Option<(i32, i32)>) -> bool {
    use v2_bot::match_brain::PageKind::*;
    let size = size.filter(|&(w,h)| w > 100 && h > 100);
    if let Some((previous, _)) = *sample {
        if seq < previous {
            // Rebinding clears the sample explicitly. An older observation
            // from this session must never promote a cached size to ready.
            *sample = Some((previous, None));
            return false;
        }
    }
    let valid = seq != 0 && matches!(page, TitleScreen | MainMenu | MatchHub | LeaguePage | PointsPage | DifficultyPage | ItemList | InMatch | FullTime);
    if !valid || size.is_none() {
        *sample = Some((seq, None));
        return false;
    }
    if let Some((previous, old)) = *sample {
        if previous == seq {
            if old != size { *sample = Some((seq, None)); }
            return false;
        }
    }
    let prior = sample.replace((seq, size));
    prior.is_some_and(|(previous, old)| previous < seq && old == size)
}

#[test]
fn late_startup_frame_needs_two_new_live_observations() {
    use v2_bot::match_brain::PageKind::MainMenu;
    let mut sample = None;
    let mut observe = |seq| ready_to_resize(&mut sample, seq, MainMenu, Some((1920, 1080)));
    for seq in [10, 9, 10, 11] {
        assert!(!observe(seq));
    }
    assert!(observe(12));
}

#[test]
fn loading_window_waits_for_distinct_recognized_frames_and_stable_dimensions() {
    use v2_bot::match_brain::PageKind::*;
    let mut s = None;
    let mut ready = |seq, page, w| ready_to_resize(&mut s, seq, page, Some((w, 720)));
    assert!(!ready(1, Unknown, 640));
    assert!(!ready(2, Black, 640));
    assert!(!ready(3, TitleScreen, 640));
    assert!(!ready(4, MainMenu, 1920));
    assert!(!ready(4, MainMenu, 1920));
    assert!(ready(5, MainMenu, 1920));
    assert!(!ready(5, MainMenu, 1280));
    assert!(!ready(6, MainMenu, 1280));
    assert!(ready(7, MainMenu, 1280));
}

#[test]
fn same_frame_size_change_or_failed_observation_invalidates_resize_stability() {
    use v2_bot::match_brain::PageKind::*;
    let mut s = None;
    let a = Some((1920, 1080));
    let b = Some((1280, 720));
    assert!(!ready_to_resize(&mut s, 1, MainMenu, a));
    assert!(!ready_to_resize(&mut s, 1, MainMenu, b));
    assert!(!ready_to_resize(&mut s, 1, MainMenu, a));
    assert!(!ready_to_resize(&mut s, 2, MainMenu, a));
    assert!(ready_to_resize(&mut s, 3, MainMenu, a));
    assert!(!ready_to_resize(&mut s, 3, MainMenu, None));
    assert!(!ready_to_resize(&mut s, 3, MainMenu, a));
    assert!(!ready_to_resize(&mut s, 4, MainMenu, a));
    assert!(ready_to_resize(&mut s, 5, MainMenu, a));
}

/// Keep throttling and backend rotation independent of the worker's I/O.
/// A menu-only probe never consumes a failure or changes the fallback order.
#[derive(Default)]
pub(super) struct RetryPolicy {
    last_attempt: Option<Instant>,
    failures: usize,
    started_black: bool,
}

impl RetryPolicy {
    pub(super) fn cooldown(&self) -> Duration {
        match self.failures {
            0..=2 => Duration::from_secs(5),
            3 => Duration::from_secs(10),
            4 => Duration::from_secs(20),
            _ => Duration::from_secs(30),
        }
    }

    pub(super) fn ready(&self, now: Instant) -> bool {
        self.last_attempt.is_none_or(|t| now.saturating_duration_since(t) >= self.cooldown())
    }

    pub(super) fn begin(&mut self, now: Instant) {
        self.last_attempt = Some(now);
    }

    pub(super) fn backend<'a>(&mut self, current: &'a str, black: bool, probe: bool, allow_screen: bool) -> &'a str {
        if probe && (current != "dxgi" || allow_screen) {
            return current;
        }
        if self.failures == 0 {
            self.started_black = black;
        }
        candidate(current, self.started_black, self.failures, allow_screen)
    }

    pub(super) fn failed(&mut self) {
        self.failures = self.failures.saturating_add(1);
    }

    pub(super) fn recovered(&mut self) {
        self.failures = 0;
    }
}

fn candidate(current: &str, black: bool, failure: usize, allow_screen: bool) -> &'static str {
    if !allow_screen {
        let window_only = if current == "wgc" { ["gdi", "wgc"] } else { ["wgc", "gdi"] };
        return window_only[failure % window_only.len()];
    }
    let order = match (current, black) {
        ("wgc", true) => ["gdi", "dxgi", "wgc"],
        ("wgc", false) => ["dxgi", "gdi", "wgc"],
        ("dxgi", _) => ["wgc", "gdi", "dxgi"],
        ("gdi", _) => ["wgc", "dxgi", "gdi"],
        _ => ["wgc", "dxgi", "gdi"],
    };
    order[failure % order.len()]
}

// A menu probe keeps the current session. Only a real rebind may need
// extra time for a low-end GPU to produce its first usable frame.
pub(super) fn first_frame_budget(compat: bool, probe: bool) -> Duration {
    Duration::from_millis(if compat && !probe { 3000 } else { 1500 })
}

#[cfg(target_os = "windows")]
pub(super) fn validate_session(
    mut session: Box<dyn v2_vision::Capturer>,
    budget: Duration,
    cancelled: impl FnMut() -> bool,
) -> io::Result<Box<dyn v2_vision::Capturer>> {
    require_usable_frame(budget, cancelled, |timeout| {
        let Some((frame, black)) = session.next_frame_with_quality(timeout)? else {
            return Ok(None);
        };
        let usable = !black && crate::frame_ring::fresh_capture(
            &frame, session.last_capture_stamp(), None, Instant::now(),
        );
        session.recycle(frame.bgra);
        Ok(Some(usable))
    })?;
    Ok(session)
}

pub(super) fn require_usable_frame(
    budget: Duration,
    mut cancelled: impl FnMut() -> bool,
    mut poll: impl FnMut(u32) -> io::Result<Option<bool>>,
) -> io::Result<()> {
    let deadline = Instant::now() + budget;
    let mut received_unusable = false;
    let mut poll_floor_ms = 16;
    loop {
        if cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "抓屏恢复已取消"));
        }
        let started = Instant::now();
        let remaining = deadline.saturating_duration_since(started);
        if remaining.is_zero() {
            let reason = if received_unusable {
                "未收到可用画面（只收到黑屏或无效帧）"
            } else {
                "后端已打开，但未收到首帧"
            };
            return Err(io::Error::new(io::ErrorKind::TimedOut, reason));
        }
        let sample = match poll(remaining.as_millis().clamp(1, 120) as u32) {
            Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => None,
            result => result?,
        };
        match sample {
            Some(true) => {
                if cancelled() {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "抓屏恢复已取消"));
                }
                if Instant::now() >= deadline {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "抓屏恢复首帧超时"));
                }
                return Ok(());
            }
            Some(_) => received_unusable = true,
            None => {}
        }
        // Some backends immediately return None. Do not spin a CPU core.
        // Immediate black/empty replies are common during slow scene loads.
        // Back off to 16 Hz without extending the deadline or blocking stop.
        let sleep = Duration::from_millis(poll_floor_ms)
            .saturating_sub(started.elapsed())
            .min(deadline.saturating_duration_since(Instant::now()));
        poll_floor_ms = (poll_floor_ms * 2).min(64);
        if !sleep.is_zero() {
            thread::sleep(sleep);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_inference_is_not_stream_loss() {
        let mut tracker = crate::frame_ring::StaleTracker::new();
        let start = Instant::now();
        tracker.note_frame_quality(start, false);
        let done = start + Duration::from_millis(100_120);
        assert!(!capture_health(&mut tracker, done, (true, Some(false)), false, false, false).0);
        assert!(!capture_health(&mut tracker, done + Duration::from_secs(1), (true, None), false, false, false).0);
        assert!(capture_health(&mut tracker, done + Duration::from_secs(10), (true, None), false, false, false).0);
    }

    #[test]
    fn stream_loss_takes_priority_over_black_history() {
        let start = Instant::now();
        let mut tracker = crate::frame_ring::StaleTracker::new();
        for s in [0, 6, 12] {
            tracker.note_frame_quality(start + Duration::from_secs(s), true);
        }
        let health = |tracker: &mut _, s, polled, rebind| {
            let (lost, black, _) = capture_health(
                tracker, start + Duration::from_secs(s), (polled, None), rebind, false, false,
            );
            (lost, black)
        };
        assert_eq!(health(&mut tracker, 12, true, false), (false, true));
        assert_eq!(health(&mut tracker, 22, true, false), (true, false));
        assert_eq!(health(&mut tracker, 23, false, true), (true, false));
        assert_eq!(health(&mut tracker, 24, false, false), (false, false));
    }

    #[test]
    fn slow_rebind_only_extends_the_deadline_and_accepts_first_good_frame() {
        for (compat, probe, ms) in [(false, false, 1500), (true, true, 1500), (true, false, 3000)] {
            let budget = first_frame_budget(compat, probe);
            assert_eq!(budget.as_millis(), ms);
            let mut calls = 0;
            require_usable_frame(budget, || false, |timeout| {
                assert!(timeout <= 120);
                calls += 1;
                Ok(Some(true))
            }).unwrap();
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn retry_order_survives_cause_changes_and_menu_probes() {
        let mut policy = RetryPolicy::default();
        let now = Instant::now();
        assert!(policy.ready(now));
        policy.begin(now);
        assert_eq!(policy.backend("wgc", true, false, true), "gdi");
        policy.failed();
        assert!(!policy.ready(now + Duration::from_millis(4999)));
        assert!(policy.ready(now + Duration::from_secs(5)));
        assert_eq!(policy.backend("wgc", false, true, true), "wgc");
        assert_eq!(policy.backend("wgc", false, false, true), "dxgi");
        policy.failed();
        assert_eq!(policy.backend("wgc", false, false, true), "wgc");
        policy.recovered();
        assert_eq!(policy.backend("wgc", false, false, true), "dxgi");
        assert!(!policy.ready(now), "recovery must not bypass the cooldown");
    }

    #[test]
    fn no_frame_rotates_away_from_the_current_backend() {
        assert_eq!(
            (0..3)
                .map(|i| candidate("wgc", false, i, true))
                .collect::<Vec<_>>(),
            ["dxgi", "gdi", "wgc"]
        );
        assert_eq!(candidate("wgc", true, 0, true), "gdi");
        assert_eq!(candidate("gdi", false, 0, true), "wgc");
    }

    #[test]
    fn window_mode_never_recovers_by_reading_the_desktop() {
        for current in ["wgc", "gdi", "dxgi", "unknown"] {
            for black in [false, true] {
                for failure in 0..24 {
                    assert!(matches!(candidate(current, black, failure, false), "wgc" | "gdi"));
                }
            }
        }
        let mut policy = RetryPolicy::default();
        assert_eq!(policy.backend("dxgi", false, true, false), "wgc");
        assert_eq!(policy.backend("dxgi", false, true, true), "dxgi");
    }

    #[test]
    fn window_change_promotes_probe_and_failed_rebind_stays_blocked() {
        assert!(!requires_rebind(false, 7, Some(7)));
        assert!(!requires_rebind(false, 7, None));
        let blocked = requires_rebind(false, 7, Some(8));
        assert!(blocked && requires_rebind(blocked, 7, None));
        assert!(requires_rebind(blocked, 7, Some(7)));
        assert!(!requires_rebind(false, 8, Some(8)));
    }

    #[test]
    fn reject_truncated_or_overflowing_capture() {
        let valid_layout = |f: &v2_vision::Frame| crate::frame_ring::fresh_capture(f, None, None, Instant::now());
        let mut f = v2_vision::Frame { w: 2, h: 2, stride: 12, bgra: vec![0; 24], dbg: String::new() };
        assert!(valid_layout(&f));
        f.bgra.pop();
        assert!(!valid_layout(&f));
        f.w = u32::MAX;
        assert!(!valid_layout(&f));
    }

    #[test]
    fn transient_poll_errors_share_the_original_first_frame_deadline() {
        let mut polls = 0;
        require_usable_frame(Duration::from_secs(1), || false, |_| {
            polls += 1;
            match polls {
                1 => Err(io::ErrorKind::TimedOut.into()),
                2 => Err(io::ErrorKind::WouldBlock.into()),
                3 => Ok(Some(false)),
                _ => Ok(Some(true)),
            }
        }).unwrap();
        assert_eq!(polls, 4);
        let err = require_usable_frame(Duration::from_millis(25), || false,
            |_| Err(io::ErrorKind::WouldBlock.into())).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn late_or_cancelled_usable_frame_is_not_a_recovery() {
        let late = require_usable_frame(Duration::from_millis(5), || false, |_| {
            thread::sleep(Duration::from_millis(12));
            Ok(Some(true))
        });
        assert_eq!(late.unwrap_err().kind(), io::ErrorKind::TimedOut);
        let mut calls = 0;
        let cancelled = require_usable_frame(Duration::from_secs(1),
            || { calls += 1; calls > 1 }, |_| Ok(Some(true)));
        assert_eq!(cancelled.unwrap_err().kind(), io::ErrorKind::Interrupted);
    }

    #[test]
    fn opening_without_a_frame_is_not_success() {
        let result = require_usable_frame(Duration::from_millis(20), || false, |_| Ok(None));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn black_frames_are_rejected_but_a_later_usable_frame_passes() {
        let black = require_usable_frame(Duration::from_millis(20), || false, |_| Ok(Some(false)));
        assert!(black.unwrap_err().to_string().contains("黑屏"));
        let mut frames = [Some(false), None, Some(true)].into_iter();
        assert!(require_usable_frame(
            Duration::from_secs(1),
            || false,
            |_| Ok(frames.next().unwrap())
        )
        .is_ok());
    }

    #[test]
    fn cancellation_and_native_failure_do_not_count_as_success() {
        let stopped = require_usable_frame(Duration::from_secs(1), || true, |_| unreachable!());
        assert_eq!(stopped.unwrap_err().kind(), io::ErrorKind::Interrupted);
        let failed = require_usable_frame(
            Duration::from_secs(1),
            || false,
            |_| Err(io::Error::other("capture failed")),
        );
        assert_eq!(failed.unwrap_err().to_string(), "capture failed");
    }

    #[test]
    fn adaptive_backoff_caps_at_30s_and_resets_after_recovery() {
        let mut p = RetryPolicy::default();
        let t0 = Instant::now();
        p.begin(t0);
        for _ in 0..3 {
            assert_eq!(p.cooldown(), Duration::from_secs(5));
            p.failed();
        }
        assert_eq!(p.cooldown(), Duration::from_secs(10));
        assert!(!p.ready(t0 + Duration::from_secs(9)));
        assert!(p.ready(t0 + Duration::from_secs(10)));

        p.failed();
        assert_eq!(p.cooldown(), Duration::from_secs(20));
        p.failed();
        assert_eq!(p.cooldown(), Duration::from_secs(30));
        p.failed();
        assert_eq!(p.cooldown(), Duration::from_secs(30));

        p.recovered();
        assert_eq!(p.cooldown(), Duration::from_secs(5));
    }
}
