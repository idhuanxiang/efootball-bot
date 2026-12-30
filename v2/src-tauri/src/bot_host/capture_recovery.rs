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

fn same_capture_identity(expected: (isize, u32), actual: (isize, u32)) -> bool {
    expected.0 != 0 && expected.1 != 0 && expected == actual
}

#[cfg(target_os = "windows")]
pub(super) fn capture_identity_matches(hwnd: isize, pid: u32) -> bool {
    same_capture_identity((hwnd, pid), (hwnd, crate::window720::window_pid(hwnd)))
}

#[test]
fn reused_window_handle_with_new_pid_is_not_a_valid_target() {
    assert!(same_capture_identity((7, 11), (7, 11)));
    assert!(!same_capture_identity((7, 11), (7, 12)));
    assert!(!same_capture_identity((7, 11), (7, 0)));
    assert!(!same_capture_identity((7, 11), (8, 11)));
    assert!(!same_capture_identity((7, 0), (7, 0)));
}

pub(super) fn resize_page_eligible(page: v2_bot::match_brain::PageKind) -> bool {
    use v2_bot::match_brain::PageKind::*;
    matches!(page, TitleScreen | MainMenu | MatchHub | LeaguePage | PointsPage | DifficultyPage | ItemList | FullTime)
}

pub(super) fn ready_to_resize(sample: &mut ResizeSample, seq: u64, page: v2_bot::match_brain::PageKind, size: Option<(i32, i32)>) -> bool {
    let size = size.filter(|&(w,h)| w > 100 && h > 100);
    if let Some((previous, _)) = *sample {
        if seq < previous {
            // Rebinding clears the sample explicitly. An older observation
            // from this session must never promote a cached size to ready.
            *sample = Some((previous, None));
            return false;
        }
    }
    let valid = seq != 0 && resize_page_eligible(page);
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

/// Opening a backend only establishes the connection. Before handing it
/// to the controller, check two independent, complete live frames of
/// the exact known game window, not one black-free image.
#[cfg(target_os = "windows")]
pub(super) fn validate_session(
    mut session: Box<dyn v2_vision::Capturer>,
    budget: Duration,
    hwnd: isize,
    pid: u32,
    mut cancelled: impl FnMut() -> bool,
) -> io::Result<Box<dyn v2_vision::Capturer>> {
    if !capture_identity_matches(hwnd, pid) || crate::window720::verified_capture_window(hwnd).is_none() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "捕获前游戏窗口身份核验失败"));
    }
    let started = Instant::now();
    session.discard_frames_before(started);
    let mut previous_stamp = None;
    let mut previous_client = None;
    require_two_usable_frames(budget, &mut cancelled, |timeout| {
        if !capture_identity_matches(hwnd, pid) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "取帧前游戏窗口身份已变化"));
        }
        let Some((frame, black)) = session.next_frame_with_quality(timeout)? else {
            return Ok(None);
        };
        let now = Instant::now();
        let stamp = session.last_capture_stamp();
        let fresh = crate::frame_ring::fresh_capture(&frame, stamp, previous_stamp, now)
            && stamp.is_none_or(|s| s.at >= started && previous_stamp.is_none_or(|p| s.at > p))
            && session.input_evidence_at().is_none_or(|at| now.checked_duration_since(at)
                .is_some_and(|age| at >= started && age <= Duration::from_secs(5)));
        if let Some(s) = stamp.filter(|_| fresh) { previous_stamp = Some(s.at); }
        let size = super::worker_restart::client_size_of(hwnd).filter(|&(w,h)| w > 100 && h > 100);
        let stable_geometry = previous_client.is_none_or(|before| Some(before) == size);
        previous_client = size;
        let complete = !black && size.is_some() && stable_geometry && fresh
            && analyze_frame_render_completeness(
                &frame.bgra, frame.w, frame.h, frame.stride,
                if session.backend_name() == "wgc" { size } else { None },
            ) == RenderHealth::Complete
            && !v2_bot::probes::verified_corner_loading_ring(&frame);
        session.recycle(frame.bgra);
        if !capture_identity_matches(hwnd, pid) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "首帧返回后游戏窗口身份已变化"));
        }
        Ok(Some(complete))
    })?;
    if !capture_identity_matches(hwnd, pid) || crate::window720::verified_capture_window(hwnd).is_none() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "恢复操作前游戏窗口身份核验失败"));
    }
    Ok(session)
}

