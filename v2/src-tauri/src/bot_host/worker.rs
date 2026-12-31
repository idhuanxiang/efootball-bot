//! 挂机工作循环（从 `bot_host` 拆出，2026-12-05）。
//!
//! 这里放「会话跑起来之后」的全部执行体：主循环、降级循环（无捕获设备时）、
//! Windows 逐拍 tick、重启游戏编排、场次结束记账、手柄重建、热键轮询。
//!
//! 拆出来的原因与网络命令层相同：`mod.rs` 之前 5000+ 行，命令层与执行层
//! 混在一起，改一个 tick 要在整个文件里翻。这里是纯搬运，行为未变；
//! 子模块可以直接访问父模块 `HostState` 的私有字段（Rust 可见性规则
//! 允许子模块看父模块私有项），所以不需要把 20 多个字段改成 `pub(crate)`。

use super::*;

mod degraded;
mod setup;
#[cfg(all(test, target_os = "windows"))]
mod render_tests;
#[cfg(target_os = "windows")]
mod completion;
#[cfg(target_os = "windows")]
mod runtime_ops;
#[cfg(target_os = "windows")]
mod tick;
#[cfg(target_os = "windows")]
use self::tick::worker_loop_windows_tick;

use self::degraded::worker_loop_degraded;
#[cfg(target_os = "windows")]
use self::setup::should_hide_physical_pads;

use super::worker_helpers::{end_daily_stats, wait_for_daily_stats};
#[cfg(target_os = "windows")]
use super::worker_helpers::{
    apply_finished_match, apply_hotkey_outcome, cleanup_before_terminal_io, format_action_log,
    game_process_gone, poll_hotkey, stop_for_changed_steam_account, GAME_CHECK_INTERVAL,
    GAME_GONE_GRACE,
};

/// worker 循环的共享依赖（打包成结构，避免参数过多；Windows 真机循环
/// 与降级循环共用同一份）。
struct LoopDeps {
    engine: Arc<Mutex<Option<BotEngine>>>,
    state: Arc<Mutex<HostState>>,
    stop: Arc<AtomicBool>,
    data_dir: PathBuf,
    ring: FrameRing,
    notify: Arc<Feed>,
    sampling: SharedSampling,
    diagnostics: Arc<diagnostics::DiagnosticWriter>,
    collection: Option<Arc<collection::Collector>>,
    #[cfg(windows)]
    archive: Option<match_archive::MatchArchive>,
}

