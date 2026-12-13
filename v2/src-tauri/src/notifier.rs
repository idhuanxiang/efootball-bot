//! 通知 Webhook（G23，与 C# `Notifier` + `WeChatFeed` 同口径）。
//!
//! - 到达层 `send_now`：URL 含 `{title}/{body}/{instance}` 或 `{msg}` 占位符 → GET；
//!   企微群机器人地址（qyapi.weixin.qq.com）→ `msgtype=text` 且按 `errcode==0` 判成功；
//!   其余 → POST JSON `{title, message, instance, error, at}`。超时 8s（C# 同款）。
//! - 事件层 [`Feed`]：分类开关（与 `NotifyConfig` 的 `On*` 一一对应）、
//!   合并节流（`MergeMinutes` 内同类只推一条，其余并成“另有 N 起”）、
//!   每日配额（`DailySendLimit`，按日期滚动，超限只记日志）、
//!   运行摘要（`OnRunningSummary` + `SummaryIntervalMinutes`，20s 一拍检查）、
//!   SessionStart/SessionStop 生命周期。
//! - 发送失败只记日志，绝不影响挂机；发送走进程内 ureq（`crate::http_client`）。
//!   原来调 `curl` 子进程，Windows 上每次推送都弹一个空白控制台窗口。
//! - 单测：`send_hook` 可注入拦截实际发送（与 C# `WeChatFeed.SendHook` 同款），
//!   时间由调用方传入，便于确定性断言合并/配额行为。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use v2_core::AppConfig;

/// 发送钩子（单测注入，拦截实际发送）。
type SendHook = Arc<dyn Fn(NotifyKind, String, String) + Send + Sync>;
/// 系统通知钩子（B5：宿主注入，调 Tauri notification 插件发 OS 级通知；
/// 与 Webhook 共用合并窗口与每日配额，开关见 `NotifyConfig.SystemNotifications`）。
type SystemHook = Arc<dyn Fn(NotifyKind, String, String) + Send + Sync>;
/// 日志回调（推送层的 warn 回落到运行日志）。
type LogHook = Arc<dyn Fn(&str, &str) + Send + Sync>;
/// 运行摘要正文提供方（宿主注入：读当前状态拼摘要）。
type SummaryFn = Arc<dyn Fn() -> String + Send + Sync>;

/// 通知事件种类（C# `NotifyKind`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NotifyKind {
    Stop,
    Error,
    MatchDone,
    MatchStarted,
    MaxLevel,
    /// 警告日志转发（C# `OnWarnLog`；宿主暂未接警告事件源，保留供后续接线）。
    #[allow(dead_code)]
    Warn,
    Summary,
    Test,
}

fn kind_enabled(cfg: &AppConfig, kind: NotifyKind) -> bool {
    let n = &cfg.notify;
    match kind {
        NotifyKind::Stop => n.on_stop,
        NotifyKind::Error => n.on_error,
        NotifyKind::MatchDone => n.on_match_done,
        NotifyKind::MatchStarted => n.on_match_started,
        NotifyKind::MaxLevel => n.on_max_level,
        NotifyKind::Warn => n.on_warn_log,
        NotifyKind::Summary => n.on_running_summary,
        NotifyKind::Test => true,
    }
}

/// URL 编码（`{title}` 等占位符替换用；只编非保留字符，够 webhook 场景用）。
fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn is_wecom_url(url: &str) -> bool {
    url.to_ascii_lowercase().contains("qyapi.weixin.qq.com")
}

/// 构造 GET 地址（占位符形态）；无占位符返回 `None`（走 POST JSON）。
fn build_get_url(url: &str, title: &str, body: &str, instance: &str) -> Option<String> {
    if url.contains("{title}") || url.contains("{body}") || url.contains("{instance}") {
        return Some(
            url.replace("{title}", &url_encode(title))
                .replace("{body}", &url_encode(body))
                .replace("{instance}", &url_encode(instance)),
        );
    }
    if url.contains("{msg}") {
        let text = format!("{title}\n{body}");
        return Some(url.replace("{msg}", &url_encode(&text)));
    }
    None
}