fn require_two_usable_frames(
    budget: Duration,
    cancelled: impl FnMut() -> bool,
    mut poll: impl FnMut(u32) -> io::Result<Option<bool>>,
) -> io::Result<()> {
    let mut consecutive = 0u8;
    require_usable_frame(budget, cancelled, |timeout| {
        Ok(match poll(timeout)? {
            Some(true) => {
                consecutive += 1;
                Some(consecutive >= 2)
            }
            Some(false) => { consecutive = 0; Some(false) }
            None => None,
        })
    })
}

#[test]
fn recovery_requires_two_good_frames_and_invalid_frame_resets_evidence() {
    let mut polls = 0;
    let mut frames = [true, false, true, true].into_iter();
    require_two_usable_frames(Duration::from_secs(1), || false, |_| {
        polls += 1;
        Ok(frames.next())
    }).unwrap();
    assert_eq!(polls, 4);
}

#[test]
fn identity_lost_between_validation_frames_is_not_recovery() {
    let mut polls = 0;
    let failure = require_two_usable_frames(Duration::from_secs(1), || false, |_| {
        polls += 1;
        if polls == 1 { Ok(Some(true)) } else { Err(io::ErrorKind::NotFound.into()) }
    });
    assert_eq!(failure.unwrap_err().kind(), io::ErrorKind::NotFound);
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

    #[test]
    fn render_completeness_detects_top_left_crop_and_preserves_modals_and_letterbox() {
        let make_canvas = |w: u32, h: u32| vec![0u8; (w * h * 4) as usize];
        let fill_rect = |buf: &mut [u8], w: u32, x0: u32, y0: u32, x1: u32, y1: u32, v: u8| {
            for y in y0..y1 {
                for x in x0..x1 {
                    let idx = ((y * w + x) * 4) as usize;
                    buf[idx] = v;
                    buf[idx + 1] = v;
                    buf[idx + 2] = v;
                    buf[idx + 3] = 255;
                }
            }
        };

        // Full rendered frame -> Complete.
        let (w, h) = (320u32, 180u32);
        let mut full = make_canvas(w, h);
        fill_rect(&mut full, w, 0, 0, w, h, 80);
        assert_eq!(
            analyze_frame_render_completeness(&full, w, h, w * 4, Some((320, 180))),
            RenderHealth::Complete
        );

        // Pure black loading frame -> Black.
        let black = make_canvas(w, h);
        assert_eq!(
            analyze_frame_render_completeness(&black, w, h, w * 4, Some((320, 180))),
            RenderHealth::Black
        );

        // Mismatched client rect -> InvalidGeometry.
        assert_eq!(
            analyze_frame_render_completeness(&full, w, h, w * 4, Some((640, 360))),
            RenderHealth::InvalidGeometry
        );

        // 1280x720-in-2560x1440 top-left crop (top-left quadrant only, rest pure black) -> TopLeftCropped.
        let mut cropped = make_canvas(w, h);
        fill_rect(&mut cropped, w, 0, 0, w / 2, h / 2, 120);
        assert!(matches!(
            analyze_frame_render_completeness(&cropped, w, h, w * 4, Some((320, 180))),
            RenderHealth::TopLeftCropped { .. }
        ));

        // Adjacent native presets (including ~86% active) are still crops.
        for (canvas, active) in [((1600, 900), (1280, 720)), ((1920, 1080), (1600, 900)), ((2240, 1260), (1920, 1080))] {
            let (cw, ch) = canvas;
            let mut crop = make_canvas(cw, ch);
            fill_rect(&mut crop, cw, 0, 0, active.0, active.1, 120);
            assert!(matches!(
                analyze_frame_render_completeness(&crop, cw, ch, cw * 4, Some((cw as i32, ch as i32))),
                RenderHealth::TopLeftCropped { .. }
            ), "{canvas:?} / {active:?}");
        }
        for gray in [5, 6, 7, 10, 12] {
            let mut dark = make_canvas(w, h);
            fill_rect(&mut dark, w, 0, 0, w, h, gray);
            assert_eq!(analyze_frame_render_completeness(&dark, w, h, w * 4, Some((w as i32, h as i32))), RenderHealth::Black);
        }

        // Centered modal dialog on black background -> Complete (NOT top-left cropped).
        let mut modal = make_canvas(w, h);
        fill_rect(&mut modal, w, w / 4, h / 4, (w * 3) / 4, (h * 3) / 4, 180);
        assert_eq!(
            analyze_frame_render_completeness(&modal, w, h, w * 4, Some((320, 180))),
            RenderHealth::Complete
        );

        // Symmetric top/bottom letterbox bars -> Complete.
        let mut letterbox = make_canvas(w, h);
        fill_rect(&mut letterbox, w, 0, h / 8, w, (h * 7) / 8, 90);
        assert_eq!(
            analyze_frame_render_completeness(&letterbox, w, h, w * 4, Some((320, 180))),
            RenderHealth::Complete
        );
    }

    #[test]
    fn startup_window_tracker_reuses_matched_switches_native_and_defers_in_match() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);

        // Already matching target + framed + 2 complete frames -> ReuseAlreadyMatched.
        let mon_2k = Some(((2560, 1440), (2560, 1392)));
        let mut reuse = StartupWindowTracker::new(100, 200, (1280, 720), t0);
        assert_eq!(
            reuse.observe(100, 200, (1280, 720), true, mon_2k, RenderHealth::Complete, false, false, at(0)),
            StartupWindowAction::WaitBounded
        );
        assert_eq!(
            reuse.observe(100, 200, (1280, 720), true, mon_2k, RenderHealth::Complete, false, false, at(50)),
            StartupWindowAction::ReuseAlreadyMatched
        );

        // Native 2560x1440 + 2 complete frames -> immediate SwitchNow (no fixed sleep!).
        let mut native = StartupWindowTracker::new(100, 200, (1280, 720), t0);
        assert_eq!(
            native.observe(100, 200, (2560, 1440), false, mon_2k, RenderHealth::Complete, false, false, at(0)),
            StartupWindowAction::WaitBounded
        );
        assert_eq!(
            native.observe(100, 200, (2560, 1440), false, mon_2k, RenderHealth::Complete, false, false, at(40)),
            StartupWindowAction::SwitchNow
        );

        // A single pitch frame cannot inherit stability from the previous menu.
        assert_eq!(
            native.observe(100, 200, (2560, 1440), false, mon_2k, RenderHealth::Complete, true, false, at(80)),
            StartupWindowAction::DeferInMatch
        );

        // Cropped / Black resets stability and times out cleanly after 15s.
        let mut stuck = StartupWindowTracker::new(100, 200, (1280, 720), t0);
        assert_eq!(
            stuck.observe(100, 200, (2560, 1440), false, mon_2k, RenderHealth::TopLeftCropped { active_w_ratio: 0.5, active_h_ratio: 0.5 }, false, false, at(1000)),
            StartupWindowAction::WaitBounded
        );
        assert!(matches!(
            stuck.observe(100, 200, (2560, 1440), false, mon_2k, RenderHealth::Black, false, false, at(15_000)),
            StartupWindowAction::GiveUpKeepCurrent(_)
        ));

        // PID/HWND mismatch resets stability.
        let mut mismatch = StartupWindowTracker::new(100, 200, (1280, 720), t0);
        mismatch.observe(100, 200, (2560, 1440), false, mon_2k, RenderHealth::Complete, false, false, at(0));
        assert_eq!(
            mismatch.observe(100, 999, (2560, 1440), false, mon_2k, RenderHealth::Complete, false, false, at(50)),
            StartupWindowAction::WaitBounded
        );
        assert_eq!(
            mismatch.observe(100, 200, (2560, 1440), false, mon_2k, RenderHealth::Complete, false, false, at(100)),
            StartupWindowAction::WaitBounded
        );
        assert_eq!(
            mismatch.observe(100, 200, (2560, 1440), false, mon_2k, RenderHealth::Complete, false, false, at(150)),
            StartupWindowAction::SwitchNow
        );
    }

    #[test]
    fn resize_budget_ignores_match_and_pause_then_restarts_on_eligible_page() {
        let now = Instant::now();
        let at = |sec| now + Duration::from_secs(sec);
        let mut budget = ResizeWaitBudget::new(now);
        assert!(!budget.expired(at(14), false));
        assert!(!budget.expired(at(16), true));
        assert!(!budget.expired(at(100), true));
        assert!(!budget.expired(at(101), false));
        assert!(!budget.expired(at(115), false));
        assert!(budget.expired(at(116), false));
        // Rebind is a newly established window, not the old 116s timer.
        let mut rebound = ResizeWaitBudget::new(at(116));
        assert!(!rebound.expired(at(117), false));
    }

    #[test]
    fn neutral_resize_keepalive_ticks_while_operation_blocks_and_joins() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let ticks = AtomicUsize::new(0);
        with_resize_keepalive(|| {
            ticks.fetch_add(1, Ordering::Relaxed);
            true
        }, || {
            let deadline = Instant::now() + Duration::from_secs(2);
            while ticks.load(Ordering::Relaxed) < 3 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(25));
            }
            assert!(ticks.load(Ordering::Relaxed) >= 3);
        });
        let done = ticks.load(Ordering::Relaxed);
        assert!(done >= 3);
    }

    #[test]
    fn non_2k_borderless_monitors_and_work_areas_switch_immediately_and_keep_ultrawide_safe() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);

        // Full monitor & taskbar work-area sizes across common non-2560x1440 PCs.
        let cases = [
            ((1920, 1080), (1920, 1040), (1920, 1080)),
            ((1920, 1080), (1920, 1040), (1920, 1040)),
            ((1366, 768), (1366, 728), (1366, 768)),
            ((1920, 1200), (1920, 1152), (1920, 1200)),
            ((2560, 1600), (2560, 1540), (2560, 1600)),
            ((2560, 1600), (2560, 1540), (2560, 1540)),
            ((3440, 1440), (3440, 1392), (3440, 1440)),
        ];
        for (monitor, work, client) in cases {
            let mut tr = StartupWindowTracker::new(10, 20, (1280, 720), t0);
            assert_eq!(
                tr.observe(10, 20, client, false, Some((monitor, work)), RenderHealth::Complete, false, false, at(0)),
                StartupWindowAction::WaitBounded,
                "case {client:?}"
            );
            assert_eq!(
                tr.observe(10, 20, client, false, Some((monitor, work)), RenderHealth::Complete, false, false, at(40)),
                StartupWindowAction::SwitchNow,
                "case {client:?}"
            );
        }

        // Transient small boot window on a 16:10 monitor must keep waiting.
        let mut boot = StartupWindowTracker::new(10, 20, (1280, 720), t0);
        boot.observe(10, 20, (640, 360), false, Some(((2560, 1600), (2560, 1540))), RenderHealth::Complete, false, false, at(0));
        assert_eq!(
            boot.observe(10, 20, (640, 360), false, Some(((2560, 1600), (2560, 1540))), RenderHealth::Complete, false, false, at(40)),
            StartupWindowAction::WaitBounded
        );

        // Ultrawide 21:9 pillarbox (black left/right bars) & 16:10 letterbox (top/bottom bars) are Complete.
        let make = |w: u32, h: u32, x0: u32, y0: u32, x1: u32, y1: u32| {
            let mut buf = vec![0u8; (w * h * 4) as usize];
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = ((y * w + x) * 4) as usize;
                    buf[i] = 90;
                    buf[i + 1] = 90;
                    buf[i + 2] = 90;
                    buf[i + 3] = 255;
                }
            }
            buf
        };
        let pillar = make(344, 144, 44, 0, 300, 144);
        assert_eq!(analyze_frame_render_completeness(&pillar, 344, 144, 344 * 4, Some((344, 144))), RenderHealth::Complete);
        let letter16x10 = make(256, 160, 0, 8, 256, 152);
        assert_eq!(analyze_frame_render_completeness(&letter16x10, 256, 160, 256 * 4, Some((256, 160))), RenderHealth::Complete);
    }
}

