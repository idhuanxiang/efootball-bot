//! 宿主运行态 `HostState`、异常过滤与结构化日志（从 `bot_host/mod.rs` 拆出，v2.9.0）。

use super::*;

/// 判断一条日志是否属于真正影响挂机、需要用户关注的「最近异常」。
/// 屏蔽不影响挂机主流程的辅助/兜底警告（如托盘最小化失败、静音失败、词典同步、
/// 虚拟显示器回退、对局归档/统计写盘警告、以及正在自愈中的过渡提示），并由
/// `latest_recent_issue` 限定在当前会话边界内，避免旧会话告警跨局残留。
pub(crate) fn is_actionable_recent_issue(entry: &LogEntry) -> bool {
    match entry.level.as_str() {
        "error" => true,
        "warn" => {
            let m = entry.message.as_str();
            const IGNORED_PATTERNS: &[&str] = &[
                "静音",
                "取消静音",
                "音频",
                "异常转储已保存",
                "诊断已跳过",
                "诊断写盘失败",
                "对局未归档",
                "每日统计",
                "对局归档",
                "清理场次记录",
                "保存场次记录",
                "旧版统计迁移",
                "最小化到托盘失败",
                "LAN 监控",
                "[词典]",
                "停机时虚拟手柄提交失败",
                "虚拟显示器不可用，已回退",
                "停靠失败（继续前台挂机）",
                "自动拉起游戏失败（挂机继续）",
                "重启放弃后重新停靠失败",
                "重启后重新停靠失败",
                "菜单停滞复核失败，保留原捕获会话",
                "等待首张可用画面",
                "本周巡回活动已完成",
                "已达到目标",
                "用户手动停止",
            ];
            !IGNORED_PATTERNS.iter().any(|pat| m.contains(pat))
        }
        _ => false,
    }
}

pub(super) fn latest_recent_issue(logs: &VecDeque<LogEntry>) -> Option<LogEntry> {
    for entry in logs.iter().rev() {
        if entry.kind.as_deref() == Some("lifecycle") && entry.action.as_deref() == Some("start") {
            break;
        }
        if is_actionable_recent_issue(entry) {
            return Some(entry.clone());
        }
    }
    None
}

