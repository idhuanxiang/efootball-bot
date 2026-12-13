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

#[cfg(target_os = "windows")]
mod completion;

/// 每拍轮询一次全局热键（仅 Windows；Linux 上无钩子）。
/// 钩子回调只把动作发进 channel，这里消费并按 `HotkeyState` 折算语义；
/// 未注册 / 无待处理动作时返回 `None`。每拍最多消费一个动作（连按
/// 两下暂停+停止会分两拍执行，天然防抖）。
#[cfg(target_os = "windows")]
fn poll_hotkey(state: &Arc<Mutex<HostState>>) -> Option<v2_input::hotkey::HotkeyOutcome> {
    lock(state).hotkey.as_mut()?.poll_outcome()
}

/// 执行一次热键动作（worker 循环顶调用）。`Pause` / `Resume` 走与 GUI
/// 按钮同口径的暂停请求（含引擎 `HotkeyState`
/// 同步）；`Stop` 只置 worker 的 stop 标志，循环顶随即以 `UserStop`
/// 退出——终态原因保持“用户停止”，不走引擎自停。
/// 返回 `true` 表示调用方应立即 `continue`（Stop 已置位，直接回循环顶退出）。
#[cfg(target_os = "windows")]
fn apply_hotkey_outcome(
    state: &Arc<Mutex<HostState>>,
    stop: &Arc<AtomicBool>,
    outcome: v2_input::hotkey::HotkeyOutcome,
) -> bool {
    use v2_input::hotkey::HotkeyOutcome;
    match outcome {
        HotkeyOutcome::Pause => {
            request_pause_inner(state, true);
            false
        }
        HotkeyOutcome::Resume => {
            request_pause_inner(state, false);
            false
        }
        HotkeyOutcome::Stop => {
            let mut st = lock(state);
            if let Some(run) = st.collection.as_ref() {
                run.cancel();
            }
            stop.store(true, Ordering::Release);
            let label = st.hotkey_active.clone().unwrap_or_else(|| "全局热键".into());
            st.push_log("info", format!("{label}：已请求停止"));
            true
        }
    }
}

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

/// 后台线程入口：Windows 走真机循环，Linux 走降级循环。
/// 降级循环本身不分平台（Windows 上外设装配失败时也退到它），
/// 只是失败原因不同：Linux 是捕获不可用，Windows 是装配中某步失败。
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

/// 降级循环（Linux 常态；Windows 外设装配失败时的退路）：
/// 捕获/手柄不可用是已知事实，不伪造动作、不 panic。
/// `reason` 已记进 `last_error`；之后每 200ms 只轮询边信道
///（无观测时场景不会置位），`bot_status` 如实报 `running=true` 但
/// `last_error` 非空。
///
/// N3：每拍包 `catch_unwind`——`poll_side_channels` 一旦 panic，线程不再
/// 静默死亡：记 error 日志、调 `finish_worker` 清理状态后退出，
/// UI 不会一直显示“运行中但 bot 已死”，且可以重新启动。
fn worker_loop_degraded(deps: LoopDeps, reason: String) {
    let LoopDeps {
        engine,
        state,
        stop,
        data_dir: _data_dir,
        ring,
        notify,
        sampling: _sampling,
        diagnostics,
        collection: _collection,
        ..
    } = deps;
    {
        let mut st = lock(&state);
        st.worker_activity = WorkerActivity::Degraded;
        st.note_error(reason);
    }
    let mut watcher = NotifyWatcher::from_state(&lock(&state));
    // G31 心跳：每 30 分钟写一行（只写文件，不进内存环），定位死亡时间。
    let mut last_heartbeat = Instant::now();
    let stop_reason = loop {
        if stop.load(Ordering::Relaxed) {
            // 降级循环因 stop 标志退出：`last_error` 非空（装配失败的原因）
            // 即降级退出，否则是用户停止。
            break if lock(&state).last_error.is_some() {
                StopReason::DegradedExit
            } else {
                StopReason::UserStop
            };
        }
        // N17：热键每拍轮询一次（仅 Windows；Linux 上无钩子，整段编译掉）。
        #[cfg(target_os = "windows")]
        if let Some(outcome) = poll_hotkey(&state) {
            if apply_hotkey_outcome(&state, &stop, outcome) {
                continue;
            }
        }
        if last_heartbeat.elapsed() >= Duration::from_secs(30 * 60) {
            last_heartbeat = Instant::now();
            let line = heartbeat_line(&lock(&state));
            file_log::write("info", &line);
        }
        // 每拍的 panic 边界：闭包只借 engine/state 的 Arc，不跨 panic 持锁。
        let tick = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (outcome, stopped, counters, dump, stop_note) = {
                let mut guard = lock(&engine);
                let e = guard.as_mut()?;
                apply_pending_controls(e, &state);
                let outcome = e.poll_side_channels();
                let stopped = e.is_stopped();
                let counters = (
                    e.matches_done(),
                    e.key_matches_done(),
                    e.skipped_matches(),
                    e.maxed_count(),
                    e.is_paused(),
                    e.active_scenario_id().map(str::to_string),
                    // O1：直接取数值版组别；旧写法 `e.division()` 是
                    // `"Division 8"` 展示串，`parse::<i32>()` 恒失败，
                    // `BotStatus.division` 恒为 0。
                    e.division_number(),
                    e.rating(),
                    e.last_page_label().to_string(),
                    // P2-9：累计开赛次数（每开赛一次 +1）。
                    e.matches_started().max(0) as u32,
                );
                let dump = e.take_failure_dump_request();
                // 降级循环同样要交代停机原因：场次达标/熔断在这条路径上
                // 也会触发，不能只有正常主循环写「停止原因」。
                let stop_note = if stopped { e.take_stop_note() } else { None };
                (outcome, stopped, counters, dump, stop_note)
            };
            // 缓存写回（合入 HEAD 的 `bot_status` 缓存读）：`bot_status` 不抢
            // 引擎锁，只读这里；worker 每拍把计数/暂停/停机写回。
            {
                let mut st = lock(&state);
                st.matches_done = counters.0;
                st.key_matches = counters.1;
                st.skipped_matches = counters.2;
                st.maxed_count = counters.3;
                st.paused = counters.4;
                st.active_scenario = counters.5.clone();
                st.division = counters.6 as i32; // O1: counters.6 已是数值版组别
                st.rating = counters.7 as i32;
                st.last_screen = Some(counters.8.clone());
                st.engine_stopped = stopped;
            }
            {
                let mut st = lock(&state);
                // 顺序与主循环一致：具体原因先入环，apply_side_channel
                // 看到 stop_reason 就不再补一条笼统的「场景请求停止」。
                if let Some(note) = stop_note {
                    st.note_stop_reason(note);
                }
                apply_side_channel(&mut st, &outcome);
            }
            // 降级循环（Linux / 装配失败）执行不了真重启：如实记错误，
            // 引擎侧已按失败回调场景、熔断 3 次后停用。
            if outcome.restart_requested {
                lock(&state)
                    .note_error("重启游戏仅支持 Windows（降级循环无法执行重启）".to_string());
            }
            // P2-9：开赛事件——新增开赛时记一条运行日志（通知通道待 Feed 接线）。
            let (last_error_snap, stop_reason_snap) = {
                let st = lock(&state);
                (st.last_error.clone(), st.stop_reason.clone())
            };
            let new_starts = watcher.observe(
                &notify,
                counters.0,
                counters.1,
                counters.3,
                counters.9,
                stopped,
                last_error_snap.as_deref(),
                stop_reason_snap.as_deref(),
            );
            if new_starts > 0 {
                lock(&state).push_log(
                    "info",
                    format!("比赛开始（累计开赛 {} 场）", counters.9),
                );
            }
            if dump {
                diagnostics.dump(&ring, &state);
            }
            Some(stopped)
        }));
        match tick {
            Ok(Some(true)) | Ok(None) => break StopReason::EngineStop,
            Ok(Some(false)) => {}
            Err(e) => {
                lock(&state).note_error(format!(
                    "后台线程 panic（已捕获，挂机停止）：{}",
                    panic_payload(&e)
                ));
                break StopReason::WorkerPanic;
            }
        }
        thread::sleep(TICK_INTERVAL);
    };
    wait_for_daily_stats(end_daily_stats(&engine), &state);
    finish_worker(&state, &stop, stop_reason);
}

fn end_daily_stats(engine: &Mutex<Option<BotEngine>>) -> Option<DailyStatsWriter> {
    lock(engine).as_mut().and_then(|engine| {
        engine.end_daily_session();
        engine.daily_stats_writer()
    })
}

fn wait_for_daily_stats(writer: Option<DailyStatsWriter>, state: &Arc<Mutex<HostState>>) -> bool {
    let saved = writer.is_none_or(|writer| writer.wait_until_saved(Duration::from_millis(300)));
    if !saved {
        lock(state).push_log("warn", "每日统计仍在后台写盘，挂机已结束");
    }
    saved
}

/// Windows 真机循环的每拍状态（G09/G11/G24/G25/G30 共用的可变状态）。
#[cfg(target_os = "windows")]
struct WindowsTickState {
    steam_input: Option<crate::steam_rotation::SteamInputSession>,
    capturer: frame_ring::TappingCapturer,
    stale: Arc<Mutex<StaleTracker>>,
    capture_retry: capture_recovery::RetryPolicy,
    rebind_required: bool,
    /// 上次提示「重建时找不到游戏窗口」的时刻（每 60s 一条，不刷屏）。
    last_hwnd_gone: Option<Instant>,
    /// 游戏进程连续消失的起点（`None` = 在跑）。用进程表判存活，不用
    /// `find_game_window`：后者会排除最小化/屏外停靠的窗口，那两种都是
    /// 合法挂机状态，不能当成游戏关了。
    game_gone_since: Option<Instant>,
    /// 上次查游戏进程的时刻（每秒一次即可，不必每拍枚举进程表）。
    last_game_check: Option<Instant>,
    parker: Option<parker::Parker>,
    /// G-虚拟显示器：本次会话的停靠目标（重停靠时沿用；默认屏外）。
    park_target: parker::ParkTarget,
    /// G-虚拟显示器：本次会话是否用了虚拟屏停靠（结束时 `try_disable` 用）。
    virtual_parked: bool,
    blind: parker::ParkedBlindWatch,
    /// 盲视触发过还原后，本会话不再重新停靠（避免“停靠→黑帧→还原→停靠”死循环）。
    blind_unparked: bool,
    watcher: NotifyWatcher,
    ring: FrameRing,
    notify: Arc<Feed>,
    sampling: SharedSampling,
    diagnostics: Arc<diagnostics::DiagnosticWriter>,
    collection: Option<Arc<collection::Collector>>,
    archive: Option<match_archive::MatchArchive>,
    data_dir: PathBuf,
    hwnd: isize,
    /// 捕获后端是否为进程内 WGC（停靠后仍能取到屏外窗口画面；DXGI 整屏不行）。
    backend_wgc: bool,
    /// R1-① XInputProxy 看门狗：会话开始 30s 后查一次 `proxy_seen`（游戏进程
    /// 是否真的在读共享内存）；`None` = 非代理后端，不查。查过一次后置 `None`。
    proxy_seen_deadline: Option<Instant>,
    /// 看门狗已查过（只报一次，不每拍刷屏）。
    proxy_seen_checked: bool,
    /// G32：上次尝试重建手柄的时刻（重建失败后 2s 内不重复重建；
    /// C# 重建失败后等 2000ms 才下一轮，v2 节拍约 200ms，不节流会每拍重建）。
    pad_last_rebuild_attempt: Option<Instant>,
    /// G32：代理 `proxy_seen` 下次周期检查时刻（首次检查后每 30s 查一次；
    /// `None` = 非代理后端，不查）。
    proxy_seen_next_check: Option<Instant>,
    /// 重建请求发出后的单调时间；只有晚于它的回报才算新响应。
    proxy_rebuild_pending_verdict: Option<u64>,
    /// P1-5：上次记“代理 DLL 已加载、游戏尚未轮询，继续等待”日志的时刻
    ///（60s 节流，不刷屏）。
    last_proxy_loaded_wait_log: Option<Instant>,
    /// G32：会话是否配了隐藏物理手柄（ViGEm 重建时按 C# 口径重藏一次）。
    hide_physical: bool,
}