/// Render completeness health for a captured BGRA frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum RenderHealth {
    Complete,
    Black,
    TopLeftCropped { active_w_ratio: f32, active_h_ratio: f32 },
    InvalidGeometry,
}

/// Inspect a BGRA frame using a coarse 48×27 grid to detect pure black frames,
/// mismatched client geometry, and broken top-left swapchain crops (while
/// allowing centered black-background modals and symmetric letterbox bars).
pub(crate) fn analyze_frame_render_completeness(
    bgra: &[u8],
    w: u32,
    h: u32,
    stride: u32,
    expected_client: Option<(i32, i32)>,
) -> RenderHealth {
    if w == 0 || h == 0
        || w.checked_mul(4).is_none_or(|row| row > stride)
        || (stride as usize).checked_mul(h as usize).is_none_or(|len| len > bgra.len())
    {
        return RenderHealth::InvalidGeometry;
    }
    if let Some((ew, eh)) = expected_client {
        if ew <= 0 || eh <= 0 || (w as i32 - ew).abs() > 8 || (h as i32 - eh).abs() > 8 {
            return RenderHealth::InvalidGeometry;
        }
    }
    const COLS: usize = 48;
    const ROWS: usize = 27;
    let mut total = 0usize;
    let mut near_black = 0usize;
    let mut non_black = 0usize;
    let mut interior_non_black = 0usize;
    let mut min_c = COLS;
    let mut max_c = 0usize;
    let mut min_r = ROWS;
    let mut max_r = 0usize;
    let mut tl_active = 0usize;
    let mut tl_total = 0usize;
    let mut black_by_col = [0usize; COLS];
    let mut black_by_row = [0usize; ROWS];

    for (r, row_black) in black_by_row.iter_mut().enumerate() {
        let y = ((r as u64 * h as u64) / ROWS as u64).min(h as u64 - 1) as usize;
        for (c, col_black) in black_by_col.iter_mut().enumerate() {
            let x = ((c as u64 * w as u64) / COLS as u64).min(w as u64 - 1) as usize;
            let idx = y * stride as usize + x * 4;
            let luma = (u32::from(bgra[idx]) * 114
                + u32::from(bgra[idx + 1]) * 587
                + u32::from(bgra[idx + 2]) * 299)
                / 1000;
            total += 1;
            // Same dark-pixel boundary as Frame::mostly_black. A separate
            // backend quality veto is applied to the actual captured frame.
            let is_black = bgra[idx..idx + 3].iter().all(|&v| v < 8);
            if is_black {
                near_black += 1;
                *col_black += 1;
                *row_black += 1;
            } else if luma > 12 {
                non_black += 1;
                if c > 0 && c + 1 < COLS && r > 0 && r + 1 < ROWS {
                    interior_non_black += 1;
                }
                min_c = min_c.min(c);
                max_c = max_c.max(c);
                min_r = min_r.min(r);
                max_r = max_r.max(r);
            }
            if c < COLS / 2 && r < ROWS / 2 {
                tl_total += 1;
                if luma > 12 {
                    tl_active += 1;
                }
            }

        }
    }
    // A uniformly dim frame without an effective content sample is not proof
    // of a rendered canvas, even when the near-black fraction is below 99%.
    // A thin capture indicator around an otherwise black canvas is not
    // evidence that the game rendered. Require at least one effective
    // interior sample, without classifying a normal colored border as bad.
    if total == 0 || non_black == 0 || interior_non_black == 0 || near_black * 100 >= total * 99 {
        return RenderHealth::Black;
    }
    if non_black > 0 {
        let min_x = min_c as f32 / COLS as f32;
        let max_x = (max_c + 1) as f32 / COLS as f32;
        let min_y = min_r as f32 / ROWS as f32;
        let max_y = (max_r + 1) as f32 / ROWS as f32;
        let tl_has_content = tl_total > 0 && tl_active * 100 >= tl_total * 12;
        // Measure the strips beyond the observed active bounds, not fixed
        // outer fifths: a 1920 canvas retaining a 1600 swapchain is ~83%
        // active, and 2240 retaining 1920 is ~86%. Require substantial
        // *two-axis*, almost black strips and a top/left anchored active
        // region; centered modals and symmetric bars are legitimate.
        let right_cols = COLS - (max_c + 1);
        let bottom_rows = ROWS - (max_r + 1);
        let right_black: usize = black_by_col[max_c + 1..].iter().sum();
        let bottom_black: usize = black_by_row[max_r + 1..].iter().sum();
        let right_empty = right_cols >= 3 && right_black * 100 >= right_cols * ROWS * 98;
        let bottom_empty = bottom_rows >= 2 && bottom_black * 100 >= bottom_rows * COLS * 98;
        if tl_has_content && right_empty && bottom_empty && min_x <= 0.05 && min_y <= 0.05 {
            return RenderHealth::TopLeftCropped {
                active_w_ratio: max_x,
                active_h_ratio: max_y,
            };
        }
    }
    RenderHealth::Complete
}