/// 同步发一次通知（阻塞 ≤8s；调用方应在后台线程调）。
/// 返回 `(成功, 说明)`；URL 为空 / 该类开关关闭时返回 `(false, 原因)`，不发请求。
pub fn send_now(cfg: &AppConfig, kind: NotifyKind, title: &str, body: &str) -> (bool, String) {
    let url = cfg.notify.webhook_url.trim().to_string();
    if url.is_empty() {
        return (false, "未配置 Webhook URL".to_string());
    }
    if !kind_enabled(cfg, kind) {
        return (false, "该类通知开关未开启".to_string());
    }
    let instance = if cfg.notify.instance_name.trim().is_empty() {
        "eFootballBot".to_string()
    } else {
        cfg.notify.instance_name.trim().to_string()
    };
    if is_wecom_url(&url) {
        let payload = serde_json::json!({
            "msgtype": "text",
            "text": { "content": format!("[{instance}] {title}\n{body}") },
        })
        .to_string();
        return match curl_post(&url, &payload, 8) {
            Ok(resp) => {
                if resp.contains("\"errcode\":0") || resp.contains("\"errcode\": 0") {
                    (true, "企微通知已发送（errcode 0）".to_string())
                } else {
                    (false, format!("企微通知失败（{})", truncate_resp(&resp)))
                }
            }
            Err(e) => (false, format!("企微通知失败：{e}")),
        };
    }
    if let Some(get_url) = build_get_url(&url, title, body, &instance) {
        return match curl_get(&get_url, 8) {
            Ok(_) => (true, "通知已发送（GET）".to_string()),
            Err(e) => (false, format!("通知发送失败：{e}")),
        };
    }
    let payload = serde_json::json!({
        "title": title,
        "message": body,
        "instance": instance,
        "error": matches!(kind, NotifyKind::Error | NotifyKind::Warn),
        "at": chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
    })
    .to_string();
    match curl_post(&url, &payload, 8) {
        Ok(_) => (true, "通知已发送".to_string()),
        Err(e) => (false, format!("通知发送失败：{e}")),
    }
}

fn truncate_resp(s: &str) -> String {
    let t = s.replace(['\r', '\n'], " ");
    let t = t.trim();
    if t.chars().count() <= 80 {
        t.to_string()
    } else {
        let prefix: String = t.chars().take(80).collect();
        format!("{prefix}…")
    }
}

/// 进程内 GET（原来调 curl 子进程，Windows 上弹空白控制台窗口；
/// 见 `crate::http_client`）。
fn curl_get(url: &str, timeout_secs: u64) -> Result<String, String> {
    crate::http_client::http_get(url, timeout_secs)
}

/// 进程内 POST JSON（同上）。
fn curl_post(url: &str, body: &str, timeout_secs: u64) -> Result<String, String> {
    crate::http_client::http_post_json(url, body, timeout_secs)
}

// ---------------------------------------------------------------------------
// 事件层 Feed（WeChatFeed 移植）
// ---------------------------------------------------------------------------

#[derive(Default)]
struct KindState {
    title: String,
    last_sent: Option<Instant>,
    pending: u32,
    last_detail: Option<String>,
}

// A slow webhook must not delay an OS notification, and neither may
// block the bot or create an unbounded number of threads.
const DELIVERY_CAPACITY: usize = 32;
type DeliveryJob = Box<dyn FnOnce() + Send + 'static>;

#[derive(Default)]
struct DeliveryLane {
    sender: Option<SyncSender<DeliveryJob>>,
    overflow_warned: bool,
}

impl DeliveryLane {
    fn submit(&mut self, name: &'static str, job: DeliveryJob) {
        if self.sender.is_none() {
            let (sender, receiver) = mpsc::sync_channel::<DeliveryJob>(DELIVERY_CAPACITY);
            match thread::Builder::new().name(format!("notify-{name}")).spawn(move || {
                while let Ok(job) = receiver.recv() {
                    job();
                }
            }) {
                Ok(_) => self.sender = Some(sender),
                Err(err) => {
                    eprintln!("[notify] 无法启动 {name} 发送线程：{err}");
                    return;
                }
            }
        }
        if let Some(sender) = &self.sender {
            match sender.try_send(job) {
                Ok(()) => self.overflow_warned = false,
                Err(TrySendError::Full(_)) => {
                    if !self.overflow_warned {
                        self.overflow_warned = true;
                        eprintln!("[notify] {name} 发送队列已满，跳过新通知");
                    }
                }
                Err(TrySendError::Disconnected(_)) => {
                    self.sender = None;
                    eprintln!("[notify] {name} 发送线程已退出，跳过本次通知");
                }
            }
        }
    }
}

