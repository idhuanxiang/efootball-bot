use super::{file_log, Feed, HostState, SystemTime};

/// G23：通知事件观测器（宿主可观测的状态变迁 → Feed 事件）。
/// 每拍读契约 6 的 getter：场次/关键场次/满级上涨、停机、last_error 变化。
/// 只记“上次看到的值”，不存引擎内部状态；观测本身 <1ms，不占节拍预算。
pub(super) struct NotifyWatcher {
    prev_matches: u32,
    prev_key: u32,
    prev_maxed: u32,
    /// 上次看到的开赛次数（P2-9：`matches_started` 计数器）。
    prev_started: u32,
    prev_error: Option<String>,
    stopped_sent: bool,
}

impl NotifyWatcher {
    // A restore is not a newly completed match. Only changes after attachment
    // should generate a notification.
    pub(super) fn from_state(state: &HostState) -> Self {
        Self {
            prev_matches: state.matches_done,
            prev_key: state.key_matches,
            prev_maxed: 0,
            prev_started: 0,
            prev_error: None,
            stopped_sent: false,
        }
    }

    fn completed_since_start(&self, matches: u32, key: u32) -> bool {
        matches > self.prev_matches || key > self.prev_key
    }

    /// 停机通知正文：有明确原因时前置展示，无原因时保持紧凑计数摘要。
    pub(super) fn format_stop_notice(
        reason: Option<&str>,
        matches: u32,
        key: u32,
        maxed: u32,
    ) -> String {
        let counts = format!("场次 {matches}（关键 {key}）· 满级 {maxed}");
        match reason.map(str::trim).filter(|r| !r.is_empty()) {
            Some(r) => format!("原因：{r} · {counts}"),
            None => counts,
        }
    }

    /// 观测一拍。`stopped` 为引擎自停标志；`error` 为本拍的 last_error；`stop_reason` 为可读停机原因。
    /// 返回本拍新增的开赛次数（P2-9：调用方据此记“比赛开始”日志）。
    // P2-9 加了 `started` 后超过 clippy 阈值：同批观测值拆 struct 无收益；保留原样。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn observe(
        &mut self,
        feed: &Feed,
        matches: u32,
        key: u32,
        maxed: u32,
        started: u32,
        stopped: bool,
        error: Option<&str>,
        stop_reason: Option<&str>,
    ) -> u32 {
        if self.completed_since_start(matches, key) {
            let key_match = key > self.prev_key;
            feed.match_done("", key_match, matches, key);
        }
        if maxed > self.prev_maxed {
            feed.max_level("检出满级球员", maxed);
        }
        // P2-9：开赛事件（`matches_started` 每开赛一次 +1，与场次 watch 同款）：
        // 新增开赛即推一条开始通知（与完场推送同款，开关 `on_match_started`），
        // 并返回新增次数由调用方记运行日志。
        let new_starts = started.saturating_sub(self.prev_started);
        if new_starts > 0 {
            feed.match_started("", started);
        }
        self.prev_matches = matches;
        self.prev_key = key;
        self.prev_maxed = maxed;
        self.prev_started = started;
        if let Some(e) = error {
            if self.prev_error.as_deref() != Some(e) {
                self.prev_error = Some(e.to_string());
                feed.error(e);
            }
        }
        if stopped && !self.stopped_sent {
            self.stopped_sent = true;
            feed.stopped(&Self::format_stop_notice(stop_reason, matches, key, maxed));
        }
        new_starts
    }
}

/// 会话终态原因（G31：停机原因是一等公民，禁止用自由文本）。
/// 原因必须在退出路径上产生，不能靠事后推断——各循环在 `break` 处定原因，
/// `finish_worker` 只负责把它写出来。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StopReason {
    /// 用户点停止（GUI / LAN / 热键）。
    UserStop,
    /// 已记录启动会话，但系统无法创建后台线程。
    WorkerStartFailed,
    /// 引擎自停（`is_stopped`，含熔断、场景完成）。
    EngineStop,
    /// 游戏进程连续消失超过宽限（整屏捕获下避免对着桌面按键）。
    GameWindowGone,
    WindowUnavailable,
    /// worker 线程 panic（已被 `catch_unwind` 捕获）。
    WorkerPanic,
    /// 装配失败降级后退出（降级循环因 stop 标志退出，但 `last_error` 非空）。
    DegradedExit,
    /// 手柄绑定硬失败（VIIPER 连接失败）：不再退降级循环空转，
    /// 直接结束会话（复验 3 任务 3：`running=true` 空转到用户手动停，
    /// 状态栏与日志都不一致）。
    /// 只在 Windows 上构造（`worker_loop_windows`）；Linux 上无调用方，
    /// `#[allow(dead_code)]` 压住跨平台死代码警告。
    #[allow(dead_code)]
    PadBindFailed,
    #[cfg(windows)]
    SteamAccountChanged,
    /// 应用退出（`BotHost::drop`，挂机仍在跑时）。
    AppExit,
}

