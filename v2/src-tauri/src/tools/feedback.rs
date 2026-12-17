//! Capture bounded, cached evidence only. Encode PNGs and write files after requesting stop.
use super::{
    current_version, diagnostics::Redactor, stall_summary, write_navigation_report, write_text,
};
use crate::{
    bot_host::{BotHost, BotStatus, LogEntry},
    frame_ring::LatestFrame,
};
use chrono::{DateTime, Utc};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use v2_bot::engine::NavigationEvent;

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

pub(super) struct Snapshot {
    at: DateTime<Utc>,
    status: BotStatus,
    pub preview: Option<Arc<LatestFrame>>,
    history: Vec<Arc<LatestFrame>>,
    images: Vec<serde_json::Value>,
    navigation: Vec<NavigationEvent>,
    memory_samples: Vec<(u64, u64)>,
    logs: Vec<LogEntry>,
    pub logs_read_at: DateTime<Utc>,
    performance: Option<String>,
    parking_mode: &'static str,
    desktop_smooth_mode: bool,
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

impl Snapshot {
    pub fn capture(host: &BotHost) -> Self {
        let (preview, history) = host.feedback_frames();
        let cfg = host.load_config();
        let parking_mode = if !cfg.background_parking.enabled {
            "关闭"
        } else if cfg.virtual_display_park.enabled {
            "虚拟显示器"
        } else if cfg.background_parking.transparent_click_through {
            "透明穿透（实验性）"
        } else {
            "屏外停靠"
        };
        Self {
            at: Utc::now(),
            status: host.status(),
            preview, history, images: Vec::new(),
            navigation: host.navigation_history(),
            memory_samples: host.memory_samples(),
            logs: host.logs(500),
            logs_read_at: Utc::now(),
            performance: host.performance_summary(),
            parking_mode,
            desktop_smooth_mode: cfg.ocr_perf.desktop_smooth_mode,
        }
    }

    pub fn attach_images(
        &mut self,
        dir: &Path,
        redactor: &Redactor,
        files: &mut Vec<PathBuf>,
        requested: bool,
    ) -> Result<usize, String> {
        if requested {
            let mut used = Vec::new();
            for frame in self.preview.iter().chain(self.history.iter().rev()) {
                if self.images.len() == 3 { break; }
                let Some(bytes) = frame.png().filter(|b| !b.is_empty()) else { continue; };
                if used.contains(&bytes) { continue; }
                used.push(bytes);
                let member = match self.images.len() {
                    0 => "screenshot.png",
                    1 => "before-1.png",
                    _ => "before-2.png",
                };
                let path = dir.join(member);
                std::fs::write(&path, bytes).map_err(|e| format!("写入反馈截图失败：{e}"))?;
                let at = DateTime::<Utc>::from(frame.at);
                let decision = frame.decision.get()
                    .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok());
                self.images.push(redactor.config(json!({
                    "member":member, "source":"cached_preview", "preview_frame_at":at.to_rfc3339(),
                    "capture_time_source":"preview_frame_timestamp", "at_ms":at.timestamp_millis(),
                    "age_ms":self.at.signed_duration_since(at).num_milliseconds(),
                    "width":frame.width, "height":frame.height, "black":frame.black,
                    "sha256":super::sha256_file(&path)?, "decision":decision,
                    "decision_from_same_capture":decision.is_some()
                })));
                files.push(path);
            }
        }
        let evidence = json!({
            "screenshot":self.images.first(), "screenshots":self.images,
            "screenshot_requested":requested, "logs_read_at":self.logs_read_at.to_rfc3339(),
            "exported_at":Utc::now().to_rfc3339(), "screenshot_log_pairing_verified":false
        });
        let path = dir.join("evidence.json");
        write_text(&path, &serde_json::to_string_pretty(&evidence).map_err(|e| e.to_string())?)?;
        files.push(path);
        Ok(self.images.len())
    }