struct FeedState {
    session: u64,
    webhook_lane: DeliveryLane,
    system_lane: DeliveryLane,
    cfg: Option<AppConfig>,
    states: HashMap<NotifyKind, KindState>,
    quota_day: Option<String>,
    sent_today: u32,
    quota_warned: bool,
    last_summary_at: Option<Instant>,
    /// 拦截实际发送的测试钩子（`Some` 时不走 HTTP 发送）。
    send_hook: Option<SendHook>,
    /// 系统通知钩子（`Some` 时 `do_send` 在 Webhook 之外再发一条 OS 通知）。
    system_hook: Option<SystemHook>,
    /// 摘要正文提供方（宿主在 SessionStart 时注入：读当前状态拼摘要）。
    summary_body: Option<SummaryFn>,
    /// 日志回调（宿主注入：把推送层的 warn 记进运行日志）。
    log: Option<LogHook>,
}

/// 事件推送层（合并节流 + 每日配额 + 运行摘要 + 生命周期）。
/// 后台 20s 一拍线程只在会话期间存活（`session_start` 建，`session_stop` 停）。
pub struct Feed {
    state: Arc<Mutex<FeedState>>,
    /// Start/stop invalidate any previous timer without waiting for callbacks.
    gen: Arc<AtomicU64>,
}

impl Feed {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(FeedState {
                session: 0,
                webhook_lane: DeliveryLane::default(),
                system_lane: DeliveryLane::default(),
                cfg: None,
                states: HashMap::new(),
                quota_day: None,
                sent_today: 0,
                quota_warned: false,
                last_summary_at: None,
                send_hook: None,
                system_hook: None,
                summary_body: None,
                log: None,
            })),
            gen: Arc::new(AtomicU64::new(0)),
        }
    }

    /// 单测注入发送钩子（拦截实际发送，记下 (kind, title, body)）。
    #[cfg(test)]
    pub fn set_send_hook(&self, hook: SendHook) {
        if let Ok(mut st) = self.state.lock() {
            st.send_hook = Some(hook);
        }
    }

    /// 注入系统通知钩子（B5：宿主在 `main.rs` 的 `setup` 里调一次，
    /// 闭包里调 Tauri notification 插件；未注入时系统通知通道静默无动作）。
    pub fn set_system_hook(&self, hook: SystemHook) {
        if let Ok(mut st) = self.state.lock() {
            st.system_hook = Some(hook);
        }
    }

    /// 会话开始：记配置 + 摘要提供方 + 日志回调，起 20s 定时器。
    pub fn session_start(&self, cfg: AppConfig, summary_body: SummaryFn, log: LogHook) {
        let my_gen = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let next = self.gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
            st.session = next;
            st.cfg = Some(cfg);
            st.states.clear();
            st.last_summary_at = Some(Instant::now());
            st.summary_body = Some(summary_body);
            st.log = Some(log);
            // Test hooks control time explicitly.
            if st.send_hook.is_some() {
                return;
            }
            next
        };
        let state = Arc::clone(&self.state);
        let gen = Arc::clone(&self.gen);
        if let Err(err) = thread::Builder::new().name("notify-timer".into()).spawn(move || {
            loop {
                for _ in 0..200 {
                    if gen.load(Ordering::Acquire) != my_gen {
                        return;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                if gen.load(Ordering::Acquire) != my_gen {
                    return;
                }
                flush_due(&state, NoticeTime::now(), Some(my_gen));
            }
        }) {
            eprintln!("[notify] 无法启动通知计时线程：{err}");
        }
    }

    /// Invalidate the timer and clear merged events. Already accepted delivery
    /// jobs (including the stop notification) drain independently.
    pub fn session_stop(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.session = self.gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        st.states.clear();
        st.cfg = None;
        st.summary_body = None;
    }

    /// 一场比赛完成。
    pub fn match_done(&self, module: &str, key_match: bool, total: u32, key_total: u32) {
        self.enqueue(
            NotifyKind::MatchDone,
            &format!("⚽ 比赛完成 · {module}"),
            &format!(
                "第 {total} 场{}",
                if key_match {
                    format!("（关键 {key_total}）")
                } else {
                    String::new()
                }
            ),
            SystemTime::now(),
        );
    }

    /// 一场比赛开始（P2-9：与完场推送同款，开关 `on_match_started`）。
    pub fn match_started(&self, module: &str, total: u32) {
        self.enqueue(
            NotifyKind::MatchStarted,
            &format!("⚽ 比赛开始 · {module}"),
            &format!("第 {total} 场"),
            SystemTime::now(),
        );
    }

    /// 检出满级球员。
    pub fn max_level(&self, detail: &str, total: u32) {
        self.enqueue(
            NotifyKind::MaxLevel,
            "★ 球员满级",
            &format!("{detail} · 累计 {total}"),
            SystemTime::now(),
        );
    }

    /// 停机通知（用户停止 / 打完场次）。
    pub fn stopped(&self, detail: &str) {
        self.enqueue(NotifyKind::Stop, "■ 挂机已停止", detail, SystemTime::now());
    }

    /// 错误通知（立即推，不走合并窗口）。
    pub fn error(&self, detail: &str) {
        self.send_now_kind(NotifyKind::Error, "‼ 挂机错误", detail, SystemTime::now());
    }

    /// 警告日志转发（走合并窗口）。宿主暂未接警告事件源（C# `OnWarnLog`），
    /// 保留供后续接线；`#[allow(dead_code)]` 是有意的。
    #[allow(dead_code)]
    pub fn warn(&self, msg: &str) {
        let detail = truncate_msg(msg);
        self.enqueue(NotifyKind::Warn, "⚠ 挂机警告", &detail, SystemTime::now());
    }

    /// 会话开始通知（C# `SessionStart` 本身不推，这里补一条“已启动”，
    /// 与 `OnStop` 对称；开关走 `OnRunningSummary`，默认关时不推）。
    pub fn session_started(&self, detail: &str) {
        self.enqueue(
            NotifyKind::Summary,
            "▶ 挂机已启动",
            detail,
            SystemTime::now(),
        );
    }

    /// 会话外直接按当前配置发送一条通知（如 Steam 换号/任务队列终态），
    /// 仍遵守对应 `On*` 开关、双通道开关与每日配额。
    #[allow(dead_code)]
    pub fn notify_with_config(&self, cfg: &AppConfig, kind: NotifyKind, title: &str, detail: &str) {
        if !kind_enabled(cfg, kind) {
            return;
        }
        if cfg.notify.webhook_url.trim().is_empty() && !cfg.notify.system_notifications {
            return;
        }
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        do_send(&mut st, cfg, kind, title, detail, NoticeTime::now(), false);
    }

    fn enqueue(&self, kind: NotifyKind, title: &str, detail: &str, now: SystemTime) {
        let state = Arc::clone(&self.state);
        enqueue_at(&state, kind, title, detail, NoticeTime { wall: now, monotonic: Instant::now() });
    }

    fn send_now_kind(&self, kind: NotifyKind, title: &str, detail: &str, now: SystemTime) {
        let state = Arc::clone(&self.state);
        send_now_at(&state, kind, title, detail, NoticeTime { wall: now, monotonic: Instant::now() });
    }

    /// 供单测：直接触发一次到期检查（含摘要）。
    #[cfg(test)]
    fn flush_due_now(&self, now: NoticeTime) {
        flush_due(&self.state, now, None);
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.gen.fetch_add(1, Ordering::AcqRel);
    }
}