/// 后台线程之外的宿主状态（`state` 锁内）。
/// `pub(crate)`：`LanControl` 的 `state` 字段需要它（LAN 线程共用同一套自由函数）。
pub(crate) struct HostState {
    #[cfg(windows)]
    pub(super) calibration: Option<Arc<calibration::Benchmark>>,
    pub(super) resume_checkpoint: Option<checkpoint::Checkpoint>,
    pub(super) resume_account: Option<u32>,
    pub(super) worker: Option<JoinHandle<()>>,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) resource_samples: VecDeque<(u64, u32, u32)>,
    pub(super) memory_samples: VecDeque<(u64, u64)>,
    pub(super) logs: VecDeque<LogEntry>,
    pub(super) navigation: VecDeque<NavigationEvent>,
    pub(super) last_action: Option<String>,
    pub(super) last_action_info: Option<super::dto::ActionInfoDto>,
    /// 上次「动作」日志的时间（动作类型变化时记一条，1.2s 内不重复）。
    pub(super) last_action_log_at: Option<Instant>,
    pub(super) last_error: Option<String>,
    /// Admission failures are distinct events even when the error text stays
    /// unchanged. Set once per reserved start, not once per distinct message.
    pub(super) start_refusal_recorded: bool,
    /// 本次停机的可读原因（「已完成 20 场…」「输入链路无响应…」）。
    /// 用户自己按停止时为空。随下一次 `bot_start` 清空。
    pub(super) stop_reason: Option<String>,
    pub(super) worker_phase: EnginePhaseProbe,
    pub(super) running: bool,
    // ---- 引擎状态的缓存 ----
    // `bot_status` 只读这里，不去抢引擎锁：worker 在 `run_step` 期间会持锁
    // 整整一拍（取帧 + YOLO + OCR 加按键节奏，实测常 1 秒以上）。同步命令
    // 在窗口消息线程上执行，等这把锁就会让整个窗口「未响应」（真机实测：
    // 挂机一启动，标题栏就变灰，日志页点不动）。计数由 worker 每拍写回。
    pub(super) matches_done: u32,
    pub(super) key_matches: u32,
    pub(super) skipped_matches: u32,
    pub(super) active_scenario: Option<String>,
    /// H5：引擎最近一次分类出的游戏画面中文名（worker 每拍写回）。
    pub(super) last_screen: Option<String>,
    pub(super) last_page_kind: Option<&'static str>,
    pub(super) paused: bool,
    pub(super) pending_pause: Option<bool>,
    pub(super) pause_signal: Arc<AtomicBool>,
    pub(super) pending_step: bool,
    pub(super) pending_hot_config: Option<AppConfig>,
    pub(super) config_pending: bool,
    pub(super) config_revision: u64,
    pub(super) config_applied: Option<ConfigApplyStatus>,
    pub(super) session_generation: u64,
    pub(super) worker_activity: WorkerActivity,
    pub(super) stud_progress: Option<v2_bot::scenario::StudProgress>,
    pub(super) task_status: task_status::TaskStatus,
    pub(super) capture_active: Option<&'static str>,
    pub(super) ocr_tier_active: Option<&'static str>,
    pub(super) inference_backend_active: Option<&'static str>,
    pub(super) inference_device_summary: Option<String>,
    pub(super) yolo_inference_ms: Option<f64>,
    pub(super) ocr_inference_ms: Option<f64>,
    pub(super) inference_threads_active: Option<usize>,
    pub(super) inference_fallback_cpu: bool,
    pub(super) pending_scenario: Option<String>,
    pub(super) engine_stopped: bool,
    /// G15/G23：满级检出数、AI 天梯组别与评分的缓存（worker 每拍写回，
    /// 与上面计数同口径；`division`/`rating` 是前端要的 number 形态）。
    pub(super) maxed_count: u32,
    pub(super) division: i32,
    pub(super) rating: i32,
    /// G-match_id：当前对局 id（worker 每拍从引擎写回；无对局为 `None`）。
    pub(super) current_match_id: Option<String>,
    /// G-match_id：最近对局（上限 20，新的在前；关场时追加）。
    pub(super) recent_matches: VecDeque<MatchRecord>,
    /// N2：正在启动中（check→spawn 未完成）。`start` 在同一把锁内
    /// 置起它，第二次并发 `start` 看到它就直接返回当前状态，不会起
    /// 第二个 worker 线程。
    pub(super) starting: bool,
    pub(super) stopping: bool,
    pub(super) pending_power_action: Option<&'static str>,
    pub(super) pending_power_remaining_secs: Option<u64>,
    pub(super) power_ctrl: super::power_action::PowerActionController,
    pub(super) diagnostic_telemetry: DiagnosticTelemetry,
    pub(super) updating: bool,
    pub(super) rescuing: bool,
    pub(super) collection: Option<Arc<collection::Collector>>,
    pub(super) rotation_owner: Option<Arc<AtomicBool>>,
    #[cfg(windows)]
    pub(super) rotation_game_account: Option<u32>,
    pub(super) rotation_view: rotation::QueueView,
    #[cfg(windows)]
    pub(super) rotation_completed: bool,
    pub(super) finish_current_pending: bool,
    pub(super) finish_current_request: Option<String>,
    /// N17：全局热键是否已注册成功（`GlobalHotkey::register` 的结果）。
    pub(super) hotkey_available: bool,
    pub(super) hotkey_active: Option<String>,
    pub(super) resume_hotkey_active: Option<String>,
    /// N17：全局热键实例（仅 Windows）。钩子随实例存活——注册完就丢弃
    /// 实例会立刻反注册（P1-6 根因），所以必须留在这里随会话存活，
    /// 由 worker 循环每拍 `poll_hotkey` 消费；停机/会话结束时取走即注销。
    /// Linux 上无钩子实现，字段不存在。
    #[cfg(target_os = "windows")]
    pub(super) hotkey: Option<v2_input::hotkey::GlobalHotkey>,
    /// G31：本次挂机会话的开始时刻（`start_inner` 置起；终态行算运行时长用）。
    pub(super) session_start: Option<SystemTime>,
    /// G31：本次会话的终态行是否已写（`finish_worker` / `Drop` 二者只写一次；
    /// `start_inner` 每次启动时复位）。
    pub(super) session_terminal_written: bool,
    /// G35：本次会话是否由助手主动静音了游戏（停机 / 自停 / 退出时据此恢复）。
    pub(super) game_muted_by_bot: bool,
    /// Per-session live audio policy. Old monitor tokens are never reused.
    pub(super) audio_maintain: Arc<AtomicBool>,
    pub(super) audio_stop_restored: bool,
    /// G35：启动时缓存的警告（HDR/独显检测，Windows DXGI；检测不到为空）。
    pub(super) warnings: Vec<String>,
    /// 应用句柄（`main.rs` 的 `setup` 里由 `BotHost::set_app_handle` 置入；
    /// 供 `tray::minimize_to_tray` 等调用）。
    pub(super) emitter: Option<AppHandle>,
    /// B2 事件流的异步非阻塞发射端：持 `state` 锁期间只做 `try_send`，
    /// 绝不在锁内同步调用 `app.emit`，避免与主线程 IPC 互相卡死。
    pub(super) event_emitter: Option<BotEventEmitter>,
}

#[derive(Clone)]
pub(super) struct BotEventEmitter {
    tx: std::sync::mpsc::SyncSender<LogEntry>,
}

impl BotEventEmitter {
    const CAPACITY: usize = 512;

    pub(super) fn spawn(app: AppHandle) -> Option<Self> {
        Self::spawn_with(move |entry| {
            let _ = app.emit("bot-event", &entry);
        })
    }

    fn spawn_with<F>(mut emit: F) -> Option<Self>
    where
        F: FnMut(LogEntry) + Send + 'static,
    {
        let (tx, rx) = std::sync::mpsc::sync_channel::<LogEntry>(Self::CAPACITY);
        std::thread::Builder::new()
            .name("v2-event-emit".into())
            .spawn(move || {
                while let Ok(entry) = rx.recv() {
                    emit(entry);
                }
            })
            .ok()?;
        Some(Self { tx })
    }

    pub(super) fn try_emit(&self, entry: LogEntry) -> bool {
        self.tx.try_send(entry).is_ok()
    }
}