/// R1-① XInputProxy 看门狗：会话开始后多久查一次 `proxy_seen`，以及“新鲜”的判定窗口。
#[cfg(target_os = "windows")]
const PROXY_SEEN_CHECK_DELAY: Duration = Duration::from_secs(30);

/// 游戏进程存活检查间隔（整屏捕获下唯一可靠的「游戏还在不在」信号）。
const GAME_CHECK_INTERVAL: Duration = Duration::from_secs(1);
/// 连续多久查不到游戏进程才停机：正常重启在 `do_restart_game` 同步分支里完成，
/// 这里保留 3 秒短暂宽限防止进程快照瞬时抖动，确认退出后立即停机。
const GAME_GONE_GRACE: Duration = Duration::from_secs(3);

/// 进程消失判定（纯函数，便于改宽限时长时单测）。`running=true` 时清零
/// 计时；否则从第一次查不到开始累计，超过 `grace` 才返回 true。
#[cfg(target_os = "windows")]
fn game_process_gone(
    gone_since: &mut Option<Instant>,
    now: Instant,
    running: bool,
    grace: Duration,
) -> bool {
    if running {
        gone_since.take();
        return false;
    }
    let since = gone_since.get_or_insert(now);
    now.duration_since(*since) >= grace
}
#[cfg(target_os = "windows")]
const PROXY_SEEN_FRESH_MS: u64 = 5_000;

/// 工作循环里的手柄输出（W3-B(b)）：按 `AppConfig.Pad.Backend` 二选一，
/// 引擎只认 `PadSink`，不知道具体后端。
#[cfg(target_os = "windows")]
enum WorkerPad<'m> {
    /// XInputProxy：写共享内存，游戏目录里的代理 DLL 消费。
    Proxy(v2_input::PadWriter<'m>),
    /// ViGEmBus：直连虚拟手柄驱动。
    Vigem(VigemPad),
}

#[cfg(any(target_os = "windows", test))]
fn sample_proxy_reply(
    read: impl FnOnce() -> v2_input::pad::ProxyReply,
    clock: impl FnOnce() -> u64,
) -> (v2_input::pad::ProxyReply, u64) {
    // A game poll may update the heartbeat during the read. Compare it
    // against a clock sample taken after that read, never against an older one.
    let reply = read();
    (reply, clock())
}

#[cfg(test)]
mod proxy_heartbeat_sampling_tests {
    use super::sample_proxy_reply;
    use std::cell::Cell;
    use v2_input::pad::ProxyReply;

    #[test]
    fn concurrent_heartbeat_is_not_compared_to_an_older_clock() {
        let time = Cell::new(100);
        let (reply, checked_at) = sample_proxy_reply(
            || {
                time.set(101);
                ProxyReply { seen_at_ms: Some(101), pid: 21528, calls: 103 }
            },
            || time.get(),
        );
        assert_eq!(reply.age_ms(checked_at), Some(0));
        assert!(reply.fresh(checked_at, 5_000));
        assert!(reply.observed_after(100, checked_at));
        assert!(!reply.fresh(checked_at + 5_001, 5_000));
        assert!(!reply.fresh(100, 5_000));
        assert!(!ProxyReply::default().fresh(checked_at, 5_000));
    }
}

#[cfg(target_os = "windows")]
impl WorkerPad<'_> {
    fn timed_proxy_reply(&self) -> Option<(v2_input::pad::ProxyReply, u64)> {
        match self {
            Self::Proxy(w) => Some(sample_proxy_reply(|| w.proxy_reply(), v2_input::shm::tick_ms)),
            Self::Vigem(_) => None,
        }
    }

    /// G32：取走本拍 ViGEm 提交失败次数（宿主按拍折叠成一次失败事件
    /// 喂给 `PadRebuildTracker`）；代理提交永不失败，恒 0。
    fn take_pad_submit_failures(&mut self) -> u32 {
        match self {
            Self::Proxy(_) => 0,
            Self::Vigem(v) => v.take_submit_failures(),
        }
    }

    /// G32：最近一次提交失败的原文（日志行「连续第 N 次：…」用；
    /// 代理恒 `None`，日志改用 `proxy_seen` 陈旧说明）。
    fn last_pad_submit_error(&self) -> Option<String> {
        match self {
            Self::Proxy(_) => None,
            Self::Vigem(v) => v.last_submit_error_text(),
        }
    }
}

#[cfg(target_os = "windows")]
impl PadSink for WorkerPad<'_> {
    fn publish(&mut self, state: &v2_input::PadState) {
        match self {
            Self::Proxy(w) => {
                let _ = w.publish(state);
            }
            Self::Vigem(v) => v.publish(state),
        }
    }
    fn heartbeat(&mut self, now_ms: u64) {
        match self {
            Self::Proxy(w) => w.heartbeat(now_ms),
            Self::Vigem(v) => v.heartbeat(now_ms),
        }
    }
    fn panic_release(&mut self) {
        match self {
            Self::Proxy(w) => w.panic_release(),
            Self::Vigem(v) => v.panic_release(),
        }
    }
}

#[cfg(any(windows, test))]
struct SteamGuardedPad<'a> {
    inner: &'a mut dyn PadSink,
    verified: &'a dyn Fn() -> bool,
    stop: &'a AtomicBool,
    blocked: bool,
}

#[cfg(any(windows, test))]
impl PadSink for SteamGuardedPad<'_> {
    fn publish(&mut self, pad: &v2_input::PadState) {
        if *pad == v2_input::PadState::neutral() {
            self.inner.publish(pad);
        } else if !self.blocked && !self.stop.load(Ordering::Acquire) {
            if (self.verified)() {
                self.inner.publish(pad);
            } else {
                self.blocked = true;
                self.stop.store(true, Ordering::Release);
                self.inner.panic_release();
            }
        }
    }
    fn heartbeat(&mut self, now_ms: u64) { self.inner.heartbeat(now_ms); }
    fn panic_release(&mut self) { self.inner.panic_release(); }
}

#[cfg(test)]
mod steam_input_gate_tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn account_change_releases_controller_and_blocks_all_following_buttons() {
        #[derive(Default)]
        struct Pad(Vec<v2_input::PadState>);
        impl PadSink for Pad {
            fn publish(&mut self, state: &v2_input::PadState) { self.0.push(*state); }
            fn heartbeat(&mut self, _: u64) {}
            fn panic_release(&mut self) { self.0.push(v2_input::PadState::neutral()); }
        }
        let valid = Cell::new(true);
        let stop = AtomicBool::new(false);
        let mut pad = Pad::default();
        let down = v2_input::PadState::neutral().with_button(1);
        let verify = || valid.get();
        let mut gate = SteamGuardedPad { inner: &mut pad, verified: &verify, stop: &stop, blocked: false };
        gate.publish(&down);
        valid.set(false);
        gate.publish(&down);
        assert!(gate.blocked);
        assert!(stop.load(Ordering::Acquire));
        valid.set(true);
        gate.publish(&down);
        assert_eq!(pad.0, [down, v2_input::PadState::neutral()]);
    }
}

#[cfg(windows)]
fn stop_for_changed_steam_account(state: &Arc<Mutex<HostState>>, stop: &AtomicBool) {
    let message = "Steam 登录会话与目标账号不一致或已失效，已停止任务，不再发送按键。";
    stop.store(true, Ordering::Release);
    lock(state).note_error(message.into());
}

/// 恢复真实手柄禁用记录并记日志（G10-③；`BotHost::restore_pending_pads`
/// 与工作循环共用同一份实现）。触发条件与原版一致（`MainWindow.Navigation.cs`
/// `EnsurePadEnvironmentAsync` / `MainWindow.xaml.cs:566`
/// `RestoreDisabledPadsIfNeeded`）：禁用记录 **或** 实机扫描到已禁用手柄
/// 任一成立即恢复——记录丢失时扫描兜底（`has_disabled_gamepad`）。
/// 恢复前先推原版检测行（触发点文案与原版一致：启动时 / 停止后 /
/// Worker 断开时）。无记录且无已禁用节点时直接返回；恢复失败时记录保留、
/// 缺失节点正常留待重试，只记日志；实际恢复错误继续告警。
#[cfg(target_os = "windows")]
pub(super) fn restore_pads_logged(state: &Arc<Mutex<HostState>>, data_dir: &Path, trigger: &str) {
    if !has_pending_restore(data_dir) && !has_disabled_gamepad().unwrap_or(false) {
        return;
    }
    lock(state).push_log(
        "info",
        format!("检测到仍被禁用的真实手柄，正在恢复（{trigger}）…"),
    );
    match restore_physical_pads(data_dir) {
        Ok(r) => {
            let level = if r.success || r.deferred_missing_devices { "info" } else { "warn" };
            lock(state).push_log(level, r.message);
        }
        Err(e) => lock(state).push_log(
            "warn",
            format!(
                "恢复真实手柄失败（{e}）：禁用记录已保留，请以管理员身份运行一次 eFootball Bot 后重试"
            ),
        ),
    }
}

