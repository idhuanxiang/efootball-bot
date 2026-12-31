//! Capture bounded, cached evidence only. Encode PNGs and write files after requesting stop.
use super::{
    current_version, diagnostics::Redactor, stall_summary, write_navigation_report, write_text,
};
use crate::{
    bot_host::{BotHost, BotStatus, LogEntry},
    frame_ring::{LatestFrame, PreviousFailure},
};
use chrono::{DateTime, Utc};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use v2_bot::engine::NavigationEvent;

#[cfg(windows)]
pub(crate) fn process_counts() -> Option<(u32, u32)> {
    use windows::Win32::System::{
        Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32First, Process32Next, PROCESSENTRY32, TH32CS_SNAPPROCESS},
        Threading::{GetCurrentProcess, GetProcessHandleCount},
    };
    let mut handles = 0;
    // The process pseudo-handle is borrowed. Only the snapshot needs closing.
    unsafe {
        GetProcessHandleCount(GetCurrentProcess(), &mut handles).ok()?;
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32 { dwSize: std::mem::size_of::<PROCESSENTRY32>() as u32, ..Default::default() };
        let mut ok = Process32First(snap, &mut entry).is_ok();
        while ok && entry.th32ProcessID != std::process::id() {
            ok = Process32Next(snap, &mut entry).is_ok();
        }
        let _ = windows::Win32::Foundation::CloseHandle(snap);
        ok.then_some((entry.cntThreads, handles))
    }
}

#[cfg(not(windows))]
pub(crate) fn process_counts() -> Option<(u32, u32)> { None }

#[cfg(windows)]
#[test]
fn self_process_counts_are_nonzero() {
    let (threads, handles) = process_counts().unwrap();
    assert!(threads > 0 && handles > 0);
}

// Smooth short-lived allocations with disjoint three-sample windows.
// Working set is not a leak diagnosis. Do not extrapolate across a restart.
fn working_set_delta(samples: &[(u64, u64)]) -> Option<i128> {
    if samples.len() < 6 || samples.windows(2).any(|w| w[1].0 <= w[0].0) { return None; }
    let median = |s: &[(u64,u64)]| {
        let mut v = [s[0].1, s[1].1, s[2].1];
        v.sort_unstable();
        i128::from(v[1])
    };
    Some(median(&samples[samples.len()-3..]) - median(samples))
}

#[test]
fn memory_trend_ignores_spikes_and_restarts() {
    let mut points = [(0,20), (300,100), (600,21), (900,23), (1200,24), (1500,300)];
    assert_eq!(working_set_delta(&points), Some(3));
    assert_eq!(working_set_delta(&points[..5]), None);
    points[3].0 = 0;
    assert_eq!(working_set_delta(&points), None);
}