/// v3.6.4 结构化诊断遥测（全部有界环形缓冲，零阻塞）。
#[derive(Clone, Debug, Default, serde::Serialize)]
pub(crate) struct DiagnosticTelemetry {
    pub(crate) decision: Option<LiveDecision>,
    pub(crate) pad_health: PadHealthSnapshot,
    pub(crate) last_progress_fault: Option<&'static str>,
    pub(crate) recent_inputs: VecDeque<InputTimelineEntry>,
    pub(crate) recovery_counts: HashMap<String, RecoveryCounter>,
    pub(crate) recovery_events: VecDeque<RecoveryEventEntry>,
    pub(crate) last_popup: Option<PopupTelemetry>,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub(crate) struct PadHealthSnapshot {
    pub(crate) backend: String,
    pub(crate) proxy_loaded: Option<bool>,
    pub(crate) proxy_seen_age_ms: Option<u64>,
    pub(crate) proxy_fresh: Option<bool>,
    pub(crate) state_calls: u32,
    pub(crate) query_calls: u32,
    pub(crate) set_state_calls: u32,
    pub(crate) last_served_seq: u32,
    pub(crate) dll_read_seq: [u32; 2],
    pub(crate) writer_released: Option<bool>,
    pub(crate) submit_failures: u32,
    pub(crate) rebuild_attempts: u32,
    pub(crate) rebuild_ok: u32,
    pub(crate) rebuild_failed: u32,
}

impl PadHealthSnapshot {
    pub(super) fn record_proxy_reply(
        &mut self,
        reply: v2_input::pad::ProxyReply,
        now_ms: u64,
        fresh: bool,
        loaded: Option<bool>,
    ) {
        // An unprobed module is unknown. Never retain an old negative verdict.
        self.proxy_loaded = loaded;
        self.proxy_seen_age_ms = reply.age_ms(now_ms);
        self.proxy_fresh = Some(fresh);
        self.state_calls = reply.state_calls;
        self.query_calls = reply.query_calls;
        self.set_state_calls = reply.set_state_calls;
        self.last_served_seq = reply.last_served_seq;
        self.dll_read_seq = reply.dll_read_seq;
    }
}

#[test]
fn recovered_proxy_clears_old_missing_module_verdict() {
    let mut health = PadHealthSnapshot::default();
    let reply = v2_input::pad::ProxyReply::default();
    health.record_proxy_reply(reply, 1, false, Some(false));
    assert_eq!(health.proxy_loaded, Some(false));
    health.record_proxy_reply(reply, 2, true, None);
    assert_eq!(health.proxy_loaded, None);
    assert_eq!(health.proxy_fresh, Some(true));
    health.record_proxy_reply(reply, 3, true, Some(true));
    assert_eq!(health.proxy_loaded, Some(true));
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub(crate) struct InputTimelineEntry {
    pub(crate) frame: u64,
    pub(crate) session_id: u64,
    pub(crate) sequence: u64,
    pub(crate) pad_sequence: Option<u64>,
    pub(crate) task: Option<String>,
    pub(crate) observed_frame: Option<u64>,
    pub(crate) requested_at_ms: u64,
    /// Timestamp of the actual press (0 when the request was not submitted).
    pub(crate) at_ms: i64,
    pub(crate) action: String,
    pub(crate) submitted: bool,
    pub(crate) accepted: bool,
    pub(crate) game_read: Option<bool>,
    pub(crate) page_before: String,
    pub(crate) page_after: String,
    pub(crate) delayed_frame: Option<u64>,
    pub(crate) delayed_page: Option<String>,
    pub(crate) fault_cause: Option<String>,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub(crate) struct RecoveryCounter {
    pub(crate) attempted: u32,
    pub(crate) succeeded: u32,
    pub(crate) failed: u32,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub(crate) struct RecoveryEventEntry {
    pub(crate) at_ms: i64,
    pub(crate) kind: String,
    pub(crate) outcome: String,
    pub(crate) detail: String,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub(crate) struct PopupTelemetry {
    pub(crate) kind: String,
    pub(crate) basis: String,
    pub(crate) blocked_reason: Option<String>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct LiveDecision {
    pub frame: u64,
    pub input_session_id: u64,
    pub task: Option<String>,
    pub fresh: bool,
    pub notice: Option<&'static str>,
    pub code: Option<&'static str>,
    pub consecutive: u32,
    pub detail: Option<&'static str>,
}

impl DiagnosticTelemetry {
    pub(crate) fn record_decision(&mut self, mut current: LiveDecision) {
        if let Some(last) = &self.decision {
            if current.input_session_id == last.input_session_id
                && current.code.is_some() && last.code == current.code && last.task == current.task
                && last.notice == current.notice && last.detail == current.detail
                && last.frame.checked_add(1) == Some(current.frame)
            {
                current.consecutive = last.consecutive.saturating_add(1);
            }
        }
        self.decision = Some(current);
    }

    // A new frame can only close the latest input of its own task. A late
    // observation must not make an earlier missed action look successful.
    pub(crate) fn observe_current_input(&mut self, page: &str, frame: u64, task: Option<&str>, session_id: u64) {
        if !v2_bot::contracts::trusted_input_page(page) {
            return;
        }
        if let Some(entry) = self.recent_inputs.back_mut() {
            if !entry.submitted || !entry.accepted || entry.frame >= frame || frame - entry.frame > 3
                || entry.task.as_deref() != task || entry.session_id != session_id {
                return;
            }
            if entry.observed_frame.is_none() && entry.page_after.is_empty() {
                entry.observed_frame = Some(frame);
                entry.page_after = page.to_string();
            } else if entry.observed_frame.is_some_and(|first| frame > first)
                && frame - entry.frame <= 3 && entry.delayed_frame.is_none()
                && !entry.page_before.is_empty() && entry.page_before == entry.page_after
                && page != entry.page_after
            {
                // Correlation only. Never use a later transition as an input ACK.
                entry.delayed_frame = Some(frame);
                entry.delayed_page = Some(page.to_string());
            }
        }
    }

    const MAX_RING: usize = 64;

    pub(crate) fn record_input(&mut self, entry: InputTimelineEntry) {
        if self.recent_inputs.len() >= Self::MAX_RING {
            self.recent_inputs.pop_front();
        }
        self.recent_inputs.push_back(entry);
    }

    pub(crate) fn record_recovery(&mut self, kind: &str, ok: bool, detail: impl Into<String>) {
        let counter = self.recovery_counts.entry(kind.to_string()).or_default();
        counter.attempted = counter.attempted.saturating_add(1);
        if ok {
            counter.succeeded = counter.succeeded.saturating_add(1);
        } else {
            counter.failed = counter.failed.saturating_add(1);
        }
        if self.recovery_events.len() >= Self::MAX_RING {
            self.recovery_events.pop_front();
        }
        self.recovery_events.push_back(RecoveryEventEntry {
            at_ms: chrono::Utc::now().timestamp_millis(),
            kind: kind.to_string(),
            outcome: if ok { "ok".to_string() } else { "failed".to_string() },
            detail: detail.into(),
        });
    }

    pub(crate) fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }
}

#[cfg(test)]
#[test]
fn decision_run_requires_adjacent_frames_and_identical_task_and_reason() {
    let mut t = DiagnosticTelemetry::default();
    let mut record = |frame, task: &str, code| {
        t.record_decision(LiveDecision { frame, input_session_id: 1, task: Some(task.into()), code: Some(code),
            notice: None, detail: None, fresh: true, consecutive: 1 });
        t.decision.as_ref().unwrap().consecutive
    };
    assert_eq!(record(1,"intl","dialog_review"),1);
    assert_eq!(record(2,"intl","dialog_review"),2);
    assert_eq!(record(3,"intlweekly","dialog_review"),1);
    assert_eq!(record(4,"intlweekly","black_frame"),1);
    assert_eq!(record(6,"intlweekly","black_frame"),1);
}

#[cfg(test)]
#[test]
fn late_transition_is_bounded_and_does_not_change_first_observation_or_ack() {
    let mut t = DiagnosticTelemetry::default();
    t.record_input(InputTimelineEntry { frame: 8, submitted: true, accepted: true, session_id: 1, task: Some("intl".into()),
        page_before: "主菜单".into(), ..Default::default() });
    t.observe_current_input("主菜单",9,Some("intl"),1);
    t.observe_current_input("识别中",10,Some("intl"),1);
    t.observe_current_input("活动列表",10,Some("intlweekly"),1);
    assert_eq!(t.recent_inputs[0].delayed_frame,None);
    t.observe_current_input("联赛主页",11,Some("intl"),1);
    t.observe_current_input("比赛页",12,Some("intl"),1);
    let e = &t.recent_inputs[0];
    assert_eq!(e.delayed_page.as_deref(),Some("联赛主页"));
    assert_eq!((e.observed_frame,e.delayed_frame,e.game_read),(Some(9),Some(11),None));
    assert_eq!(e.page_after,"主菜单");
    t.record_input(InputTimelineEntry {frame: 20, submitted:true,accepted:true,page_before:"主菜单".into(),..Default::default()});
    t.observe_current_input("主菜单",21,None,0);
    t.observe_current_input("比赛页",24,None,0);
    assert!(t.recent_inputs[1].delayed_page.is_none());
}

#[cfg(test)]
#[test]
fn input_timeline_is_bounded_and_preserves_first_observed_destination() {
    let mut telemetry = DiagnosticTelemetry::default();
    for at_ms in 0..70 {
        telemetry.record_input(InputTimelineEntry {
            at_ms, submitted: true, accepted: true, ..Default::default()
        });
    }
    telemetry.observe_current_input("活动列表",1,None,0);
    telemetry.observe_current_input("主菜单",2,None,0);
    assert_eq!(telemetry.recent_inputs.back().unwrap().observed_frame, Some(1));
    assert!(telemetry.recent_inputs.front().unwrap().page_after.is_empty());
    let json = telemetry.to_json();
    let entries = json["recent_inputs"].as_array().unwrap();
    assert_eq!(entries.len(), 64);
    assert_eq!(entries[0]["at_ms"], 6);
    assert_eq!(entries[63]["page_after"], "活动列表");
    assert!(entries[63]["game_read"].is_null());
}

#[cfg(test)]
#[test]
fn input_destination_excludes_failed_and_cross_task_events() {
    let mut t = DiagnosticTelemetry::default();
    t.record_input(InputTimelineEntry { frame: 8, submitted: true, accepted: true, task: Some("intl".into()), ..Default::default() });
    t.observe_current_input("A", 8, Some("intl"),0);
    t.observe_current_input("B", 9, Some("intlweekly"),0);
    assert!(t.recent_inputs[0].page_after.is_empty());
    t.record_input(InputTimelineEntry { frame: 10, submitted: false, ..Default::default() });
    t.observe_current_input("C", 11, None,0);
    assert!(t.recent_inputs.iter().all(|e| e.observed_frame.is_none()));
}

#[cfg(test)]
#[test]
fn first_observation_rejects_placeholder_and_previous_session() {
    let mut telemetry = DiagnosticTelemetry::default();
    telemetry.record_input(InputTimelineEntry { frame: 8, submitted: true, accepted: true,
        session_id: 3, task: Some("intl".into()), page_before: "主菜单".into(), ..Default::default() });
    for page in ["识别中", "未知页", "黑屏", "水印加载页"] {
        telemetry.observe_current_input(page, 9, Some("intl"), 3);
    }
    telemetry.observe_current_input("联赛主页", 9, Some("intl"), 4);
    assert!(telemetry.recent_inputs.back().unwrap().page_after.is_empty());
    telemetry.observe_current_input("联赛主页", 10, Some("intl"), 3);
    let entry = telemetry.recent_inputs.back().unwrap();
    assert_eq!(entry.page_after, "联赛主页");
    assert_eq!(entry.observed_frame, Some(10));
}

#[derive(Clone, Copy)]
pub(super) enum WorkerActivity {
    Waiting,
    Running,
    Restarting,
    Degraded,
}

/// Serialized under HostState's lock. Starting and stopping may overlap when
/// the user cancels startup. Worker activity never supersedes a pending stop.
pub(super) enum SessionEvent {
    Begin,
    Started,
    StartFailed,
    Activity(WorkerActivity),
    Pause(bool),
    StopRequested,
    Finished,
    Joined,
}

impl HostState {
    pub(super) fn claim_audio_stop_restore(&mut self) -> bool {
        self.audio_maintain.store(false, Ordering::Release);
        self.game_muted_by_bot = false;
        !std::mem::replace(&mut self.audio_stop_restored, true)
    }

    pub(super) fn transition(&mut self, event: SessionEvent) {
        match event {
            SessionEvent::Begin => {
                self.session_generation = self.session_generation.saturating_add(1);
                self.start_refusal_recorded = false;
                self.stop = Arc::new(AtomicBool::new(false));
                self.audio_maintain.store(false, Ordering::Release);
                self.audio_maintain = Arc::new(AtomicBool::new(false));
                self.audio_stop_restored = false;
                self.worker_activity = WorkerActivity::Waiting;
                self.starting = true;
                self.paused = false;
                self.finish_current_pending = false;
                self.finish_current_request = None;
            }
            SessionEvent::Started => {
                self.starting = false;
                if !self.stopping {
                    self.running = true;
                }
            }
            SessionEvent::StartFailed => {
                self.starting = false;
                self.audio_maintain.store(false, Ordering::Release);
            },
            SessionEvent::Activity(activity) => {
                if !self.stopping {
                    self.worker_activity = activity;
                }
            }
            SessionEvent::Pause(paused) => self.paused = self.running && !self.stopping && paused,
            SessionEvent::StopRequested => {
                self.stopping = true;
                self.stop.store(true, Ordering::Release);
                self.audio_maintain.store(false, Ordering::Release);
            }
            SessionEvent::Finished => {
                self.audio_maintain.store(false, Ordering::Release);
                self.running = false;
                self.paused = false;
                self.finish_current_pending = false;
                self.finish_current_request = None;
                self.pending_step = false;
                self.pending_pause = None;
            }
            SessionEvent::Joined => self.stopping = false,
        }
    }
}

#[test]
fn stop_dominates_late_worker_activity_and_next_generation_is_clean() {
    let mut st = HostState::default();
    st.transition(SessionEvent::Begin);
    let previous = st.stop.clone();
    assert_eq!(st.session_phase(), "starting");
    st.transition(SessionEvent::Started);
    st.transition(SessionEvent::Pause(true));
    assert_eq!(st.session_phase(), "paused");
    st.transition(SessionEvent::StopRequested);
    st.transition(SessionEvent::Activity(WorkerActivity::Restarting));
    assert_eq!(st.session_phase(), "stopping");
    st.transition(SessionEvent::Finished);
    st.transition(SessionEvent::Joined);
    assert_eq!(st.session_phase(), "idle");
    st.transition(SessionEvent::Begin);
    assert!(previous.load(Ordering::Acquire) && !st.stop.load(Ordering::Acquire));
    assert!(!st.paused && !st.running);
    st.transition(SessionEvent::StartFailed);
    assert_eq!(st.session_phase(), "idle");
}

#[test]
fn late_start_restart_pause_during_stop_cannot_corrupt_next_session() {
    let mut st = HostState::default();
    st.transition(SessionEvent::Begin);
    let gen1 = st.session_generation;
    let stop1 = st.stop.clone();

    // Cancel while starting.
    st.transition(SessionEvent::StopRequested);
    assert_eq!(st.session_phase(), "stopping");
    assert!(stop1.load(Ordering::Acquire));

    // Late worker transitions arrive while stop is pending.
    st.transition(SessionEvent::Started);
    st.transition(SessionEvent::Pause(true));
    st.transition(SessionEvent::Activity(WorkerActivity::Restarting));
    assert!(!st.paused);
    assert_eq!(st.session_phase(), "stopping");

    // Old worker finishes and joins.
    st.transition(SessionEvent::Finished);
    st.transition(SessionEvent::Joined);
    assert_eq!(st.session_phase(), "idle");
    assert!(!st.running && !st.starting && !st.stopping && !st.paused);

    // New session gets a new generation and fresh stop token.
    st.transition(SessionEvent::Begin);
    assert!(st.session_generation > gen1);
    assert!(!Arc::ptr_eq(&st.stop, &stop1));
    assert!(stop1.load(Ordering::Acquire));
    assert!(!st.stop.load(Ordering::Acquire));
    assert_eq!(st.session_phase(), "starting");

    // Old stop token must not affect new session's completion flag.
    st.transition(SessionEvent::Started);
    st.transition(SessionEvent::Activity(WorkerActivity::Running));
    assert_eq!(st.session_phase(), "running");
    assert!(!st.stop.load(Ordering::Acquire));
}

impl Default for HostState {
    fn default() -> Self {
        Self {
            #[cfg(windows)]
            calibration: None,
            resume_checkpoint: None,
            resume_account: None,
            worker: None,
            stop: Arc::new(AtomicBool::new(false)),
            resource_samples: VecDeque::new(),
            memory_samples: VecDeque::new(),
            logs: VecDeque::new(),
            navigation: VecDeque::new(),
            last_action: None,
            last_action_info: None,
            last_action_log_at: None,
            last_error: None,
            start_refusal_recorded: false,
            stop_reason: None,
            worker_phase: EnginePhaseProbe::default(),
            running: false,
            matches_done: 0,
            key_matches: 0,
            skipped_matches: 0,
            active_scenario: None,
            last_screen: None,
            last_page_kind: None,
            paused: false,
            pending_pause: None,
            pause_signal: Arc::new(AtomicBool::new(false)),
            pending_step: false,
            pending_hot_config: None,
            config_pending: false,
            config_revision: 0,
            config_applied: None,
            session_generation: 0,
            worker_activity: WorkerActivity::Waiting,
            stud_progress: None,
            task_status: Default::default(),
            capture_active: None,
            ocr_tier_active: None,
            inference_backend_active: None,
            inference_device_summary: None,
            yolo_inference_ms: None,
            ocr_inference_ms: None,
            inference_threads_active: None,
            inference_fallback_cpu: false,
            pending_scenario: None,
            engine_stopped: false,
            game_muted_by_bot: false,
            audio_maintain: Arc::new(AtomicBool::new(false)),
            audio_stop_restored: false,
            maxed_count: 0,
            division: 0,
            rating: 0,
            current_match_id: None,
            recent_matches: VecDeque::new(),
            starting: false,
            stopping: false,
            pending_power_action: None,
            pending_power_remaining_secs: None,
            power_ctrl: super::power_action::PowerActionController::default(),
            diagnostic_telemetry: DiagnosticTelemetry::default(),
            updating: false,
            rescuing: false,
            collection: None,
            rotation_owner: None,
            #[cfg(windows)]
            rotation_game_account: None,
            rotation_view: rotation::QueueView::default(),
            #[cfg(windows)]
            rotation_completed: false,
            finish_current_pending: false,
            finish_current_request: None,
            hotkey_available: false,
            hotkey_active: None,
            resume_hotkey_active: None,
            #[cfg(target_os = "windows")]
            hotkey: None,
            session_start: None,
            session_terminal_written: false,
            warnings: Vec::new(),
            emitter: None,
            event_emitter: None,
        }
    }
}

/// B2 结构化日志字段（`push_log_full` 的入参包；直接传 7 个参数会触发
/// clippy `too_many_arguments`）。未填的字段序列化时跳过。
#[derive(Default)]
pub(super) struct LogFields<'a> {
    pub(super) module: Option<&'a str>,
    pub(super) kind: Option<&'a str>,
    pub(super) action: Option<&'a str>,
    pub(super) session_id: Option<String>,
    pub(super) match_id: Option<String>,
}

/// 运行栏只显示进度和异常。文件保留原始日志用于排查。
pub(super) fn runtime_log_text<'a>(level: &str, message: &'a str) -> Option<&'a str> {
    if matches!(level, "debug" | "trace") {
        return None;
    }
    if level != "info" {
        return Some(message);
    }
    let (tag, body) = message.strip_prefix('[')
        .and_then(|text| text.split_once("] "))
        .unwrap_or(("", message));
    if matches!(
        tag,
        "OCR原文" | "决策" | "比赛页定位" | "性能" | "性能分布" | "PerfTrace" | "v2-vision"
            | "sidecar" | "sidecar 耗时"
    ) || body.starts_with("手柄 ")
        || (body.starts_with("等待 ") && body.ends_with("ms"))
        || body.starts_with("动作：")
        || body.starts_with("认不出的界面（")
        || (body.starts_with("界面=") && body.contains(" · 词"))
        || (tag == "周活动" && body.starts_with("界面：") && body.contains(" · 阶段="))
    {
        return None;
    }
    if message.starts_with("定位到游戏窗口 hwnd=") {
        return Some("已定位到游戏窗口");
    }
    if message.starts_with("界面：") {
        return Some(message.split("（OCR ").next().unwrap_or(message));
    }
    Some(message.split("（目标可见=").next().unwrap_or(message))
}

impl HostState {
    pub(super) fn session_phase(&self) -> &'static str {
        if self.updating {
            "updating"
        } else if self.stop_pending() {
            "stopping"
        } else if self.starting {
            "starting"
        } else if self.running && self.paused {
            "paused"
        } else if self.running {
            match self.worker_activity {
                WorkerActivity::Waiting => "waiting_for_game",
                WorkerActivity::Running => "running",
                WorkerActivity::Restarting => "restarting",
                WorkerActivity::Degraded => "degraded",
            }
        } else if self.rotation_owner.is_some() {
            "restarting"
        } else if self.last_error.is_some() {
            "failed"
        } else {
            "idle"
        }
    }

    pub(super) fn worker_live(&self) -> bool {
        self.worker.as_ref().is_some_and(|worker| !worker.is_finished())
    }

    pub(super) fn stop_pending(&self) -> bool {
        self.stopping || (self.stop.load(Ordering::Acquire) && (self.starting || self.worker_live()))
            || (!self.running && self.rotation_owner.is_none() && self.worker_live()
                && self.active_scenario.as_deref().is_some_and(commands::is_stud_mode))
            || self.rotation_owner.as_ref().is_some_and(|cancel| cancel.load(Ordering::Acquire))
    }

    pub(super) fn confirm_scenario_switch(&mut self, next: &str, from: Option<&str>) {
        self.active_scenario = Some(next.to_string());
        self.stud_progress = None;
        self.task_status = Default::default();
        self.matches_done = 0;
        self.key_matches = 0;
        self.skipped_matches = 0;
        self.last_action = None;
        self.last_action_info = None;
        self.last_screen = None;
        self.last_page_kind = None;
        self.current_match_id = None;
        self.navigation.clear();
        self.push_log_full(
            "info",
            LogFields {
                module: Some("bot_host"),
                kind: Some("lifecycle"),
                action: Some("switch_scenario"),
                session_id: Some(next.to_string()),
                ..Default::default()
            },
            format!("切换场景：{} → {next}", from.unwrap_or("无")),
        );
    }

    /// 记一条生命周期日志（启动/停止/暂停/恢复/切场景/错误/边信道动作）。
    /// 每节拍的动作不记，只在 `last_action` 里滚动更新。
    pub(super) fn push_log(&mut self, level: &str, message: impl Into<String>) {
        self.push_log_full(level, LogFields::default(), message);
    }

    /// 带结构化字段的日志：进环形缓冲的同时以 `bot-event` 事件发给前端
    ///（`emitter` 已置入时；事件发不出去静默丢弃——`get_logs` 仍是兜底口），
    /// 并写一份进文件日志（G31 单入口原则：`push_log` / `note_error` 的
    /// 全部调用点自动双写，不再需要调用方各自补 `file_log::write`）。
    /// 前端契约：事件名 `bot-event`，载荷 = `LogEntry` 的 JSON；
    /// 未填的 `Option` 字段不出现在 JSON 里，旧前端按原来三个字段消费即可。
    pub(super) fn push_log_full(&mut self, level: &str, fields: LogFields<'_>, message: impl Into<String>) {
        let message = message.into();
        file_log::write(level, &message);
        let Some(message) = runtime_log_text(level, &message) else {
            return;
        };
        // G-match_id：调用方没填 match_id 时，默认取当前对局 id——
        // 对局期间的日志全带 match_id；对局外为 None。
        let match_id = fields.match_id.or_else(|| self.current_match_id.clone());
        self.logs.push_back(LogEntry {
            ts: Local::now().to_rfc3339(),
            level: level.to_string(),
            module: fields.module.map(str::to_string),
            kind: fields.kind.map(str::to_string),
            action: fields.action.map(str::to_string),
            session_id: fields.session_id,
            match_id,
            message: message.to_string(),
        });
        while self.logs.len() > LOG_CAP {
            self.logs.pop_front();
        }
        if let (Some(emitter), Some(entry)) = (&self.event_emitter, self.logs.back()) {
            let _ = emitter.try_emit(entry.clone());
        }
    }

    /// 记一次错误：更新 `last_error`；只有错误文本变化时才进环形缓冲，
    /// 同一条错误不每 200ms 刷屏。
    /// 停机原因留在运行日志和状态；正常完成是提醒，不进入「最近异常」。
    pub(super) fn note_stop_reason(&mut self, message: String) {
        self.note_terminal_reason(message, false);
    }

    pub(super) fn note_terminal_reason(&mut self, message: String, completed: bool) {
        if self.stop_reason.as_deref() != Some(message.as_str()) {
            self.stop_reason = Some(message.clone());
            let level = if completed || message == BotEngine::FINISH_CURRENT_SETTLED
                || message == v2_bot::scenarios::weekly::WEEKLY_COMPLETED_STOP_REASON
            {
                "info"
            } else {
                "warn"
            };
            self.push_log(level, format!("停止挂机：{message}"));
        }
    }

    pub(super) fn note_error(&mut self, message: String) {
        if self.last_error.as_deref() != Some(message.as_str()) {
            self.last_error = Some(message.clone());
            self.push_log("error", message);
        }
    }

    /// Log exactly one admission failure for the reserved start. Unlike
    /// per-tick errors, identical failures on separate attempts are evidence,
    /// not duplicates. Keep the same message/kind for the existing UI toast
    /// coalescing; do not append a changing attempt number to the message.
    pub(super) fn note_start_refusal(&mut self, message: String) {
        if !self.starting || self.start_refusal_recorded {
            return;
        }
        self.start_refusal_recorded = true;
        self.last_error = Some(message.clone());
        self.push_log_full("error", LogFields {
            module: Some("bot_host"),
            kind: Some("lifecycle"),
            action: Some("start_refused"),
            ..Default::default()
        }, message);
    }
}

#[test]
fn distinct_start_refusals_preserve_the_first_window_failure_and_exact_attempt_count() {
    let mut st = HostState::default();
    let original = "用户激活游戏窗口：停靠恢复未核实，已保留恢复记录，停止挂机";
    let blocked = "[窗口恢复] 启动拦截：记录清理未核实";
    st.note_error(original.into());
    // A call outside a reserved start cannot manufacture another attempt.
    st.note_start_refusal(blocked.into());
    assert_eq!(st.logs.len(), 1);

    for _ in 0..4 {
        st.transition(SessionEvent::Begin);
        st.note_start_refusal(blocked.into());
        // Repeated reporting within this same attempt is not another start.
        st.note_start_refusal(blocked.into());
        st.note_error(blocked.into());
        st.transition(SessionEvent::StartFailed);
        assert_eq!(st.last_error.as_deref(), Some(blocked));
    }
    st.note_start_refusal(blocked.into());
    // Repeated ordinary worker errors still coalesce to one log.
    st.note_error("普通运行错误".into());
    st.note_error("普通运行错误".into());
    assert_eq!(st.logs.len(), 6);
    let attempts: Vec<_> = st.logs.iter().filter(|entry| {
        entry.action.as_deref() == Some("start_refused")
    }).collect();
    assert_eq!(attempts.len(), 4);
    assert!(attempts.iter().all(|entry| entry.message == blocked
        && entry.level == "error" && entry.kind.as_deref() == Some("lifecycle")));
    let history = crate::tools::window_recovery_history(
        &st.logs.iter().cloned().collect::<Vec<_>>());
    assert_eq!(history["blocked_start_count"], 4);
    assert_eq!(history["blocked_after_first_failure_count"], 4);
    assert_eq!(history["first_observed_failure"]["detail"], original);
}

#[cfg(test)]
mod event_emitter_tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn try_emit_is_non_blocking_when_consumer_is_stalled() {
        let (block_tx, block_rx) = mpsc::channel::<()>();
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let emitter = BotEventEmitter::spawn_with(move |_| {
            let _ = started_tx.send(());
            let _ = block_rx.recv();
        })
        .expect("spawn event emitter");