impl Default for Feed {
    fn default() -> Self {
        Self::new()
    }
}

fn day_key(now: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(now)
        .format("%Y-%m-%d")
        .to_string()
}

#[derive(Clone, Copy)]
struct NoticeTime {
    wall: SystemTime,
    monotonic: Instant,
}

impl NoticeTime {
    fn now() -> Self {
        Self { wall: SystemTime::now(), monotonic: Instant::now() }
    }
}

fn within_window(cfg: &AppConfig, last_sent: Instant, now: Instant) -> bool {
    now.saturating_duration_since(last_sent)
        < Duration::from_secs(cfg.notify.merge_minutes.max(0) as u64 * 60)
}

fn try_consume_quota(
    st: &mut FeedState,
    cfg: &AppConfig,
    now: SystemTime,
    log: &Option<LogHook>,
) -> bool {
    let day = day_key(now);
    if st.quota_day.as_deref() != Some(day.as_str()) {
        st.quota_day = Some(day);
        st.sent_today = 0;
        st.quota_warned = false;
    }
    let limit = cfg.notify.daily_send_limit;
    if limit > 0 && st.sent_today >= limit as u32 {
        if !st.quota_warned {
            st.quota_warned = true;
            if let Some(log) = log {
                log(
                    "warn",
                    &format!("微信推送已达今日上限（{limit} 条），后续事件只记日志，明日自动恢复"),
                );
            }
        }
        return false;
    }
    if limit > 0 {
        st.sent_today += 1;
    }
    true
}