/// Windows 真机循环：装配捕获器 + 视觉管线 + 手柄共享内存后，
/// 每轮调 `run_step`（200ms 节拍）再调 `poll_side_channels`。
/// 任一步装配失败 → 记错误后退到降级循环（与 Linux 同款空转，不崩）；
/// 唯一例外是 ViGEm 绑定硬失败：直接结束会话（`PadBindFailed`），
/// 不降级空转（见该分支注释）。
#[cfg(target_os = "windows")]
fn worker_loop_windows(deps: LoopDeps) {
    use v2_vision::{Capturer, Vision, VisionOptions};

    unsafe {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }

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
    match setup_ort_dylib() {
        Some(p) => lock(&state).push_log(
            "info",
            format!("onnxruntime.dll 已定位：{}", p.display()),
        ),
        None if std::env::var_os("ORT_DYLIB_PATH").is_some() => lock(&state).push_log(
            "info",
            "ORT_DYLIB_PATH 已设置，沿用现值",
        ),
        None => lock(&state).push_log(
            "warn",
            "未找到 onnxruntime.dll（exe 旁 / resources / 当前目录均无）：将回退系统 DLL，可能因版本过低导致视觉装配失败",
        ),
    }

    // 模型目录：进程内配置里的 `ModelsDir`（历史段名 `VisionSidecar`） 优先，否则按安装/开发布局找。
    // 视觉选项一并从 `AppConfig.ocr_perf` 取（C12 接线）；手柄后端与接管开关
    // 也在这里一次读出（W3-B(b)(c)(d)）。
    let (
        models_dir,
        ep,
        vision_options,
        _cfg_wgc,
        pad_backend,
        hide_physical,
    ) = {
        let guard = lock(&engine);
        let Some(e) = guard.as_ref() else {
            return;
        };
        let cfg = e.config();
        let models = resolve_models_dir(&cfg.vision_runtime.models_dir, &data_dir);
        let options = VisionOptions {
            det_limit: cfg.ocr_perf.det_limit_side_length.max(0) as u32,
            line_reread: cfg.ocr_perf.line_reread,
            max_lines: 12,
            // W3-B(d)：不再硬编码 true，从 `AppConfig.OcrPerf.PreferInt8`
            // 取（默认 true，与 C# `RapidV6OcrBackend(preferInt8 = true)` 一致；
            // 缺失自动回退 fp32，`VisionOptions::default()` 也是 true）。
            prefer_int8: cfg.ocr_perf.prefer_int8,
            // P2-3：PP-OCRv6 模型档位跟配置走（Tiny 走 models/v6_tiny/，
            // 三件套缺失时回退 Small；`..default()` 会永远 Small）。
            tier: cfg.ocr_tier,
            low_cpu_impact: cfg.ocr_perf.desktop_smooth_mode,
            ..VisionOptions::default()
        };
        let wgc = cfg.capture_mode == v2_core::config::CaptureMode::Wgc;
        (
            models,
            cfg.vision_runtime.ep.clone(),
            options,
            wgc,
            cfg.pad.backend,
            cfg.hid_hide.hide_physical_gamepad,
        )
    };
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
                StopReason::GameWindowGone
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
    let mut via_auto = false;
    let capturer: Box<dyn Capturer> = {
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
    let requested_tier = vision_options.tier;
    let mut vision: Vision = match BotEngine::load_vision_with_options(
        &models_dir,
        &ep,
        vision_options.clone(),
    ) {
        Ok(v) => v,
        Err(err) => {
            return worker_loop_degraded(deps_for_degraded(), err.to_string());
        }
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
    if hide_physical {
        match hide_physical_pads(&data_dir) {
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
    // W3-B(b)：按 `AppConfig.Pad.Backend` 选手柄后端（旧版无视配置、永远走代理
    // 共享内存，配了 ViGEm 也白配）。装配失败时先把刚禁的手柄恢复了再降级，
    // 否则用户连手动玩都玩不了。
    // 代理后端先建映射（ViGEm 不走共享内存）：映射必须比 writer 活得久，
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
        PadBackendKind::Vigem => None,
    };
    let mut pad: WorkerPad = match pad_backend {
        PadBackendKind::Vigem => match VigemPad::connect() {
            Ok(mut vigem_pad) => {
                // G10-②：连接后立刻做微码见证：虚拟手柄落在 slot0，游戏才会响应。
                let mut witness_blocked = false;
                let witness = if let Some(session) = steam_input.as_ref() {
                    let pad_ref = std::cell::RefCell::new(&mut vigem_pad);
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
                    witness_with_pad(&mut vigem_pad, IDENTITY_CODE)
                };
                let cancelled = stop.load(Ordering::Acquire);
                if cancelled || witness_blocked || steam_input.as_ref().is_some_and(|session| !session.verified()) {
                    vigem_pad.panic_release();
                    drop(vigem_pad);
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
                    vigem_pad.is_connected(),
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
                    lock(&state)
                        .note_error(format!("虚拟手柄未落在玩家 1：{desc}，游戏不响应 bot 输入"));
                }
                WorkerPad::Vigem(vigem_pad)
            }
            Err(err) => {
                // 复验 3 任务 3：ViGEm 绑定硬失败不再退降级循环空转——
                // 降级循环要等用户手动停才退出，期间状态栏显示“运行中”，
                // 与“手柄根本没连上”的事实不符。先把刚禁的手柄恢复了，
                // 再记错误、直接结束会话（`finish_worker` 落 `running=false`
                // + 终态行“原因=手柄绑定失败 · 最后错误：…”）。
                restore_pads_logged(&state, &data_dir, "Worker 断开时");
                let msg = format!(
                    "虚拟手柄（ViGEm）连接失败：{err}；请按上述原因处理，或把手柄后端切回 XInputProxy"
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
            WorkerPad::Proxy(w)
        }
    };
    // G30：包一层 TappingCapturer（帧环 + 陈旧跟踪），决策路径不受影响。
    let tapping = frame_ring::TappingCapturer::new(capturer, Arc::clone(&ring));
    let stale = tapping.stale();
    // G24：停靠（只在 WGC 捕获下启用——DXGI 整屏拿不到屏外窗口画面，
    // 盲视会误触发还原；配置开了但后端是 DXGI 时记 warn 并跳过停靠）。
    // G-虚拟显示器：配置开启时先确保虚拟显示器（安装/激活最长等 35s+，
    // 在后台线程做），成功则停到虚拟屏左上角，失败记 warn 回退屏外停靠。
    let mut parker = None;
    let mut park_target = parker::ParkTarget::Offscreen;
    let mut virtual_display_enabled = false;
    {
        let (cfg_enabled, transparent_ct, watchdog_ms, vpark) = lock(&engine)
            .as_ref()
            .map(|e| {
                (
                    e.config().background_parking.enabled,
                    e.config().background_parking.transparent_click_through,
                    e.config().background_parking.watchdog_interval_ms,
                    e.config().virtual_display_park.clone(),
                )
            })
            .unwrap_or((false, false, 2500, Default::default()));
        let can_park_backend = backend_wgc || backend_gdi;
        if cfg_enabled && hwnd != 0 {
            if can_park_backend {
                if vpark.enabled {
                    // 分辨率非法（≤0）时用 1920×1080 兜底并记 warn。
                    let (w, h) = if vpark.desktop_width > 0 && vpark.desktop_height > 0 {
                        (vpark.desktop_width, vpark.desktop_height)
                    } else {
                        lock(&state).push_log(
                            "warn",
                            format!(
                                "虚拟显示器分辨率非法（{}×{}），用 1920×1080",
                                vpark.desktop_width, vpark.desktop_height
                            ),
                        );
                        (1920, 1080)
                    };
                    let state_ref = &state;
                    let mut log = |level: &str, msg: &str| {
                        lock(state_ref).push_log(level, msg.to_string());
                    };
                    if let Some(screen) = virtual_display::ensure_enabled(w, h, &mut log) {
                        virtual_display_enabled = true;
                        park_target = parker::ParkTarget::Virtual {
                            x: screen.x,
                            y: screen.y,
                        };
                    } else {
                        lock(&state).push_log("warn", "虚拟显示器不可用，已回退到屏外停靠");
                    }
                } else if transparent_ct && backend_wgc {
                    park_target = parker::ParkTarget::TransparentClickThrough;
                }
                match parker::Parker::start_with_options(
                    hwnd,
                    &data_dir,
                    park_target,
                    Duration::from_millis(watchdog_ms.clamp(500, 60_000) as u64),
                ) {
                    Ok(p) => {
                        // P2-14：停靠记录落盘失败要记 error（崩溃后无法按记录还原窗口）。
                        if let Some(e) = p.record_save_error() {
                            lock(&state).push_log(
                                "error",
                                format!("停靠记录保存失败（崩溃后无法自动还原窗口）：{e}"),
                            );
                        }
                        if matches!(park_target, parker::ParkTarget::Virtual { .. }) {
                            lock(&state).push_log("info", "游戏窗口已停靠到虚拟显示器");
                        } else if matches!(park_target, parker::ParkTarget::TransparentClickThrough) {
                            lock(&state).push_log("info", "游戏窗口已启用透明穿透后台停靠");
                        } else {
                            lock(&state).push_log("info", "游戏窗口已停靠到屏幕外");
                        }
                        parker = Some(p);
                    }
                    Err(e) => {
                        lock(&state).push_log("warn", format!("停靠失败（继续前台挂机）：{e}"))
                    }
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
        park_target,
        virtual_parked: virtual_display_enabled,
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
        backend_wgc,
        proxy_seen_deadline: if matches!(
            pad_backend,
            PadBackendKind::XInputProxy | PadBackendKind::Unknown(_)
        ) {
            Some(Instant::now() + PROXY_SEEN_CHECK_DELAY)
        } else {
            None
        },
        proxy_seen_checked: false,
        pad_last_rebuild_attempt: None,
        proxy_seen_next_check: None,
        proxy_rebuild_pending_verdict: None,
        last_proxy_loaded_wait_log: None,
        hide_physical,
    };
    // G-教学：轨迹落 `data/traces/`（C# `data\traces\` 同款）。
    if let Some(e) = lock(&engine).as_mut() {
        e.set_teaching_data_dir(&data_dir.join("traces"));
    }
    // N15：pad 的所有权在工作循环内——无论正常停机、panic 捕获后
    // 还是 stop 超时后线程自行退出，循环结束时都调 `panic_release()`
    //（代理：拉 PANIC 总闸 + 发布一次中性状态；ViGEm：发一次中性状态），
    // 不让手柄停在半按状态。
    // N3：每拍包 `catch_unwind`，panic 后记日志并退出循环（不再静默死亡）。
    {
        let mut st = lock(&state);
        st.worker_activity = WorkerActivity::Running;
        st.capture_active = Some(tick_state.capturer.backend_name());
        st.ocr_tier_active = Some(match vision.ocr_tier() {
            v2_core::config::OcrModelTier::Tiny => "Tiny",
            v2_core::config::OcrModelTier::Small => "Small",
            _ => "未知",
        });
        st.inference_backend_active = Some(vision.effective_backend_label());
        st.inference_threads_active = Some(vision.inference_threads_active());
        st.inference_fallback_cpu = vision.fell_back_to_cpu();
    }
    let (engine_stopped, reason) = worker_loop_windows_tick(
        &engine,
        &state,
        &stop,
        &mut tick_state,
        &mut vision,
        &mut pad,
        || BotEngine::load_vision_with_options(&models_dir, &ep, vision_options.clone())
            .map_err(|err| err.to_string()),
    );
    let stats_saved = cleanup_before_terminal_io(
        || {
            // Release input before device/window cleanup or writes. A failed
            // neutral submission is reported but does not bypass restoration.
            pad.panic_release();
            let submit_error = (pad.take_pad_submit_failures() != 0)
                .then(|| pad.last_pad_submit_error().unwrap_or_else(|| "原因未知".into()));
            // Drop the parker (restoring the window) before any device or
            // display cleanup which may take longer than a native window move.
            let virtual_display_enabled = tick_state.virtual_parked;
            drop(tick_state);
            if let Some(detail) = submit_error {
                lock(&state).push_log("warn", format!("停机时虚拟手柄提交失败（仍会断开设备）：{detail}"));
            }
            restore_pads_logged(&state, &data_dir, "Worker 断开时");
            if virtual_display_enabled {
                let mut log = |level: &str, msg: &str| {
                    lock(&state).push_log(level, msg.to_string());
                };
                virtual_display::try_disable(&mut log);
            }
        },
        || {
            if let Some(e) = lock(&engine).as_mut() {
                e.flush_teaching();
            }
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
            if reason == StopReason::GameWindowGone && !stop.load(Ordering::Acquire) {
                let summary = {
                    let st = lock(&state);
                    session_events::NotifyWatcher::format_stop_notice(
                        st.stop_reason.as_deref().or(Some("游戏进程已退出，自动停止挂机")),
                        st.matches_done,
                        st.key_matches,
                        st.maxed_count,
                    )
                };
                notify.stopped(&summary);
                notify.session_stop();
            }
            wait_for_daily_stats(stats_writer, &state)
        },
    );
    // G35：AutoCloseWhenDone——引擎自停（非用户点停止）且配置开启时，
    // 停靠已还原（Parker::drop），通知已推，退出应用。
    let completed = engine_stopped && stats_saved && !stop.load(Ordering::Acquire)
        && lock(&engine).as_ref().is_some_and(|engine| engine.task_completed() && !engine.config().dry_run);
    {
        let mut st = lock(&state);
        st.rotation_completed = completed;
        // The rotation supervisor owns the transition. No process exit or tray
        // hide until the user can see any switch/login failure.
        if st.rotation_owner.is_some() {
            return;
        }
    }
    if completed {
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
            let (ok, msg) = crate::restart::kill_game_tree_stop_aware(|| stop.load(Ordering::Acquire));
            lock(&state).push_log(if ok { "info" } else { "warn" }, format!("达标后关闭游戏：{msg}"));
            if stop.load(Ordering::Acquire) { return; }
        }
        #[cfg(target_os = "windows")]
        match power_action.as_str() {
            "shutdown" => {
                let mut cmd = std::process::Command::new("shutdown");
                v2_core::hide_console_window(&mut cmd);
                match cmd
                    .args([
                        "/s",
                        "/t",
                        "60",
                        "/c",
                        "eFootball Bot 已完成全部挂机目标，60 秒后自动关机（可运行 shutdown /a 取消）",
                    ])
                    .status()
                {
                    Ok(status) if status.success() => lock(&state).push_log(
                        "info",
                        "达标完成，已安排 60 秒后自动关机（可在终端运行 shutdown /a 取消）",
                    ),
                    Ok(status) => lock(&state).push_log("warn", format!("安排自动关机失败：{status}")),
                    Err(e) => lock(&state).push_log("warn", format!("安排自动关机失败：{e}")),
                }
            }
            "sleep" => {
                completion::schedule_sleep(&state, &stop, auto_close);
                // The timer owns AutoCloseWhenDone until sleep has been requested.
                if auto_close { return; }
            }
            _ => {}
        }
        if auto_close {
            lock(&state).push_log("info", "打完场次，自动关闭应用（AutoCloseWhenDone）");
            std::process::exit(0);
        }
        // H3：MinimizeToTrayOnDone——自动关闭未开启时，引擎自停且配置开启，
        // 藏进托盘而不是关闭（点托盘图标恢复）；托盘创建失败时记日志，
        // 窗口保持显示，不静默丢状态。
        // 只在 Windows 编译（钩子在 Windows 真机循环里；Linux 是降级循环，
        // 引擎不会自停到这里）。
        #[cfg(target_os = "windows")]
        {
            let minimize_to_tray = lock(&engine)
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
    }
}

#[cfg(target_os = "windows")]
pub(super) use crate::restart::wait_for_game_window_stop_aware;

/// G11：重启游戏编排（C# `BotEngine.RestartGameAsync` 分步口径）。
/// 顺序：停停靠看门狗（不还原）→ 杀整棵进程树等 15s → 拉起（Steam→等 8s→exe）
/// → 等窗口 120s（客户区>100×100）→ 重绑捕获/停靠 → 契约 3 回调。
/// 返回 `(成功, 新 hwnd)`；失败时已调 `note_restart_result(false)`，
/// 调用方按 C# 口径决定是否停机（拉起/等窗失败 → 停机；杀不干净 → 不停机，继续跑）。
/// P1-5：编排全程可打断——每步之间查 `stop`，等窗 120s 走
/// `wait_for_game_window_stop_aware`；用户点停止时立即放弃重启回循环顶
/// 退出；等待游戏进程退出时同样定期检查停止标志。
#[cfg(target_os = "windows")]
fn do_restart_game(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
    tick: &mut WindowsTickState,
    stop: &Arc<AtomicBool>,
) -> (bool, isize) {
    let log = |state: &Arc<Mutex<HostState>>, level: &str, msg: String| {
        lock(state).push_log(level, msg);
    };
    // 停机信号已置位：直接放弃重启（调用方 `continue` 回循环顶即退出）。
    if stop.load(Ordering::Relaxed) {
        log(state, "info", "重启游戏已取消（用户停止）".to_string());
        note_restart(engine, false);
        return (false, tick.hwnd);
    }
    // ① 停停靠看门狗（不还原；C# `StopWatchdogOnly`）。
    let was_parked = tick.parker.is_some() && !tick.blind_unparked;
    if let Some(p) = tick.parker.as_mut() {
        p.stop_watchdog_only();
    }
    // ② 杀整棵进程树，等 15s。
    let (killed, kill_msg) = restart::kill_game_tree_stop_aware(|| stop.load(Ordering::Relaxed));
    log(state, "info", format!("重启游戏：{kill_msg}"));
    if stop.load(Ordering::Relaxed) {
        log(state, "info", "重启游戏已取消（用户停止）".to_string());
        note_restart(engine, false);
        return (false, tick.hwnd);
    }
    if !killed {
        // 未退干净：放弃重启，恢复停靠（C# 同款），场景保持请求标记，
        // 熔断在引擎侧（契约 3 传 false 即烧一次额度）。
        if !restart::is_elevated() {
            log(
                state,
                "warn",
                "重启失败：游戏进程 15s 内未退干净，且本程序未提权（可能被 UIPI 挡住），请以管理员身份运行后重试"
                    .to_string(),
            );
        }
        if let Some(p) = tick.parker.take() {
            drop(p); // 还原窗口（Parker::drop → stop）。
        }
        // 旧窗口还在：重新停靠（尽力而为；沿用本次会话的停靠目标）。
        if was_parked && tick.hwnd != 0 {
            match parker::Parker::start_with_target(tick.hwnd, &tick.data_dir, tick.park_target) {
                Ok(p) => {
                    // P2-14：停靠记录落盘失败要记 error（崩溃后无法按记录还原窗口）。
                    if let Some(e) = p.record_save_error() {
                        log(
                            state,
                            "error",
                            format!("停靠记录保存失败（崩溃后无法自动还原窗口）：{e}"),
                        );
                    }
                    tick.parker = Some(p);
                }
                Err(e) => log(state, "warn", format!("重启放弃后重新停靠失败：{e}")),
            }
        }
        note_restart(engine, false);
        return (false, tick.hwnd);
    }
    // 旧进程已杀干净：立即清除旧停靠实例，防止后续步骤失败时 Parker::drop 对死/复用 HWND 调 SetWindowPos。
    let _ = tick.parker.take();
    // ③ 拉起：Steam 链路优先，等 8s 见进程才报成功，否则回退 exe 直启。
    let launch = if let Some(session) = tick.steam_input.as_ref() {
        session.restart_game_client(stop).map(|()| "已用核对过的 Steam 会话启动游戏。".into())
    } else {
        let cfg = AppConfig::load_from(&config_path(&tick.data_dir), false).unwrap_or_default();
        crate::tools::try_launch_game(&cfg)
    };
    match launch {
        Ok(msg) => log(state, "info", format!("重启游戏：{msg}")),
        Err(e) => {
            log(state, "error", format!("重启游戏拉起失败：{e}"));
            note_restart(engine, false);
            return (false, tick.hwnd);
        }
    }
    if stop.load(Ordering::Relaxed) {
        log(state, "info", "重启游戏已取消（用户停止）".to_string());
        note_restart(engine, false);
        return (false, tick.hwnd);
    }
    // ④ 等窗口 120s（客户区>100×100），可打断版（见上）。
    let found = wait_for_game_window_stop_aware(
        &|| crate::tools::find_game_window().map(|h| (h.0 as isize, String::new())),
        &|hwnd| client_size_of(hwnd),
        stop,
        restart::WINDOW_WAIT,
    );
    let Some((new_hwnd, _)) = found else {
        if stop.load(Ordering::Relaxed) {
            log(state, "info", "重启游戏已取消（用户停止）".to_string());
        } else {
            log(
                state,
                "error",
                "重启游戏：120s 内未等到游戏窗口，停机".to_string(),
            );
        }
        note_restart(engine, false);
        return (false, tick.hwnd);
    };
    tick.hwnd = new_hwnd;
    if stop.load(Ordering::Relaxed) {
        log(state, "info", "重启游戏已取消（用户停止）".to_string());
        note_restart(engine, false);
        return (false, tick.hwnd);
    }
    // ⑤ 重绑捕获/停靠（偏好文件落真实数据目录，与首选打开同口径）。
    let rebuilt = {
        let guard = lock(engine);
        match guard.as_ref() {
            Some(e) => e.open_capturer_with_data_dir(new_hwnd, &tick.data_dir),
            None => return (false, tick.hwnd),
        }
    }.and_then(|session| {
        capture_recovery::validate_session(session, || stop.load(Ordering::Acquire))
            .map_err(Into::into)
    });
    let capture_rebound = rebuilt.is_ok();
    tick.rebind_required = !capture_rebound;
    tick.capture_retry = Default::default();
    match rebuilt {
        Ok(c) => {
            tick.backend_wgc = c.backend_name() == "wgc";
            tick.capturer = frame_ring::TappingCapturer::with_tracker(
                c,
                Arc::clone(&tick.ring),
                Arc::clone(&tick.stale),
            );
            if let Ok(mut stale) = tick.stale.lock() {
                stale.note_frame(Instant::now());
            }
            tick.last_hwnd_gone = None;
            tick.hwnd = new_hwnd;
        }
        Err(e) => {
            // C# 口径：捕获重绑失败仍返回 true（主循环自动重建）。
            log(
                state,
                "warn",
                format!("重启后捕获重绑失败（主循环将自动重建）：{e}"),
            );
        }
    }
    if was_parked && capture_rebound && matches!(tick.capturer.backend_name(), "wgc" | "gdi") {
        match parker::Parker::start_with_target(new_hwnd, &tick.data_dir, tick.park_target) {
            Ok(p) => {
                // P2-14：停靠记录落盘失败要记 error（崩溃后无法按记录还原窗口）。
                if let Some(e) = p.record_save_error() {
                    log(
                        state,
                        "error",
                        format!("停靠记录保存失败（崩溃后无法自动还原窗口）：{e}"),
                    );
                }
                tick.parker = Some(p);
            }
            Err(e) => log(state, "warn", format!("重启后重新停靠失败：{e}")),
        }
    }
    let mute_game = lock(engine)
        .as_ref()
        .is_some_and(|e| e.config().audio.mute_game);
    if mute_game {
        let (ok, msg) = audio::set_game_muted(true);
        if ok {
            lock(state).game_muted_by_bot = true;
        }
        log(state, if ok { "info" } else { "warn" }, format!("重启后游戏静音：{msg}"));
    }
    note_restart(engine, true);
    log(state, "info", "重启游戏成功，继续挂机".to_string());
    (true, new_hwnd)
}

/// 契约 3 回调（引擎侧消费：失败时场景保持请求标记、熔断 3 次停用）。
#[cfg(target_os = "windows")]
fn note_restart(engine: &Arc<Mutex<Option<BotEngine>>>, restarted: bool) {
    if let Some(e) = lock(engine).as_mut() {
        e.note_restart_result(restarted);
    }
}

/// 取窗口客户区尺寸（等窗口 120s 时用；失败返回 None）。
#[cfg(target_os = "windows")]
fn client_size_of(hwnd: isize) -> Option<(i32, i32)> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let h = HWND(hwnd as *mut core::ffi::c_void);
    let mut rect = RECT::default();
    unsafe { GetClientRect(h, &mut rect) }.ok()?;
    Some((rect.right - rect.left, rect.bottom - rect.top))
}

/// G32：一次重建尝试的结果。ViGEm 当场可判（`IsConnected`）；代理
/// `reclaim` 无返回值，裁决延迟到下次 `proxy_seen` 周期检查。
#[cfg(target_os = "windows")]
enum PadRebuildOutcome {
    /// ViGEm 重建已出结果（`true` = 已重连且 `IsConnected`）。
    Rebuilt(bool),
    /// 代理夺回已发出，待下次 `proxy_seen` 检查裁决。
    VerdictPending,
}

/// G32：按 C# `BotEngine.ReconnectPadAsync`（`:1592`）重建手柄。
///
/// - ViGEm：`Disconnect` → 配了隐藏物理手柄则重藏一次（+300ms）
///   → 等 500ms → `Connect`，`IsConnected` 真即成功；
///   （C# 只判 `IsConnected`，不重做 slot0 见证——与原版同口径；
///   阻塞约 500–800ms，节拍顺延一拍，C# 异步等待同理。）
/// - 代理：`PadWriter::reclaim` 夺回映射（写头 + 发布中性状态），
///   返回 [`PadRebuildOutcome::VerdictPending`]。
#[cfg(target_os = "windows")]
fn rebuild_pad(pad: &mut WorkerPad, hide_physical: bool, data_dir: &Path) -> PadRebuildOutcome {
    match pad {
        WorkerPad::Vigem(_) => {
            if let WorkerPad::Vigem(old) = pad {
                old.disconnect();
            }
            if hide_physical {
                if let Err(e) = hide_physical_pads(data_dir) {
                    eprintln!("[v2-input] ViGEm 重建时重藏物理手柄失败：{e}");
                }
                std::thread::sleep(Duration::from_millis(300));
            }
            std::thread::sleep(Duration::from_millis(500));
            match VigemPad::connect() {
                Ok(new_pad) => {
                    let ok = new_pad.is_connected();
                    *pad = WorkerPad::Vigem(new_pad);
                    PadRebuildOutcome::Rebuilt(ok)
                }
                Err(e) => {
                    eprintln!("[v2-input] ViGEm 重建连接失败：{e}");
                    PadRebuildOutcome::Rebuilt(false)
                }
            }
        }
        WorkerPad::Proxy(w) => {
            w.reclaim(
                std::process::id(),
                v2_input::pad::TARGET_GLOBAL,
                &v2_input::PadState::neutral(),
            );
            PadRebuildOutcome::VerdictPending
        }
    }
}

/// G-教学：游戏窗口是否前台（教学录制门：C# 只在游戏窗口前台时录制；
/// `hwnd == 0` = 未定位到游戏窗口，算非前台）。
#[cfg(target_os = "windows")]
fn is_game_foreground(hwnd: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    if hwnd == 0 {
        return false;
    }
    let fg = unsafe { GetForegroundWindow() };
    fg.0 as isize == hwnd
}

/// G-match_id：排出引擎刚可信关场的对局记录 → 最近对局（上限 20，
/// 新的在前）+ `data/matches.jsonl` 归档 + 对局结束日志行（带 match_id）。
/// 无记录时什么都不做；归档失败只记 warn，不中断循环。
#[cfg(target_os = "windows")]
fn apply_finished_match(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
    archive: Option<&match_archive::MatchArchive>,
) {
    let Some(finished) = lock(engine).as_mut().and_then(|e| e.take_finished_match()) else {
        return;
    };
    let record = MatchRecord {
        match_id: finished.match_id.clone(),
        scenario: finished.scenario.clone(),
        started_at: chrono::DateTime::<Local>::from(finished.started_at).to_rfc3339(),
        duration_secs: finished.duration_secs,
        key_match: finished.key_match,
    };
    let archived = archive.ok_or("归档线程不可用").and_then(|archive| {
        let line = serde_json::to_string(&record).map_err(|_| "记录序列化失败")?;
        archive.enqueue(&record.match_id, line)
    });
    if let Err(err) = archived {
        lock(state).push_log("warn", format!("对局未归档（{}）：{err}", record.match_id));
    }
    let scenario = if record.scenario.is_empty() {
        "未知场景"
    } else {
        record.scenario.as_str()
    };
    let kind = if record.key_match {
        "关键场"
    } else {
        "普通场"
    };
    // 先拼好日志行再移交 record（`scenario` 借了 `record.scenario`）。
    let message = format!(
        "对局结束：{}（{}，{}分{:02}秒，{}）",
        finished.match_id,
        scenario,
        finished.duration_secs / 60,
        finished.duration_secs % 60,
        kind
    );
    let mut st = lock(state);
    st.recent_matches.push_front(record);
    while st.recent_matches.len() > 20 {
        st.recent_matches.pop_back();
    }
    st.push_log_full(
        "info",
        LogFields {
            match_id: Some(finished.match_id.clone()),
            ..Default::default()
        },
        message,
    );
}

#[cfg(target_os = "windows")]
fn proxy_diagnostic(
    reply: v2_input::pad::ProxyReply,
    now_ms: u64,
    game_pid: Option<u32>,
    loaded: Option<bool>,
) -> String {
    let module = match (game_pid, loaded) {
        (_, Some(true)) => "已加载",
        (_, Some(false)) => "未加载",
        (None, None) => "未定位到游戏进程",
        (_, None) => "加载状态无法确认",
    };
    let age = match (reply.seen_at_ms, reply.age_ms(now_ms)) {
        (None, _) => "无回报".to_string(),
        (_, Some(age)) => format!("{age}ms"),
        _ => "时间戳无效".to_string(),
    };
    let game = game_pid.map_or_else(|| "未知".to_string(), |pid| pid.to_string());
    format!("DLL={module} · 游戏PID={game} · 回报PID={} · 距上次回报={age} · 读取次数={}", reply.pid, reply.calls)
}

/// G32：每拍的手柄提交失败处理（C# 提交失败分支 `:929` 的宿主侧）。
///
/// 信号源：ViGEm 每拍取走的提交失败计数（已折叠成一拍一次事件）；
/// 代理每 30s 的 `proxy_seen` 周期检查（陈旧 = 一次失败事件，
/// fresh = 成功复位；待裁决的重建由本次检查判胜负）。
/// 返回 `true` = 重建连续失败 2 次，调用方应记错并停机。
#[cfg(target_os = "windows")]
fn handle_pad_rebuild(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
    pad: &mut WorkerPad,
    tick: &mut WindowsTickState,
    now: Instant,
) -> bool {
    let uses_proxy = matches!(pad, WorkerPad::Proxy(_));
    let give_up = |action: PadRebuildAction, state: &Arc<Mutex<HostState>>| -> bool {
        if action == PadRebuildAction::GiveUp {
            let message = if uses_proxy {
                "手柄代理重建失败，请查看最近的代理诊断后重试"
            } else {
                "虚拟手柄重建失败，请检查 ViGEmBus 驱动后重试"
            };
            lock(state).note_error(message.to_string());
            true
        } else {
            false
        }
    };

    let mut failures = pad.take_pad_submit_failures();
    let mut proxy_failure = None;
    // 代理周期性检查（每 30s）：待裁决的重建由本次检查判胜负；
    // 无待裁决时 fresh 复位、stale 按加载状态裁决（P1-5）。
    if let Some(next) = tick.proxy_seen_next_check {
        if now >= next {
            tick.proxy_seen_next_check = Some(now + PROXY_SEEN_CHECK_DELAY);
            let (reply, now_ms) = pad.timed_proxy_reply()
                .unwrap_or_else(|| (v2_input::pad::ProxyReply::default(), v2_input::shm::tick_ms()));
            let fresh = reply.fresh(now_ms, PROXY_SEEN_FRESH_MS);
            let pending = tick.proxy_rebuild_pending_verdict.take();
            // Normal heartbeat polls need no process enumeration. A failed or
            // post-rebuild check records the module verdict separately from the heartbeat.
            let (game_pid, loaded, deployed_after_start) = if !fresh || pending.is_some() {
                let pid = game_pid_from_window();
                let (loaded, deployed) = pid.map(probe_proxy_module).unwrap_or((None, false));
                (pid, loaded, deployed)
            } else {
                (None, None, false)
            };
            let verdict = v2_bot::pad_rebuild::classify_proxy_seen(fresh, loaded, deployed_after_start);
            // 游戏启动早于代理投放：运行中的进程永远不会加载新 DLL，
            // 立即失败并明说完全退出游戏重开，不进重建循环。
            if verdict == ProxySeenVerdict::FailDeployedAfterStart {
                let detail = proxy_diagnostic(reply, now_ms, game_pid, loaded);
                lock(state).note_error(format!(
                    "游戏启动早于手柄代理投放。请完全退出 eFootball，重启后再开始挂机。{STEAM_INPUT_HELP}（{detail}）"
                ));
                return true;
            }
            if let Some(marker) = pending {
                // Preserve the existing recovery policy, but do not claim a
                // successful input round-trip if only the module was observed.
                let ok = matches!(
                    verdict,
                    ProxySeenVerdict::Ok | ProxySeenVerdict::WaitLoadedNotPolling
                );
                let action = lock(engine)
                    .as_mut()
                    .map(|e| e.note_pad_rebuilt(ok))
                    .unwrap_or(PadRebuildAction::None);
                let detail = proxy_diagnostic(reply, now_ms, game_pid, loaded);
                let response = if reply.observed_after(marker, now_ms) {
                    if game_pid == Some(reply.pid) {
                        "收到当前游戏进程的新回报"
                    } else {
                        "收到新回报，但未确认来自当前游戏进程"
                    }
                } else {
                    "未收到可确认的重建后新回报"
                };
                lock(state).push_log(
                    if ok { "info" } else { "warn" },
                    format!("[手柄代理] 重建复查：{response}（{detail}）"),
                );
                if give_up(action, state) {
                    return true;
                }
            } else {
                match verdict {
                    ProxySeenVerdict::Ok | ProxySeenVerdict::WaitLoadedNotPolling => {
                        if let Some(e) = lock(engine).as_mut() {
                            e.note_pad_submit_ok();
                        }
                    }
                    ProxySeenVerdict::Failure => {
                        failures += 1;
                        proxy_failure = Some(format!("[手柄代理] 未收到近期回报（{}）", proxy_diagnostic(reply, now_ms, game_pid, loaded)));
                    }
                    // 已在上面处理（直接停机）。
                    ProxySeenVerdict::FailDeployedAfterStart => unreachable!(),
                }
            }
            // 已加载未轮询：60s 节流记一条“继续等待”，不刷屏、不计失败。
            if verdict == ProxySeenVerdict::WaitLoadedNotPolling {
                let due = tick.last_proxy_loaded_wait_log.is_none_or(|t| {
                    now.duration_since(t) >= Duration::from_secs(60)
                });
                if due {
                    tick.last_proxy_loaded_wait_log = Some(now);
                    lock(state).push_log(
                        "info",
                        format!(
                            "[手柄代理] DLL 已加载，但未收到近期回报；继续等待，不计失败（{}）",
                            proxy_diagnostic(reply, now_ms, game_pid, loaded)
                        ),
                    );
                }
            }
        }
    }
    if failures == 0 {
        if matches!(pad, WorkerPad::Vigem(_)) {
            if let Some(e) = lock(engine).as_mut() {
                e.note_pad_submit_ok();
            }
        }
        return false;
    }
    let action = lock(engine)
        .as_mut()
        .map(|e| e.note_pad_submit_failure())
        .unwrap_or(PadRebuildAction::None);
    let streak = lock(engine)
        .as_ref()
        .map(|e| e.pad_fail_streak())
        .unwrap_or(0);
    let detail = pad
        .last_pad_submit_error()
        .or(proxy_failure)
        .unwrap_or_else(|| "手柄回报状态未知".to_string());
    lock(state).push_log(
        "warn",
        format!("虚拟手柄提交失败（连续第 {streak} 次）：{detail}"),
    );
    match action {
        PadRebuildAction::None => false,
        PadRebuildAction::Rebuild => {
            // 待裁决期间不再重建；2s 节流（C# 重建失败后等 2000ms）。
            if tick.proxy_rebuild_pending_verdict.is_some() {
                return false;
            }
            if let Some(last) = tick.pad_last_rebuild_attempt {
                if now.duration_since(last) < Duration::from_secs(2) {
                    return false;
                }
            }
            tick.pad_last_rebuild_attempt = Some(now);
            lock(state).push_log(
                "warn",
                "虚拟手柄提交连续失败或玩家 1 归属漂移，正在重建控制器自愈…",
            );
            match rebuild_pad(pad, tick.hide_physical, &tick.data_dir) {
                PadRebuildOutcome::Rebuilt(ok) => {
                    let action = lock(engine)
                        .as_mut()
                        .map(|e| e.note_pad_rebuilt(ok))
                        .unwrap_or(PadRebuildAction::None);
                    if ok {
                        lock(state).push_log("info", "虚拟手柄已重建，挂机继续。");
                    }
                    give_up(action, state)
                }
                PadRebuildOutcome::VerdictPending => {
                    tick.proxy_rebuild_pending_verdict = Some(v2_input::shm::tick_ms());
                    false
                }
            }
        }
        PadRebuildAction::GiveUp => give_up(action, state),
    }
}

/// Keep device/window release in a separate phase from terminal file work.
#[cfg(any(target_os = "windows", test))]
fn cleanup_before_terminal_io<T>(cleanup: impl FnOnce(), terminal: impl FnOnce() -> T) -> T {
    cleanup();
    terminal()
}

/// Windows 真机循环的每拍部分（`worker_loop_windows` 的循环体抽出，
/// 以便调用方在循环结束后统一做 `panic_release`）。
/// 返回 `true` 表示引擎自停（`is_stopped`），调用方据此判断 AutoCloseWhenDone。
#[cfg(target_os = "windows")]
fn worker_loop_windows_tick(
    engine: &Arc<Mutex<Option<BotEngine>>>,
    state: &Arc<Mutex<HostState>>,
    stop: &Arc<AtomicBool>,
    tick: &mut WindowsTickState,
    vision: &mut v2_vision::Vision,
    // R1-①：取具体类型 `WorkerPad` 而不是 `dyn PadSink`——看门狗要调
    // `WorkerPad::proxy_seen`（`PadSink` trait 里没有这个方法，pad.rs 不在本组可改范围）。
    // 传给引擎 `run_step` 时仍按 `&mut dyn PadSink` 走（自动强转）。
    pad: &mut WorkerPad,
    reload_vision: impl Fn() -> Result<v2_vision::Vision, String>,
) -> (bool, StopReason) {
    let mut engine_stopped = false;
    let mut recorder = checkpoint::Recorder::new(tick.collection.is_none() && lock(state).rotation_owner.is_none());
    let mut last_step_errored = false;
    // G31 心跳：每 30 分钟写一行（只写文件，不进内存环），定位死亡时间。
    let mut last_heartbeat = Instant::now();
    let reason = loop {
        if stop.load(Ordering::Relaxed) {
            break StopReason::UserStop;
        }
        if tick.steam_input.as_ref().is_some_and(|session| !session.verified()) {
            stop_for_changed_steam_account(state, stop);
            break StopReason::SteamAccountChanged;
        }
        // N17：热键每拍轮询一次（见 `poll_hotkey`）。
        #[cfg(target_os = "windows")]
        if let Some(outcome) = poll_hotkey(state) {
            if apply_hotkey_outcome(state, stop, outcome) {
                continue;
            }
        }
        // 游戏进程存活检查。整屏 DXGI 捕获在游戏退出后照样出桌面帧，
        // 「无新帧 → 停止」那条链走不到；不额外判存活就会继续对着桌面
        // 按键（C# `GameWindow.IsGameWindowAlive` 就是为这个加的）。
        // 用进程表而不是 `find_game_window`：后者排除最小化与屏外停靠。
        if tick.last_game_check.map_or(true, |t| t.elapsed() >= GAME_CHECK_INTERVAL) {
            tick.last_game_check = Some(Instant::now());
            if game_process_gone(
                &mut tick.game_gone_since,
                Instant::now(),
                crate::restart::is_game_running(),
                GAME_GONE_GRACE,
            ) {
                pad.publish(&v2_input::PadState::neutral());
                lock(state).note_stop_reason(
                    "游戏进程已退出，自动停止挂机".to_string(),
                );
                break StopReason::GameWindowGone;
            }
        }
        // 游戏进程已消失、正在等待 3 秒确认窗口期间：保持手柄归中，跳过本拍捕获/识别/操作，
        // 避免触发捕获重建刷屏或误按键。
        if tick.game_gone_since.is_some() {
            pad.publish(&v2_input::PadState::neutral());
            thread::sleep(TICK_INTERVAL);
            continue;
        }
        // R1-① XInputProxy 看门狗（只查一次）：启动门禁只拦得住“DLL 不在盘上”，
        // 拦不住“DLL 在盘上、但游戏在投放前就已启动”（运行中的游戏不会重载 DLL，
        // 共享内存照写无人读）。会话开始 30s 后查一次 `proxy_seen`：游戏在跑
        // 但从未读过 → 记 error + `last_error`（运行条/状态栏“最近错误”可见），
        // 不停机（完全退出游戏重开即恢复）；游戏根本没起来时不报（捕获侧自会处理）。
        if !tick.proxy_seen_checked {
            if let Some(deadline) = tick.proxy_seen_deadline {
                if Instant::now() >= deadline {
                    tick.proxy_seen_checked = true;
                    tick.proxy_seen_deadline = None;
                    // G32：首次检查后每 30s 复查一次 `proxy_seen`（周期性信号：
                    // 游戏中途关闭 / 代理 DLL 掉线时，陈旧即一次失败事件）。
                    tick.proxy_seen_next_check = Some(Instant::now() + PROXY_SEEN_CHECK_DELAY);
                    if let (Some(pid), Some((reply, now_ms))) =
                        (game_pid_from_window(), pad.timed_proxy_reply())
                    {
                        if !reply.fresh(now_ms, PROXY_SEEN_FRESH_MS) {
                            let (loaded, _) = probe_proxy_module(pid);
                            let detail = proxy_diagnostic(reply, now_ms, Some(pid), loaded);
                            let message = format!("[手柄代理] 启动检查未收到近期回报（{detail}）");
                            if loaded == Some(false) {
                                lock(state).note_error(format!("{message}。请完全退出游戏后重启。{STEAM_INPUT_HELP}"));
                            } else {
                                lock(state).push_log(if loaded.is_some() { "info" } else { "warn" }, message);
                            }
                        }
                    }
                }
            }
        }
        let now = Instant::now();
        if last_heartbeat.elapsed() >= Duration::from_secs(30 * 60) {
            last_heartbeat = Instant::now();
            let line = heartbeat_line(&lock(state));
            file_log::write("info", &line);
        }
        // 持续收到黑帧不等于捕获正常。短暂过场仍由引擎安全等待；
        // 超时才走同一套重建节流与熔断，避免一直显示运行中。
        let polled = tick.capturer.take_poll_attempt();
        let (no_frames, persistent_black) = tick
            .stale
            .lock()
            .map(|mut s| {
                if !polled && !tick.rebind_required {
                    s.note_frame(now);
                }
                (s.is_stale(now), s.has_persistent_black())
            })
            .unwrap_or_default();
        let ready = tick.capture_retry.ready(now);
        let menu_stall = ready && tick.collection.is_none()
            && lock(engine).as_mut().is_some_and(BotEngine::take_capture_reopen_request);
        let probe_only = menu_stall && !no_frames && !persistent_black && !tick.rebind_required;
        if ready && (no_frames || persistent_black || tick.rebind_required || menu_stall) {
            tick.capture_retry.begin(now);
            lock(state).task_status.begin_capture();
            let recover_black = persistent_black && !no_frames;
            let rebuilt = match crate::tools::find_game_window() {
                Some(h) => {
                    let hwnd = h.0 as isize;
                    tick.last_hwnd_gone = None;
                    let backend = tick.capture_retry.backend(
                        tick.capturer.backend_name(), recover_black, probe_only,
                    );
                    let cause = if tick.rebind_required { "窗口已更换" }
                        else if probe_only { "菜单停滞" }
                        else if recover_black { "持续黑屏" } else { "无新帧" };
                    lock(state).push_log("warn", format!("捕获{cause}：尝试 {backend}，等待首张可用画面"));
                    // A screen-based backend should not probe an off-screen game.
                    if !probe_only && backend != "wgc" && tick.parker.take().is_some() {
                        tick.blind_unparked = true;
                    }
                    let result = v2_vision::open_capturer_with_data_dir(backend, hwnd, tick.data_dir.clone())
                        .and_then(|session| capture_recovery::validate_session(session, || {
                            stop.load(Ordering::Acquire)
                                || tick.collection.as_ref().is_some_and(|run| run.is_cancelled())
                        }))
                        .map(|session| (session, hwnd));
                    Some(result)
                }
                None if tick.rebind_required => Some(Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound, "重启后未找到可重绑的游戏窗口",
                ))),
                None => {
                    if let Some(first) = tick.last_hwnd_gone {
                        if now.saturating_duration_since(first) >= restart::WINDOW_WAIT {
                            let reason = "捕获中断后 120 秒仍未找到游戏窗口，已停止并请求保存诊断";
                            pad.publish(&v2_input::PadState::neutral());
                            lock(state).note_error(reason.into());
                            lock(state).note_stop_reason(reason.into());
                            tick.diagnostics.dump(&tick.ring, state);
                            break StopReason::GameWindowGone;
                        }
                    } else {
                        tick.last_hwnd_gone = Some(now);
                        lock(state).push_log("warn", "捕获重建未找到游戏窗口，最多等待 120 秒");
                    }
                    None
                }
            };
            let outcome = match rebuilt {
                Some(Ok((c, hwnd))) => {
                    tick.hwnd = hwnd;
                    tick.rebind_required = false;
                    if let Some(e) = lock(engine).as_mut() { e.capture_rebound(); }
                    tick.capture_retry.recovered();
                    {
                        let mut st = lock(state);
                        st.task_status.finish_capture();
                        st.capture_active = Some(c.backend_name());
                        st.push_log("info", format!("捕获已恢复：{} 已收到可用画面", c.backend_name()));
                    }
                    tick.backend_wgc = c.backend_name() == "wgc";
                    if !matches!(c.backend_name(), "wgc" | "gdi") {
                        let _ = tick.parker.take();
                    }
                    tick.capturer = frame_ring::TappingCapturer::with_tracker(
                        c,
                        Arc::clone(&tick.ring),
                        Arc::clone(&tick.stale),
                    );
                    tick.stale
                        .lock()
                        .map(|mut s| s.note_rebuild(true, Instant::now()))
                        .unwrap_or(frame_ring::RebuildOutcome::Ok)
                }
                Some(Err(_)) if stop.load(Ordering::Acquire)
                    || tick.collection.as_ref().is_some_and(|run| run.is_cancelled()) => {
                    break StopReason::UserStop;
                }
                Some(Err(e)) if probe_only => {
                    lock(state).task_status.finish_capture();
                    lock(state).push_log("warn", format!("菜单停滞复核失败，保留原捕获会话：{e}"));
                    frame_ring::RebuildOutcome::Ok
                }
                Some(Err(e)) => {
                    tick.capture_retry.failed();
                    lock(state).push_log("warn", format!("捕获重建未通过首帧验证：{e}"));
                    tick.stale
                        .lock()
                        .map(|mut s| s.note_rebuild(false, now))
                        .unwrap_or(frame_ring::RebuildOutcome::Ok)
                }
                None => frame_ring::RebuildOutcome::Ok,
            };
            if let frame_ring::RebuildOutcome::Fuse(reason) = outcome {
                pad.publish(&v2_input::PadState::neutral());
                {
                    let mut st = lock(state);
                    st.note_error(reason.to_string());
                    st.note_stop_reason(reason.to_string());
                }
                tick.diagnostics.dump(&tick.ring, state);
                break StopReason::EngineStop;
            }
        }
        if tick.collection.as_ref().is_some_and(|run| run.is_cancelled()) {
            break StopReason::UserStop;
        }
        // Never feed the old process's images to the new game's input loop.
        if tick.rebind_required {
            pad.publish(&v2_input::PadState::neutral());
            thread::sleep(TICK_INTERVAL);
            continue;
        }
        let mut steam_blocked = false;
        let mut checkpoint_update = None;
        let mut capture_pending = false;
        let mut reload_requested = false;
        let tick_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut sample = None;
            let ocr_miss;
            let hard_case;
            let (action_desc, error_desc, outcome, stopped, counters, park_restore, dump, stop_note, manual_ticket) = {
                let mut guard = lock(engine);
                let e = guard.as_mut()?;
                apply_pending_controls(e, state);
                lock(&tick.ring).configure_history(e.config().learning.diagnostic_replay);
                // G-教学：每拍同步游戏窗口是否前台（录制门）。
                e.set_teaching_foreground(is_game_foreground(tick.hwnd));
                if tick.collection.is_none() && e.config().frame_dump.enabled {
                    let already_active = tick.sampling.lock().unwrap_or_else(|e| e.into_inner()).active;
                    if !already_active {
                        let _ = sampling::start_manual(
                            &tick.sampling,
                            &tick.data_dir,
                            e.config().frame_dump.interval_ms as i64,
                        );
                    }
                }
                let manual_ticket = tick.collection.is_none().then(|| {
                    let mut sampling = tick.sampling.lock().unwrap_or_else(|e| e.into_inner());
                    sampling.set_standalone_stop(None);
                    sampling.interval_ms = e.config().frame_dump.interval_ms as i64;
                    sampling.manual_ticket(
                        Instant::now(),
                        e.config().learning.max_frames_per_day.max(1) as u32,
                    )
                }).flatten();
                let flow_due = tick.collection.as_ref().is_some_and(|run| run.wants_sample(Instant::now()));
                let collect = (manual_ticket.is_some() || flow_due).then_some(|paired| sample = Some(paired));
                let step = if let Some(session) = tick.steam_input.as_ref() {
                    let check = || session.verified();
                    let mut guarded = SteamGuardedPad { inner: &mut *pad, verified: &check, stop, blocked: false };
                    let result = e.run_step_with_sample(&mut tick.capturer, vision, &mut guarded, collect);
                    steam_blocked = guarded.blocked;
                    result
                } else {
                    e.run_step_with_sample(&mut tick.capturer, vision, pad, collect)
                };
                let (action_desc, error_desc) = match step {
                    Ok(action) => (Some(format!("{action:?}")), None),
                    Err(err) => (None, Some(err.to_string())),
                };
                let outcome = e.poll_side_channels();
                let stopped = e.is_stopped();
                let counters = (
                    e.matches_done(),
                    e.key_matches_done(),
                    e.skipped_matches(),
                    e.maxed_count(),
                    e.is_paused(),
                    e.active_scenario_id().map(str::to_string),
                    // O1：数值版组别（见降级循环同处注释）。
                    e.division_number(),
                    e.rating(),
                    // G-match_id：当前对局 id（无对局为 `None`）。
                    e.current_match_id().map(str::to_string),
                    // P2-9：累计开赛次数（每开赛一次 +1）。
                    e.matches_started().max(0) as u32,
                    e.last_page_label(),
                    task_status::TaskSample::read(e),
                );
                ocr_miss = e.take_ocr_miss();
                hard_case = e.take_hard_case();
                checkpoint_update = recorder.snapshot(e);
                reload_requested = e.take_vision_reload_request();
                let park_restore = e.take_park_restore_request();
                let dump = e.take_failure_dump_request();
                // 停机原因（用户可读）。只在真的停机那一拍取一次，
                // 由下面写进运行日志与 `stop_reason` 字段。
                let stop_note = if stopped { e.take_stop_note() } else { None };
                (
                    action_desc,
                    error_desc,
                    outcome,
                    stopped,
                    counters,
                    park_restore,
                    dump,
                    stop_note,
                    manual_ticket,
                )
            };
            let had_error = error_desc.is_some();
            {
                let mut st = lock(state);
                if let Some(action) = action_desc {
                    // 动作序列日志：PerfTrace 每 60s 才一条，出问题时日志里只剩
                    // 一串“挂机中”什么也看不出——用户实机“依旧不行”时无法判断
                    // 到底按没按 B、按了几下。动作类型变化记一条（Wait 与具体
                    // 按键交替时不重复），1.2s 节流防比赛中 IdleTap 刷屏。
                    let kind = action.split('(').next().unwrap_or("");
                    let prev_kind = st
                        .last_action
                        .as_deref()
                        .map(|s| s.split('(').next().unwrap_or(""));
                    let due = st
                        .last_action_log_at
                        .is_none_or(|t: Instant| t.elapsed() >= Duration::from_millis(1200));
                    if prev_kind != Some(kind) && due {
                        st.last_action_log_at = Some(Instant::now());
                        st.push_log("info", format_action_log(&action));
                    }
                    st.last_action = Some(action);
                    if last_step_errored {
                        st.last_error = None;
                    }
                }
                last_step_errored = had_error;
                if let Some(err) = error_desc.clone() {
                    st.note_error(err);
                }
                // 停机原因：既进运行日志（用户能翻到），也进 `stop_reason`
                // 供挂机页/首页显示「停止原因」。用户自己按停止时没有原因，
                // 这里保持 `None`，界面按普通停止显示。
                if let Some(note) = stop_note.clone() {
                    st.note_stop_reason(note);
                }
                // 缓存写回（合入 HEAD 的 `bot_status` 缓存读）：与降级循环同口径。
                st.matches_done = counters.0;
                st.key_matches = counters.1;
                st.skipped_matches = counters.2;
                st.maxed_count = counters.3;
                st.paused = counters.4;
                st.active_scenario = counters.5.clone();
                st.division = counters.6 as i32; // O1: counters.6 已是数值版组别
                st.rating = counters.7 as i32;
                st.current_match_id = counters.8;
                st.last_screen = Some(counters.10.to_string());
                st.task_status.update(counters.11, counters.4);
                capture_pending = st.task_status.capture_attempts > 0;
                st.capture_active = Some(tick.capturer.backend_name());
                st.engine_stopped = stopped;
                apply_side_channel(&mut st, &outcome);
            }
            let stop_reason_snap = stop_note.or_else(|| lock(state).stop_reason.clone());
            // G23：观测状态变迁（场次/满级/停机/错误）。
            // P2-9：开赛事件——新增开赛时记一条运行日志（通知通道待 Feed 接线）。
            let new_starts = tick.watcher.observe(
                &tick.notify,
                counters.0,
                counters.1,
                counters.3,
                counters.9,
                stopped,
                error_desc.as_deref(),
                stop_reason_snap.as_deref(),
            );
            if new_starts > 0 {
                lock(state).push_log(
                    "info",
                    format!("比赛开始（累计开赛 {} 场）", counters.9),
                );
            }
            // G24：契约 4 触发 → 还原停靠（盲视/黑帧），本会话不再重停靠；
            // 普通 WGC 屏外停靠允许过场黑屏不误退，但实验性透明穿透停靠出现连续黑帧时自动还原。
            let transparent_park =
                matches!(tick.park_target, parker::ParkTarget::TransparentClickThrough);
            if park_restore && (!tick.backend_wgc || transparent_park) {
                if let Some(p) = tick.parker.take() {
                    drop(p);
                    tick.blind_unparked = true;
                    lock(state).push_log(
                        if transparent_park { "warn" } else { "info" },
                        if transparent_park {
                            "透明穿透停靠出现连续黑帧：已自动还原游戏窗口（本会话不再透明穿透停靠，建议切回普通屏外停靠）"
                        } else {
                            "停靠盲视：已还原游戏窗口（本会话不再停靠）"
                        },
                    );
                }
            }
            // G39 + G25-②: snapshot only. PNG encoding and all disk I/O
            // occur on the bounded diagnostic writer, even during a fault.
            if dump {
                tick.diagnostics.dump(&tick.ring, state);
            }
            if had_error || ocr_miss.is_some() || hard_case.is_some() {
                let cfg = lock(engine).as_ref().map(|e| e.config().learning.clone());
                if let Some(lc) = cfg.filter(|cfg| cfg.collect_suspicious) {
                    tick.diagnostics.unpaired(
                        &tick.ring,
                        state,
                        &tick.sampling,
                        error_desc.as_deref().or(ocr_miss).or(hard_case.as_deref()).unwrap_or_default(),
                        lc.throttle_seconds.max(1) as u64,
                        lc.max_frames_per_day.max(1) as u32,
                    );
                }
            }
            // A due manual sample retries on later ticks if evidence was
            // cached, absent, or black. Nothing is written to the training directory.
            if let Some(paired) = sample {
                if let Some(run) = tick.collection.as_ref() {
                    run.sample(paired, Instant::now());
                } else if let Some(ticket) = manual_ticket {
                    sampling::enqueue_manual(&tick.sampling, ticket, paired);
                }
            }
            Some((stopped, had_error, outcome.restart_requested))
        }));
        if steam_blocked || tick.steam_input.as_ref().is_some_and(|session| !session.verified()) {
            stop_for_changed_steam_account(state, stop);
            break StopReason::SteamAccountChanged;
        }
        match tick_result {
            Ok(None) => break StopReason::EngineStop,
            Ok(Some((stopped, had_error, restart_requested))) => {
                apply_finished_match(engine, state, tick.archive.as_ref());
                if let Some(value) = checkpoint_update { recorder.persist(&tick.data_dir, value); }
                if stopped {
                    engine_stopped = true;
                    break StopReason::EngineStop;
                }
                if reload_requested && !stop.load(Ordering::Acquire) {
                    // No held input or engine/state lock while ORT constructs new sessions.
                    pad.publish(&v2_input::PadState::neutral());
                    lock(state).push_log("warn", "推理连续失败，按本次任务配置重载视觉模型一次");
                    let next = reload_vision();
                    if stop.load(Ordering::Acquire)
                        || tick.collection.as_ref().is_some_and(|run| run.is_cancelled()) {
                        break StopReason::UserStop;
                    }
                    match next {
                        Ok(mut replacement) if replacement.has_ocr()
                            && (vision.yolo.is_none() || replacement.yolo.is_some()) => {
                            replacement.set_stop_flag(Arc::clone(stop));
                            *vision = replacement;
                            if let Some(e) = lock(engine).as_mut() { e.capture_rebound(); }
                            lock(state).push_log("info", format!("视觉模型已重载，等待有效识别。{}", vision.ep_diagnostic()));
                        }
                        Ok(_) => lock(state).push_log("warn", "重载后缺少必要模型，保留原会话并继续有限重试"),
                        Err(err) => lock(state).push_log("warn", format!("视觉模型重载失败，保留原会话：{err}")),
                    }
                }
                // G32：虚拟手柄提交失败计数与重建（3 次失败重建，
                // 2 次重建失败记错停机；返回 true = 已放弃）。
                if handle_pad_rebuild(engine, state, pad, tick, now) {
                    break StopReason::EngineStop;
                }
                // G11：场景请求重启 → 在 worker 循环内执行重启编排。
                if restart_requested {
                    if tick.collection.is_some() {
                        lock(state).note_error("采集期间不自动重启游戏。已停止以保留现场。".into());
                        break StopReason::EngineStop;
                    }
                    lock(state).worker_activity = WorkerActivity::Restarting;
                    let (ok, _) = do_restart_game(engine, state, tick, stop);
                    lock(state).worker_activity = WorkerActivity::Running;
                    tick.game_gone_since = None;
                    tick.last_game_check = Some(Instant::now());
                    if !ok {
                        // 杀不干净时继续跑（C# 口径：不因重启失败停机，
                        // 场景保持请求标记、熔断 3 次后停用）；
                        // 拉起/等窗失败时 do_restart 已记 error，引擎侧熔断后
                        // 会自停，这里只记一条日志并继续循环。
                        lock(state).push_log("info", "重启游戏未成功（原因见上条日志），继续挂机");
                    }
                    // 重启后（无论成败）不补睡，直接进下一拍。
                    continue;
                }
                // G24：停靠盲视看门狗（每拍检查，间隔 ≥1s 才计一次）。
                let fresh_frame_black = tick.capturer.take_frame_black();
                if fresh_frame_black == Some(false) {
                    tick.last_hwnd_gone = None;
                    tick.capture_retry.recovered();
                    if capture_pending && !tick.rebind_required {
                        lock(state).task_status.finish_capture();
                    }
                }
                if tick.parker.is_some()
                    && !tick.backend_wgc
                    && !tick.blind_unparked
                    && fresh_frame_black
                        .is_some_and(|black| tick.blind.observe(true, false, black, now))
                {
                    if let Some(p) = tick.parker.take() {
                        drop(p);
                        tick.blind_unparked = true;
                        lock(state).push_log(
                            "info",
                            "停靠盲视：连续 3 帧全黑，已还原游戏窗口（本会话不再停靠）",
                        );
                    }
                }
                // 成功时 `run_step` 自带 200ms 取帧超时做节拍，不再补睡；
                // 报错时退避一拍再继续。
                if had_error {
                    thread::sleep(TICK_INTERVAL);
                }
            }
            Err(e) => {
                lock(state).note_error(format!(
                    "后台线程 panic（已捕获，挂机停止）：{}",
                    panic_payload(&e)
                ));
                break StopReason::WorkerPanic;
            }
        }
    };
    (engine_stopped, reason)
}

// ---------------------------------------------------------------------------
// Tauri 命令（命令名与参数名与前端约定一字不差；错误一律返回 String）
// ---------------------------------------------------------------------------


/// 将引擎动作字符串转成 C# 同款中文日志（`手柄 A` / `手柄 方向下` / `等待 300ms`），
/// 供前端按 `手柄 ` / `等待 ` 前缀自动弱化高频机械流水。
fn format_action_log(action: &str) -> String {
    let trimmed = action.trim();
    match trimmed {
        "DpadUp" => return "手柄 方向上".to_string(),
        "DpadDown" => return "手柄 方向下".to_string(),
        "DpadLeft" => return "手柄 方向左".to_string(),
        "DpadRight" => return "手柄 方向右".to_string(),
        "Confirm" => return "手柄 A（确认）".to_string(),
        "Back" => return "手柄 B（返回）".to_string(),
        "None" => return "等待".to_string(),
        _ => {}
    }
    if let Some(inner) = trimmed
        .strip_prefix("WaitAfter(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let mut parts = inner.splitn(2, ',');
        let btn = parts.next().unwrap_or("").trim();
        let ms = parts.next().unwrap_or("").trim();
        let label = match btn {
            "Confirm" => "A（确认）",
            "Back" => "B（返回）",
            "DpadUp" => "方向上",
            "DpadDown" => "方向下",
            "DpadLeft" => "方向左",
            "DpadRight" => "方向右",
            other => other,
        };
        return if ms.is_empty() {
            format!("手柄 {label}")
        } else {
            format!("手柄 {label}（等待 {ms}ms）")
        };
    }
    if let Some(inner) = trimmed
        .strip_prefix("Tap(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let key = match inner.trim() {
            "Up" | "DpadUp" => "方向上",
            "Down" | "DpadDown" => "方向下",
            "Left" | "DpadLeft" => "方向左",
            "Right" | "DpadRight" => "方向右",
            other => other,
        };
        return format!("手柄 {key}");
    }
    if let Some(inner) = trimmed
        .strip_prefix("Hold(")
        .and_then(|s| s.strip_suffix(')'))
    {
        return format!("手柄 长按 {inner}");
    }
    if let Some(inner) = trimmed
        .strip_prefix("Wait(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let w = inner.trim();
        return if w.ends_with("ms") || w.ends_with('s') {
            format!("等待 {w}")
        } else {
            format!("等待 {w}ms")
        };
    }
    format!("动作：{trimmed}")
}

#[cfg(test)]
#[test]
fn cleanup_releases_resources_before_a_slow_or_failed_terminal_sink() {
    use std::sync::mpsc;
    let (events, read_events) = mpsc::channel();
    let (release, wait) = mpsc::channel::<()>();
    let teardown = thread::spawn(move || {
        cleanup_before_terminal_io(
            || {
                events.send("neutral").unwrap();
                events.send("window restored").unwrap();
            },
            || {
                events.send("terminal entered").unwrap();
                wait.recv_timeout(Duration::from_secs(3)).unwrap();
                Err::<(), _>("disk failure")
            },
        )
    });
    for expected in ["neutral", "window restored", "terminal entered"] {
        assert_eq!(read_events.recv_timeout(Duration::from_secs(2)).unwrap(), expected);
    }
    release.send(()).unwrap();
    assert_eq!(teardown.join().unwrap(), Err("disk failure"));
}

#[cfg(all(test, target_os = "windows"))]
mod game_watch_tests {
    use super::*;

    #[test]
    fn game_gone_waits_for_grace_and_resets_when_game_returns() {
        let grace = GAME_GONE_GRACE;
        let t0 = Instant::now();
        let mut since = None;

        // 进程在跑：不清零以外没有任何动作。
        assert!(!game_process_gone(&mut since, t0, true, grace));
        assert!(since.is_none());

        // 第一次查不到：只记起点，不停机。
        assert!(!game_process_gone(&mut since, t0, false, grace));
        assert_eq!(since, Some(t0));

        // 宽限期内不误停（2 秒 < 3 秒）。
        assert!(!game_process_gone(
            &mut since,
            t0 + Duration::from_secs(2),
            false,
            grace
        ));
        // 达到 3 秒仍未恢复：停。
        assert!(game_process_gone(
            &mut since,
            t0 + Duration::from_secs(3),
            false,
            grace
        ));

        // 中途恢复：计时清零，下次消失重新数。
        let mut since2 = Some(t0);
        assert!(!game_process_gone(
            &mut since2,
            t0 + Duration::from_secs(30),
            true,
            grace
        ));
        assert!(since2.is_none());
        assert!(!game_process_gone(
            &mut since2,
            t0 + Duration::from_secs(30),
            false,
            grace
        ));
    }

    #[test]
    fn format_action_log_matches_csharp_style() {
        assert_eq!(format_action_log("DpadDown"), "手柄 方向下");
        assert_eq!(format_action_log("WaitAfter(Confirm, 7500)"), "手柄 A（确认）（等待 7500ms）");
        assert_eq!(format_action_log("WaitAfter(Back, 2400)"), "手柄 B（返回）（等待 2400ms）");
        assert_eq!(format_action_log("Tap(A)"), "手柄 A");
        assert_eq!(format_action_log("Tap(Up)"), "手柄 方向上");
        assert_eq!(format_action_log("Hold(A, 500)"), "手柄 长按 A, 500");
        assert_eq!(format_action_log("Wait(300)"), "等待 300ms");
        assert_eq!(format_action_log("None"), "等待");
    }
}