    fn replay_guide(&self) -> String {
        if self.images.is_empty() {
            return "本包无截图。可在问题出现时选择「生成带图反馈包」。".into();
        }
        let mut lines = vec!["画面顺序（旧到新），screenshot.png 为最近可用图。".to_string()];
        for image in self.images.iter().rev() {
            let d = &image["decision"];
            let state = if image["black"] == true { "黑帧" } else { "预览" };
            let member = image["member"].as_str().unwrap_or("?");
            let time = image["preview_frame_at"].as_str().unwrap_or("?");
            lines.push(format!("{time}  {member}  {state}"));
            if d.is_object() {
                lines.push(format!("帧 #{} · {} · 动作 {} · 焦点 {} · {} · OCR 词数 {} · Small 局部复核 {} 次（非空 {} 次） · 菜单词 {}",
                    d["frame"], d["page"].as_str().unwrap_or("?"), d["action"].as_str().unwrap_or("?"),
                    d["focus"].as_u64().map_or_else(|| "未知".into(), |x| x.to_string()),
                    d["ocr_tier"].as_str().unwrap_or("?"), d["ocr_words"], d["small_line_attempts"],
                    d["small_line_nonempty"], d["menu_labels"]));
                if d["menu_repairs"].as_array().is_some_and(|v| !v.is_empty()) {
                    lines.push(format!("本帧局部纠错（原词、修正词） {}", d["menu_repairs"]));
                }
            } else {
                lines.push("没有同次采集的决策记录，不能根据时间接近推断按键。".into());
            }
        }
        lines.push("查看 evidence.json 核对画面时间、识别来源和耗时。菜单词仅保留指定游戏用语。动作不代表游戏已响应。".into());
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
                "member":image["member"], "decision":image["decision"]}));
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
        let public = format!("eFootball Bot {} · {source} · {}\n模块 {} · 状态 {} · 页面 {}\n捕获 {} · OCR {} · 预览 {frame}\n排查建议：{hint}\n线索分组：{group}",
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
                let mut parts = vec![backend.to_string()];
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
        let visit_count = visit.len();
        let guide = format!("{public}\n本段导航共 {visit_count} 次，待观测 {pending} 次，忽略 {ignored} 帧，末尾连续焦点未变 {unchanged} 次。\n最近页面或焦点变化：{last_change}\n首个异常分歧帧：{first_divergence_line}\n用户说明：{}\n停止原因：{}\n已完成 {} 场 · 截图 {} · 性能记录 {}\n运行配置：停靠 {} · 桌面流畅优先 {} · 推理 {inference_label} · 内存 {mem_label}\n\n{summary}\n最近导航（新到旧，物品列表焦点为绝对行号，帧间隔不等于按键响应时间）\n{}\n\n最近警告和错误（新到旧，可能跨会话）\n{}\n\n按时间查 timeline.json，按帧号查 navigation.json。预览和日志独立采集，未校验为同一时刻。分享前请检查隐私。",
            note.unwrap_or("无"), status.stop_reason.as_deref().unwrap_or("无"), status.matches_done,
            if has_screenshot {"有"} else {"无"}, if self.performance.is_some() {"有"} else {"无"},
            self.parking_mode, if self.desktop_smooth_mode {"开"} else {"关"},
            if recent.is_empty() {"无".into()} else {recent.join("\n")},
            if alerts.is_empty() {"无".into()} else {alerts.join("\n")});
        recovery.sort_by_key(|entry| entry.0);
        let guide = format!("{guide}\n本次运行有 {} 条恢复记录，详见 timeline.json 的 recovery_events（相对毫秒、事件类型）。\n\n{}", recovery.len(), self.replay_guide());
        save("00-start-here.txt", &guide)?;
        let timeline = redactor.config(json!({
            "schema":1, "group_id":group, "last_change_frame":progress.map(|n| n.frame),
            "worker_elapsed_sec_working_set_mb": &self.memory_samples,
            "recovery_events": recovery,
            "navigation_summary": {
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
            "logs_read_at":self.logs_read_at.to_rfc3339(), "has_screenshot":has_screenshot,
            "preview":self.preview.as_ref().map(|p| json!({"at":DateTime::<Utc>::from(p.at).to_rfc3339(),
                "width":p.width,"height":p.height,"black":p.black})),
            "scenario":status.active_scenario,"phase":status.session_phase,"started_at_ms":status.started_at_ms,
            "capture":status.capture_active,"ocr":status.ocr_tier_active,"warnings":status.warnings,
            "parking_mode":self.parking_mode,"desktop_smooth_mode":self.desktop_smooth_mode,
            "inference_backend":status.inference_backend_active,"inference_threads":status.inference_threads_active,
            "inference_fallback_cpu":status.inference_fallback_cpu,
            "memory_mb": mem.map(|(cur, peak)| json!({"working_set": cur, "peak": peak})),
            "match_id":status.match_id,"config_pending":status.config_pending,"stop_reason":status.stop_reason,
            "events":events
        }));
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
    fn visit_excludes_prior_sessions_and_interleaved_tasks() {
        let rows = [("league", 1u64), ("weekly", 2), ("league", 3), ("league", 4)];
        fn key<'a>(row: &'a (&'static str, u64)) -> (&'a str, u64) { *row }
        assert_eq!(current_visit(&rows, None, key), &rows[2..]);
        assert_eq!(current_visit(&rows, Some(4), key), &rows[3..]);
        assert!(current_visit(&rows, Some(5), key).is_empty());
        assert!(current_visit(&rows[..0], None, key).is_empty());
    }

    #[test]
    fn feedback_images_are_bounded_distinct_and_bound_to_their_own_decision() {
        let base = std::env::temp_dir().join(format!(
            "feedback-images-{}-{}", std::process::id(), Utc::now().timestamp_nanos_opt().unwrap()
        ));
        fs::create_dir_all(&base).unwrap();
        let host = BotHost::with_report_test_frame(base.clone(), None);
        let mut snap = Snapshot::capture(&host);
        let frame = |v| Arc::new(LatestFrame::new(vec![v; 3], 1, 1, false, std::time::SystemTime::now()));
        snap.history = vec![frame(1), frame(2), frame(3), frame(4)];
        snap.preview = Some(frame(4));
        let latest = snap.preview.as_ref().unwrap();
        latest.decision.set(json!({"frame":42,"page":"test","action":"Wait","secret":"hidden-value"}).to_string()).unwrap();
        let mut files = vec![];
        let mask = Redactor::new(&json!({"token":"hidden-value"}));
        assert_eq!(snap.attach_images(&base, &mask, &mut files, true).unwrap(), 3);
        assert_eq!(snap.images[0]["decision"]["frame"], 42);
        assert_eq!(snap.images[1]["decision_from_same_capture"], false);
        assert_eq!(fs::read(base.join("before-2.png")).unwrap(), frame(2).png().unwrap());
        assert!(!fs::read_to_string(base.join("evidence.json")).unwrap().contains("hidden-value"));
        assert!(snap.replay_guide().contains("#42"));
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
        snap.status.session_phase = "running";
        snap.status.last_error = Some("private-error fake-monitor-key".into());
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
        assert_eq!(timeline["worker_elapsed_sec_working_set_mb"], json!([[0,124],[300,126]]));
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
        assert!(guide.contains("运行配置：停靠"));
        assert!(guide.contains("首个异常分歧帧："));
        assert!(!base.join("screenshot.png").exists());
        drop(host);
        let _ = fs::remove_dir_all(base);
    }
}