#[test]
fn white_or_dashed_capture_border_does_not_make_black_canvas_ready() {
    let (w, h) = (1280u32, 720u32);
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            if x < 2 || y < 2 || x >= w - 2 || y >= h - 2 {
                let i = ((y * w + x) * 4) as usize;
                pixels[i..i + 3].fill(255);
            }
        }
    }
    assert_eq!(analyze_frame_render_completeness(&pixels, w, h, w * 4, Some((1280, 720))), RenderHealth::Black);
    for y in h / 4..3 * h / 4 {
        for x in w / 4..3 * w / 4 {
            let i = ((y * w + x) * 4) as usize;
            pixels[i..i + 3].fill(160);
        }
    }
    assert_eq!(analyze_frame_render_completeness(&pixels, w, h, w * 4, Some((1280, 720))), RenderHealth::Complete);
}

pub(crate) fn is_native_game_resolution(
    client: (i32, i32),
    monitor_bounds: Option<((i32, i32), (i32, i32))>,
) -> bool {
    const NATIVE_PRESETS: &[(i32, i32)] = &[
        (1280, 720),
        (1600, 900),
        (1920, 1080),
        (2240, 1260),
        (2560, 1440),
        (3840, 2160),
    ];
    let near = |a: (i32, i32), b: (i32, i32)| (a.0 - b.0).abs() <= 4 && (a.1 - b.1).abs() <= 4;
    NATIVE_PRESETS.iter().any(|&p| near(client, p))
        || monitor_bounds.is_some_and(|(full, work)| near(client, full) || near(client, work))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartupWindowAction {
    ReuseAlreadyMatched,
    SwitchNow,
    WaitBounded,
    DeferInMatch,
    GiveUpKeepCurrent(&'static str),
}

/// Only time eligible to attempt a resize counts against its startup budget.
#[derive(Debug)]
pub(super) struct ResizeWaitBudget {
    parking_since: Instant,
    started_at: Instant,
    deferred: bool,
}

#[test]
fn background_parking_is_not_starved_by_deferred_resize_and_respects_controls() {
    use crate::parker::{ParkingLifecycle, ParkingTransition::*};
    let start = Instant::now();
    let mut budget = ResizeWaitBudget::new(start);
    let mut parking = ParkingLifecycle::new(true, false);
    let mut poll = |seconds, enabled| {
        let now = start + Duration::from_secs(seconds);
        assert!(!budget.expired(now, true));
        if budget.parking_due(now) && enabled { parking.rearm(); }
        parking.plan(enabled, false)
    };
    assert_eq!(poll(0, true), None);
    assert_eq!(poll(15, true), TryPark);
    assert_eq!(poll(17, false), None);
    assert_eq!(poll(18, true), TryPark);
    parking.complete();
    assert_eq!(parking.plan(true, true), None);
    assert_eq!(parking.plan(false, true), ShowDisabled);
    assert_eq!(parking.plan(false, false), None);
}

#[test]
fn stable_pitch_startup_requires_independent_geometry_before_switch_or_reuse() {
    let start = Instant::now();
    for (size, framed, expected) in [
        ((1920, 1080), false, StartupWindowAction::SwitchNow),
        ((1280, 720), true, StartupWindowAction::ReuseAlreadyMatched),
    ] {
        let mut tracker = StartupWindowTracker::new(7, 11, (1280, 720), start);
        let mut observe = |ms, pid, health, loading| tracker.observe(
            7, pid, size, framed, None, health, true, loading,
            start + Duration::from_millis(ms),
        );
        for (ms, pid, health, loading) in [
            (0, 11, RenderHealth::Complete, false),
            (70, 11, RenderHealth::Black, false),
            (160, 11, RenderHealth::Complete, false),
            (220, 11, RenderHealth::Complete, true),
            (310, 11, RenderHealth::Complete, false),
            (400, 12, RenderHealth::Complete, false),
            (500, 11, RenderHealth::Complete, false),
            (570, 11, RenderHealth::Complete, false),
        ] {
            assert!(matches!(observe(ms, pid, health, loading),
                StartupWindowAction::WaitBounded | StartupWindowAction::DeferInMatch));
        }
        assert_eq!(observe(650, 11, RenderHealth::Complete, false), expected);
    }
}

#[test]
fn startup_loading_does_not_consume_first_valid_menu_resize_budget() {
    use v2_bot::match_brain::PageKind::*;
    let start = Instant::now();
    let mut budget = ResizeWaitBudget::new(start);
    let mut sample = None;
    for (seconds, page) in [(0, Unknown), (13, Unknown), (19, Unknown), (30, InMatch)] {
        assert!(!resize_page_eligible(page));
        assert!(!budget.expired(start + Duration::from_secs(seconds), !resize_page_eligible(page)));
        assert!(!ready_to_resize(&mut sample, seconds + 1, page, Some((2560, 1440))));
    }
    assert!(!budget.parking_due(start + Duration::from_secs(14)));
    assert!(budget.parking_due(start + Duration::from_secs(30)));
    let menu = start + Duration::from_secs(31);
    assert!(resize_page_eligible(TitleScreen));
    assert!(!budget.expired(menu, false));
    assert!(!ready_to_resize(&mut sample, 32, TitleScreen, Some((2560, 1440))));
    assert!(ready_to_resize(&mut sample, 33, TitleScreen, Some((2560, 1440))));
}

impl ResizeWaitBudget {
    pub(super) fn new(now: Instant) -> Self {
        Self { parking_since: now, started_at: now, deferred: false }
    }

    // Unlike the menu deadline, this does not reset on match/loading frames.
    // The parking path still checks two complete fresh frames before any move.
    pub(super) fn parking_due(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.parking_since) >= StartupWindowTracker::MAX_WAIT
    }

    pub(super) fn expired(&mut self, now: Instant, defer: bool) -> bool {
        if defer || self.deferred {
            // Entering and leaving a match/pause invalidates the old deadline.
            // Give the next eligible menu a fresh budget.
            self.started_at = now;
        }
        self.deferred = defer;
        !defer && now.saturating_duration_since(self.started_at) >= StartupWindowTracker::MAX_WAIT
    }
}

/// Run a bounded neutral keepalive independently of a synchronous window/capture
/// operation. The callback owns the sink exclusively; no concurrent key writes.
/// Dropping the sender on either normal return or panic ends the helper.
#[cfg(any(windows, test))]
pub(super) fn with_resize_keepalive<T>(
    mut pulse: impl FnMut() -> bool + Send,
    operation: impl FnOnce() -> T,
) -> T {
    std::thread::scope(|scope| {
        let (done, wake) = std::sync::mpsc::channel::<()>();
        let keepalive = scope.spawn(move || {
            while pulse() {
                match wake.recv_timeout(Duration::from_millis(200)) {
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    _ => break,
                }
            }
        });
        let result = operation();
        drop(done);
        keepalive.join().expect("resize neutral keepalive panicked");
        result
    })
}

pub(crate) struct StartupWindowTracker {
    expected_hwnd: isize,
    expected_pid: u32,
    target_size: (i32, i32),
    budget: ResizeWaitBudget,
    stable_complete_samples: u8,
    pitch_since: Option<Instant>,
    last_client: Option<(i32, i32)>,
}

impl StartupWindowTracker {
    pub(crate) const MAX_WAIT: Duration = Duration::from_secs(15);

    pub(crate) fn new(expected_hwnd: isize, expected_pid: u32, target_size: (i32, i32), started_at: Instant) -> Self {
        Self {
            expected_hwnd,
            expected_pid,
            target_size,
            budget: ResizeWaitBudget::new(started_at),
            stable_complete_samples: 0,
            pitch_since: None,
            last_client: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn observe(
        &mut self,
        hwnd: isize,
        pid: u32,
        client_size: (i32, i32),
        is_framed: bool,
        monitor_bounds: Option<((i32, i32), (i32, i32))>,
        render_health: RenderHealth,
        in_match: bool,
        loading: bool,
        now: Instant,
    ) -> StartupWindowAction {
        if hwnd == 0 || pid == 0 || hwnd != self.expected_hwnd || pid != self.expected_pid {
            self.stable_complete_samples = 0;
            self.last_client = None;
            return StartupWindowAction::WaitBounded;
        }
        let expired = self.budget.expired(now, in_match);
        if render_health != RenderHealth::Complete || loading || client_size.0 <= 100 || client_size.1 <= 100 {
            self.stable_complete_samples = 0;
            self.last_client = None;
            if expired {
                return StartupWindowAction::GiveUpKeepCurrent("等待完整稳定画面超时，保留当前窗口");
            }
            return StartupWindowAction::WaitBounded;
        }
        if self.last_client == Some(client_size) && self.pitch_since.is_some() == in_match {
            self.stable_complete_samples = self.stable_complete_samples.saturating_add(1);
        } else {
            self.last_client = Some(client_size);
            self.stable_complete_samples = 1;
            self.pitch_since = in_match.then_some(now);
        }
        // Starting automation on an already running match is common. Do not
        // let one green frame (or any prior menu samples) authorize a resize.
        if let Some(since) = self.pitch_since {
            if self.stable_complete_samples < 3
                || now.saturating_duration_since(since) < Duration::from_millis(120)
            {
                return StartupWindowAction::DeferInMatch;
            }
        }
        if self.stable_complete_samples < 2 {
            return StartupWindowAction::WaitBounded;
        }
        if client_size == self.target_size && is_framed {
            return StartupWindowAction::ReuseAlreadyMatched;
        }
        if is_native_game_resolution(client_size, monitor_bounds) {
            return StartupWindowAction::SwitchNow;
        }
        if expired {
            return StartupWindowAction::GiveUpKeepCurrent("窗口尺寸非原生预设且等待超时，保留当前窗口");
        }
        StartupWindowAction::WaitBounded
    }
}