        let sample = || LogEntry {
            ts: "2026-12-15T00:00:00Z".into(),
            level: "info".into(),
            module: None,
            kind: None,
            action: None,
            session_id: None,
            match_id: None,
            message: "test".into(),
        };

        assert!(emitter.try_emit(sample()));
        started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker thread should receive first item");

        // Fill the bounded channel; further emits must drop immediately without blocking.
        let mut accepted = 0usize;
        let mut dropped = false;
        let t0 = Instant::now();
        for _ in 0..(BotEventEmitter::CAPACITY + 16) {
            if emitter.try_emit(sample()) {
                accepted += 1;
            } else {
                dropped = true;
                break;
            }
        }
        assert!(dropped, "bounded emitter should drop once channel is full");
        assert!(accepted <= BotEventEmitter::CAPACITY);
        assert!(
            t0.elapsed() < Duration::from_millis(200),
            "try_emit blocked for {:?}",
            t0.elapsed()
        );
        let _ = block_tx.send(());
    }
}


#[test]
fn audio_maintenance_token_cannot_rearm_after_stop_or_new_session() {
    let mut st = HostState::default();
    st.transition(SessionEvent::Begin);
    st.audio_maintain.store(true, Ordering::Release);
    let old = Arc::clone(&st.audio_maintain);
    st.transition(SessionEvent::Started);
    assert!(old.load(Ordering::Acquire));
    st.transition(SessionEvent::Finished);
    assert!(!old.load(Ordering::Acquire));
    st.transition(SessionEvent::Joined);
    st.transition(SessionEvent::Begin);
    assert!(!Arc::ptr_eq(&old, &st.audio_maintain));
    st.audio_maintain.store(true, Ordering::Release);
    assert!(!old.load(Ordering::Acquire));
    assert!(st.audio_maintain.load(Ordering::Acquire));
    st.transition(SessionEvent::StopRequested);
    assert!(!st.audio_maintain.load(Ordering::Acquire));
    assert!(st.claim_audio_stop_restore());
    assert!(!st.claim_audio_stop_restore());
    st.transition(SessionEvent::Begin);
    assert!(st.claim_audio_stop_restore());
}
