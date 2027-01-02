use super::*;

/// Require newly captured, complete canvas evidence, not merely a matching
/// Win32 rectangle. The backend black veto applies to the exact same frame.
#[cfg(target_os = "windows")]
pub(in crate::bot_host) fn verify_resize_render(
    capturer: &mut dyn v2_vision::Capturer,
    target: (i32, i32),
    budget: Duration,
    expected_pitch: Option<bool>,
    cancelled: impl FnMut() -> bool,
    geometry_valid: impl FnMut() -> bool,
) -> Result<(), String> {
    verify_resize_render_with_loading(capturer, target, budget, budget, expected_pitch, cancelled, geometry_valid)
}

/// Foreground yield may coincide with the next-match loading animation.
/// Grant additional bounded time only after a real loading indicator.
#[cfg(target_os = "windows")]
pub(in crate::bot_host) fn verify_resize_render_with_loading(
    capturer: &mut dyn v2_vision::Capturer,
    target: (i32, i32),
    budget: Duration,
    loading_budget: Duration,
    expected_pitch: Option<bool>,
    mut cancelled: impl FnMut() -> bool,
    mut geometry_valid: impl FnMut() -> bool,
) -> Result<(), String> {
    let started = Instant::now();
    let mut deadline = started + budget;
    capturer.discard_frames_before(started);
    let mut last_health = None;
    let mut previous_native = None;
    let mut consecutive = 0u8;
    while Instant::now() < deadline && !cancelled() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let timeout = remaining.as_millis().clamp(1, 120) as u32;
        let (frame, black) = match capturer.next_frame_with_quality(timeout) {
            Ok(Some(value)) => value,
            Ok(None) | Err(_) => {
                thread::sleep(Duration::from_millis(20));
                continue;
            }
        };
        let stamp = capturer.last_capture_stamp();
        let fresh = frame_ring::fresh_capture(&frame, stamp, previous_native, Instant::now())
            && stamp.is_none_or(|s| s.at >= started)
            && capturer.input_evidence_at().is_none_or(|at| at >= started
                && Instant::now().checked_duration_since(at).is_some_and(|age| age <= Duration::from_secs(5)));
        if !fresh {
            capturer.recycle(frame.bgra);
            continue;
        }
        if let Some(stamp) = stamp.filter(|s| s.source == v2_vision::FrameCaptureSource::Native) {
            previous_native = Some(stamp.at);
        }
        let health = if black {
            capture_recovery::RenderHealth::Black
        } else {
            capture_recovery::analyze_frame_render_completeness(
                &frame.bgra, frame.w, frame.h, frame.stride,
                (capturer.backend_name() == "wgc").then_some(target),
            )
        };
        let loading = v2_bot::probes::verified_corner_loading_ring(&frame);
        if loading { deadline = deadline.max(started + loading_budget); }
        let unsafe_phase = loading
            || expected_pitch.is_some_and(|pitch| frame_looks_like_live_pitch(&frame) != pitch);
        capturer.recycle(frame.bgra);
        last_health = Some(health);
        if health == capture_recovery::RenderHealth::Complete && !unsafe_phase && geometry_valid() {
            consecutive += 1;
            if consecutive >= 2 && !cancelled() && Instant::now() < deadline {
                return Ok(());
            }
        } else {
            consecutive = 0;
        }
        thread::sleep(Duration::from_millis(25));
    }
    if cancelled() {
        return Err("窗口画面核验已取消".into());
    }
    match last_health {
        Some(capture_recovery::RenderHealth::TopLeftCropped { active_w_ratio, active_h_ratio }) => {
            Err(format!(
                "检测到画面疑似左上角裁切（有效区约 {:.0}%×{:.0}%）",
                active_w_ratio * 100.0,
                active_h_ratio * 100.0
            ))
        }
        Some(capture_recovery::RenderHealth::Black) => Err("窗口持续黑屏或有效画面不足".into()),
        Some(capture_recovery::RenderHealth::InvalidGeometry) => Err("窗口帧尺寸与目标客户区不一致".into()),
        _ => Err("未在时限内收到完整稳定画面".into()),
    }
}