/// Return `(working_set_mb, peak_working_set_mb)` for the current process on Windows.
#[cfg(target_os = "windows")]
pub(crate) fn process_memory_mb() -> Option<(f64, f64)> {
    #[repr(C)]
    #[allow(non_snake_case)]
    struct ProcessMemoryCounters {
        cb: u32,
        PageFaultCount: u32,
        PeakWorkingSetSize: usize,
        WorkingSetSize: usize,
        QuotaPeakPagedPoolUsage: usize,
        QuotaPagedPoolUsage: usize,
        QuotaPeakNonPagedPoolUsage: usize,
        QuotaNonPagedPoolUsage: usize,
        PagefileUsage: usize,
        PeakPagefileUsage: usize,
    }
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(
            process: *mut core::ffi::c_void,
            ppsmem_counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }
    let handle = unsafe { windows::Win32::System::Threading::GetCurrentProcess() };
    let mut counters = ProcessMemoryCounters {
        cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
        PageFaultCount: 0,
        PeakWorkingSetSize: 0,
        WorkingSetSize: 0,
        QuotaPeakPagedPoolUsage: 0,
        QuotaPagedPoolUsage: 0,
        QuotaPeakNonPagedPoolUsage: 0,
        QuotaNonPagedPoolUsage: 0,
        PagefileUsage: 0,
        PeakPagefileUsage: 0,
    };
    let ok = unsafe {
        K32GetProcessMemoryInfo(handle.0, &mut counters, counters.cb)
    };
    if ok == 0 {
        return None;
    }
    const MB: f64 = 1024.0 * 1024.0;
    Some((
        counters.WorkingSetSize as f64 / MB,
        counters.PeakWorkingSetSize as f64 / MB,
    ))
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn process_memory_mb() -> Option<(f64, f64)> {
    None
}

// Reserve half of the raw archive budget for text, navigation, and metadata.
// Decide what to include before writing evidence.json so every advertised
// screenshot actually belongs to the ZIP. This does not acquire new pixels.
const MAX_FEEDBACK_IMAGE_BYTES: u64 = super::logs_and_reports::MAX_FEEDBACK_ZIP_BYTES / 2;

fn spend_image_budget(used: &mut u64, bytes: u64, max_bytes: u64) -> bool {
    let Some(total) = used.checked_add(bytes).filter(|n| *n <= max_bytes) else {
        return false;
    };
    *used = total;
    true
}

#[test]
fn image_budget_preserves_room_for_text_and_rejects_overflow() {
    let mut used = 0;
    assert!(spend_image_budget(&mut used, MAX_FEEDBACK_IMAGE_BYTES - 2, MAX_FEEDBACK_IMAGE_BYTES));
    assert!(!spend_image_budget(&mut used, 3, MAX_FEEDBACK_IMAGE_BYTES));
    assert!(!spend_image_budget(&mut used, u64::MAX, MAX_FEEDBACK_IMAGE_BYTES));
    assert!(spend_image_budget(&mut used, 2, MAX_FEEDBACK_IMAGE_BYTES));
    assert!(!spend_image_budget(&mut used, 1, MAX_FEEDBACK_IMAGE_BYTES));
}

pub(super) struct Snapshot {
    at: DateTime<Utc>,
    status: BotStatus,
    pub preview: Option<Arc<LatestFrame>>,
    history: Vec<Arc<LatestFrame>>,
    decisions: Vec<String>,
    images: Vec<serde_json::Value>,
    image_coverage: serde_json::Value,
    session_generation: u64,
    generation_consistent: bool,
    previous_failure: Option<PreviousFailure>,
    previous_failure_report: Option<serde_json::Value>,
    navigation: Vec<NavigationEvent>,
    resource_samples: Vec<(u64, u32, u32)>,
    memory_samples: Vec<(u64, u64)>,
    logs: Vec<LogEntry>,
    pub logs_read_at: DateTime<Utc>,
    performance: Option<String>,
    #[cfg(windows)]
    model_file: PathBuf,
    parking_mode: &'static str,
    desktop_smooth_mode: bool,
    diagnostic_telemetry: serde_json::Value,
}

// A task may return after switching scenarios. Never attribute an earlier
// visit's divergence to the current one, even when the scenario names match.
fn current_visit<T>(
    history: &[T], started: Option<i64>, key: impl Fn(&T) -> (&str, u64),
) -> &[T] {
    let Some(last) = history.last() else { return history };
    let scenario = key(last).0;
    let since = started.unwrap_or_default().max(0) as u64;
    let len = history.iter().rev().take_while(|n| {
        let (name, at) = key(n);
        name == scenario && at >= since
    }).count();
    &history[history.len() - len..]
}

// Restrict the conclusion to what the current visit actually proves.
fn input_summary(telemetry: &serde_json::Value) -> String {
    let mut summary = input_counts(telemetry);
    let decision = &telemetry["decision"];
    let count = decision["consecutive"].as_u64().unwrap_or(0);
    if let Some(reason) = decision["code"].as_str().and_then(|code| match code {
        "navigation_loop" => Some("检测到重复导航，请对照入口和焦点"),
        "black_frame" => Some("捕获黑帧，检查游戏画面是否恢复"),
        "stale_evidence" => Some("识别结果与当前帧不同步，等待新的识别结果"),
        "dialog_not_submitted" | "notice_not_submitted" => Some("弹窗确认未提交，检查输入记录"),
        "popup_option_unread" => Some("弹窗文字未读全，等待完整选项"),
        "menu_transition_review" => Some("正在复核切页，暂不重复按键"),
        "dangerous_popup_guard" => Some("已拦截敏感操作，请核对画面"),
        _ => None,
    }) {
        summary.push_str(&format!(" 最近决策连续 {count} 帧。{reason}。"));
    }
    let pad = &telemetry["pad_health"];
    let seq = |i: usize| pad["dll_read_seq"][i].as_u64().filter(|&n| n > 0)
        .map(|n| n.to_string()).unwrap_or_else(|| "未知".into());
    if pad["writer_released"].is_boolean() || seq(0) != "未知" || seq(1) != "未知" {
        summary.push_str(&format!(" 代理读取序号 1.3 / 1.4 为 {} / {}。同一序号可被多次轮询，不代表连按。", seq(0), seq(1)));
        match pad["writer_released"].as_bool() {
            Some(true) => summary.push_str(" 已确认助手撤销接管并归中。系统识别和游戏重新读取实体手柄尚未核验。"),
            Some(false) => summary.push_str(" 未能确认助手已撤销接管并归中。"),
            None => {}
        }
    }
    summary
}

#[test]
fn release_evidence_is_not_hardware_confirmation() {
    let report = input_summary(&json!({"pad_health":{"writer_released":true,"dll_read_seq":[12,12]}}));
    assert!(report.contains("12 / 12") && report.contains("尚未核验"));
    let missing = input_summary(&json!({"pad_health":{"writer_released":false,"dll_read_seq":[12,0]}}));
    assert!(missing.contains("12 / 未知") && missing.contains("未能确认"));
    assert_eq!(input_summary(&json!({})), "无按键采样");
}

fn input_counts(telemetry: &serde_json::Value) -> String {
    let Some(entries) = telemetry["recent_inputs"].as_array() else {
        return "无按键采样".into();
    };
    let accepted = |e: &serde_json::Value| e["submitted"] == true && e["accepted"] == true;
    let known = |v: &serde_json::Value| v.as_str().is_some_and(|s| {
        !matches!(s.trim(), "" | "未知" | "未知页" | "识别中" | "黑屏" | "水印加载页" | "加载中")
            && !matches!(s.trim().to_ascii_lowercase().as_str(), "unknown" | "black" | "loading" | "watermark")
    });
    let observed = |e: &serde_json::Value, field: &str, page: &str| {
        accepted(e) && known(&e["page_before"]) && known(&e[page])
            && matches!((e["frame"].as_u64(), e[field].as_u64()), (Some(a),Some(b)) if b > a && b - a <= 3)
    };
    let submitted = entries.iter().filter(|e| accepted(e)).count();
    let unconfirmed = entries.iter().filter(|e| e["submitted"] == true && e["accepted"] != true).count();
    let read = entries.iter().filter(|e| accepted(e) && e["game_read"] == true).count();
    let delayed = entries.iter().filter(|e| observed(e, "delayed_frame", "delayed_page") && e["page_before"] != e["delayed_page"]).count();
    let changed = entries.iter().filter(|e| observed(e, "observed_frame", "page_after") && e["page_before"] != e["page_after"]).count();
    let pending = entries.iter().filter(|e| accepted(e) && e["game_read"].is_null()).count();
    let failed = entries.iter().filter(|e| e["submitted"] == false).count();
    let same = entries.iter().filter(|e| observed(e, "observed_frame", "page_after") && e["game_read"] == true
        && e["page_before"] == e["page_after"]).count();
    format!("最近 {} 次输入请求，提交成功 {submitted} 次，确认代理读取 {read} 次，后续页面变化 {changed} 次。另有 {delayed} 次后续有效帧观察到切页。未提交 {failed} 次，提交回执未确认 {unconfirmed} 次，读取状态未知 {pending} 次，已读且首帧同页 {same} 次。页面或焦点变化不代表业务操作成功，缺少回报不能判定按键失败。", entries.len())
}

#[test]
fn diagnostic_decision_uses_only_known_labels() {
    let report = input_summary(&json!({"decision":{"code":"black_frame","consecutive":5,"detail":"private"}}));
    assert!(report.contains("连续 5 帧") && report.contains("黑帧") && !report.contains("private"));
    assert_eq!(input_summary(&json!({"decision":{"code":"other","consecutive":20}})), "无按键采样");
}

#[test]
fn pending_input_is_not_a_failed_read_or_transition() {
    let summary = input_summary(&json!({"recent_inputs": [
        {"submitted":true,"accepted":true,"frame":8,"game_read":null,"page_before":"A","page_after":""},
        {"submitted":true,"accepted":true,"frame":9,"game_read":true,"page_before":"A","page_after":"B","observed_frame":10}
    ]}));
    assert!(summary.contains("读取状态未知 1 次，已读且首帧同页 0 次"));
    assert!(summary.contains("提交成功 2 次，确认代理读取 1 次，后续页面变化 1 次"));
}

#[test]
fn diagnostic_input_summary_rejects_unconfirmed_unknown_and_stale_page_changes() {
    let report = input_counts(&json!({"recent_inputs":[
        {"submitted":true,"accepted":false,"game_read":true,"frame":10,"observed_frame":11,"page_before":"A","page_after":"B"},
        {"submitted":true,"accepted":true,"game_read":true,"frame":10,"observed_frame":11,"page_before":"A","page_after":"加载中"},
        {"submitted":true,"accepted":true,"game_read":true,"frame":10,"observed_frame":10,"page_before":"A","page_after":"B"},
        {"submitted":true,"accepted":true,"game_read":true,"frame":10,"observed_frame":20,"page_before":"A","page_after":"B"},
        {"submitted":true,"accepted":true,"game_read":true,"frame":10,"observed_frame":11,"page_before":"A","page_after":"B"},
        {"submitted":false,"accepted":false,"game_read":true,"frame":10,"observed_frame":11,"page_before":"A","page_after":"B"}
    ]}));
    assert!(report.contains("提交成功 4 次，确认代理读取 4 次，后续页面变化 1 次"));
    assert!(report.contains("提交回执未确认 1 次"));
    assert!(report.contains("不代表业务操作成功"));
}

// Read-only classification of retained logs. Use timestamps rather than
// scenario names as session boundaries; do not confuse matching frame numbers
// or a later zero-second startup failure with the original window fault.
pub(crate) fn window_recovery_history(logs: &[LogEntry]) -> serde_json::Value {
    let mut ordered: Vec<_> = logs.iter().filter_map(|log| {
        let at = DateTime::parse_from_rfc3339(&log.ts).ok()?;
        Some((at, log))
    }).collect();
    ordered.sort_by_key(|(at, _)| *at);
    let mut session_start: Option<i64> = None;
    let mut first_fault = None;
    let mut blocked_count = 0;
    let mut blocked_after_fault = 0;
    let mut events = Vec::new();
    for (at, log) in ordered {
        let ms = at.timestamp_millis();
        let m = log.message.as_str();
        if m.starts_with("=== 会话开始") {
            session_start = Some(ms);
            continue;
        }
        if m.starts_with("=== 会话结束") {
            session_start = None;
            continue;
        }
        // New start refusals carry an explicit lifecycle action. Preserve the
        // known unstructured legacy error markers without counting warnings
        // or other structured actions that happen to mention a start gate.
        let startup_blocked = log.level == "error"
            && matches!(log.action.as_deref(), None | Some("start_refused"))
            && (m.starts_with("[窗口恢复] 启动拦截")
                || m.starts_with("存在尚未核实的停靠恢复记录"));
        let kind = if startup_blocked {
            blocked_count += 1;
            if first_fault.is_some() { blocked_after_fault += 1; }
            "startup_blocked"
        } else if m.starts_with("[窗口恢复] 停靠恢复") {
            if matches!(log.level.as_str(), "error" | "warn") { "parking_restore_failed" } else { "parking_restore_result" }
        } else if m.starts_with("[窗口恢复] 原窗口恢复") || m == "已核验原游戏窗口恢复" {
            if matches!(log.level.as_str(), "error" | "warn") { "original_window_restore_failed" } else { "original_window_restore_result" }
        } else if m.starts_with("游戏窗口已停靠到屏幕外") || m.contains("已启用透明穿透停靠") {
            "parking_applied"
        } else if log.level == "error" && m.contains("停靠恢复未核实")
            && !m.contains("后无法核实恢复画面") {
            "parking_restore_failed"
        } else if log.level == "error" && m.contains("无法核实恢复画面") {
            "window_or_render_unverified"
        } else {
            continue;
        };
        let event = json!({"at_ms":ms, "at":log.ts, "kind":kind, "session_start_at_ms":session_start,
            "scenario":log.session_id, "level":log.level, "detail":log.message});
        if first_fault.is_none() && matches!(kind, "parking_restore_failed" | "original_window_restore_failed" | "window_or_render_unverified") {
            first_fault = Some(event.clone());
        }
        events.push(event);
    }
    json!({"source":"bounded_runtime_log", "first_observed_failure":first_fault,
        "blocked_start_count":blocked_count, "blocked_after_first_failure_count":blocked_after_fault,
        "events":events})
}

#[test]
fn historical_window_fault_and_four_blocked_restarts_are_separated() {
    let logs = [
        ("00","info","=== 会话开始：场景 intl ==="),
        ("01","info","游戏窗口已停靠到屏幕外"),
        ("02","error","用户激活游戏窗口：停靠恢复未核实，已保留恢复记录，停止挂机"),
        ("03","warn","停止挂机：用户激活游戏窗口：停靠恢复未核实"),
        ("04","info","已核验原游戏窗口恢复"),
        ("05","warn","=== 会话结束：原因=游戏窗口不可用 ==="),
        ("06","info","=== 会话开始：场景 intl ==="),
        ("07","error","存在尚未核实的停靠恢复记录，请先恢复游戏窗口再开始挂机"),
        ("07","warn","停止挂机：存在尚未核实的停靠恢复记录，请先恢复游戏窗口再开始挂机"),
        ("08","warn","=== 会话结束：原因=游戏窗口不可用 ==="),
        ("09","error","[窗口恢复] 启动拦截：记录清理未核实"),
        ("10","error","[窗口恢复] 启动拦截：记录清理未核实"),
        ("11","error","[窗口恢复] 启动拦截：记录清理未核实"),
    ].into_iter().rev().map(|(sec,level,message)| LogEntry{ts:format!("2026-12-30T07:52:{sec}+08:00"),
        level:level.into(),module:None, kind:None, action:None, session_id:None, match_id:None, message:message.into()})
      .collect::<Vec<_>>();
    let history = window_recovery_history(&logs);
    assert_eq!(history["blocked_start_count"],4);
    assert_eq!(history["blocked_after_first_failure_count"],4);
    assert_eq!(history["first_observed_failure"]["kind"],"parking_restore_failed");
    let events = history["events"].as_array().unwrap();
    assert_eq!(events[2]["kind"],"original_window_restore_result");
    assert_ne!(events[1]["session_start_at_ms"],events[3]["session_start_at_ms"]);
    assert!(events[4]["session_start_at_ms"].is_null(),"early admission gate may precede a session marker");
}

#[test]
fn window_history_does_not_count_non_starting_messages_as_attempts() {
    let msg = "[窗口恢复] 启动拦截：记录清理未核实";
    let logs = [
        ("info", None),
        ("warn", None),
        ("error", Some("stop")),
        ("error", Some("start_refused")),
        ("error", None),
    ].into_iter().enumerate().map(|(i, (level, action))| LogEntry {
        ts: format!("2026-12-30T07:52:0{i}+08:00"),
        level: level.into(), module: None, kind: None,
        action: action.map(str::to_string), session_id: None,
        match_id: None, message: msg.into(),
    }).collect::<Vec<_>>();
    let history = window_recovery_history(&logs);
    assert_eq!(history["blocked_start_count"], 2);
    assert_eq!(history["blocked_after_first_failure_count"], 0);
    assert!(history["first_observed_failure"].is_null());
}

fn triage(unchanged: usize, pending: usize, ignored: u64, diverged: bool) -> (&'static str, &'static str) {
    if unchanged >= 3 {
        ("focus_stalled", "连续操作后焦点未变。对照末尾决策帧和手柄提交记录，检查焦点与弹窗遮挡。")
    } else if pending > 0 && ignored > 0 {
        ("awaiting_evidence", "部分操作尚无有效后续画面。先查捕获与识别时间线，不能据此认定手柄失效。")
    } else if diverged {
        ("unexpected_transition", "导航结果与预期不一致。对照首个分歧帧及下一张有效画面，检查迟到弹窗。")
    } else if pending > 0 {
        ("pending", "有操作等待后续画面，暂无法判定执行结果。")
    } else {
        ("inconclusive", "当前导航记录未定位异常。请结合停止原因和运行日志排查。")
    }
}

fn previous_image_is_present(report: &Option<serde_json::Value>) -> bool {
    report.as_ref().and_then(|r| r.get("screenshot")).is_some_and(|img| img.is_object())
}

// True only when every exported screenshot carries an exact-frame decision.
// "partial" is not equivalent to complete verification, and zero is "none".
pub(super) fn screenshot_pairing<'a>(images: impl IntoIterator<Item = &'a serde_json::Value>)
    -> (usize, usize, &'static str)
{
    let (mut paired, mut total) = (0, 0);
    for image in images {
        total += 1;
        if image["decision_from_same_capture"].as_bool() == Some(true)
            && image["frame"].as_u64().is_some() {
            paired += 1;
        }
    }
    let status = if paired == 0 { "none" } else if paired == total { "complete" } else { "partial" };
    (paired, total, status)
}

impl Snapshot {
    pub fn capture(host: &BotHost) -> Self {
        let crate::frame_ring::FeedbackSnapshot {
            mut preview, mut history, mut decisions, generation: session_generation, previous_failure,
        } = host.feedback_frames();
        let cfg = host.load_config();
        let parking_mode = if !cfg.background_parking.enabled {
            "关闭"
        } else if cfg.background_parking.transparent_click_through {
            "透明穿透（实验性）"
        } else {
            "屏外停靠"
        };
        let status = host.status();
        let mut navigation = host.navigation_history();
        let mut resource_samples = host.resource_samples();
        let mut memory_samples = host.memory_samples();
        let logs = host.logs(500);
        let logs_read_at = Utc::now();
        let mut performance = host.performance_summary();
        let mut diagnostic_telemetry = host.diagnostic_telemetry();
        let generation_consistent = host.feedback_generation() == session_generation;
        if !generation_consistent {
            // Export overlapped a session restart. Never attach one session's
            // images or decisions to a different session's current status.
            preview = None;
            history.clear();
            decisions.clear();
            navigation.clear();
            resource_samples.clear();
            memory_samples.clear();
            performance = None;
            diagnostic_telemetry = serde_json::Value::Null;
        }
        Self {
            at: Utc::now(),
            status,
            preview, history, decisions, images: Vec::new(), image_coverage: serde_json::Value::Null,
            session_generation, generation_consistent, previous_failure, previous_failure_report: None,
            navigation, resource_samples, memory_samples, logs, logs_read_at, performance,
            #[cfg(windows)]
            model_file: crate::bot_host::resolve_models_dir(&cfg.vision_runtime.models_dir, host.data_dir())
                .join("yolo/yolo26n.onnx"),
            parking_mode,
            desktop_smooth_mode: cfg.ocr_perf.desktop_smooth_mode,
            diagnostic_telemetry,
        }
    }

    pub fn attach_images(
        &mut self,
        dir: &Path,
        redactor: &Redactor,
        files: &mut Vec<PathBuf>,
        requested: bool,
    ) -> Result<usize, String> {
        self.attach_images_with_budget(dir, redactor, files, requested, MAX_FEEDBACK_IMAGE_BYTES)
    }

    fn attach_images_with_budget(
        &mut self,
        dir: &Path,
        redactor: &Redactor,
        files: &mut Vec<PathBuf>,
        requested: bool,
        max_image_bytes: u64,
    ) -> Result<usize, String> {
        let mut image_bytes = 0;
        let mut omitted_by_size = 0;
        let mut current_image_budget_rejected = 0;
        let mut current_image_encode_unavailable = 0;
        let mut current_image_limit_reached = false;
        let mut previous_image_budget_rejected = false;
        let mut previous_image = None;
        if let Some(failure) = &self.previous_failure {
            // Reserve the failed session's single opt-in image first; current
            // images cannot evict it. Never use an adjacent frame as terminal.
            if requested {
                if let Some(frame) = &failure.frame {
                    if let Some(bytes) = frame.png().filter(|b| !b.is_empty()) {
                        if spend_image_budget(&mut image_bytes, bytes.len() as u64, max_image_bytes) {
                            let member = "previous-failure.png";
                            let path = dir.join(member);
                            std::fs::write(&path, bytes).map_err(|e| format!("写入前次异常截图失败：{e}"))?;
                            let mut control_member = None;
                            if let Some(crop) = frame.control_png() {
                                if spend_image_budget(&mut image_bytes, crop.len() as u64, max_image_bytes) {
                                    let name = "previous-failure-control.png";
                                    let path = dir.join(name);
                                    std::fs::write(&path, crop).map_err(|e| format!("写入前次异常控件截图失败：{e}"))?;
                                    files.push(path);
                                    control_member = Some(name);
                                } else {
                                    omitted_by_size += 1;
                                }
                            }
                            let decision = frame.decision.get()
                                .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok());
                            let frame_no = decision.as_ref().and_then(|d| d["frame"].as_u64());
                            let capture_ms = decision.as_ref().and_then(|d| d["captured_at_ms"].as_i64());
                            previous_image = Some(redactor.config(json!({
                                "member":member, "native_control":control_member,
                                "session_generation":failure.generation,
                                "source":"previous_failure",
                                "role": if failure.frame_is_terminal {"terminal_fault"} else {"last_available_context"},
                                "frame":frame_no, "at_ms":capture_ms.unwrap_or_else(|| DateTime::<Utc>::from(frame.at).timestamp_millis()),
                                "preview_frame_at":DateTime::<Utc>::from(frame.at).to_rfc3339(),
                                "width":frame.width, "height":frame.height, "black":frame.black,
                                "sha256":super::sha256_file(&path)?, "decision":decision,
                                "decision_from_same_capture":frame_no.is_some() && capture_ms.is_some()
                            })));
                            files.push(path);
                        } else {
                            omitted_by_size += 1;
                            previous_image_budget_rejected = true;
                        }
                    }
                }
            }
            let recent: Vec<_> = failure.recent_decisions.iter()
                .filter_map(|raw| serde_json::from_str::<serde_json::Value>(raw).ok()).collect();
            let terminal = failure.terminal_decision.as_ref()
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok());
            self.previous_failure_report = Some(redactor.config(json!({
                "session_generation":failure.generation, "scenario":failure.scenario,
                "stop_reason":failure.stop_reason, "last_error":failure.last_error,
                "saved_at":DateTime::<Utc>::from(failure.saved_at).to_rfc3339(),
                "terminal_decision":terminal, "recent_decisions":recent,
                "frame_is_terminal":failure.frame_is_terminal && previous_image.is_some(),
                "screenshot":previous_image
            })));
        }
        if requested {
            let mut frames: Vec<_> = self.history.iter()
                .filter(|frame| frame.feedback_role.is_some()).collect();
            if frames.is_empty() { frames.extend(self.preview.iter()); }
            frames.sort_by_key(|frame| std::cmp::Reverse(frame.at));
            let members = ["screenshot.png", "before-1.png", "before-2.png", "before-3.png", "before-4.png", "before-5.png", "before-6.png", "before-7.png"];
            for frame in frames {
                let decision = frame.decision.get()
                    .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok());
                let frame_no = decision.as_ref().and_then(|d| d["frame"].as_u64());
                let capture_ms = decision.as_ref().and_then(|d| d["captured_at_ms"].as_i64());
                let at = DateTime::<Utc>::from(frame.at);
                let at_text = at.to_rfc3339();
                if let Some(existing) = self.images.iter_mut().find(|image| {
                    frame_no.is_some() && capture_ms.is_some() && image["frame"].as_u64() == frame_no
                        && image["at_ms"].as_i64() == capture_ms
                        && image["preview_frame_at"].as_str() == Some(at_text.as_str())
                }) {
                    if let (Some(role), Some(roles)) = (frame.feedback_role, existing["roles"].as_array_mut()) {
                        if !roles.iter().any(|r| r == role) { roles.push(json!(role)); }
                    }
                    continue;
                }
                if self.images.len() + usize::from(previous_image_is_present(&self.previous_failure_report)) >= members.len() {
                    current_image_limit_reached = true;
                    break;
                }
                let member = members[self.images.len()];
                let Some(bytes) = frame.png().filter(|b| !b.is_empty()) else {
                    current_image_encode_unavailable += 1;
                    continue;
                };
                if !spend_image_budget(&mut image_bytes, bytes.len() as u64, max_image_bytes) {
                    omitted_by_size += 1;
                    current_image_budget_rejected += 1;
                    continue;
                }
                let path = dir.join(member);
                std::fs::write(&path, bytes).map_err(|e| format!("写入反馈截图失败：{e}"))?;
                let mut control_member = None;
                if let Some(crop) = frame.control_png() {
                    if spend_image_budget(&mut image_bytes, crop.len() as u64, max_image_bytes) {
                        let name = format!("control-{}.png", self.images.len());
                        let file = dir.join(&name);
                        std::fs::write(&file, crop).map_err(|e| format!("写入按钮区域失败：{e}"))?;
                        files.push(file);
                        control_member = Some(name);
                    } else {
                        omitted_by_size += 1;
                    }
                }
                self.images.push(redactor.config(json!({
                    "member":member, "native_control":control_member,
                    "source":if frame.feedback_role.is_some() { "decision_capture" } else { "cached_preview" },
                    "role":frame.feedback_role, "roles":frame.feedback_role.into_iter().collect::<Vec<_>>(),
                    "session_generation":self.session_generation,
                    "preview_frame_at":at_text, "frame":frame_no,
                    "capture_time_source":if capture_ms.is_some() { "decision_frame_timestamp" } else { "preview_frame_timestamp" },
                    "at_ms":capture_ms.unwrap_or_else(|| at.timestamp_millis()),
                    "age_ms":self.at.signed_duration_since(at).num_milliseconds(),
                    "width":frame.width, "height":frame.height, "black":frame.black,
                    "sha256":super::sha256_file(&path)?, "decision":decision,
                    "decision_from_same_capture":frame_no.is_some() && capture_ms.is_some()
                })));
                files.push(path);
            }
        }
        let previous_image = self.previous_failure_report.as_ref()
            .and_then(|report| report.get("screenshot")).filter(|img| img.is_object());
        let (paired, total, pairing_status) = screenshot_pairing(self.images.iter().chain(previous_image));
        let (current_paired, current_total, current_pairing) = screenshot_pairing(self.images.iter());
        let (previous_paired, previous_total, previous_pairing) = screenshot_pairing(previous_image);
        let current_missing = if current_total > 0 { None } else if !requested {
            Some("not_requested")
        } else if !self.generation_consistent {
            Some("session_changed")
        } else if current_image_budget_rejected > 0 || current_image_limit_reached {
            Some("image_budget_or_limit")
        } else if current_image_encode_unavailable > 0 {
            Some("capture_image_unavailable")
        } else { Some("no_available_frame") };
        let previous_missing = if previous_total > 0 { None } else if self.previous_failure.is_none() {
            Some("no_previous_failure")
        } else if !requested {
            Some("not_requested")
        } else if previous_image_budget_rejected {
            Some("image_budget")
        } else { Some("no_available_frame") };
        self.image_coverage = json!({
            "current":{"count":current_total, "paired_count":current_paired, "pairing_status":current_pairing,
                "terminal_count":self.images.iter().filter(|i| i["roles"].as_array().is_some_and(|r| r.iter().any(|v| v == "terminal_fault"))).count(),
                "missing_reason":current_missing, "image_budget_rejected":current_image_budget_rejected,
                "image_encode_unavailable":current_image_encode_unavailable, "limit_reached":current_image_limit_reached},
            "previous_failure":{"count":previous_total, "paired_count":previous_paired, "pairing_status":previous_pairing,
                "terminal_count":usize::from(previous_total > 0 && self.previous_failure_report.as_ref().is_some_and(|r| r["frame_is_terminal"] == true)),
                "missing_reason":previous_missing}
        });
        let evidence = json!({
            "session_generation":self.session_generation,
            "generation_consistent":self.generation_consistent,
            "screenshot":self.images.first(), "screenshots":self.images,
            "previous_failure":self.previous_failure_report,
            "screenshot_requested":requested, "screenshots_omitted_by_size":omitted_by_size,
            "logs_read_at":self.logs_read_at.to_rfc3339(),
            "exported_at":Utc::now().to_rfc3339(),
            "screenshot_log_pairing_verified":current_total > 0 && pairing_status == "complete",
            "screenshot_pairing_status":pairing_status,
            "pairing_scope":"all_exported_images; use image_coverage for current and previous sessions",
            "image_coverage":self.image_coverage,
            "screenshot_paired_count":paired, "screenshot_total_count":total
        });
        let path = dir.join("evidence.json");
        write_text(&path, &serde_json::to_string_pretty(&evidence).map_err(|e| e.to_string())?)?;
        files.push(path);
        // Text and observable evidence stay available even when images are not requested.
        if !self.decisions.is_empty() {
            let trace: Vec<_> = self.decisions.iter().filter_map(|line| {
                serde_json::from_str::<serde_json::Value>(line).ok()
            }).map(|decision| redactor.config(decision)).collect();
            let path = dir.join("decision-trace.json");
            write_text(&path, &serde_json::to_string_pretty(&trace).map_err(|e| e.to_string())?)?;
            files.push(path);
        }
        Ok(total)
    }

    fn decision_guide(d: &serde_json::Value) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(reason) = d["decision_reason"]["detail"].as_str() {
            let page = d["decision_reason"]["page"].as_str().unwrap_or("未细分页面");
            lines.push(format!("决策理由：{page} · {reason}"));
        } else {
            lines.push("该帧未记录具体决策理由。".into());
        }
        if let Some(n) = d.get("notice").filter(|n| n.is_object()) {
            let count = n["submitted"].as_u64().unwrap_or(0);
            let reason = n["waiting"].as_str().unwrap_or("");
            let step = match (count, d["proxy_read"].as_bool()) {
                (0, _) => "尚无确认提交，请先核对识别和拦截原因",
                (_, Some(true)) => "本帧代理已读取，请核对后续画面",
                _ => "已有确认提交，请核对按键时间线与后续画面",
            };
            lines.push(format!("{} · 已提交 {count} 次 · {step}。{reason}", n["title"].as_str().unwrap_or("前景通知")));
        }
        if let Some(submission) = d["input_submission"].as_str() {
            let detail = match submission {
                "submitted_to_pad" => "已提交到手柄输出，不代表游戏收到",
                "not_submitted" => "决定按键，但未提交",
                "not_requested" => "没有决定按键",
                _ => "未知",
            };
            lines.push(format!("输入：{detail}"));
        }
        if let Some(prior) = d["observation"]["prior_decision_frame"].as_u64() {
            let detail = match d["observation"]["result"].as_str() {
                Some("page_changed") => "观察到页面变化",
                Some("focus_changed") => "观察到焦点变化",
                Some("no_change_seen") => "未观察到变化",
                Some("focus_unknown") => "未识别到焦点",
                Some("unclassified_page") => "后续页面未识别",
                _ => "未知",
            };
            lines.push(format!("按键后观察（关联决策帧 #{prior}）：{detail}"));
        }
        lines
    }

    fn replay_guide(&self) -> String {
        let mut lines = Vec::new();
        if !self.generation_consistent {
            lines.push("导出时会话正在切换，当前决策和截图不作串场关联；请在稳定会话中重新导出。".into());
        }
        if let Some(last) = self.decisions.last().and_then(|line| serde_json::from_str::<serde_json::Value>(line).ok()) {
            lines.push(format!("最近保留的决策帧 #{} · {} · {}。详见 decision-trace.json。",
                last["frame"], last["page"].as_str().unwrap_or("未知页面"), last["action"].as_str().unwrap_or("未知动作")));
            lines.extend(Self::decision_guide(&last));
        }
        if let Some(task) = self.status.task_status.filter(|task| task.capture_attempts > 0) {
            lines.push(format!("画面恢复中 · {} · 已尝试 {} 次。请先核对窗口和捕获记录，再判断手柄响应。",
                task.capture_reason.unwrap_or("等待有效画面"), task.capture_attempts));
        }
        if let Some(failure) = &self.previous_failure_report {
            lines.push(format!("前次异常会话（独立于本次） #{} · {} · {}。",
                failure["session_generation"], failure["scenario"].as_str().unwrap_or("未知任务"),
                failure["stop_reason"].as_str().or_else(|| failure["last_error"].as_str()).unwrap_or("未记录停机条件")));
            if let Some(decision) = failure["terminal_decision"].as_object() {
                lines.push(format!("前次终止决策帧 #{}。详见 evidence.json 的 previous_failure。", decision.get("frame").unwrap_or(&serde_json::Value::Null)));
            }
            if let Some(member) = failure["screenshot"]["member"].as_str() {
                let role = if failure["frame_is_terminal"] == true { "终止帧" } else { "仅终止前最近可用画面，不是终止帧" };
                lines.push(format!("{member}（{role}），请勿与当前会话截图串接。"));
            }
        }
        if self.images.is_empty() {
            let missing = match self.image_coverage["current"]["missing_reason"].as_str() {
                Some("not_requested") => "用户未选择附图",
                Some("session_changed") => "导出期间会话切换",
                Some("image_budget_or_limit") => "图片预算或数量上限",
                Some("capture_image_unavailable") => "没有可导出的游戏窗口像素",
                _ => "没有可用的当前会话帧",
            };
            lines.push(format!("本次无图原因：{missing}。"));
            if previous_image_is_present(&self.previous_failure_report) {
                lines.push("本次会话无截图，仅有前次异常会话截图。".into());
            } else {
                lines.push("本包无截图。可选择生成带图反馈包；只有 WGC 游戏窗口画面会被附上。".into());
            }
            return lines.join("\n");
        }
        if self.image_coverage["current"]["terminal_count"] == 0 {
            lines.push("本次保留的画面都不是已核实终止帧。".into());
        }
        lines.push("本次画面顺序（旧到新），screenshot.png 为最近保留的当前会话图。".into());
        let role_name = |role| match role {
            "last_progress" => "最近一次可见推进",
            "unchanged_before" => "焦点未变化 · 按键前",
            "unchanged_after" => "焦点未变化 · 首次观察（可能仍在切页）",
            "inference_fault" => "识别异常 · 最近一次异常帧",
            "terminal_fault" => "异常停机 · 终止决策帧",
            "before_input" => "按键前",
            "after_input" => "按键后观察",
            "last_decision" => "最近一次决策",
            _ => "独立预览",
        };
        for image in self.images.iter().rev() {
            let d = &image["decision"];
            let roles = image["roles"].as_array().into_iter().flatten().filter_map(|v| v.as_str())
                .map(role_name).collect::<Vec<_>>();
            let state = if image["black"] == true { "黑帧".into() }
                else if roles.is_empty() { "独立预览".into() } else { roles.join(" / ") };
            let member = image["member"].as_str().unwrap_or("?");
            let at = image["at_ms"].as_i64().and_then(DateTime::<Utc>::from_timestamp_millis)
                .map(|at| at.to_rfc3339()).unwrap_or_else(|| "时间未知".into());
            lines.push(format!("{at}  {member}  {state}"));
            if d.is_object() {
                lines.push(format!("帧 #{} · {} · 动作 {} · 焦点 {} · {} · OCR 词数 {} · Small 局部复核 {} 次（非空 {} 次） · 菜单词 {}",
                    d["frame"], d["page"].as_str().unwrap_or("?"), d["action"].as_str().unwrap_or("?"),
                    d["focus"].as_u64().map_or_else(|| "未知".into(), |x| x.to_string()),
                    d["ocr_tier"].as_str().unwrap_or("?"), d["ocr_words"], d["small_line_attempts"],
                    d["small_line_nonempty"], d["menu_labels"]));
                lines.extend(Self::decision_guide(d));
                if d["menu_repairs"].as_array().is_some_and(|v| !v.is_empty()) {
                    lines.push(format!("本帧局部纠错（原词、修正词） {}", d["menu_repairs"]));
                }
            } else {
                lines.push("没有同次采集的决策记录，不能根据时间接近推断按键。".into());
            }
        }
        lines.push("查看 evidence.json 核对帧号和时间。按键后页面变化不代表该按键造成变化。".into());
        lines.join("\n")
    }

    pub fn write(
        &self,
        dir: &Path,
        redactor: &Redactor,
        files: &mut Vec<PathBuf>,
        source: &str,
        has_screenshot: bool,
        note: Option<&str>,
    ) -> Result<String, String> {
        let status = &self.status;
        let window_history = window_recovery_history(&self.logs);
        let current_image_count = self.images.len();
        let previous_image_count = usize::from(previous_image_is_present(&self.previous_failure_report));
        let frame = match self.preview.as_ref() {
            Some(frame) => {
                let how = if frame.black { "黑帧" } else { "非黑帧" };
                match self
                    .at
                    .signed_duration_since(chrono::DateTime::<chrono::Utc>::from(frame.at))
                    .to_std()
                {
                    Ok(age) if age >= std::time::Duration::from_secs(10) => {
                        format!("{how}，已陈旧（{} 秒前）", age.as_secs())
                    }
                    Ok(age) => format!("{how}，{} 毫秒前", age.as_millis()),
                    Err(_) => format!("{how}，系统时钟变化，帧龄未知"),
                }
            }
            None => "没有可用的预览快照".to_string(),
        };
        let summary = stall_summary::render(stall_summary::Snapshot {
            phase: status.session_phase,
            screen: status.current_screen.as_deref(),
            action: status.last_action.as_deref(),
            decision_code: status.decision.as_ref().and_then(|d| d.code),
            decision_detail: status.decision.as_ref().and_then(|d| d.detail),
            navigation: status
                .navigation
                .as_ref()
                .map(|n| stall_summary::Navigation {
                    expected: n.expected,
                    observed: n.observed,
                    from: n.from,
                    focus_before: n.focus_before,
                    focus_after: n.focus_after,
                }),
            frame: &frame,
            issue: status.last_error.as_deref().or_else(|| {
                status
                    .recent_issue
                    .as_ref()
                    .map(|entry| entry.message.as_str())
            }),
        });

        let mut save = |name: &str, text: &str| -> Result<(), String> {
            let path = dir.join(name);
            write_text(&path, &redactor.text(text))?;
            files.push(path);
            Ok(())
        };
        save("stall-summary.txt", &summary)?;
        if let Some(perf) = &self.performance {
            save("performance.txt", perf)?;
        }
        let mut events = Vec::new();
        let mut recovery = Vec::new();
        let mut lines = Vec::new();
        let mut alerts = Vec::new();
        for log in &self.logs {
            let line = format!(
                "[{}] [{}] [{}] {}",
                log.ts,
                log.level,
                log.module.as_deref().unwrap_or("-"),
                log.message
            );
            if matches!(log.level.as_str(), "warn" | "error") && alerts.len() < 5 {
                alerts.push(line.clone());
            }
            lines.push(line);
            let ms = DateTime::parse_from_rfc3339(&log.ts)
                .ok()
                .map(|t| t.timestamp_millis());
            if let (Some(at), Some(start)) = (ms, status.started_at_ms) {
                if at >= start {
                    let code = match log.message.as_str() {
                        m if m.starts_with("[任务接力] 接力超时") => Some("queue_timeout"),
                        m if m.starts_with("[任务接力] 未核实交接入口") => Some("queue_relocate"),
                        m if m.starts_with("[任务接力] 已在") && m.contains("核实入口") => Some("queue_reuse"),
                        m if m.starts_with("[任务接力] 重试 ") => Some("queue_retry"),
                        m if m.starts_with("[任务接力] 跳过 ") => Some("queue_skip"),
                        m if m.starts_with("[任务接力] 未核实主菜单") => Some("queue_restart"),
                        m if m.starts_with("[任务接力] 已核实主菜单") => Some("queue_reuse"),
                        m if m.starts_with("[任务接力]") => Some("queue_transition"),
                        m if m.starts_with("[导航保护]") => Some("route_review"),
                        m if m.starts_with("[弹窗复核] 画面静止") => Some("dialog_reopen"),
                        m if m.starts_with("[识别恢复] 连续") => Some("vision_reload"),
                        m if m.starts_with("[识别恢复] 模型") => Some("vision_loaded"),
                        m if m.starts_with("视觉模型重载失败") || m.starts_with("重载后缺少必要模型") => Some("vision_failed"),
                        m if m.starts_with("捕获重建未通过") => Some("capture_failed"),
                        m if m.starts_with("捕获已恢复") => Some("capture_ready"),
                        m if m.starts_with("[队列续跑]") => Some("queue_resumed"),
                        _ => None,
                    };
                    if let Some(code) = code { recovery.push((at.saturating_sub(start), code)); }
                }
            }
            events.push(json!({"at_ms":ms, "type":"log", "log":log}));
        }
        save("runtime-log.txt", &lines.join("\n"))?;
        for nav in &self.navigation {
            events.push(json!({"at_ms":nav.captured_at_ms, "type":"decision_frame", "frame":nav.frame, "from":nav.from,
                "action":nav.action, "dequeue_to_pad_ms":nav.dequeue_to_pad_ms, "expected":nav.expected, "focus":nav.focus_before, "evidence":nav.evidence_before}));
            if let Some(ms) = nav
                .unchanged_at_ms
                .filter(|t| Some(*t) != nav.observed_at_ms)
            {
                events.push(
                    json!({"at_ms":ms, "type":"unchanged_scroll", "decision_frame":nav.frame,
                    "screen":nav.from, "focus":nav.focus_before}),
                );
            }
            if let Some(ms) = nav.observed_at_ms {
                events.push(json!({"at_ms":ms, "type":"observation", "decision_frame":nav.frame, "frame":nav.observed_frame,
                    "screen":nav.observed, "focus":nav.focus_after, "ocr_words":nav.ocr_words,
                    "ignored_frames":nav.ignored_frames, "evidence":nav.evidence_after}));
            }
        }
        for image in &self.images {
            events.push(json!({"type":"preview_image", "at_ms":image["at_ms"],
                "member":image["member"], "roles":image["roles"], "frame":image["frame"], "decision":image["decision"],
                "session_generation":self.session_generation}));
        }
        events.sort_by_key(|e| e["at_ms"].as_i64().unwrap_or(i64::MAX));
        let visit = current_visit(&self.navigation, status.started_at_ms, |n| {
            (n.scenario.as_str(), n.captured_at_ms)
        });
        let latest = visit.last();
        let ignored: u64 = visit.iter().map(|n| u64::from(n.ignored_frames)).sum();
        let pending = visit.iter().filter(|n| n.observed.is_none()).count();
        let unchanged = visit
            .iter()
            .rev()
            .take_while(|n| {
                latest.is_some_and(|last| {
                    last.scenario == n.scenario
                        && last.from == n.from
                        && last.focus_before == n.focus_before
                }) && n.observed == Some(n.from)
                    && n.focus_before.is_some()
                    && n.focus_before == n.focus_after
            })
            .count();
        // A changed screen or focus is evidence of movement, not proof of
        // success. Limit the search to the last contiguous scenario.
        let progress = visit.iter().rev()
            .find(|n| {
                n.observed.is_some_and(|page| {
                    page != n.from
                        || n.focus_before
                            .zip(n.focus_after)
                            .is_some_and(|(a, b)| a != b)
                })
            });
        let first_divergence = visit.iter()
            .find(|n| {
                (n.observed == Some(n.from)
                    && n.focus_before.is_some()
                    && n.focus_before == n.focus_after)
                    || n.observed.is_some_and(|obs| {
                        obs != n.expected && n.expected != "任意" && !n.expected.is_empty()
                    })
            });
        let first_divergence_line = first_divergence.map_or_else(
            || "无".to_string(),
            |n| {
                let f_before = n.focus_before.map_or("未知".into(), |v| v.to_string());
                let f_after = n.focus_after.map_or("未知".into(), |v| v.to_string());
                format!(
                    "决策帧 #{}：{} → {}（目标 {}，观测 {}，焦点 {f_before} → {f_after}）",
                    n.frame,
                    n.from,
                    n.action,
                    n.expected,
                    n.observed.unwrap_or("待观测"),
                )
            },
        );
        let last_change = progress.map_or_else(
            || "未观察到".to_string(),
            |n| {
                format!(
                    "决策帧 #{}，{} → {}，后续观测帧 #{}",
                    n.frame,
                    n.from,
                    n.observed.unwrap_or("未知"),
                    n.observed_frame.unwrap_or_default()
                )
            },
        );
        let hint = match () {
            _ if !status.running => {
                "当前未运行，先核对停止原因和最近异常，历史记录可能来自上一次运行。"
            }
            _ if status.paused => "当前已暂停，先核对暂停时间。",
            _ if self.preview.as_ref().is_some_and(|p| p.black) => {
                "缓存预览为黑帧，核对窗口和捕获日志。"
            }
            _ if self.preview.as_ref().is_some_and(|p| {
                self.at
                    .signed_duration_since(DateTime::<Utc>::from(p.at))
                    .num_seconds()
                    >= 10
            }) =>
            {
                "预览快照已超过 10 秒，先核对捕获和预览更新日志，不能仅凭旧快照判断游戏冻结。"
            }
            _ if unchanged >= 2 => "连续多次记录到页面及焦点相同，核对按键、焦点和页面判定。",
            _ if latest.is_some_and(|n| n.observed.is_none()) => {
                "最近一次导航尚无后续观测，核对捕获时间和忽略帧数。"
            }
            _ if latest.is_some_and(|n| n.ocr_words == 0 && n.fresh_ocr) => {
                "最近一次导航观测没有文字，核对画面和识别来源。"
            }
            _ => "按时间核对动作前后的画面和最近异常。",
        };
        // Stable across exports. Only application-defined labels contribute.
        use sha2::{Digest, Sha256};
        let signature = format!(
            "{}|{}|{}|{}",
            status.active_scenario.as_deref().unwrap_or("-"),
            latest.map_or("-", |n| n.from),
            latest.map_or("-", |n| n.expected),
            hint
        );
        let digest = Sha256::digest(signature.as_bytes());
        let group: String = digest[..6].iter().map(|byte| format!("{byte:02x}")).collect();
        // A deliberately narrow clipboard view. Free-form errors, actions and notes stay local.
        let public = format!("eFootball Bot {} · {source} · {}\n模块 {} · 状态 {} · 页面 {}\n捕获 {} · OCR {} · 预览 {frame}\n导出图片：本次 {current_image_count} 张，前次异常 {previous_image_count} 张\n排查建议：{hint}\n线索分组：{group}",
            current_version(), self.at.to_rfc3339(), status.active_scenario.as_deref().unwrap_or("未知"),
            status.session_phase, status.current_screen.as_deref().unwrap_or("未知"),
            status.capture_active.unwrap_or("未知"), status.ocr_tier_active.unwrap_or("未知"));
        let recent = visit.iter().rev().take(8).map(|n| {
            let delta = n.observed_at_ms.and_then(|t| t.checked_sub(n.captured_at_ms));
            let focus = |slot: Option<usize>| slot.map_or("未知".into(), |v| v.to_string());
            format!("#{} {} → {} · 目标 {} · 观测 {} · 焦点 {} → {} · 取帧到提交 {} · 两帧间隔 {} · 忽略 {} 帧 · OCR 词数 {}",
                n.frame, n.from, n.action, n.expected, n.observed.unwrap_or("待观测"),
                focus(n.focus_before), focus(n.focus_after), n.dequeue_to_pad_ms.map_or("未知".into(), |d| format!("{d} ms")), delta.map_or("未知".into(), |d| format!("{d} ms")), n.ignored_frames,
                if n.observed.is_some() { n.ocr_words.to_string() } else { "未知".into() })
        }).collect::<Vec<_>>();
        let inference_label = match status.inference_backend_active {
            Some(backend) => {
                let mut parts = vec![status.inference_device_summary.as_deref().unwrap_or(backend).to_string()];
                if let Some(t) = status.inference_threads_active {
                    parts.push(format!("{t} 线程"));
                }
                if status.inference_fallback_cpu {
                    parts.push("DirectML 回退".to_string());
                }
                parts.join("，")
            }
            None => "未运行".to_string(),
        };
        let mem = process_memory_mb();
        let mem_label = mem.map_or_else(
            || "未采到".to_string(),
            |(cur, peak)| format!("当前 {cur:.1} MB / 峰值 {peak:.1} MB"),
        );
        let count_delta = |threads: bool| working_set_delta(&self.resource_samples.iter()
            .map(|&(t, n, h)| (t, u64::from(if threads { n } else { h }))).collect::<Vec<_>>());
        let (thread_delta, handle_delta) = (count_delta(true), count_delta(false));
        let mem_label = match (thread_delta, handle_delta) {
            (Some(n), Some(h)) => format!("{mem_label}，线程变化 {n:+}，句柄变化 {h:+}（首尾各三次中位数）"),
            _ => mem_label,
        };
        let delta = working_set_delta(&self.memory_samples);
        let mem_label = match delta {
            Some(mb) => format!("{mem_label}，首尾各三次工作集中位数变化 {mb:+} MB"),
            None => mem_label,
        };
        let visit_count = visit.len();
        let guide = format!("{public}\n本段导航共 {visit_count} 次，待观测 {pending} 次，忽略 {ignored} 帧，末尾连续焦点未变 {unchanged} 次。\n最近页面或焦点变化：{last_change}\n首个异常分歧帧：{first_divergence_line}\n用户说明：{}\n停止原因：{}\n已完成 {} 场 · 截图 {} · 性能记录 {}\n运行配置：停靠 {} · 桌面流畅优先 {} · 推理 {inference_label} · 内存 {mem_label}\n\n{summary}\n最近导航（新到旧，物品列表焦点为绝对行号，帧间隔不等于按键响应时间）\n{}\n\n最近警告和错误（新到旧，可能跨会话）\n{}\n\n按时间查 timeline.json，按帧号查 navigation.json。只按相同帧号关联画面与决策；独立预览不能用来推断按键。分享前请检查隐私。",
            note.unwrap_or("无"), status.stop_reason.as_deref().unwrap_or("无"), status.matches_done,
            if current_image_count > 0 {"本次有图"} else if previous_image_count > 0 {"仅前次异常图"} else {"无"},
            if self.performance.is_some() {"有"} else {"无"},
            self.parking_mode, if self.desktop_smooth_mode {"开"} else {"关"},
            if recent.is_empty() {"无".into()} else {recent.join("\n")},
            if alerts.is_empty() {"无".into()} else {alerts.join("\n")});
        recovery.sort_by_key(|entry| entry.0);
        let input = input_summary(&self.diagnostic_telemetry);
        let guide = format!("{guide}\n{input}\n本次运行有 {} 条恢复记录，详见 timeline.json 的 recovery_events（相对毫秒、事件类型）。\n保留日志中发现 {} 次窗口恢复相关启动拦截，详见 window_recovery_history（首次观察到的故障及后续尝试，非当前状态）。\n\n{}", recovery.len(), window_history["blocked_start_count"], self.replay_guide());
        let (category, advice) = triage(unchanged, pending, ignored, first_divergence.is_some());
        let latest_page = status
            .current_screen
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| latest.map(|n| n.observed.unwrap_or(n.from)))
            .unwrap_or("未知");
        let latest_action = status
            .last_action
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| latest.map(|n| n.action.as_str()))
            .unwrap_or("无");
        let stall_overview = status
            .stop_reason
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{advice}（末尾连续焦点未变 {unchanged} 次）"));
        let stall_summary = format!(
            "当前页面：{latest_page}\n最后动作：{latest_action}\n卡点概况：{stall_overview}"
        );
        let guide = format!("导航初判 · {advice}\n{stall_summary}\n\n{guide}");
        save("00-start-here.txt", &guide)?;
        // File identity at report time, never claim it is the loaded session.
        // Keep hashing out of both capture and the inference loop.
        #[cfg(windows)]
        let model_sha = self.model_file.metadata().ok()
            .filter(|m| m.is_file() && m.len() <= 128 * 1024 * 1024)
            .and_then(|_| super::sha256_file(&self.model_file).ok());
        #[cfg(not(windows))]
        let model_sha: Option<String> = None;
        let mut report = json!({
            "yolo_file_sha256_at_report": model_sha,
            "schema":1, "group_id":group, "last_change_frame":progress.map(|n| n.frame),
            "working_set_median_delta_mb": delta,
            "worker_elapsed_sec_threads_handles": &self.resource_samples,
            "thread_median_delta": thread_delta,
            "handle_median_delta": handle_delta,
            "worker_elapsed_sec_working_set_mb": &self.memory_samples,
            "recovery_events": recovery,
            "navigation_summary": {
                "triage": category, "advice": advice,
                "events": visit_count, "pending": pending, "ignored_frames": ignored,
                "unchanged_focus_tail": unchanged,
                "first_frame": visit.first().map(|n| n.frame),
                "last_frame": latest.map(|n| n.frame),
            },
            "first_divergence": first_divergence.map(|n| json!({
                "frame": n.frame,
                "from": n.from,
                "action": n.action,
                "expected": n.expected,
                "observed": n.observed,
                "focus_before": n.focus_before,
                "focus_after": n.focus_after,
            })),
            "source":source, "snapshot_at":self.at.to_rfc3339(),
            "logs_read_at":self.logs_read_at.to_rfc3339(), "has_screenshot":current_image_count > 0,
            "preview":self.preview.as_ref().map(|p| json!({"at":DateTime::<Utc>::from(p.at).to_rfc3339(),
                "width":p.width,"height":p.height,"black":p.black})),
            "scenario":status.active_scenario,"phase":status.session_phase,"started_at_ms":status.started_at_ms,
            "capture":status.capture_active,"ocr":status.ocr_tier_active,"warnings":status.warnings,
            "parking_mode":self.parking_mode,"desktop_smooth_mode":self.desktop_smooth_mode,
            "inference_backend":status.inference_backend_active,"inference_threads":status.inference_threads_active,
            "inference_fallback_cpu":status.inference_fallback_cpu,
            "inference_devices":status.inference_device_summary,
            "next_task":status.next_task_label,
            "capture_recovery":status.task_status.map(|s| json!({"attempts":s.capture_attempts,"reason":s.capture_reason})),
            "pre_match":status.task_status.and_then(|s| s.pre_match),
            "task_peak_ms":status.task_status.map(|s| json!({"yolo":s.inference_peak_ms[0],"ocr":s.inference_peak_ms[1]})),
            "yolo_inference_ms":status.yolo_inference_ms,"ocr_inference_ms":status.ocr_inference_ms,
            "memory_mb": mem.map(|(cur, peak)| json!({"working_set": cur, "peak": peak})),
            "diagnostic_telemetry": &self.diagnostic_telemetry,
            "match_id":status.match_id,"config_pending":status.config_pending,"stop_reason":status.stop_reason,
            "events":events
        });
        // Keep this long-standing timeline JSON macro within its expansion depth.
        report["session_generation"] = json!(self.session_generation);
        report["generation_consistent"] = json!(self.generation_consistent);
        report["previous_failure"] = json!(self.previous_failure_report);
        report["window_recovery_history"] = window_history;
        report["image_coverage"] = self.image_coverage.clone();
        report["has_any_screenshot"] = json!(has_screenshot);
        report["parking_mode_source"] = json!("configuration_at_export_not_proof_of_mode_at_fault");
        report["schedule_pressure"] = status.task_status.and_then(|s| s.pressure_sources)
            .map(|[cpu, yolo, ocr]| json!({"cpu":cpu, "dml_yolo":yolo, "dml_ocr":ocr}))
            .unwrap_or(serde_json::Value::Null);
        let timeline = redactor.config(report);
        let path = dir.join("timeline.json");
        write_text(
            &path,
            &serde_json::to_string_pretty(&timeline).map_err(|e| e.to_string())?,
        )?;
        files.push(path);
        files.push(write_navigation_report(&self.navigation, dir, redactor)?);
        Ok(redactor.text(&public))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn triage_does_not_infer_input_failure_from_pending_frames() {
        assert_eq!(triage(0, 0, 0, false).0, "inconclusive");
        assert_eq!(triage(1, 1, 0, false).0, "pending");
        assert_eq!(triage(1, 1, 9, true).0, "awaiting_evidence");
        assert_eq!(triage(1, 0, 0, true).0, "unexpected_transition");
        assert_eq!(triage(3, 1, 0, true).0, "focus_stalled");
    }

    #[test]
    fn visit_excludes_prior_sessions_and_interleaved_tasks() {
        let rows = [("league", 1u64), ("weekly", 2), ("league", 3), ("league", 4)];
        fn key<'a>(row: &'a (&'static str, u64)) -> (&'a str, u64) { *row }
        assert_eq!(current_visit(&rows, None, key), &rows[2..]);
        assert_eq!(current_visit(&rows, Some(4), key), &rows[3..]);
        assert!(current_visit(&rows, Some(5), key).is_empty());
        assert!(current_visit(&rows[..0], None, key).is_empty());
    }

    #[test]
    fn workshop_crop_requires_window_consent_and_budget() {
        let base = std::env::temp_dir().join(format!("control-{}-{}", std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()));
        fs::create_dir_all(&base).unwrap();
        let host = BotHost::with_report_test_frame(base.clone(), None);
        let mut snap = Snapshot::capture(&host);
        let source = v2_vision::Frame { bgra: vec![20; 412 * 80], w: 100, h: 80,
            stride: 412, dbg: String::new() };
        let pct = [30, 25, 70, 75];
        let mut frame = LatestFrame::new(vec![1; 12], 2, 2, false, std::time::SystemTime::now());
        assert!(frame.clone().with_control(&source, pct).control_png().is_none());
        frame.feedback_window_only = true;
        frame.feedback_role = Some("before_input");
        let frame = Arc::new(frame.with_control(&source, pct));
        let bytes = frame.png().unwrap().len() as u64;
        snap.history = vec![frame.clone()];
        let mask = Redactor::new(&json!({}));
        let mut files = vec![];
        snap.attach_images(&base, &mask, &mut files, false).unwrap();
        assert!(!base.join("control-0.png").exists());
        snap.attach_images_with_budget(&base, &mask, &mut files, true, bytes).unwrap();
        assert!(!base.join("control-0.png").exists());
        snap.images.clear();
        snap.attach_images(&base, &mask, &mut files, true).unwrap();
        assert_eq!(snap.images[0]["native_control"], "control-0.png");
        let png = fs::read(base.join("control-0.png")).unwrap();
        assert_eq!(&png[16..24], &[0,0,0,40,0,0,0,40]);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn feedback_images_are_bounded_distinct_and_bound_to_their_own_decision() {
        let base = std::env::temp_dir().join(format!(
            "feedback-images-{}-{}", std::process::id(), Utc::now().timestamp_nanos_opt().unwrap()
        ));
        fs::create_dir_all(&base).unwrap();
        let host = BotHost::with_report_test_frame(base.clone(), None);
        let mut snap = Snapshot::capture(&host);
        let start = std::time::SystemTime::now();
        let frame = |n, role| {
            let mut frame = LatestFrame::new(vec![1; 3], 1, 1, false, start + std::time::Duration::from_millis(n));
            frame.feedback_role = role;
            Arc::new(frame)
        };
        snap.history = vec![frame(1, Some("last_progress")), frame(2, Some("before_input")),
            frame(3, Some("after_input")), frame(4, Some("last_decision"))];
        snap.preview = Some(frame(5, None));
        for (i, image) in snap.history.iter().enumerate() {
            image.decision.set(json!({"frame":42+i,"captured_at_ms":1000+i,"page":"test",
                "action":"Wait","decision_reason":{"detail":"测试"},
                "input_submission":"submitted_to_pad",
                "observation":{"prior_decision_frame":41+i,"result":"no_change_seen"},
                "secret":"hidden-value"}).to_string()).unwrap();
        }
        let mut files = vec![];
        let mask = Redactor::new(&json!({"token":"hidden-value"}));
        assert_eq!(snap.attach_images(&base, &mask, &mut files, true).unwrap(), 4);
        assert_eq!(snap.images[0]["decision"]["frame"], 45);
        assert_eq!(snap.images[2]["role"], "before_input");
        assert_eq!(snap.images[2]["at_ms"], 1001);
        assert_eq!(snap.images[3]["decision_from_same_capture"], true);
        assert_eq!(fs::read(base.join("before-2.png")).unwrap(), frame(2, None).png().unwrap());
        assert!(!fs::read_to_string(base.join("evidence.json")).unwrap().contains("hidden-value"));
        let guide = snap.replay_guide();
        assert!(guide.contains("#42") && guide.contains("不代表游戏收到") && guide.contains("未观察到变化"));
        // Tight budget: retain the newest two captures; every advertised
        // image member exists and no discarded member enters the timeline.
        let limited_dir = base.join("limited");
        fs::create_dir(&limited_dir).unwrap();
        let mut limited = Snapshot::capture(&host);
        limited.history = snap.history.clone();
        let two_pngs = 2 * limited.history[0].png().unwrap().len() as u64;
        let mut limited_files = vec![];
        assert_eq!(limited.attach_images_with_budget(&limited_dir, &mask, &mut limited_files, true, two_pngs).unwrap(), 2);
        let evidence: serde_json::Value = serde_json::from_slice(&fs::read(limited_dir.join("evidence.json")).unwrap()).unwrap();
        assert_eq!(evidence["screenshots_omitted_by_size"], 2);
        let images = evidence["screenshots"].as_array().unwrap();
        assert_eq!(images.len(), 2);
        assert_eq!(images[0]["frame"], 45);
        assert_eq!(images[1]["frame"], 44);
        for image in images { assert!(limited_dir.join(image["member"].as_str().unwrap()).is_file()); }
        assert!(!limited_dir.join("before-2.png").exists());
        assert_eq!(limited_files.len(), 3);
        limited.write(&limited_dir, &mask, &mut limited_files, "测试", true, None).unwrap();
        let timeline: serde_json::Value = serde_json::from_slice(&fs::read(limited_dir.join("timeline.json")).unwrap()).unwrap();
        let event_images: Vec<_> = timeline["events"].as_array().unwrap().iter()
            .filter(|event| event["type"] == "preview_image").collect();
        assert_eq!(event_images.len(), 2);
        for event in event_images { assert!(limited_dir.join(event["member"].as_str().unwrap()).is_file()); }
        let mut no_images = Snapshot::capture(&host);
        no_images.preview = Some(frame(6, None));
        no_images.decisions = vec![snap.history[0].decision.get().unwrap().clone()];
        let mut text_only = vec![];
        assert_eq!(no_images.attach_images(&base, &mask, &mut text_only, false).unwrap(), 0);
        assert_eq!(text_only, vec![base.join("evidence.json"), base.join("decision-trace.json")]);
        let trace = fs::read_to_string(base.join("decision-trace.json")).unwrap();
        assert!(!trace.contains("hidden-value"));
        assert!(no_images.replay_guide().contains("帧 #42"));
        let mut fallback = Snapshot::capture(&host);
        fallback.preview = Some(frame(6, None));
        assert_eq!(fallback.attach_images(&base, &mask, &mut files, true).unwrap(), 1);
        assert_eq!(fallback.images[0]["decision_from_same_capture"], false);
        assert_eq!(fallback.images[0]["source"], "cached_preview");
        drop(host);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn prior_failure_export_respects_consent_and_does_not_pair_with_current_frame_number() {
        let base = std::env::temp_dir().join(format!("prior-failure-{}-{}", std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()));
        fs::create_dir_all(&base).unwrap();
        let host = BotHost::with_report_test_frame(base.clone(), None);
        let make = |value, task: &str| {
            let mut frame = LatestFrame::new(vec![value; 3], 1, 1, false, std::time::SystemTime::now());
            frame.feedback_role = Some("last_decision");
            frame.feedback_window_only = true;
            frame.decision.set(json!({"frame":42, "captured_at_ms":1000, "scenario":task,
                "secret":"hidden-value"}).to_string()).unwrap();
            Arc::new(frame)
        };
        let old = make(1, "intlstud");
        let now = make(2, "intlstudtrain");
        let mut snap = Snapshot::capture(&host);
        snap.session_generation = 8;
        snap.history = vec![now.clone()];
        snap.previous_failure = Some(PreviousFailure {
            generation:7, scenario:Some("intlstud".into()),
            stop_reason:Some("could not verify amount hidden-value".into()),
            last_error:None, saved_at:std::time::SystemTime::now(),
            frame:Some(old.clone()), frame_is_terminal:true,
            terminal_decision:old.decision.get().cloned(),
            recent_decisions:vec![old.decision.get().unwrap().clone()],
        });
        let mask = Redactor::new(&json!({"token":"hidden-value"}));
        let mut files = vec![];
        assert_eq!(snap.attach_images(&base, &mask, &mut files, false).unwrap(), 0);
        let read_evidence = || -> serde_json::Value {
            let text = fs::read_to_string(base.join("evidence.json")).unwrap();
            assert!(!text.contains("hidden-value"));
            serde_json::from_str(&text).unwrap()
        };
        let text_only = read_evidence();
        assert!(text_only["previous_failure"]["screenshot"].is_null());
        assert_eq!(text_only["previous_failure"]["terminal_decision"]["scenario"], "intlstud");
        assert!(!base.join("previous-failure.png").exists());
        assert!(!text_only["screenshot_log_pairing_verified"].as_bool().unwrap());

        files.clear();
        assert_eq!(snap.attach_images(&base, &mask, &mut files, true).unwrap(), 2);
        let pair = read_evidence();
        assert_eq!(pair["screenshot_pairing_status"], "complete");
        assert_eq!(pair["screenshot_paired_count"], 2);
        assert_eq!(pair["previous_failure"]["screenshot"]["frame"], 42);
        assert_eq!(pair["previous_failure"]["screenshot"]["session_generation"], 7);
        assert_eq!(pair["screenshots"][0]["frame"], 42);
        assert_eq!(pair["screenshots"][0]["session_generation"], 8);
        assert_eq!(pair["image_coverage"]["current"]["count"],1);
        assert_eq!(pair["image_coverage"]["current"]["terminal_count"],0);
        assert_eq!(pair["image_coverage"]["previous_failure"]["terminal_count"],1);
        assert_eq!(fs::read(base.join("previous-failure.png")).unwrap(), old.png().unwrap());
        assert_eq!(fs::read(base.join("screenshot.png")).unwrap(), now.png().unwrap());
        assert!(snap.replay_guide().contains("前次异常会话（独立于本次）"));
        snap.write(&base, &mask, &mut files, "普通反馈", true, None).unwrap();
        let timeline: serde_json::Value = serde_json::from_slice(&fs::read(base.join("timeline.json")).unwrap()).unwrap();
        assert_eq!(timeline["previous_failure"]["session_generation"], 7);
        let current_images: Vec<_> = timeline["events"].as_array().unwrap().iter()
            .filter(|e| e["type"] == "preview_image").collect();
        assert_eq!(current_images.len(),1);
        assert_eq!(current_images[0]["session_generation"], 8);
        // A prior paired screenshot plus an unpaired current preview is partial,
        // not a global verified label.
        snap.images.clear();
        snap.history.clear();
        snap.preview = Some(Arc::new(LatestFrame::new(vec![3; 3], 1, 1, false, std::time::SystemTime::now())));
        assert_eq!(snap.attach_images(&base, &mask, &mut files, true).unwrap(),2);
        let partial = read_evidence();
        assert_eq!(partial["screenshot_pairing_status"], "partial");
        assert_eq!(partial["screenshot_log_pairing_verified"], false);

        // The original incident had a previous screenshot and no current
        // screenshot. An all-images pairing label must not imply a current
        // terminal frame exists; and each advertised ZIP member must exist.
        let prior_only_dir = base.join("prior-only");
        fs::create_dir(&prior_only_dir).unwrap();
        let mut prior_only = Snapshot::capture(&host);
        prior_only.preview = None;
        prior_only.history.clear();
        prior_only.session_generation = 8;
        prior_only.previous_failure = snap.previous_failure.clone();
        prior_only.previous_failure.as_mut().unwrap().frame_is_terminal = false;
        let mut prior_files = Vec::new();
        assert_eq!(prior_only.attach_images(&prior_only_dir,&mask,&mut prior_files,true).unwrap(),1);
        let prior_evidence: serde_json::Value = serde_json::from_slice(&fs::read(prior_only_dir.join("evidence.json")).unwrap()).unwrap();
        assert!(prior_evidence["screenshot"].is_null());
        assert_eq!(prior_evidence["image_coverage"]["current"]["missing_reason"],"no_available_frame");
        assert_eq!(prior_evidence["image_coverage"]["previous_failure"]["terminal_count"],0);
        assert_eq!(prior_evidence["screenshot_log_pairing_verified"],false);
        assert_eq!(prior_evidence["screenshot_pairing_status"],"complete");
        assert!(prior_only_dir.join("previous-failure.png").is_file());
        assert!(!prior_only_dir.join("screenshot.png").exists());
        prior_only.write(&prior_only_dir,&mask,&mut prior_files,"普通反馈",true,None).unwrap();
        let prior_timeline: serde_json::Value = serde_json::from_slice(&fs::read(prior_only_dir.join("timeline.json")).unwrap()).unwrap();
        assert_eq!(prior_timeline["has_screenshot"],false);
        assert_eq!(prior_timeline["has_any_screenshot"],true);
        assert!(prior_only.replay_guide().contains("仅有前次异常会话截图"));

        drop(host);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn running_black_frame_keeps_ordered_evidence_and_hides_secrets() {
        let base = std::env::temp_dir().join(format!(
            "feedback-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()
        ));
        fs::create_dir_all(&base).unwrap();
        let frame = LatestFrame::new(vec![0; 3], 1, 1, true, std::time::SystemTime::now());
        let host = BotHost::with_report_test_frame(base.clone(), Some(Arc::new(frame)));
        let mut snap = Snapshot::capture(&host);
        snap.status.running = true;
        snap.status.task_status.get_or_insert_with(Default::default).pressure_sources = Some([true, false, true]);
        snap.status.session_phase = "running";
        snap.status.last_error = Some("private-error fake-monitor-key".into());
        snap.resource_samples = vec![(0,5,100),(300,6,120),(600,5,110),(900,8,125),(1200,9,123),(1500,8,128)];
        snap.memory_samples = vec![(0, 124), (300, 126)];
        snap.logs = [
            "2026-12-12T22:00:03+08:00",
            "2026-12-12T14:00:01Z",
            "unknown",
        ]
        .into_iter()
        .map(|ts| LogEntry {
            ts: ts.into(),
            level: "warn".into(),
            module: Some("capture".into()),
            kind: None,
            action: None,
            session_id: None,
            match_id: None,
            message: "private-error fake-monitor-key".into(),
        })
        .collect();
        snap.status.started_at_ms = Some(DateTime::parse_from_rfc3339("2026-12-12T14:00:02Z").unwrap().timestamp_millis());
        snap.logs[0].message = "捕获已恢复：fake-monitor-key".into();
        snap.logs[1].message = "[识别恢复] 连续推理失败".into();
        let mut files = Vec::new();
        let redactor = Redactor::new(&json!({"token":"fake-monitor-key"}));
        let public = snap
            .write(
                &base,
                &redactor,
                &mut files,
                "普通诊断",
                false,
                Some("fake-monitor-key"),
            )
            .unwrap();
        assert!(public.contains("缓存预览为黑帧"));
        assert!(!public.contains("private-error"));
        for file in files {
            assert!(!fs::read_to_string(file)
                .unwrap()
                .contains("fake-monitor-key"));
        }
        let timeline: serde_json::Value =
            serde_json::from_slice(&fs::read(base.join("timeline.json")).unwrap()).unwrap();
        assert_eq!(timeline["thread_median_delta"], 3);
        assert_eq!(timeline["handle_median_delta"], 15);
        assert_eq!(timeline["worker_elapsed_sec_working_set_mb"], json!([[0,124],[300,126]]));
        assert_eq!(timeline["schedule_pressure"], json!({"cpu":true, "dml_yolo":false, "dml_ocr":true}));
        assert_eq!(timeline["recovery_events"], json!([[1000, "capture_ready"]]));
        let events = &timeline["events"];
        assert_eq!(events[0]["log"]["ts"], "2026-12-12T14:00:01Z");
        assert_eq!(events[1]["log"]["module"], "capture");
        assert!(events[2]["at_ms"].is_null());
        assert_eq!(timeline["preview"]["black"], true);
        let group = timeline["group_id"].as_str().unwrap();
        assert_eq!(group.len(), 12);
        assert!(public.contains(group));
        assert!(timeline["last_change_frame"].is_null());
        assert_eq!(timeline["navigation_summary"]["events"], 0);
        assert_eq!(timeline["has_screenshot"], false);
        assert!(timeline["parking_mode"].is_string());
        assert!(timeline["desktop_smooth_mode"].is_boolean());
        let guide = fs::read_to_string(base.join("00-start-here.txt")).unwrap();
        assert!(guide.contains("当前页面："));
        assert!(guide.contains("最后动作："));
        assert!(guide.contains("卡点概况："));
        assert!(guide.contains("运行配置：停靠"));
        assert!(guide.contains("首个异常分歧帧："));
        assert!(!base.join("screenshot.png").exists());
        drop(host);
        let _ = fs::remove_dir_all(base);
    }
}
