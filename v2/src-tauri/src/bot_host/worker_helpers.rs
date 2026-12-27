//! 工作循环辅助（热键消费、日统计收尾、进程存活判定、完赛归档、动作日志格式化，从 `worker.rs` 拆出，v2.9.0）。

use super::*;

/// 每拍轮询一次全局热键（仅 Windows；Linux 上无钩子）。
/// 钩子回调只把动作发进 channel，这里消费并按 `HotkeyState` 折算语义；
/// 未注册 / 无待处理动作时返回 `None`。每拍最多消费一个动作（连按
/// 两下暂停+停止会分两拍执行，天然防抖）。
#[cfg(target_os = "windows")]
pub(super) fn poll_hotkey(state: &Arc<Mutex<HostState>>) -> Option<v2_input::hotkey::HotkeyOutcome> {
    lock(state).hotkey.as_mut()?.poll_outcome()
}

/// 执行一次热键动作（worker 循环顶调用）。`Pause` / `Resume` 走与 GUI
/// 按钮同口径的暂停请求（含引擎 `HotkeyState`
/// 同步）；`Stop` 只置 worker 的 stop 标志，循环顶随即以 `UserStop`
/// 退出——终态原因保持“用户停止”，不走引擎自停。
/// 返回 `true` 表示调用方应立即 `continue`（Stop 已置位，直接回循环顶退出）。
#[cfg(target_os = "windows")]
pub(super) fn apply_hotkey_outcome(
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

pub(super) fn end_daily_stats(engine: &Mutex<Option<BotEngine>>) -> Option<DailyStatsWriter> {
    lock(engine).as_mut().and_then(|engine| {
        engine.end_daily_session();
        engine.daily_stats_writer()
    })
}

pub(super) fn wait_for_daily_stats(
    writer: Option<DailyStatsWriter>,
    state: &Arc<Mutex<HostState>>,
) -> bool {
    let saved = writer.is_none_or(|writer| writer.wait_until_saved(Duration::from_millis(300)));
    if !saved {
        lock(state).push_log("warn", "每日统计仍在后台写盘，挂机已结束");
    }
    saved
}

/// 游戏进程存活检查间隔（整屏捕获下唯一可靠的「游戏还在不在」信号）。
#[cfg(target_os = "windows")]
pub(super) const GAME_CHECK_INTERVAL: Duration = Duration::from_secs(1);
/// 连续多久查不到游戏进程才停机：正常重启在 `do_restart_game` 同步分支里完成，
/// 这里保留 3 秒短暂宽限防止进程快照瞬时抖动，确认退出后立即停机。
#[cfg(any(target_os = "windows", test))]
pub(super) const GAME_GONE_GRACE: Duration = Duration::from_secs(3);

/// 进程消失判定（纯函数，便于改宽限时长时单测）。`running=true` 时清零
/// 计时；否则从第一次查不到开始累计，超过 `grace` 才返回 true。
#[cfg(target_os = "windows")]
pub(super) fn game_process_gone(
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

#[cfg(windows)]
pub(super) fn stop_for_changed_steam_account(state: &Arc<Mutex<HostState>>, stop: &AtomicBool) {
    let message = "Steam 登录会话与目标账号不一致或已失效，已停止任务，不再发送按键。";
    stop.store(true, Ordering::Release);
    lock(state).note_error(message.into());
}

/// G-match_id：排出引擎刚可信关场的对局记录 → 最近对局（上限 20，
/// 新的在前）+ `data/matches.jsonl` 归档 + 对局结束日志行（带 match_id）。
/// 无记录时什么都不做；归档失败只记 warn，不中断循环。
#[cfg(target_os = "windows")]
pub(super) fn apply_finished_match(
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

/// Keep device/window release in a separate phase from terminal file work.
#[cfg(any(target_os = "windows", test))]
pub(super) fn cleanup_before_terminal_io<T>(cleanup: impl FnOnce(), terminal: impl FnOnce() -> T) -> T {
    cleanup();
    terminal()
}

#[cfg(any(target_os = "windows", test))]
fn action_button_label(btn: &str) -> Option<&'static str> {
    match btn {
        "Confirm" => Some("A（确认）"),
        "Back" => Some("B（返回）"),
        "DpadUp" => Some("方向上"),
        "DpadDown" => Some("方向下"),
        "DpadLeft" => Some("方向左"),
        "DpadRight" => Some("方向右"),
        "PressX" => Some("X"),
        "PressY" => Some("Y"),
        "Start" => Some("Start（暂停）"),
        "PressLb" => Some("LB"),
        "PressRb" => Some("RB"),
        "PressRt" => Some("RT"),
        "RsFlickLeft" => Some("右摇杆左拨"),
        "RsFlickRight" => Some("右摇杆右拨"),
        "IdleTap" => Some("轻点（防息屏）"),
        _ => None,
    }
}

/// 将引擎动作字符串转成 C# 同款中文日志（`手柄 A` / `手柄 方向下` / `等待 300ms`），
/// 供前端按 `手柄 ` / `等待 ` 前缀自动弱化高频机械流水。
#[cfg(any(target_os = "windows", test))]
pub(super) fn format_action_log(action: &str) -> String {
    let trimmed = action.trim();
    if matches!(trimmed, "Nothing" | "None") {
        return "等待".to_string();
    }
    if let Some(label) = action_button_label(trimmed) {
        return format!("手柄 {label}");
    }
    if let Some(inner) = trimmed
        .strip_prefix("WaitAfter(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let mut parts = inner.splitn(2, ',');
        let btn = parts.next().unwrap_or("").trim();
        let ms = parts.next().unwrap_or("").trim();
        let label = action_button_label(btn).unwrap_or(btn);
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
        assert_eq!(format_action_log("Nothing"), "等待");
        assert_eq!(format_action_log("IdleTap"), "手柄 轻点（防息屏）");
        assert_eq!(format_action_log("PressX"), "手柄 X");
        assert_eq!(format_action_log("PressY"), "手柄 Y");
        assert_eq!(format_action_log("Start"), "手柄 Start（暂停）");
        assert_eq!(format_action_log("PressLb"), "手柄 LB");
        assert_eq!(format_action_log("PressRb"), "手柄 RB");
        assert_eq!(format_action_log("PressRt"), "手柄 RT");
        assert_eq!(format_action_log("RsFlickLeft"), "手柄 右摇杆左拨");
        assert_eq!(format_action_log("RsFlickRight"), "手柄 右摇杆右拨");
        assert_eq!(format_action_log("WaitAfter(PressX, 500)"), "手柄 X（等待 500ms）");
    }
}