/// After restoring the original window size on session end, inspect fresh
/// frames for a stuck top-left DXGI swapchain crop (e.g. 1280×720 inside a
/// 2560×1440 borderless window). Only nudges after two consecutive cropped
/// frames, and never disturbs black loading screens or closed windows.
#[cfg(target_os = "windows")]
pub(in crate::bot_host) fn verify_restored_window_canvas(
    capturer: &mut dyn v2_vision::Capturer,
    expected_client: (i32, i32),
    max_nudges: usize,
    per_attempt_budget: Duration,
    mut window_alive: impl FnMut() -> bool,
    mut nudge: impl FnMut() -> Result<(), String>,
) -> Result<usize, String> {
    for attempt in 0..=max_nudges {
        capturer.discard_frames_before(Instant::now());
        let mut cropped_streak = 0usize;
        let deadline = Instant::now() + per_attempt_budget;
        let mut nudged = false;
        while Instant::now() < deadline {
            if !window_alive() {
                return Ok(attempt);
            }
            let frame = match capturer.next_frame(80) {
                Ok(Some(f)) => f,
                Ok(None) => {
                    thread::sleep(Duration::from_millis(25));
                    continue;
                }
                Err(_) => return Ok(attempt),
            };
            let health = capture_recovery::analyze_frame_render_completeness(
                &frame.bgra,
                frame.w,
                frame.h,
                frame.stride,
                Some(expected_client),
            );
            capturer.recycle(frame.bgra);
            match health {
                capture_recovery::RenderHealth::Complete => return Ok(attempt),
                capture_recovery::RenderHealth::TopLeftCropped {
                    active_w_ratio,
                    active_h_ratio,
                } => {
                    cropped_streak += 1;
                    if cropped_streak >= 2 {
                        if attempt < max_nudges {
                            nudge()?;
                            nudged = true;
                            break;
                        }
                        return Err(format!(
                            "恢复后画面仍停留在左上角裁切（约 {:.0}%×{:.0}%）",
                            active_w_ratio * 100.0,
                            active_h_ratio * 100.0
                        ));
                    }
                }
                capture_recovery::RenderHealth::Black
                | capture_recovery::RenderHealth::InvalidGeometry => {
                    cropped_streak = 0;
                }
            }
            thread::sleep(Duration::from_millis(25));
        }
        if !nudged {
            return Ok(attempt);
        }
    }
    Ok(max_nudges)
}

/// Parking preserves the client dimensions but moving the window can still
/// upset the render surface. Verify new complete frames after parking before
/// allowing gameplay input. Roll back immediately on a failed/cancelled check.
#[cfg(target_os = "windows")]
pub(in crate::bot_host) fn park_and_verify(
    capturer: &mut dyn v2_vision::Capturer,
    hwnd: isize,
    data_dir: &Path,
    target: parker::ParkTarget,
    interval: Duration,
    mut cancelled: impl FnMut() -> bool,
) -> Result<parker::Parker, String> {
    let size = client_size_of(hwnd).ok_or("停靠前无法核实游戏客户区")?;
    let pid = crate::window720::window_pid(hwnd);
    if pid == 0 || cancelled() {
        return Err("游戏窗口状态已变化，暂不启用停靠".into());
    }
    let mut parked = parker::Parker::start_with_options(hwnd, data_dir, target, interval)?;
    let verified = verify_resize_render(
        capturer, size, Duration::from_millis(2500), None,
        || cancelled()
            || crate::window720::window_pid(hwnd) != pid,
        || crate::window720::window_pid(hwnd) == pid && client_size_of(hwnd) == Some(size),
    );
    if let Err(error) = verified {
        let restored = parked.stop_checked();
        return Err(if restored {
            format!("停靠后画面未核实：{error}；已解除停靠")
        } else {
            format!("停靠后画面未核实：{error}；解除停靠也未核实，保留恢复记录")
        });
    }
    Ok(parked)
}