/// Require newly captured, complete canvas evidence, not merely a matching
/// Win32 rectangle. The backend black veto applies to the exact same frame.
#[cfg(target_os = "windows")]
pub(super) fn verify_resize_render(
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
pub(super) fn verify_resize_render_with_loading(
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
pub(super) fn verify_restored_window_canvas(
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
pub(super) fn park_and_verify(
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
fn with_resize_pad_keepalive<T>(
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
pub(super) fn stop_parking_checked(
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
pub(super) fn stop_parking_checked_with_cancel(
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
fn frame_looks_like_live_pitch(frame: &v2_vision::Frame) -> bool {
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

/// 后台线程入口：Windows 走真机循环，Linux 走降级循环。
/// 降级循环本身不分平台（Windows 上外设装配失败时也退到它），
/// 只是失败原因不同：Linux 是捕获不可用，Windows 是装配中某步失败。
#[allow(clippy::too_many_arguments)]
pub(super) fn worker_loop(
    engine: Arc<Mutex<Option<BotEngine>>>,
    state: Arc<Mutex<HostState>>,
    stop: Arc<AtomicBool>,
    data_dir: PathBuf,
    ring: FrameRing,
    notify: Arc<Feed>,
    sampling: SharedSampling,
    diagnostics: Arc<diagnostics::DiagnosticWriter>,
    collection: Option<Arc<collection::Collector>>,
    #[cfg(windows)] archive: Option<match_archive::MatchArchive>,
) {
    #[cfg(windows)]
    if collection.is_none() {
        spawn_audio_maintenance(&state, &stop);
    }
    let deps = LoopDeps {
        engine,
        state,
        stop,
        data_dir,
        ring,
        notify,
        sampling,
        diagnostics,
        collection,
        #[cfg(windows)]
        archive,
    };
    #[cfg(target_os = "windows")]
    return worker_loop_windows(deps);
    #[cfg(not(target_os = "windows"))]
    {
        // 先调一次 `open_capturer(0)` 拿到 Linux 上真实的失败原因。
        let reason = {
            let guard = lock(&deps.engine);
            match guard.as_ref() {
                Some(e) => match e.open_capturer(0) {
                    Ok(_) => "捕获器意外可用，但本机无手柄/视觉管线，降级为空转".to_string(),
                    Err(err) => err.to_string(),
                },
                None => return,
            }
        };
        worker_loop_degraded(deps, reason);
    }
}





/// Windows 真机循环的每拍状态（G09/G11/G24/G25/G30 共用的可变状态）。
#[cfg(target_os = "windows")]
pub(super) struct WindowsTickState {
    pub(super) steam_input: Option<crate::steam_rotation::SteamInputSession>,
    pub(super) capturer: frame_ring::TappingCapturer,
    pub(super) stale: Arc<Mutex<StaleTracker>>,
    pub(super) capture_retry: capture_recovery::RetryPolicy,
    pub(super) rebind_required: bool,
    /// 上次提示「重建时找不到游戏窗口」的时刻（每 60s 一条，不刷屏）。
    pub(super) last_hwnd_gone: Option<Instant>,
    /// 游戏进程连续消失的起点（`None` = 在跑）。用进程表判存活，不用
    /// `find_game_window`：后者会排除最小化/屏外停靠的窗口，那两种都是
    /// 合法挂机状态，不能当成游戏关了。
    game_gone_since: Option<Instant>,
    /// 上次查游戏进程的时刻（每秒一次即可，不必每拍枚举进程表）。
    last_game_check: Option<Instant>,
    pub(super) parker: Option<parker::Parker>,
    pub(super) parking_lifecycle: parker::ParkingLifecycle,
    // Drop after Parker so the original placement wins.
    pub(super) window720: crate::window720::Window720,
    pub(super) resize_target: Option<(i32, i32)>,
    pub(super) resize_pending: bool,
    pub(super) resize_wait: capture_recovery::ResizeWaitBudget,
    pub(super) resize_sample: capture_recovery::ResizeSample,
    pub(super) park_after_resize: bool,
    park_interval: Duration,
    /// G-虚拟显示器：本次会话的停靠目标（重停靠时沿用；默认屏外）。
    pub(super) park_target: parker::ParkTarget,
    blind: parker::ParkedBlindWatch,
    /// 盲视触发过还原后，本会话不再重新停靠（避免“停靠→黑帧→还原→停靠”死循环）。
    pub(super) blind_unparked: bool,
    watcher: NotifyWatcher,
    pub(super) ring: FrameRing,
    notify: Arc<Feed>,
    sampling: SharedSampling,
    diagnostics: Arc<diagnostics::DiagnosticWriter>,
    collection: Option<Arc<collection::Collector>>,
    archive: Option<match_archive::MatchArchive>,
    pub(super) data_dir: PathBuf,
    pub(super) hwnd: isize,
    pub(super) capture_pid: u32,
    /// Retained from before opening this capture, not discovered by name at restart.
    pub(super) restart_target: Option<restart::BoundGameProcess>,
    /// 捕获后端是否为进程内 WGC（停靠后仍能取到屏外窗口画面；DXGI 整屏不行）。
    pub(super) backend_wgc: bool,
    pub(super) proxy_watch: ProxyWatch,
    pub(super) pad_last_rebuild_attempt: Option<Instant>,
    /// G32：会话是否配了隐藏物理手柄（VIIPER 重建时按 C# 口径重藏一次）。
    pub(super) hide_physical: bool,
}

#[cfg(target_os = "windows")]
use super::worker_pad::{
    proxy_diagnostic, restore_pads_logged, SteamGuardedPad, WorkerPad, ProxyWatch, PROXY_SEEN_FRESH_MS,
};



/// Windows 真机循环：装配捕获器 + 视觉管线 + 手柄共享内存后，
/// 每轮调 `run_step`（200ms 节拍）再调 `poll_side_channels`。
/// 任一步装配失败 → 记错误后退到降级循环（与 Linux 同款空转，不崩）；
/// 唯一例外是 VIIPER 绑定硬失败：直接结束会话（`PadBindFailed`），
/// 不降级空转（见该分支注释）。
#[cfg(target_os = "windows")]
fn worker_loop_windows(deps: LoopDeps) {
    use v2_vision::{Capturer, Vision};

    let LoopDeps {
        engine,
        state,
        stop,
        data_dir,
        ring,
        notify,
        sampling,
        diagnostics,
        collection,
        archive,
    } = deps;
    if stop.load(Ordering::Acquire) {
        finish_worker(&state, &stop, StopReason::UserStop);
        return;
    }
    let steam_target = {
        let st = lock(&state);
        st.rotation_owner.as_ref().map(|_| st.rotation_game_account)
            .or_else(|| st.resume_account.map(Some))
    };
    let steam_input = match steam_target {
        None => None,
        Some(expected) => match expected.ok_or_else(|| "Steam 队列没有指定目标账号".to_owned())
            .and_then(crate::steam_rotation::SteamInputSession::bind)
        {
            Ok(session) => Some(session),
            Err(error) => {
                lock(&state).note_error(format!("Steam 输入校验未通过：{error}；未接管手柄。"));
                stop.store(true, Ordering::Release);
                finish_worker(&state, &stop, StopReason::SteamAccountChanged);
                return;
            }
        },
    };
    // 降级回退时重建依赖（Arc/PathBuf 都是廉价克隆）。
    let deps_for_degraded = || LoopDeps {
        engine: Arc::clone(&engine),
        state: Arc::clone(&state),
        stop: Arc::clone(&stop),
        data_dir: data_dir.clone(),
        ring: Arc::clone(&ring),
        notify: Arc::clone(&notify),
        sampling: Arc::clone(&sampling),
        diagnostics: Arc::clone(&diagnostics),
        collection: collection.clone(),
        archive: archive.clone(),
    };

    // onnxruntime.dll 必须在第一次建 ort 会话前定好路径（load-dynamic）。
    // `main.rs` 的 `setup` 里已调过一次，这里再调一次兜底（幂等）；
    // 找不到时明说（不找 dll 就会回退到 System32 的 1.17.1，而 ort 2.0
    // 要求 ≥1.31.x，视觉装配会在下一步报缺失错误）。
    use super::paths::OrtSource;
    let (level, message) = match setup_ort_dylib() {
        OrtSource::Bundled => ("info", "ONNX Runtime 已选用随包版本"),
        OrtSource::Custom => ("info", "ONNX Runtime 沿用自定义路径"),
        OrtSource::System => ("warn", "未找到随包 ONNX Runtime，沿用系统版本，可能不兼容"),
        OrtSource::Missing => ("warn", "未找到 ONNX Runtime 文件，将按系统规则搜索，可能不兼容"),
    };
    lock(&state).push_log(level, message);

    // 提前核实实际加载，失败时不调整窗口、不绑定输入，也不进入降级空转。
    if let Err(error) = v2_vision::check_runtime() {
        lock(&state).note_error(format!("[视觉] {error}。本次未接管游戏。"));
        stop.store(true, Ordering::Release);
        finish_worker(&state, &stop, StopReason::WorkerStartFailed);
        return;
    }

    // 模型目录：进程内配置里的 `ModelsDir`（历史段名 `VisionSidecar`） 优先，否则按安装/开发布局找。
    // 视觉选项一并从 `AppConfig.ocr_perf` 取（C12 接线）；手柄后端与接管开关
    // 也在这里一次读出（W3-B(b)(c)(d)）。
    let (
        mut plan,
        _cfg_wgc,
        pad_backend,
        hide_physical,
        manual_stud,
    ) = {
        let guard = lock(&engine);
        let Some(e) = guard.as_ref() else {
            return;
        };
        let cfg = e.config();
        if cfg.ocr_perf.desktop_smooth_mode {
            unsafe {
                use windows::Win32::System::Threading::{
                    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
                };
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
        }
        let wgc = cfg.capture_mode == v2_core::config::CaptureMode::Wgc;
        (
            super::calibration::Plan::new(cfg, &data_dir),
            wgc,
            cfg.pad.backend,
            cfg.hid_hide.hide_physical_gamepad,
            completion::ManualStud::capture(&lock(&state), cfg, collection.is_some()),
        )
    };
    plan.prepare(&state, collection.is_none());
    if let Err(message) = crate::window720::recover_pending_windows(&data_dir) {
        let message = format!("[窗口恢复] 启动拦截：{message}");
        lock(&state).note_error(message.clone());
        lock(&state).note_stop_reason(message);
        finish_worker(&state, &stop, StopReason::WindowUnavailable);
        return;
    }
    let hwnd = if let Some(hwnd) = crate::tools::find_game_window() {
        hwnd.0 as isize
    } else {
        lock(&state).push_log("info", "等待 eFootball 窗口打开并还原");
        let found = wait_for_game_window_stop_aware(
            &|| {
                if let Some(e) = lock(&engine).as_mut() {
                    apply_pending_controls(e, &state);
                }
                crate::tools::find_game_window().map(|h| (h.0 as isize, String::new()))
            },
            &client_size_of,
            &stop,
            restart::WINDOW_WAIT,
        );
        let Some((hwnd, _)) = found else {
            let reason = if stop.load(Ordering::Relaxed) {
                StopReason::UserStop
            } else {
                lock(&state).note_error("等待 eFootball 窗口超时，请打开游戏后重试".to_string());
                notify.session_stop();
                StopReason::WindowUnavailable
            };
            finish_worker(&state, &stop, reason);
            return;
        };
        hwnd
    };
    if stop.load(Ordering::Acquire) {
        finish_worker(&state, &stop, StopReason::UserStop);
        return;
    }
    lock(&state).push_log("info", format!("定位到游戏窗口 hwnd={hwnd}"));
    if stop.load(Ordering::Acquire) || crate::window720::window_pid(hwnd) == 0 {
        finish_worker(&state, &stop, if stop.load(Ordering::Acquire) { StopReason::UserStop } else { StopReason::WindowUnavailable });
        return;
    }
    let mut window720 = crate::window720::Window720::new(&data_dir);
    let (resize, target, restore_win) = lock(&engine)
        .as_ref()
        .map(|e| {
            let cfg = e.config();
            (
                collection.is_none() && !cfg.dry_run && cfg.auto_window_mode,
                crate::window720::parse_resolution(&cfg.bot_window_resolution),
                cfg.restore_window_on_stop,
            )
        })
        .unwrap_or((false, (1280, 720), true));
    window720.configure(resize, target, restore_win);
    if resize {
        lock(&state).push_log("info", "等待游戏加载完成后调整窗口");
    } else if let Err(e) = crate::window720::recover(&data_dir) {
        lock(&state).push_log("warn", format!("尝试恢复上次残留窗口记录失败：{e}"));
    }
    // 开跑前窗口异常自动扶正：若游戏窗口被最小化或客户区异常过小，自动还原一次。
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{IsIconic, ShowWindow, SW_RESTORE};
        let win = HWND(hwnd as _);
        let iconic = unsafe { IsIconic(win).as_bool() };
        let (cw, ch) = client_size_of(hwnd).unwrap_or((0, 0));
        if iconic || cw < 100 || ch < 100 {
            unsafe {
                let _ = ShowWindow(win, SW_RESTORE);
            }
            thread::sleep(Duration::from_millis(250));
            lock(&state).push_log(
                "info",
                format!("检测到游戏窗口处于最小化或异常缩窗状态（{cw}×{ch}），已自动还原"),
            );
        }
    }
    // W3-B(a)：按配置 + 真实 hwnd 开捕获器（`open_capturer_with_data_dir`，
    // 偏好文件落真实数据目录）；首选后端打不开时走一次 `"auto"` 完整探测链
    //（WGC → DXGI → GDI，与 C# 熔断降级链同顺序），再失败才退降级循环——
    // 旧版首选失败就直接降级，WGC 偶发失败（如窗口最小化）会让整轮挂机空转。
    // 注意：引擎锁与状态锁不嵌套（见文件头注释），先放引擎锁再记日志。
    let capture_pid = crate::window720::window_pid(hwnd);
    if capture_pid == 0 || (!cfg!(test) && crate::window720::verified_capture_window(hwnd).is_none()) {
        lock(&state).note_error("初始化捕获前窗口身份未核实".into());
        finish_worker(&state, &stop, StopReason::WindowUnavailable);
        return;
    }
    let restart_target = restart::BoundGameProcess::bind(hwnd, capture_pid).ok();
    let mut via_auto = false;
    let mut capturer: Box<dyn Capturer> = {
        let guard = lock(&engine);
        let Some(e) = guard.as_ref() else {
            return;
        };
        match e.open_capturer_with_data_dir(hwnd, &data_dir) {
            Ok(c) => c,
            Err(first_err) => {
                let first_err = first_err.to_string();
                drop(guard);
                lock(&state).push_log(
                    "warn",
                    format!("首选捕获后端打开失败（{first_err}），走 auto 探测链重试"),
                );
                match v2_vision::open_capturer_with_data_dir("auto", hwnd, data_dir.clone()) {
                    Ok(c) => {
                        via_auto = true;
                        c
                    }
                    Err(auto_err) => {
                        return worker_loop_degraded(
                            deps_for_degraded(),
                            format!("捕获器打开失败（首选：{first_err}；auto：{auto_err}）"),
                        );
                    }
                }
            }
        }
    };
    if crate::window720::window_pid(hwnd) != capture_pid {
        lock(&state).note_error("捕获连接期间窗口身份已改变".into());
        finish_worker(&state, &stop, StopReason::WindowUnavailable);
        return;
    }
    let backend_wgc = capturer.backend_name() == "wgc";
    let backend_gdi = capturer.backend_name() == "gdi";
    lock(&state).push_log(
        "info",
        format!(
            "捕获后端{}：{}（hwnd={hwnd}）",
            if via_auto { "（auto 兜底）" } else { "" },
            capturer.backend_name()
        ),
    );
    // Henry 22:02 ready-driven startup window optimization: if the window already
    // matches a native game preset (or target) and renders completely on 2 consecutive
    // frames, reuse or switch immediately with zero fixed sleep, then verify the
    // rendered canvas after resize (rolling back safely on crop/black).
    let mut resize_pending = resize;
    let mut resize_verified = !resize;
    let resize_started_at = Instant::now();
    if resize_pending && !stop.load(Ordering::Acquire) {
        let target_pid = capture_pid;
        let mut tracker = capture_recovery::StartupWindowTracker::new(
            hwnd, target_pid, target, resize_started_at,
        );
        let check_exact_client = capturer.backend_name() == "wgc";
        let mut previous_native = None;
        let deadline = Instant::now() + Duration::from_secs(2);
        let pause = Arc::clone(&lock(&state).pause_signal);
        while Instant::now() < deadline && !stop.load(Ordering::Acquire) && !pause.load(Ordering::Acquire) {
            let Ok(Some((frame, black))) = capturer.next_frame_with_quality(120) else {
                thread::sleep(Duration::from_millis(20));
                continue;
            };
            let stamp = capturer.last_capture_stamp();
            if !frame_ring::fresh_capture(&frame, stamp, previous_native, Instant::now()) {
                capturer.recycle(frame.bgra);
                continue;
            }
            if let Some(stamp) = stamp.filter(|s| s.source == v2_vision::FrameCaptureSource::Native) {
                previous_native = Some(stamp.at);
            }
            let client = client_size_of(hwnd).unwrap_or((0, 0));
            let health = if black {
                capture_recovery::RenderHealth::Black
            } else {
                capture_recovery::analyze_frame_render_completeness(
                    &frame.bgra, frame.w, frame.h, frame.stride,
                    check_exact_client.then_some(client),
                )
            };
            let loading = v2_bot::probes::verified_corner_loading_ring(&frame);
            let in_match = frame_looks_like_live_pitch(&frame);
            capturer.recycle(frame.bgra);
            let framed = crate::window720::is_framed_window(hwnd);
            let monitor_bounds = crate::window720::monitor_bounds_of(hwnd);
            // A desktop capture can show a different foreground application.
            // Only a direct window capture can establish live pitch readiness.
            if in_match && !matches!(capturer.backend_name(), "wgc" | "gdi") {
                break;
            }
            let action = tracker.observe(
                hwnd,
                crate::window720::window_pid(hwnd),
                client,
                framed,
                monitor_bounds,
                health,
                in_match,
                loading,
                Instant::now(),
            );
            match action {
                capture_recovery::StartupWindowAction::ReuseAlreadyMatched => {
                    resize_pending = false;
                    resize_verified = true;
                    lock(&state).push_log(
                        "info",
                        format!("游戏窗口已匹配目标挂机尺寸 {}×{} 且画面完整，直接复用", target.0, target.1),
                    );
                    break;
                }
                capture_recovery::StartupWindowAction::SwitchNow => {
                    if stop.load(Ordering::Acquire) || pause.load(Ordering::Acquire)
                        || crate::window720::window_pid(hwnd) != target_pid
                        || client_size_of(hwnd) != Some(client)
                    {
                        break;
                    }
                    resize_pending = false;
                    let result = window720.bind(hwnd).and_then(|()| verify_resize_render(
                        capturer.as_mut(), target, Duration::from_millis(2500), None,
                        || stop.load(Ordering::Acquire) || pause.load(Ordering::Acquire)
                            || crate::window720::window_pid(hwnd) != target_pid,
                        || client_size_of(hwnd) == Some(target) && crate::window720::is_framed_window(hwnd),
                    ));
                    match result {
                        Ok(()) => {
                            resize_verified = true;
                            lock(&state).push_log("info", format!("启动检测原生窗口就绪，已切换并核验 {}×{} 画面完整", target.0, target.1));
                        }
                        Err(err) => match window720.rollback_and_release() {
                            Ok(()) => lock(&state).push_log("warn", format!("启动窗口调整失败，未调整或已恢复原窗口（不重试、不停靠）：{err}")),
                            Err(restore) => {
                                let reason = format!("启动窗口调整失败且无法确认恢复，保留恢复记录并停止：{err}；{restore}");
                                lock(&state).note_error(reason.clone());
                                lock(&state).note_stop_reason(reason);
                                finish_worker(&state, &stop, StopReason::WindowUnavailable);
                                return;
                            }
                        },
                    }
                    break;
                }
                capture_recovery::StartupWindowAction::GiveUpKeepCurrent(reason) => {
                    resize_pending = false;
                    lock(&state).push_log("warn", reason.to_string());
                    break;
                }
                capture_recovery::StartupWindowAction::DeferInMatch
                | capture_recovery::StartupWindowAction::WaitBounded => {}
            }
        }
    }
    if stop.load(Ordering::Acquire) {
        finish_worker(&state, &stop, StopReason::UserStop);
        return;
    }
    plan.poll();
    if plan.pending() && collection.is_none() {
        lock(&state).push_log("info", "[视觉] 正在测速，自动模式先使用 CPU，待操作间隙应用结果。");
    }
    let requested_tier = plan.tier();
    let mut vision: Vision = match plan.load([false; 2]) {
        Ok(v) => v,
        Err(err) => return worker_loop_degraded(deps_for_degraded(), err),
    };
    if collection.is_some() && vision.yolo.is_none() {
        return worker_loop_degraded(deps_for_degraded(), "全流程采集缺少 YOLO，无法产出同帧标注。".into());
    }
    // P1-6：把宿主停机信号装进 Vision（与引擎 `set_stop_flag` 同一个
    // `stop`）：停机后跳过 OCR 和长行重读。
    vision.set_stop_flag(Arc::clone(&stop));
    // R2：推理后端诊断行同时进文件日志与 UI 日志页（`push_log` 单入口双写，
    // 与 stdout 行同一份字符串，见 `Vision::ep_diagnostic`；旧版只进 stdout）。
    lock(&state).push_log("info", vision.ep_diagnostic());
    // G34：OCR 引擎诊断行同款进日志（请求/实际/回退说明）。
    lock(&state).push_log("info", vision.ocr_engine_line());
    let effective_tier = match (requested_tier, vision.ocr_tier()) {
        (_, v2_core::config::OcrModelTier::Tiny) => "Tiny (v6_tiny)",
        (v2_core::config::OcrModelTier::Tiny, _) => "Small (v6，Tiny 模型缺失已回退)",
        _ => "Small (v6)",
    };
    lock(&state).push_log("info", format!("[v2-vision] OCR 模型档位：{effective_tier}"));
    // G10-②③：启动前禁用真实手柄（配置 `HidHide.HidePhysicalGamepad` 开启时），
    // 把 XInput 玩家 1 让给虚拟手柄。放在视觉装配成功之后、手柄连接之前：
    // 视觉失败就走降级循环（无输入），没必要先把用户的手柄禁掉。
    // 提权只在首次启用时要一次：首次启用弹一次 UAC（提权助手重起注册
    // 提权计划任务），之后非提权启动走任务静默执行（`HideResult.delegated`），
    // 不再进 `warnings`；只有 UAC 被拒 / 注册失败才报 `NeedsElevation`。
    // 无手柄可禁时 `hide_physical_pads` 直接成功，不查提权、不报任何提示。
    if stop.load(Ordering::Acquire) {
        finish_worker(&state, &stop, StopReason::UserStop);
        return;
    }
    let session = lock(&state).active_scenario.clone();
    if should_hide_physical_pads(hide_physical, pad_backend) {
        match v2_input::hide_physical_pads_cancellable(&data_dir, || {
            stop.load(Ordering::Acquire)
                || steam_input.as_ref().is_some_and(|s| !s.verified())
        }) {
            Ok(r) => {
                let level = if r.success { "info" } else { "warn" };
                // 任务代办（首次授权后）不是故障：只记日志，不进 warnings；
                // 只有进程内禁用失败才进 warnings（slot0 真被占了）。
                if !r.success && !r.delegated {
                    lock(&state).warnings.push(r.message.clone());
                }
                lock(&state).push_log_full(
                    level,
                    LogFields {
                        module: Some("pad"),
                        kind: Some("takeover"),
                        action: Some("hide"),
                        session_id: session.clone(),
                        ..Default::default()
                    },
                    r.message,
                );
            }
            Err(e) => {
                let msg = if matches!(e, v2_input::InputError::NeedsElevation(_)) {
                    // 首次启用才到这里：提权助手重起注册已被拒绝或失败，
                    // v2-input 的原因里已带具体失败（UAC 被拒 / Win32 错误 /
                    // 超时）与处置，原样展示，不再用“右键以管理员身份运行”
                    // 的旧文案覆盖（助手已经试过弹 UAC 了）。
                    e.to_string()
                } else {
                    format!("禁用真实手柄失败（{e}）：虚拟手柄可能抢不到玩家 1")
                };
                // 非管理员时这是必然结果，不是故障：warn 级别（之前是 error，
                // 每次启动必报一条 error，容易被当成故障；复验 §四-4）。
                let mut st = lock(&state);
                st.warnings.push(msg.clone());
                st.push_log_full(
                    "warn",
                    LogFields {
                        module: Some("pad"),
                        kind: Some("takeover"),
                        action: Some("hide"),
                        session_id: session.clone(),
                        ..Default::default()
                    },
                    msg,
                );
            }
        }
    }
    // Do not connect a virtual controller if a delayed task can still mutate
    // the physical devices, or stop/account change arrived during authorization.
    if stop.load(Ordering::Acquire) || steam_input.as_ref().is_some_and(|s| !s.verified()) {
        restore_pads_logged(&state, &data_dir, "启动中止时");
        let reason = if stop.load(Ordering::Acquire) {
            StopReason::UserStop
        } else {
            stop_for_changed_steam_account(&state, &stop);
            StopReason::SteamAccountChanged
        };
        finish_worker(&state, &stop, reason);
        return;
    }
    if should_hide_physical_pads(hide_physical, pad_backend)
        && !v2_input::pad_takeover_quiescent(&data_dir)
    {
        restore_pads_logged(&state, &data_dir, "接管任务仍未结束");
        return worker_loop_degraded(deps_for_degraded(), "实体手柄接管或恢复尚未核实，请停止后重试。".into());
    }
    // W3-B(b)：按 `AppConfig.Pad.Backend` 选手柄后端（旧版无视配置、永远走代理
    // 共享内存，配了 VIIPER 也白配）。装配失败时先把刚禁的手柄恢复了再降级，
    // 否则用户连手动玩都玩不了。
    // 代理后端先建映射（VIIPER 不走共享内存）：映射必须比 writer 活得久，
    // 所以它单独一个绑定，不能塞进下面那个返回 `WorkerPad` 的 match 里。
    let mut mapping = match pad_backend {
        PadBackendKind::XInputProxy | PadBackendKind::Unknown(_) => {
            match PadSharedMapping::create_or_open_default() {
                Ok(m) => Some(m),
                Err(err) => {
                    restore_pads_logged(&state, &data_dir, "Worker 断开时");
                    return worker_loop_degraded(
                        deps_for_degraded(),
                        format!("手柄共享内存打开失败：{err}"),
                    );
                }
            }
        }
        PadBackendKind::Viiper => None,
    };
    let mut pad: WorkerPad = match pad_backend {
        PadBackendKind::Viiper => match ViiperPad::connect(bundled_viiper_path().as_deref()) {
            Ok(mut viiper_pad) => {
                // G10-②：连接后立刻做微码见证：虚拟手柄落在 slot0，游戏才会响应。
                let mut witness_blocked = false;
                let witness = if let Some(session) = steam_input.as_ref() {
                    let pad_ref = std::cell::RefCell::new(&mut viiper_pad);
                    v2_input::pad_probe::witness(
                        IDENTITY_CODE,
                        |lx, ly| {
                            if stop.load(Ordering::Acquire) { return; }
                            if session.verified() {
                                let mut sample = v2_input::PadState::neutral();
                                sample.thumb_lx = lx;
                                sample.thumb_ly = ly;
                                let _ = pad_ref.borrow_mut().submit(&sample);
                            } else {
                                witness_blocked = true;
                            }
                        },
                        || { let _ = pad_ref.borrow_mut().submit(&v2_input::PadState::neutral()); },
                        || v2_input::pad_probe::try_read_slot(0),
                    )
                } else {
                    witness_with_pad(&mut viiper_pad, IDENTITY_CODE)
                };
                let cancelled = stop.load(Ordering::Acquire);
                if cancelled || witness_blocked || steam_input.as_ref().is_some_and(|session| !session.verified()) {
                    viiper_pad.panic_release();
                    drop(viiper_pad);
                    restore_pads_logged(&state, &data_dir, "启动中止时");
                    let reason = if cancelled && !witness_blocked {
                        StopReason::UserStop
                    } else {
                        stop_for_changed_steam_account(&state, &stop);
                        StopReason::SteamAccountChanged
                    };
                    finish_worker(&state, &stop, reason);
                    return;
                }
                let desc = describe_slot(
                    witness.slot0_occupied,
                    witness.virtual_in_slot0,
                    viiper_pad.is_connected(),
                );
                lock(&state).push_log_full(
                    "info",
                    LogFields {
                        module: Some("pad"),
                        kind: Some("witness"),
                        action: Some("witness"),
                        session_id: session.clone(),
                        ..Default::default()
                    },
                    format!(
                        "手柄归属探测：{desc}（{}）",
                        v2_input::describe_witness(&witness, IDENTITY_CODE)
                    ),
                );
                if !witness.virtual_in_slot0 {
                    viiper_pad.panic_release();
                    drop(viiper_pad);
                    restore_pads_logged(&state, &data_dir, "玩家 1 探测失败");
                    lock(&state).note_error(format!("虚拟手柄未落在玩家 1：{desc}，停止挂机"));
                    finish_worker(&state, &stop, StopReason::PadBindFailed);
                    return;
                }
                WorkerPad::Viiper(viiper_pad)
            }
            Err(err) => {
                // 复验 3 任务 3：VIIPER 绑定硬失败不再退降级循环空转——
                // 降级循环要等用户手动停才退出，期间状态栏显示“运行中”，
                // 与“手柄根本没连上”的事实不符。先把刚禁的手柄恢复了，
                // 再记错误、直接结束会话（`finish_worker` 落 `running=false`
                // + 终态行“原因=手柄绑定失败 · 最后错误：…”）。
                restore_pads_logged(&state, &data_dir, "Worker 断开时");
                let msg = format!(
                    "虚拟手柄（VIIPER）连接失败：{err}；请按上述原因处理，或把手柄后端切回 XInputProxy"
                );
                lock(&state).note_error(msg);
                finish_worker(&state, &stop, StopReason::PadBindFailed);
                return;
            }
        },
        PadBackendKind::XInputProxy | PadBackendKind::Unknown(_) => {
            let mut w = mapping.as_mut().expect("代理后端已建好映射").writer();
            // B2（复验 4 根因）：**必须初始化共享内存头再接管**。
            // 之前只做 `writer()`（= `PadWriter::new`，不碰头部），magic/version/
            // targetMask 一直是 0，代理 `BotOwns()` 第一关
            //（`snap->magic != PAD_SHM_MAGIC`）就返回 FALSE，于是它把 slot0 原样
            // 透传给真实手柄，也**永远不写 proxy_seen_ms**——v2 的看门狗因此恒定
            // 报“代理 DLL 未被游戏加载（proxy_seen 陈旧）”，实际是 Worker 侧的
            // 协议头没写，跟投放、路径、游戏重启时机都无关。
            // `init` 同时清掉上一轮遗留的代理遥测（与 C# 构造器同口径）。
            w.init(std::process::id());
            w.set_targets(v2_input::pad::TARGET_GLOBAL);
            w.set_active(true, false);
            w.heartbeat(v2_input::shm::tick_ms());
            WorkerPad::Proxy(w)
        }
    };
    // G30：包一层 TappingCapturer（帧环 + 陈旧跟踪），决策路径不受影响。
    let mut tapping = frame_ring::TappingCapturer::new(capturer, Arc::clone(&ring));
    tapping.bind_input_target(hwnd, capture_pid);
    let stale = tapping.stale();
    // G24：停靠（只在 WGC 捕获下启用——DXGI 整屏拿不到屏外窗口画面，
    // 盲视会误触发还原；配置开了但后端是 DXGI 时记 warn 并跳过停靠）。
    // G-虚拟显示器：配置开启时先确保虚拟显示器（安装/激活最长等 35s+，
    // 在后台线程做），成功则停到虚拟屏左上角，失败记 warn 回退屏外停靠。
    let mut parker = None;
    let mut park_after_resize = false;
    let mut park_interval = Duration::from_millis(2500);
    let mut parking_lifecycle;
    let mut park_target = parker::ParkTarget::Offscreen;
    {
        let (cfg_enabled, transparent_ct, watchdog_ms) = lock(&engine)
            .as_ref()
            .map(|e| {
                (
                    e.config().background_parking.enabled,
                    e.config().background_parking.transparent_click_through,
                    e.config().background_parking.watchdog_interval_ms,
                )
            })
            .unwrap_or((false, false, 2500));
        let can_park_backend = backend_wgc || backend_gdi;
        parking_lifecycle = parker::ParkingLifecycle::new(cfg_enabled, false);
        if cfg_enabled && hwnd != 0 && !stop.load(Ordering::Acquire) {
            if can_park_backend {
                if transparent_ct && backend_wgc {
                    park_target = parker::ParkTarget::TransparentClickThrough;
                }
                park_interval = Duration::from_millis(watchdog_ms.clamp(500, 60_000) as u64);
                if resize_pending {
                    park_after_resize = true;
                    lock(&state).push_log("info", "等待窗口稳定后停靠，若缩放延迟将单独核验当前尺寸");
                } else if resize_verified {
                let pause = Arc::clone(&lock(&state).pause_signal);
                match with_resize_pad_keepalive(&mut pad, hwnd, &stop, &pause, || park_and_verify(
                    &mut tapping, hwnd, &data_dir, park_target, park_interval,
                    || stop.load(Ordering::Acquire) || pause.load(Ordering::Acquire)
                        || lock(&state).pending_hot_config.as_ref().is_some_and(|c| !c.background_parking.enabled),
                )) {
                    Ok(p) => {
                        if matches!(park_target, parker::ParkTarget::TransparentClickThrough) {
                            lock(&state).push_log("info", "游戏窗口已启用透明穿透后台停靠");
                        } else {
                            lock(&state).push_log("info", "游戏窗口已停靠到屏幕外");
                        }
                        parker = Some(p);
                    }
                    Err(e) => {
                        if parker::recovery_pending(&data_dir) {
                            pad.panic_release();
                            restore_pads_logged(&state, &data_dir, "停靠恢复失败");
                            let message = format!("停靠失败且恢复未核实，停止挂机：{e}");
                            lock(&state).note_error(message.clone());
                            lock(&state).note_stop_reason(message);
                            finish_worker(&state, &stop, StopReason::WindowUnavailable);
                            return;
                        }
                        if pause.load(Ordering::Acquire)
                            || lock(&state).pending_hot_config.as_ref().is_some_and(|c| !c.background_parking.enabled)
                        { parking_lifecycle.rearm(); } else { parking_lifecycle.block(); }
                        lock(&state).push_log("warn", format!("停靠未启用（继续前台挂机）：{e}"))
                    }
                }
                } else {
                    lock(&state).push_log("warn", "窗口调整未通过实际画面核验，本次不后台停靠");
                }
            } else {
                lock(&state).push_log(
                    "warn",
                    "后台停靠已跳过：当前捕获后端是 DXGI 整屏，拿不到屏外窗口画面（请切 WGC 捕获再启用停靠）",
                );
            }
        }
    }
    let mut tick_state = WindowsTickState {
        steam_input,
        capturer: tapping,
        stale,
        capture_retry: Default::default(),
        rebind_required: false,
        last_hwnd_gone: None,
        game_gone_since: None,
        last_game_check: None,
        parker,
        parking_lifecycle,
        park_target,
        window720,
        resize_target: resize.then_some(target),
        resize_pending,
        // Delayed readiness is measured only after assembly, not during
        // model loading / pad installation before the actual tick loop.
        resize_wait: capture_recovery::ResizeWaitBudget::new(Instant::now()),
        resize_sample: None,
        park_after_resize,
        park_interval,
        blind: parker::ParkedBlindWatch::new(),
        blind_unparked: false,
        watcher: NotifyWatcher::from_state(&lock(&state)),
        ring: Arc::clone(&ring),
        notify: Arc::clone(&notify),
        sampling: Arc::clone(&sampling),
        diagnostics: Arc::clone(&diagnostics),
        collection: collection.clone(),
        archive: archive.clone(),
        data_dir: data_dir.clone(),
        hwnd,
        capture_pid,
        restart_target: restart_target.filter(|bound| bound.still_matches(hwnd, capture_pid)),
        backend_wgc,
        proxy_watch: ProxyWatch::new(matches!(pad_backend,
            PadBackendKind::XInputProxy | PadBackendKind::Unknown(_)), Instant::now()),
        pad_last_rebuild_attempt: None,
        hide_physical,
    };
    // N15：pad 的所有权在工作循环内——无论正常停机、panic 捕获后
    // 还是 stop 超时后线程自行退出，循环结束时都调 `panic_release()`
    //（代理：拉 PANIC 总闸 + 发布一次中性状态；VIIPER：发一次中性状态），
    // 不让手柄停在半按状态。
    // N3：每拍包 `catch_unwind`，panic 后记日志并退出循环（不再静默死亡）。
    {
        let mut st = lock(&state);
        st.transition(SessionEvent::Activity(WorkerActivity::Running));
        st.capture_active = Some(tick_state.capturer.backend_name());
        super::calibration::publish(&mut st, &vision, [false; 2]);
    }
    // Guard against panics escaping the outer tick loop (restore physical pads,
    // flush daily stats, and stop notify timer even during unwinding).
    struct WorkerPanicGuard<'a> {
        armed: bool,
        state: &'a Arc<Mutex<HostState>>,
        engine: &'a Arc<Mutex<Option<BotEngine>>>,
        data_dir: &'a Path,
        notify: &'a Arc<Feed>,
    }
    impl Drop for WorkerPanicGuard<'_> {
        fn drop(&mut self) {
            if !self.armed {
                return;
            }
            restore_pads_logged(self.state, self.data_dir, "Worker 异常退出时");
            let stats_writer = end_daily_stats(self.engine);
            self.notify.session_stop();
            let _ = wait_for_daily_stats(stats_writer, self.state);
        }
    }
    let mut panic_guard = WorkerPanicGuard {
        armed: true,
        state: &state,
        engine: &engine,
        data_dir: &data_dir,
        notify: &notify,
    };
    let session_input = super::worker_pad::SessionInput(&mut pad);
    let (engine_stopped, reason) = worker_loop_windows_tick(
        &engine,
        &state,
        &stop,
        &mut tick_state,
        &mut vision,
        session_input.0,
        plan,
    );
    drop(session_input);
    panic_guard.armed = false;
    // Completion may close only the same captured process, even though the
    // earlier cleanup consumes tick_state.
    let completion_restart_target = tick_state.restart_target.take();
    let completion_hwnd = tick_state.hwnd;
    let completion_pid = tick_state.capture_pid;
    let stats_saved = cleanup_before_terminal_io(
        || {
            // Check the writer handoff separately from window restoration.
            if let WorkerPad::Proxy(writer) = &pad {
                let released = writer.owner_epoch(std::process::id()).is_some() && writer.release_confirmed();
                let reply = writer.proxy_reply();
                let mut st = lock(&state);
                let health = &mut st.diagnostic_telemetry.pad_health;
                health.writer_released = Some(released);
                health.dll_read_seq = reply.dll_read_seq;
                if released {
                    st.push_log("info", "[输入恢复] 已核实 XInput 接管关闭，虚拟按键和摇杆已归中");
                } else {
                    st.push_log("warn", "[输入恢复] 未核实本会话的 XInput 释放，未改写其他进程的手柄映射");
                }
            }
            let submit_error = (pad.take_pad_submit_failures() != 0)
                .then(|| pad.last_pad_submit_error().unwrap_or_else(|| "原因未知".into()));
            // Stop the parking watchdog before restoring original placement;
            // report the outcome instead of relying on a silent Drop.
            let was_parked = tick_state.parker.is_some() || parker::recovery_pending(&data_dir);
            if let Some(mut parking) = tick_state.parker.take() {
                match parking.stop_checked_with_cancel(|| false) {
                    Ok(()) => lock(&state).push_log("info", "[窗口恢复] 停靠恢复：已核验解除后台停靠（或游戏窗口已关闭）"),
                    Err(detail) => lock(&state).push_log("warn", format!("[窗口恢复] 停靠恢复：未核实，停靠记录保留供恢复重试：{detail}")),
                }
            }
            if parker::recovery_pending(&data_dir) {
                let outcome = parker::restore_from_record_with_retry(&data_dir);
                let pending = parker::recovery_pending(&data_dir);
                lock(&state).push_log(if pending { "warn" } else { "info" },
                    format!("[窗口恢复] 停靠恢复：停机阶段重试：{}", outcome.message()));
            }
            let faulted = !stop.load(Ordering::Acquire)
                && lock(&engine).as_ref().is_none_or(|e|
                    e.is_faulted() || (!e.task_completed() && !e.finish_current_match_stopped()));
            if parker::recovery_pending(&data_dir) {
                lock(&state).push_log("warn", "[窗口恢复] 原窗口恢复：停靠仍未核实，暂不恢复原尺寸；两份恢复记录保留，下次按顺序重试");
            } else {
                if was_parked {
                    thread::sleep(Duration::from_millis(100));
                }
                if let Some(restoration) = tick_state.window720.restore_for_session_end(faulted) {
                    match restoration {
                        Ok(()) => {
                            let hwnd = tick_state.hwnd;
                            let pid = tick_state.capture_pid;
                            let canvas_check = if pid != 0
                                && crate::window720::window_pid(hwnd) == pid
                                && !crate::window720::is_minimized(hwnd)
                                && tick_state.capturer.backend_name() == "wgc"
                            {
                                client_size_of(hwnd).map(|restored_client| {
                                    verify_restored_window_canvas(
                                        &mut tick_state.capturer,
                                        restored_client,
                                        2,
                                        Duration::from_millis(700),
                                        || {
                                            crate::window720::window_pid(hwnd) == pid
                                                && !crate::window720::is_minimized(hwnd)
                                        },
                                        || crate::window720::nudge_borderless_swapchain(hwnd, pid),
                                    )
                                })
                            } else {
                                None
                            };
                            match canvas_check {
                                Some(Ok(n)) if n > 0 => lock(&state).push_log(
                                    "info",
                                    format!("[窗口恢复] 原窗口恢复：检测到左上角渲染裁切，已自动刷新窗口尺寸并核验铺满（{n} 次）"),
                                ),
                                Some(Err(e)) => lock(&state).push_log(
                                    "warn",
                                    format!("[窗口恢复] 原窗口恢复：几何尺寸已恢复，但画面完整度未核实（{e}）"),
                                ),
                                _ => lock(&state).push_log("info", "[窗口恢复] 原窗口恢复：已核验原游戏窗口恢复"),
                            }
                        }
                        Err(e) => lock(&state).push_log("warn", format!("[窗口恢复] 原窗口恢复：未核实，保留恢复记录：{e}")),
                    }
                }
            }
            // Both guards still have their Drop recovery as a final fallback.
            drop(tick_state);
            if let Some(detail) = submit_error {
                lock(&state).push_log("warn", format!("停机时虚拟手柄提交失败（仍会断开设备）：{detail}"));
            }
            restore_pads_logged(&state, &data_dir, "Worker 断开时");
        },
        || {
            let resume_cfg = lock(&engine).as_ref().and_then(|e| {
                checkpoint::keep_after(reason, e.task_completed(), stop.load(Ordering::Acquire))
                    .then(|| e.config().clone())
            });
            let offer = if let Some(cfg) = resume_cfg {
                checkpoint::Checkpoint::load(&data_dir, &cfg)
            } else {
                checkpoint::clear(&data_dir);
                None
            };
            {
                let mut st = lock(&state);
                if Arc::ptr_eq(&st.stop, &stop) {
                    st.resume_checkpoint = offer;
                }
            }
            let stats_writer = end_daily_stats(&engine);
            finish_worker(&state, &stop, reason);
            if matches!(reason, StopReason::GameWindowGone | StopReason::WindowUnavailable) && !stop.load(Ordering::Acquire) {
                let summary = {
                    let st = lock(&state);
                    session_events::NotifyWatcher::format_stop_notice(
                        st.stop_reason.as_deref().or(Some("游戏或窗口不可用，自动停止挂机")),
                        st.matches_done,
                        st.key_matches,
                        st.maxed_count,
                    )
                };
                notify.stopped(&summary);
                notify.session_stop();
            } else if reason != StopReason::UserStop {
                notify.session_stop();
            }
            wait_for_daily_stats(stats_writer, &state)
        },
    );
    // G35：AutoCloseWhenDone——引擎自停（非用户点停止）且配置开启时，
    // 停靠已还原（Parker::drop），通知已推，退出应用。
    let outcome = completion::SessionEnd::classify(
        lock(&engine).as_ref(), engine_stopped, stats_saved,
    );
    let completed = outcome.publish(&mut lock(&state), &stop);
    if completed {
        if let Some(batch) = manual_stud {
            match batch.finish(&data_dir, checkpoint::account()) {
                Ok(true) => lock(&state).push_log("info", "技巧工坊批次已自动结束，下次手动开始将按当前设置执行"),
                Ok(false) => {}
                Err(err) => lock(&state).push_log("warn", format!("工坊批次自动结束未核实，已保留记录：{err}")),
            }
        }
        let (auto_close, close_game, power_action) = lock(&engine)
            .as_ref()
            .map(|e| {
                let cfg = e.config();
                (
                    cfg.auto_close_when_done,
                    cfg.close_game_when_done,
                    cfg.power_action_when_done.trim().to_ascii_lowercase(),
                )
            })
            .unwrap_or((false, false, String::new()));
        if close_game {
            let (ok, msg) = completion_restart_target.as_ref()
                .filter(|bound| bound.still_matches(completion_hwnd, completion_pid))
                .map_or_else(|| (false, "原游戏身份未核实，不关闭新窗口".to_owned()), |bound| {
                    let (ok, _, msg) = bound.terminate_stop_aware(
                        || Arc::ptr_eq(&lock(&state).stop, &stop),
                        || stop.load(Ordering::Acquire),
                    );
                    (ok, msg)
                });
            lock(&state).push_log(if ok { "info" } else { "warn" }, format!("达标后关闭游戏：{msg}"));
            if stop.load(Ordering::Acquire) { return; }
        }
        #[cfg(target_os = "windows")]
        match power_action.as_str() {
            "shutdown" => {
                let scheduled = completion::schedule_shutdown(&state, &stop, auto_close);
                // The timer owns AutoCloseWhenDone until shutdown has been requested.
                if auto_close && scheduled { return; }
            }
            "sleep" => {
                let scheduled = completion::schedule_sleep(&state, &stop, auto_close);
                // The timer owns AutoCloseWhenDone until sleep has been requested.
                if auto_close && scheduled { return; }
            }
            _ => {}
        }
        if auto_close {
            lock(&state).push_log("info", "打完场次，自动关闭应用（AutoCloseWhenDone）");
            #[cfg(windows)]
            if let Some(a) = archive.as_ref() {
                let _ = a.wait_until_empty(Duration::from_millis(300));
            }
            crate::audio::restore_game_audio_before_exit();
            file_log::sync();
            std::process::exit(0);
        }
        // H3：MinimizeToTrayOnDone——自动关闭未开启时，引擎自停且配置开启，
        // 藏进托盘而不是关闭（点托盘图标恢复）；托盘创建失败时记日志，
        // 窗口保持显示，不静默丢状态。
        // 只在 Windows 编译（钩子在 Windows 真机循环里；Linux 是降级循环，
        // 引擎不会自停到这里）。
        #[cfg(target_os = "windows")]
        {
            let has_pending_power = matches!(power_action.as_str(), "shutdown" | "sleep");
            let minimize_to_tray = !has_pending_power
                && lock(&engine)
                    .as_ref()
                    .map(|e| e.config().minimize_to_tray_on_done)
                    .unwrap_or(false);
            if minimize_to_tray {
                // 先把 AppHandle 克隆出来再 match（match  scrutinee 里的临时
                // 锁守卫会活到整个 match 结束，臂内再 lock(&state) 会死锁）。
                let app_handle = lock(&state).emitter.clone();
                match app_handle {
                    Some(app) => match crate::tray::minimize_to_tray(&app) {
                        Ok(()) => {
                            lock(&state)
                                .push_log("info", "打完场次，已最小化到托盘（点托盘图标恢复）");
                        }
                        Err(e) => {
                            lock(&state)
                                .push_log("warn", format!("最小化到托盘失败（窗口保持显示）：{e}"));
                        }
                    },
                    None => {
                        lock(&state).push_log(
                            "warn",
                            "最小化到托盘失败：宿主未拿到 AppHandle（窗口保持显示）",
                        );
                    }
                }
            }
        }
    } else {
        #[cfg(target_os = "windows")]
        {
            let outage_sleep = completion::engine_stopped_on_outage(
                lock(&engine).as_ref(),
                engine_stopped,
            );
            if outage_sleep {
                let _ = completion::schedule_sleep_with_reason(
                    &state,
                    &stop,
                    false,
                    "服务器维护/连接异常停机，已按「维护停机后自动睡眠」预约 60 秒后睡眠（可随时取消）",
                );
            }
        }
    }
}

#[cfg(target_os = "windows")]
use super::worker_restart::{client_size_of, do_restart_game};
#[cfg(target_os = "windows")]
pub(super) use super::worker_restart::wait_for_game_window_stop_aware;

#[cfg(target_os = "windows")]
use super::worker_pad::handle_pad_rebuild;








// ---------------------------------------------------------------------------
// Tauri 命令（命令名与参数名与前端约定一字不差；错误一律返回 String）
// ---------------------------------------------------------------------------





/// Keep game audio muted independently of the input/vision loop. An audio
/// endpoint or a new session can appear after a match, even with the same PID.
/// No audio calls while disabled, no blocking the worker, no old-generation
/// session can mute after stop. Only changed sessions generate logs.
#[cfg(windows)]
fn spawn_audio_maintenance(state: &Arc<Mutex<HostState>>, stop: &Arc<AtomicBool>) {
    let (policy, initial_matches) = {
        let st = lock(state);
        (Arc::clone(&st.audio_maintain), st.matches_done)
    };
    let worker_state = Arc::clone(state);
    let worker_stop = Arc::clone(stop);
    let result = thread::Builder::new().name("game-audio-maintenance".into()).spawn(move || {
        let mut last_scan = Instant::now();
        let mut previous_matches = initial_matches;
        let mut previous_enabled = false;
        loop {
            thread::sleep(Duration::from_millis(500));
            let matches = {
                let st = lock(&worker_state);
                if worker_stop.load(Ordering::Acquire) || !Arc::ptr_eq(&st.stop, &worker_stop)
                    || !st.running || st.stopping { return; }
                st.matches_done
            };
            let enabled = policy.load(Ordering::Acquire);
            let due = audio_maintenance_due(enabled, previous_enabled, matches != previous_matches, last_scan.elapsed());
            previous_enabled = enabled;
            previous_matches = matches;
            if !due { continue; }
            last_scan = Instant::now();
            let eligible = || policy.load(Ordering::Acquire) && !worker_stop.load(Ordering::Acquire);
            let (changed, message) = crate::audio::set_game_muted_if(true, eligible);
            if changed {
                let mut st = lock(&worker_state);
                if Arc::ptr_eq(&st.stop, &worker_stop) && st.running && !st.stopping && eligible() {
                    st.game_muted_by_bot = true;
                    st.push_log("info", format!("[音频维护] {message}"));
                }
            }
        }
    });
    if let Err(err) = result {
        lock(state).push_log("warn", format!("无法启动游戏音频维护线程：{err}"));
    }
}


#[cfg(any(windows, test))]
fn audio_maintenance_due(enabled: bool, previously_enabled: bool, finished_match: bool, elapsed: Duration) -> bool {
    enabled && (!previously_enabled || finished_match || elapsed >= Duration::from_secs(10))
}

#[test]
fn audio_maintenance_is_low_frequency_and_checks_on_match_completion() {
    assert!(!audio_maintenance_due(false, true, true, Duration::from_secs(30)));
    assert!(audio_maintenance_due(true, false, false, Duration::ZERO));
    assert!(!audio_maintenance_due(true, true, false, Duration::from_millis(9999)));
    assert!(audio_maintenance_due(true, true, false, Duration::from_secs(10)));
    assert!(audio_maintenance_due(true, true, true, Duration::ZERO));
}
