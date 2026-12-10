//! Bounded capture recovery policy. Opening a backend is not a frame test.
use std::{
    io, thread,
    time::{Duration, Instant},
};

pub(super) fn candidate(current: &str, black: bool, failure: usize) -> &'static str {
    let order = match (current, black) {
        ("wgc", true) => ["gdi", "dxgi", "wgc"],
        ("wgc", false) => ["dxgi", "gdi", "wgc"],
        ("dxgi", _) => ["wgc", "gdi", "dxgi"],
        ("gdi", _) => ["wgc", "dxgi", "gdi"],
        _ => ["wgc", "dxgi", "gdi"],
    };
    order[failure % order.len()]
}

pub(super) fn require_usable_frame(
    budget: Duration,
    mut cancelled: impl FnMut() -> bool,
    mut poll: impl FnMut(u32) -> io::Result<Option<bool>>,
) -> io::Result<()> {
    let deadline = Instant::now() + budget;
    let mut received_unusable = false;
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
        match poll(remaining.as_millis().clamp(1, 120) as u32)? {
            Some(true) if !cancelled() => return Ok(()),
            Some(_) => received_unusable = true,
            None => {}
        }
        // Some backends immediately return None. Do not spin a CPU core.
        let sleep = Duration::from_millis(16)
            .saturating_sub(started.elapsed())
            .min(deadline.saturating_duration_since(Instant::now()));
        if !sleep.is_zero() {
            thread::sleep(sleep);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_frame_rotates_away_from_the_current_backend() {
        assert_eq!(
            (0..3)
                .map(|i| candidate("wgc", false, i))
                .collect::<Vec<_>>(),
            ["dxgi", "gdi", "wgc"]
        );
        assert_eq!(candidate("wgc", true, 0), "gdi");
        assert_eq!(candidate("gdi", false, 0), "wgc");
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
}