impl StopReason {
    fn label(self) -> &'static str {
        match self {
            Self::UserStop => "用户停止",
            Self::WorkerStartFailed => "后台线程启动失败",
            Self::EngineStop => "引擎自停",
            Self::GameWindowGone => "游戏进程已退出",
            Self::WindowUnavailable => "游戏窗口不可用",
            Self::WorkerPanic => "后台线程 panic（已捕获）",
            Self::DegradedExit => "降级退出",
            Self::PadBindFailed => "手柄绑定失败",
            #[cfg(windows)]
            Self::SteamAccountChanged => "Steam 账号核验失败",
            Self::AppExit => "应用退出",
        }
    }

    /// 终态行级别：熔断自停为 warn（`last_error` 含“熔断”时），其余按原因。
    fn level(self, st: &HostState) -> &'static str {
        match self {
            Self::WorkerStartFailed | Self::WorkerPanic | Self::PadBindFailed => "error",
            #[cfg(windows)]
            Self::SteamAccountChanged => "error",
            Self::DegradedExit | Self::GameWindowGone | Self::WindowUnavailable => "warn",
            Self::EngineStop if st.last_error.as_deref().is_some_and(|e| e.contains("熔断")) => {
                "warn"
            }
            _ => "info",
        }
    }
}

/// 运行时长：≥1h 记 `3h42m`，≥1m 记 `42m07s`，否则记 `15s`。
fn format_duration(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

/// 会话终态行（固定格式，便于 grep 取证）：
/// `=== 会话结束：原因=用户停止 · 场次 12（关键 3）· 满级 1 · 运行时长 3h42m ===`
/// panic / 降级退出 / 手柄绑定失败时附最后一条错误。
pub(super) fn session_terminal_line(st: &HostState, reason: StopReason) -> (&'static str, String) {
    let runtime = st
        .session_start
        .map(|t| {
            format_duration(
                SystemTime::now()
                    .duration_since(t)
                    .unwrap_or_default()
                    .as_secs(),
            )
        })
        .unwrap_or_else(|| "-".to_string());
    let mut msg = format!(
        "{}：原因={} · 场次 {}（关键 {}）· 满级 {} · 运行时长 {} ===",
        file_log::SESSION_END_MARKER,
        reason.label(),
        st.matches_done,
        st.key_matches,
        st.maxed_count,
        runtime
    );
    if matches!(
        reason,
        StopReason::WorkerStartFailed | StopReason::WorkerPanic | StopReason::DegradedExit | StopReason::PadBindFailed
    ) {
        if let Some(e) = &st.last_error {
            msg.push_str(&format!(" · 最后错误：{e}"));
        }
    }
    if reason == StopReason::EngineStop {
        let detail = st.stop_reason.as_deref().unwrap_or("未记录具体触发条件");
        msg.push_str(&format!(" · 停机触发条件：{detail}"));
    }
    (reason.level(st), msg)
}

/// 心跳行（只写文件，不进内存环，避免刷屏）：定位死亡时间的 30 分钟窗口。
pub(super) fn heartbeat_line(st: &HostState) -> String {
    format!(
        "心跳：仍在运行 · 场次 {} · 场景 {} · 最后动作：{}",
        st.matches_done,
        st.active_scenario.as_deref().unwrap_or("-"),
        st.last_action.as_deref().unwrap_or("无")
    )
}

#[cfg(test)]
mod checkpoint_tests {
    use super::*;

    #[test]
    fn restored_tally_does_not_generate_a_completion_notification() {
        let state = HostState { matches_done: 4, key_matches: 2, ..HostState::default() };
        let watcher = NotifyWatcher::from_state(&state);
        assert!(!watcher.completed_since_start(4, 2));
        assert!(watcher.completed_since_start(5, 2));
        assert!(watcher.completed_since_start(5, 3));
    }
}