/// 实际发送一次（配额 + 状态更新 + hook/HTTP 二选一 + 系统通知）。
/// 系统通知与 Webhook 共用合并窗口与每日配额（同一 `do_send` 调用）：
/// 每日配额是“通知总条数”口径，两通道共用同一计数，避免系统通知绕过
/// 用户设的每日上限刷屏；各类 `On*` 开关与 `SystemNotifications` 总开关
/// 在 `enqueue_at` / `send_now_at` 的门控里先行判断。
fn do_send(
    st: &mut FeedState,
    cfg: &AppConfig,
    kind: NotifyKind,
    title: &str,
    body: &str,
    now: NoticeTime,
    update_state: bool,
) {
    let log = st.log.clone();
    if !try_consume_quota(st, cfg, now.wall, &log) {
        return;
    }
    if update_state {
        let entry = st.states.entry(kind).or_default();
        entry.title = title.to_string();
        entry.last_sent = Some(now.monotonic);
    }
    if let Some(hook) = st.send_hook.clone() {
        hook(kind, title.to_string(), body.to_string());
        return;
    }
    // Webhook 通道：没配 URL 时跳过。放到后台线程发送，避免 8s HTTP 超时阻塞 worker 节拍或拖住 FeedState 锁。
    if !cfg.notify.webhook_url.trim().is_empty() {
        let cfg_owned = cfg.clone();
        let title_owned = title.to_string();
        let body_owned = body.to_string();
        let log_owned = log.clone();
        st.webhook_lane.submit("webhook", Box::new(move || {
            let (ok, msg) = send_now(&cfg_owned, kind, &title_owned, &body_owned);
            if !ok {
                if let Some(log) = &log_owned {
                    log("warn", &msg);
                }
            }
        }));
    }
    // 系统通知通道：总开关开且宿主已注入钩子时发；失败由钩子内记日志。
    if cfg.notify.system_notifications {
        if let Some(sys) = st.system_hook.clone() {
            let title = title.to_string();
            let body = body.to_string();
            st.system_lane.submit("system", Box::new(move || sys(kind, title, body)));
        }
    }
}

fn enqueue_at(
    state: &Arc<Mutex<FeedState>>,
    kind: NotifyKind,
    title: &str,
    detail: &str,
    now: NoticeTime,
) {
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    let Some(cfg) = st.cfg.clone() else {
        return;
    };
    // B5：两通道任一可用即放行——Webhook 未配但系统通知开时，事件仍要
    // 走合并/配额进 `do_send` 发系统通知；两通道都关时直接丢弃。
    if !kind_enabled(&cfg, kind) {
        return;
    }
    if cfg.notify.webhook_url.trim().is_empty() && !cfg.notify.system_notifications {
        return;
    }
    let entry = st.states.entry(kind).or_default();
    entry.title = title.to_string();
    if let Some(last) = entry.last_sent {
        if within_window(&cfg, last, now.monotonic) {
            entry.pending += 1;
            entry.last_detail = Some(detail.to_string());
            return;
        }
    }
    let pending = entry.pending;
    let body = if pending > 0 {
        format!("{detail}\n（另有 {pending} 起同类未单独推送）")
    } else {
        detail.to_string()
    };
    entry.pending = 0;
    entry.last_detail = None;
    do_send(&mut st, &cfg, kind, title, &body, now, true);
}

fn send_now_at(
    state: &Arc<Mutex<FeedState>>,
    kind: NotifyKind,
    title: &str,
    detail: &str,
    now: NoticeTime,
) {
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    let Some(cfg) = st.cfg.clone() else {
        return;
    };
    // B5：与 `enqueue_at` 同款双通道门控。
    if !kind_enabled(&cfg, kind) {
        return;
    }
    if cfg.notify.webhook_url.trim().is_empty() && !cfg.notify.system_notifications {
        return;
    }
    // 错误即时推送不改写 Warn 的 LastSent，避免吞掉待合并的警告计数。
    do_send(&mut st, &cfg, kind, title, detail, now, false);
}