/// A window resize may synchronously wait for Win32/GPU; refreshing in its
/// own polling loop is insufficient if a native call blocks. Only the
/// *neutral* proxy writer is lent to a scoped independent heartbeat helper.
/// The lease is bounded; pause/stop/lost window/ownership stop refreshing.
#[cfg(target_os = "windows")]
pub(super) fn with_resize_pad_keepalive<T>(
    pad: &mut WorkerPad,
    hwnd: isize,
    stop: &AtomicBool,
    pause: &AtomicBool,
    operation: impl FnOnce() -> T,
) -> T {
    match pad {
        WorkerPad::Proxy(writer) => {
            let owner = std::process::id();
            // An expired/replaced writer must not even submit a neutral
            // state to somebody else's shared mapping.
            if !writer.is_owned(owner) {
                return operation();
            }
            let _ = writer.publish(&v2_input::PadState::neutral());
            let pid = crate::window720::window_pid(hwnd);
            let deadline = Instant::now() + Duration::from_secs(10);
            // Refresh once before starting the native operation.
            if writer.is_owned(owner) && !stop.load(Ordering::Acquire) && !pause.load(Ordering::Acquire) {
                writer.heartbeat(v2_input::shm::tick_ms());
            }
            capture_recovery::with_resize_keepalive(
                || {
                    if !writer.is_owned(owner) {
                        return false;
                    }
                    if stop.load(Ordering::Acquire) {
                        writer.panic_release();
                        return false;
                    }
                    if pause.load(Ordering::Acquire) || pid == 0
                        || crate::window720::window_pid(hwnd) != pid || Instant::now() >= deadline
                    {
                        return false;
                    }
                    writer.heartbeat(v2_input::shm::tick_ms());
                    true
                },
                operation,
            )
        }
        // VIIPER has no proxy heartbeat lease. Still release input first;
        // keep its normal connection/watchdog checks on their owning thread.
        WorkerPad::Viiper(v) => {
            v.publish(&v2_input::PadState::neutral());
            operation()
        }
    }
}

/// Only proceed to a different capture/backend or parking target after
/// the original window actually returned. Failure preserves the journal.
#[cfg(target_os = "windows")]
pub(in crate::bot_host) fn stop_parking_checked(
    slot: &mut Option<parker::Parker>, state: &Arc<Mutex<HostState>>, cause: &str,
) -> bool {
    match stop_parking_checked_with_cancel(slot, state, cause, || false) {
        Ok(()) => true,
        Err(detail) => {
            let message = format!("[窗口恢复] 停靠恢复：{cause}，未核实：{detail}");
            let mut st = lock(state);
            st.note_error(message.clone());
            st.note_stop_reason(message);
            false
        }
    }
}

#[cfg(target_os = "windows")]
pub(in crate::bot_host) fn stop_parking_checked_with_cancel(
    slot: &mut Option<parker::Parker>, state: &Arc<Mutex<HostState>>, cause: &str,
    cancelled: impl Fn() -> bool,
) -> Result<(), String> {
    let Some(parked) = slot.as_mut() else { return Ok(()); };
    match parked.stop_checked_with_cancel(&cancelled) {
        Ok(()) => {
            // Only drop after verification AND durable record cleanup.
            *slot = None;
            lock(state).push_log("info", format!("[窗口恢复] 停靠恢复：{cause}，已核验解除后台停靠（或原窗口已关闭）"));
            Ok(())
        }
        Err(detail) => {
            if cancelled() { return Err(detail); }
            let message = format!("[窗口恢复] 停靠恢复：{cause}，停靠恢复未核实，已保留恢复记录：{detail}");
            lock(state).push_log("warn", message);
            Err(detail)
        }
    }
}

/// Lightweight pixel-only pitch check for the startup probe (before Vision/OCR loads).
/// Green frames require a longer stability check before switching dimensions.
#[cfg(target_os = "windows")]
pub(super) fn frame_looks_like_live_pitch(frame: &v2_vision::Frame) -> bool {
    if frame.w == 0 || frame.h == 0 || frame.stride < frame.w * 4 {
        return false;
    }
    let (mut green, mut total) = (0usize, 0usize);
    let y0 = frame.h / 4;
    let y1 = (frame.h * 3) / 4;
    let x0 = frame.w / 6;
    let x1 = (frame.w * 5) / 6;
    let sy = ((y1 - y0) / 12).max(1);
    let sx = ((x1 - x0) / 16).max(1);
    let mut y = y0;
    while y < y1 {
        let row = y as usize * frame.stride as usize;
        let mut x = x0;
        while x < x1 {
            let i = row + x as usize * 4;
            if i + 2 < frame.bgra.len() {
                let (b, g, r) = (frame.bgra[i], frame.bgra[i + 1], frame.bgra[i + 2]);
                if g >= 85 && g > r.saturating_add(18) && g > b.saturating_add(18) {
                    green += 1;
                }
                total += 1;
            }
            x += sx;
        }
        y += sy;
    }
    total > 0 && green * 10 >= total * 3
}