/// 到期检查：把到期的合并积压推出去，并检查运行摘要是否到期。
fn flush_due(state: &Arc<Mutex<FeedState>>, now: NoticeTime, expected_session: Option<u64>) {
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    let session = st.session;
    if expected_session.is_some_and(|expected| expected != session) {
        return;
    }
    let Some(cfg) = st.cfg.clone() else {
        return;
    };
    let mut due: Vec<(NotifyKind, String, String)> = Vec::new();
    for (kind, entry) in st.states.iter_mut() {
        if entry.pending == 0 {
            continue;
        }
        if let Some(last) = entry.last_sent {
            if within_window(&cfg, last, now.monotonic) {
                continue;
            }
        }
        let body = format!(
            "最新：{}\n（合并推送：另有 {} 起同类）",
            entry.last_detail.clone().unwrap_or_default(),
            entry.pending
        );
        let title = entry.title.clone();
        entry.pending = 0;
        entry.last_detail = None;
        due.push((*kind, title, body));
    }
    for (kind, title, body) in due {
        do_send(&mut st, &cfg, kind, &title, &body, now, true);
    }
    // 运行摘要。B5：Webhook 未配但系统通知开时，摘要到期也要走 `do_send`
    //（系统通道）；两通道都关时不尝试。
    let interval = cfg.notify.summary_interval_minutes;
    let summary_body = st.summary_body.clone();
    let due_summary_fn = if cfg.notify.on_running_summary
        && interval > 0
        && (!cfg.notify.webhook_url.trim().is_empty() || cfg.notify.system_notifications)
    {
        if let Some(summary_body) = summary_body {
            let due_summary = match st.last_summary_at {
                None => true,
                Some(last) => now.monotonic.saturating_duration_since(last)
                    >= Duration::from_secs(interval as u64 * 60),
            };
            if due_summary {
                st.last_summary_at = Some(now.monotonic);
                Some(summary_body)
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };
    drop(st);
    if let Some(summary_body) = due_summary_fn {
        let body = summary_body();
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        if st.session != session || st.cfg.is_none() {
            return;
        }
        do_send(
            &mut st,
            &cfg,
            NotifyKind::Summary,
            "📊 挂机运行摘要",
            &body,
            now,
            false,
        );
    }
}

/// 截断到 200 字（警告正文用；随 `warn()` 保留，见上）。
#[allow(dead_code)]
fn truncate_msg(msg: &str) -> String {
    let t: String = msg.replace(['\r', '\n'], " ").trim().to_string();
    if t.chars().count() <= 200 {
        t
    } else {
        format!("{}…", t.chars().take(200).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_with_url() -> AppConfig {
        let mut cfg = AppConfig::default();
        cfg.notify.webhook_url = "https://example.invalid/hook".to_string();
        cfg.notify.merge_minutes = 5;
        cfg.notify.daily_send_limit = 50;
        cfg
    }

    /// 测试钩子收到的发送记录（`kind / 标题 / 正文`）。
    type HookLog = Arc<Mutex<Vec<(NotifyKind, String, String)>>>;

    fn feed_with_hook() -> (Feed, HookLog) {
        let feed = Feed::new();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let sent2 = Arc::clone(&sent);
        feed.set_send_hook(Arc::new(move |k, t, b| {
            sent2.lock().unwrap().push((k, t, b));
        }));
        (feed, sent)
    }

    fn start_session(feed: &Feed, cfg: AppConfig) {
        feed.session_start(
            cfg,
            Arc::new(|| "摘要正文".to_string()),
            Arc::new(|_, _| {}),
        );
    }

    #[test]
    fn merge_window_coalesces_same_kind() {
        let (feed, sent) = feed_with_hook();
        start_session(&feed, cfg_with_url());
        let t0 = NoticeTime::now();
        feed.match_done("我的联赛", false, 1, 0);
        feed.match_done("我的联赛", false, 2, 0);
        feed.match_done("我的联赛", false, 3, 0);
        // 5 分钟合并窗口内：只推第 1 条，后两条并成 pending。
        assert_eq!(sent.lock().unwrap().len(), 1);
        assert!(sent.lock().unwrap()[0].2.contains("第 1 场"));
        // 6 分钟后 flush：积压以“最新 + 另有 2 起”推出。
        // Wall time jumped backwards, but elapsed merge time still expires.
        feed.flush_due_now(NoticeTime {
            wall: t0.wall - Duration::from_secs(3600),
            monotonic: t0.monotonic + Duration::from_secs(6 * 60),
        });
        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 2);
        assert!(sent[1].2.contains("另有 2 起"));
        assert!(sent[1].2.contains("第 3 场"));
        feed.session_stop();
    }

    #[test]
    fn summary_uses_elapsed_time_even_when_wall_clock_rolls_back() {
        let (feed, sent) = feed_with_hook();
        let mut cfg = cfg_with_url();
        cfg.notify.on_running_summary = true;
        cfg.notify.summary_interval_minutes = 1;
        start_session(&feed, cfg);
        let t0 = NoticeTime::now();
        feed.flush_due_now(NoticeTime {
            wall: t0.wall - Duration::from_secs(3600),
            monotonic: t0.monotonic + Duration::from_secs(61),
        });
        assert_eq!(sent.lock().unwrap()[0].0, NotifyKind::Summary);
        feed.session_stop();
    }

    #[test]
    fn daily_quota_blocks_after_limit() {
        let (feed, sent) = feed_with_hook();
        let mut cfg = cfg_with_url();
        cfg.notify.daily_send_limit = 2;
        cfg.notify.merge_minutes = 0; // 不合并，每条都推。
        start_session(&feed, cfg);
        feed.match_done("我的联赛", false, 1, 0);
        feed.match_done("我的联赛", false, 2, 0);
        feed.match_done("我的联赛", false, 3, 0);
        assert_eq!(sent.lock().unwrap().len(), 2, "第 3 条应被每日配额拦下");
        feed.session_stop();
    }

    #[test]
    fn error_bypasses_merge_window() {
        let (feed, sent) = feed_with_hook();
        start_session(&feed, cfg_with_url());
        feed.warn("警告 A");
        feed.warn("警告 B");
        assert_eq!(sent.lock().unwrap().len(), 1, "警告走合并窗口");
        feed.error("错误立即推");
        assert_eq!(sent.lock().unwrap().len(), 2, "错误不走合并窗口");
        assert_eq!(sent.lock().unwrap()[1].0, NotifyKind::Error);
        feed.session_stop();
    }

    #[test]
    fn disabled_kind_and_empty_url_send_nothing() {
        let (feed, sent) = feed_with_hook();
        let mut cfg = cfg_with_url();
        cfg.notify.on_match_done = false;
        start_session(&feed, cfg);
        feed.match_done("我的联赛", false, 1, 0);
        assert!(sent.lock().unwrap().is_empty());
        feed.session_stop();

        // B5：空 URL + 系统通知关 = 两通道都关，什么都不发。
        let (feed2, sent2) = feed_with_hook();
        let mut cfg2 = AppConfig::default(); // URL 为空。
        cfg2.notify.merge_minutes = 5;
        cfg2.notify.system_notifications = false;
        start_session(&feed2, cfg2);
        feed2.match_done("我的联赛", false, 1, 0);
        assert!(sent2.lock().unwrap().is_empty());
        feed2.session_stop();
    }

    /// B5：系统通知通道——Webhook 未配时事件仍放行（走系统钩子），
    /// 总开关关时不发，各类开关关时不发。
    fn feed_with_system_hook() -> (Feed, HookLog) {
        let feed = Feed::new();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let sent2 = Arc::clone(&sent);
        feed.set_system_hook(Arc::new(move |k, t, b| {
            sent2.lock().unwrap().push((k, t, b));
        }));
        (feed, sent)
    }

    fn drain_system_lane(feed: &Feed) {
        let sender = feed.state.lock().unwrap().system_lane.sender.clone();
        if let Some(sender) = sender {
            let (done, recv) = mpsc::channel();
            sender.try_send(Box::new(move || { let _ = done.send(()); })).ok().unwrap();
            recv.recv_timeout(Duration::from_secs(2)).unwrap();
        }
    }

    #[test]
    fn blocked_system_delivery_cannot_hold_feed_or_stop_session() {
        let feed = Arc::new(Feed::new());
        let (entered, entered_rx) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        feed.set_system_hook(Arc::new(move |_, _, _| {
            let _ = entered.send(());
            let _ = release_rx.lock().unwrap().recv_timeout(Duration::from_secs(3));
        }));
        start_session(&feed, AppConfig::default());
        let worker_feed = Arc::clone(&feed);
        let (done, done_rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            worker_feed.match_done("我的联赛", false, 1, 0);
            worker_feed.session_stop();
            let _ = done.send(());
        });
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let stopped = done_rx.recv_timeout(Duration::from_secs(1)).is_ok();
        let _ = release.send(());
        worker.join().unwrap();
        assert!(stopped, "SessionStop must not wait for system notifications");
    }

    #[test]
    fn previous_session_summary_cannot_notify_after_restart() {
        let (feed, sent) = feed_with_hook();
        let feed = Arc::new(feed);
        let mut cfg = cfg_with_url();
        cfg.notify.on_running_summary = true;
        cfg.notify.summary_interval_minutes = 1;
        let weak = Arc::downgrade(&feed);
        feed.session_start(
            cfg,
            Arc::new(move || {
                if let Some(feed) = weak.upgrade() {
                    feed.session_stop();
                    start_session(&feed, cfg_with_url());
                }
                "旧会话摘要".into()
            }),
            Arc::new(|_, _| {}),
        );
        let now = NoticeTime::now();
        feed.flush_due_now(NoticeTime {
            wall: now.wall,
            monotonic: now.monotonic + Duration::from_secs(61),
        });
        assert!(sent.lock().unwrap().is_empty());
    }

    #[test]
    fn delivery_lane_is_bounded_even_while_worker_is_blocked() {
        let mut lane = DeliveryLane::default();
        let (entered, entered_rx) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        lane.submit("test", Box::new(move || {
            entered.send(()).unwrap();
            let _ = release_rx.recv_timeout(Duration::from_secs(3));
        }));
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        for _ in 0..DELIVERY_CAPACITY {
            lane.submit("test", Box::new(|| {}));
        }
        assert!(!lane.overflow_warned);
        lane.submit("test", Box::new(|| {}));
        assert!(lane.overflow_warned);
        let _ = release.send(());
    }

    #[test]
    fn system_hook_fires_without_webhook_url() {
        // 默认配置：URL 为空、系统通知开、OnMatchDone 开。
        let (feed, sys) = feed_with_system_hook();
        start_session(&feed, AppConfig::default());
        feed.match_done("我的联赛", false, 1, 0);
        drain_system_lane(&feed);
        assert_eq!(sys.lock().unwrap().len(), 1);
        assert_eq!(sys.lock().unwrap()[0].0, NotifyKind::MatchDone);
        assert!(sys.lock().unwrap()[0].2.contains("第 1 场"));
        feed.session_stop();

        // 总开关关：系统钩子不触发。
        let (feed2, sys2) = feed_with_system_hook();
        let mut cfg = AppConfig::default();
        cfg.notify.system_notifications = false;
        start_session(&feed2, cfg);
        feed2.match_done("我的联赛", false, 1, 0);
        drain_system_lane(&feed2);
        assert!(sys2.lock().unwrap().is_empty());
        feed2.session_stop();

        // 各类开关关：系统钩子不触发（与 Webhook 同款联动）。
        let (feed3, sys3) = feed_with_system_hook();
        let mut cfg3 = AppConfig::default();
        cfg3.notify.on_match_done = false;
        start_session(&feed3, cfg3);
        feed3.match_done("我的联赛", false, 1, 0);
        drain_system_lane(&feed3);
        assert!(sys3.lock().unwrap().is_empty());
        feed3.session_stop();
    }

    #[test]
    fn send_now_is_fast_and_honest_without_url() {
        // 无 URL / 开关关闭时不发请求、立即返回（关键路径耗时上界：<5ms）。
        let cfg = AppConfig::default();
        let start = std::time::Instant::now();
        let (ok, _) = send_now(&cfg, NotifyKind::Test, "测试", "正文");
        assert!(!ok);
        assert!(
            start.elapsed() < Duration::from_millis(5),
            "无 URL 时应立即返回，实际 {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn build_get_url_replaces_placeholders() {
        assert_eq!(
            build_get_url(
                "https://example.com/hook?title={title}&body={body}",
                "你好",
                "世界",
                "bot1"
            )
            .unwrap(),
            "https://example.com/hook?title=%E4%BD%A0%E5%A5%BD&body=%E4%B8%96%E7%95%8C"
        );
        assert!(build_get_url("https://example.com/hook", "t", "b", "i").is_none());
        assert!(is_wecom_url(
            "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=x"
        ));
    }

    #[test]
    fn truncate_resp_handles_multibyte_utf8_without_panicking() {
        let long_cn = "中文错误提示信息".repeat(20);
        let out = truncate_resp(&long_cn);
        assert!(out.ends_with('…'));
        assert_eq!(out.chars().count(), 81);
    }

    #[test]
    fn notify_with_config_respects_toggles_without_active_session() {
        let feed = Feed::new();
        let sent = Arc::new(Mutex::new(Vec::<(NotifyKind, String, String)>::new()));
        let sent2 = Arc::clone(&sent);
        feed.set_send_hook(Arc::new(move |k, t, b| {
            sent2.lock().unwrap().push((k, t, b));
        }));

        let mut cfg = AppConfig::default();
        cfg.notify.on_stop = false;
        feed.notify_with_config(&cfg, NotifyKind::Stop, "■ 队列已完成", "全部完成");
        assert!(sent.lock().unwrap().is_empty(), "on_stop=false 时不应发送");

        cfg.notify.on_stop = true;
        feed.notify_with_config(&cfg, NotifyKind::Stop, "■ 队列已完成", "全部完成");
        let got = sent.lock().unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, NotifyKind::Stop);
        assert_eq!(got[0].1, "■ 队列已完成");
        assert_eq!(got[0].2, "全部完成");
    }
}
