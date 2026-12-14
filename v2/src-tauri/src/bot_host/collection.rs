//! Bounded, developer-triggered game-flow collection. No model training.
use super::*;

use std::sync::mpsc::{self, SyncSender};
use v2_bot::engine::TrainingFrame;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Goal {
    OneMatch,
    ReadOnly,
    Skipped,
}

#[derive(Clone, Copy)]
struct Step {
    id: &'static str,
    goal: Goal,
    seconds: u64,
}

const PLAN: &[Step] = &[
    Step {
        id: "intl",
        goal: Goal::OneMatch,
        seconds: 1_050,
    },
    Step {
        id: "intlweekly",
        goal: Goal::OneMatch,
        seconds: 1_050,
    },
    Step {
        id: "intlladder",
        goal: Goal::OneMatch,
        seconds: 1_050,
    },
    Step {
        id: "intlstudbuy",
        goal: Goal::ReadOnly,
        seconds: 105,
    },
    Step {
        id: "intlstudtrain",
        goal: Goal::ReadOnly,
        seconds: 150,
    },
    Step {
        id: "intlswaptest",
        goal: Goal::Skipped,
        seconds: 0,
    },
];

#[derive(Debug, Clone, Serialize)]
pub struct CollectionStep {
    id: String,
    name: String,
    result: &'static str,
    detail: String,
    samples: usize,
    training_samples: usize,
    review_samples: usize,
    matches: u32,
    dropped: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct CollectionStatus {
    running: bool,
    message: String,
    output_dir: Option<String>,
    steps: Vec<CollectionStep>,
}

impl CollectionStatus {
    fn idle() -> Self {
        Self {
            running: false,
            message: String::new(),
            output_dir: None,
            steps: PLAN
                .iter()
                .map(|step| CollectionStep {
                    id: step.id.into(),
                    name: find_module(step.id)
                        .map_or(step.id, |m| m.display_name)
                        .into(),
                    result: "pending",
                    detail: String::new(),
                    samples: 0,
                    training_samples: 0,
                    review_samples: 0,
                    matches: 0,
                    dropped: 0,
                })
                .collect(),
        }
    }
}

struct SampleJob {
    index: usize,
    frame: TrainingFrame,
}

pub(super) struct Collector {
    running: AtomicBool,
    cancelled: AtomicBool,
    active_step: Mutex<Option<usize>>,
    due: Mutex<Option<Instant>>,
    by_page: Mutex<std::collections::HashMap<&'static str, usize>>,
    view: Mutex<CollectionStatus>,
    send: Mutex<Option<SyncSender<SampleJob>>>,
}

impl Collector {
    fn new() -> (Arc<Self>, mpsc::Receiver<SampleJob>) {
        let (tx, rx) = mpsc::sync_channel(3);
        let mut view = CollectionStatus::idle();
        view.running = true;
        view.message = "正在准备全流程采集…".into();
        (
            Arc::new(Self {
                running: AtomicBool::new(true),
                cancelled: AtomicBool::new(false),
                active_step: Mutex::new(None),
                due: Mutex::new(None),
                by_page: Mutex::new(std::collections::HashMap::new()),
                view: Mutex::new(view),
                send: Mutex::new(Some(tx)),
            }),
            rx,
        )
    }

    pub(super) fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub(super) fn is_first_step(&self) -> bool {
        *lock(&self.active_step) == Some(0)
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub(super) fn wants_sample(&self, now: Instant) -> bool {
        !self.is_cancelled()
            && lock(&self.active_step).is_some()
            && lock(&self.due).is_none_or(|at| now >= at)
    }

    pub(super) fn sample(&self, frame: TrainingFrame, now: Instant) {
        if !self.wants_sample(now) {
            return;
        }
        let Some(index) = *lock(&self.active_step) else {
            return;
        };
        *lock(&self.due) = Some(now + Duration::from_secs(2));
        let mut counts = lock(&self.by_page);
        if counts.values().sum::<usize>() >= 100 {
            return;
        }
        let count = counts.entry(frame.page().describe()).or_default();
        if *count >= 12 {
            return;
        }
        let sent = lock(&self.send)
            .as_ref()
            .is_some_and(|tx| tx.try_send(SampleJob { index, frame }).is_ok());
        if sent {
            *count += 1;
        } else {
            lock(&self.view).steps[index].dropped += 1;
        }
    }

    fn measure(&self, i: usize, result: &'static str, detail: impl Into<String>, matches: u32) {
        let mut view = lock(&self.view);
        let row = &mut view.steps[i];
        row.result = result;
        row.detail = detail.into();
        row.matches = matches;
    }

    fn finish(&self, result: Result<(), String>) {
        let mut view = lock(&self.view);
        view.running = false;
        view.message = match result {
            Ok(()) if self.is_cancelled() => "已取消；已采集的内容和报告已保留。".into(),
            Ok(()) => "本轮采集已结束，逐项结果见报告。".into(),
            Err(e) => e,
        };
        self.running.store(false, Ordering::Release);
    }
}

/// Safety overrides are for this run only. Never serialize back to Config.json.
pub(super) fn session_config(mut cfg: AppConfig) -> AppConfig {
    cfg.auto_launch_game = false;
    cfg.auto_close_when_done = false;
    cfg.close_game_when_done = false;
    cfg.power_action_when_done.clear();
    cfg.minimize_to_tray_on_done = false;
    cfg.background_parking.enabled = false;
    cfg.virtual_display_park.enabled = false;
    cfg.hid_hide.hide_physical_gamepad = false;
    cfg.audio.mute_game = false;
    cfg.schedule.enabled = false;
    cfg.dry_run = false;
    cfg.yolo.enabled = true;
    cfg.notify.webhook_url.clear();
    cfg.notify.system_notifications = false;
    cfg.learning.collect_suspicious = false;
    // Teaching can return its own action before the audited scenario's tick.
    // A collection session must use neither replay nor physical-pad recording.
    cfg.learning.teaching_enabled = false;
    cfg.learning.teaching_mode = "Off".into();
    cfg.learning.teaching_trace_name.clear();
    cfg.my_league.buy_exp_boost = false;
    cfg.my_league.buy_coach_boost = false;
    cfg.my_league.buy_condition_boost = false;
    cfg.my_league.auto_swap_max_level = false;
    cfg.my_league.only_key_matches = false;
    cfg.my_league.stop_after_matches = 1;
    cfg.my_league.stop_after_key_matches = 0;
    cfg.weekly.stop_after_matches = 1;
    cfg.weekly.after_complete_module.clear();
    cfg.ai_ladder.stop_after_matches = 1;
    cfg.ai_ladder.stop_at_division = 0;
    cfg.ai_ladder.stop_at_rating = 0;
    cfg.stud_training.buy_goalkeeper_count = 0;
    cfg.stud_training.buy_outfield_count = 0;
    cfg.stud_training.skill_card_count = 0;
    cfg.stud_training.skill_card_all = false;
    cfg.post_match_activity.auto_advance_weekly_tasks = false;
    cfg
}

fn outcome(
    goal: Goal,
    matches: u32,
    error: Option<&str>,
    stop_note: Option<&str>,
) -> (&'static str, String) {
    if let Some(error) = error {
        return ("failed", error.to_string());
    }
    match goal {
        Goal::OneMatch if matches > 0 => ("covered", "已完成一场；只代表本次跑过。".into()),
        Goal::ReadOnly
            if stop_note.is_some_and(|s| {
                s.starts_with("球员购买任务已完成") || s.starts_with("球员培训任务已完成")
            }) =>
        {
            (
                "partial",
                "正常结束；只覆盖导航或筛选，未购买、未消耗技巧卡。".into(),
            )
        }
        _ => (
            "not_verified",
            stop_note.unwrap_or("未达到已确认的完成条件。").into(),
        ),
    }
}

#[cfg(target_os = "windows")]
struct StopOnDrop<'a>(&'a BotHost);
#[cfg(target_os = "windows")]
impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        let _ = self.0.stop_game_session();
    }
}

#[cfg(target_os = "windows")]
fn run_collection(
    host: &BotHost,
    run: &Arc<Collector>,
    rx: mpsc::Receiver<SampleJob>,
) -> Result<(), String> {
    let stamp = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis();
    let root = host
        .data_dir()
        .join("flow-captures")
        .join(format!("{stamp}-{}", std::process::id()));
    std::fs::create_dir_all(root.parent().ok_or("采集目录无父目录")?).map_err(|e| e.to_string())?;
    std::fs::create_dir(&root).map_err(|e| e.to_string())?;
    let mut events = Vec::new();
    lock(&run.view).output_dir = Some(root.display().to_string());
    let writer_dir = root.clone();
    let state = Arc::clone(run);
    let saver = thread::spawn(move || {
        for job in rx {
            let dir = writer_dir.join(PLAN[job.index].id);
            let result = sampling::save_collection_frame(&dir, job.frame);
            let mut view = lock(&state.view);
            if let Some(path) = result {
                let step = &mut view.steps[job.index];
                step.samples += 1;
                if path
                    .parent()
                    .and_then(|p| p.file_name())
                    .is_some_and(|name| name == "training")
                {
                    step.training_samples += 1;
                } else {
                    step.review_samples += 1;
                }
            } else {
                view.steps[job.index].dropped += 1;
            }
        }
    });
    let steps = run_steps(host, run, &mut events);
    lock(&run.send).take();
    let saver_result = wait_for_writer(saver, "样本写盘");
    {
        let mut view = lock(&run.view);
        for step in &mut view.steps {
            if step.result == "covered" && step.samples == 0 {
                step.result = "partial";
                step.detail.push_str(" 未保存到同帧证据。");
            }
        }
    }
    let report = lock(&run.view).steps.clone();
    let path = root.join("report.json");
    let bytes = serde_json::to_vec_pretty(&serde_json::json!({
        "scope": "Windows 实机游戏流程采集；不是模型准确率或全量回归",
        "cancelled": run.is_cancelled(),
        "error": steps.as_ref().err(),
        "sample_writer_error": saver_result.as_ref().err(),
        "events_at_limit": events.len() == 4_000,
        "steps": report,
    }))
    .map_err(|e| e.to_string())?;
    let folder = root.clone();
    let output = thread::spawn(move || {
        std::fs::write(folder.join("events.jsonl"), events.join("\n") + "\n")?;
        let tmp = path.with_extension("json.partial");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(tmp, path)
    });
    let written =
        wait_for_writer(output, "报告写盘")?.map_err(|e| format!("无法写入采集报告：{e}"));
    steps.and(saver_result).and(written)
}

#[cfg(target_os = "windows")]
fn wait_for_writer<T>(handle: JoinHandle<T>, label: &str) -> Result<T, String> {
    let deadline = Instant::now() + Duration::from_secs(4);
    while !handle.is_finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(40));
    }
    if !handle.is_finished() {
        return Err(format!("{label}超时，后台仍可能完成写入。"));
    }
    handle.join().map_err(|_| format!("{label}异常停止。"))
}

#[cfg(target_os = "windows")]
fn run_steps(host: &BotHost, run: &Arc<Collector>, events: &mut Vec<String>) -> Result<(), String> {
    for (i, step) in PLAN.iter().enumerate() {
        if run.is_cancelled() {
            break;
        }
        if step.goal == Goal::Skipped {
            run.measure(
                i,
                "skipped",
                "此模式可能更改阵容，本轮只采集不执行换人。",
                0,
            );
            continue;
        }
        if crate::tools::find_game_window().is_none() {
            run.measure(i, "not_verified", "没有可用的游戏窗口。", 0);
            return Err("找不到已打开的 eFootball 窗口，已停止。".into());
        }
        run.measure(i, "running", "正在运行；请勿在游戏内输入。", 0);
        lock(&run.view).message = format!(
            "正在采集：{}",
            find_module(step.id).map_or(step.id, |m| m.display_name)
        );
        *lock(&run.active_step) = Some(i);
        *lock(&run.due) = None;
        lock(&run.by_page).clear();
        let started = host.start_collecting(step.id, Arc::clone(run));
        let status = match started {
            Ok(status) => status,
            Err(e) => {
                run.measure(i, "failed", &e, 0);
                return Err(format!("无法启动 {}：{e}", step.id));
            }
        };
        let guard = StopOnDrop(host);
        let started_at = Instant::now();
        let deadline = started_at + Duration::from_secs(step.seconds);
        let mut last_json = String::new();
        let mut status = status;
        loop {
            if run.is_cancelled() || !status.running || Instant::now() >= deadline {
                break;
            }
            if started_at.elapsed() > Duration::from_secs(35) && status.current_screen.is_none() {
                run.measure(
                    i,
                    "failed",
                    status
                        .last_error
                        .clone()
                        .unwrap_or_else(|| "启动 35 秒仍未识别到画面。".into()),
                    status.matches_done,
                );
                return Err("没有可用的游戏画面，未开始下一项。".into());
            }
            let json = serde_json::json!({
                "mode": step.id, "screen": status.current_screen, "action": status.last_action,
                "error": status.last_error, "matches": status.matches_done,
            })
            .to_string();
            if json != last_json {
                if events.len() < 4_000 {
                    events.push(format!(
                        "{{\"at\":{},\"state\":{}}}",
                        SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |v| v.as_secs()),
                        json
                    ));
                }
                last_json = json;
            }
            thread::sleep(Duration::from_millis(350));
            status = host.status();
        }
        drop(guard);
        if run.is_cancelled() {
            run.measure(
                i,
                "cancelled",
                "手动取消，未继续下一项。",
                status.matches_done,
            );
            break;
        }
        if status.running {
            run.measure(
                i,
                "timeout",
                status
                    .current_screen
                    .unwrap_or_else(|| "未识别到当前页面。".into()),
                status.matches_done,
            );
            // A timed-out game may still be on the pitch or in a modal. Never
            // start a different mode on an uncertain screen.
            return Err("流程超时，未在未知画面继续下一项。已保留本轮记录。".into());
        }
        let (mut result, mut detail) = outcome(
            step.goal,
            status.matches_done,
            status.last_error.as_deref(),
            status.stop_reason.as_deref(),
        );
        if result == "not_verified"
            && step.id == "intlweekly"
            && status.stop_reason.as_deref() == Some(v2_bot::scenarios::weekly::WEEKLY_COMPLETED_STOP_REASON)
        {
            result = "partial";
            detail = "周活动入口已运行；未发现可继续的活动，本项没有完成一场。".into();
        }
        run.measure(i, result, detail, status.matches_done);
        let wait = Instant::now() + Duration::from_secs(5);
        while host.collection_worker_busy() && Instant::now() < wait {
            if run.is_cancelled() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        if host.collection_worker_busy() {
            return Err("上一后台会话尚未退出，未启动下一项。".into());
        }
        if result == "failed" || result == "not_verified" {
            return Err("上一项未到安全结束点，未启动下一项。请查看报告。".into());
        }
    }
    Ok(())
}

fn collection_status_inner(host: &BotHost) -> CollectionStatus {
    let run = lock(&host.state).collection.clone();
    run.as_ref()
        .map_or_else(CollectionStatus::idle, |run| lock(&run.view).clone())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn collection_status(app: AppHandle) -> Result<CollectionStatus, String> {
    run_blocking(app, collection_status_inner).await
}

#[tauri::command(rename_all = "snake_case")]
pub fn collection_cancel(host: State<'_, BotHost>) -> CollectionStatus {
    let run = lock(&host.state).collection.clone();
    if let Some(run) = run.filter(|r| r.is_running()) {
        run.cancel();
        lock(&run.view).message = "正在停止…".into();
    }
    collection_status_inner(host.inner())
}

#[tauri::command(rename_all = "snake_case")]
pub fn collection_start(app: AppHandle) -> Result<CollectionStatus, String> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = app;
        Err("全流程采集需要 Windows 和已打开的游戏窗口。".into())
    }
    #[cfg(target_os = "windows")]
    {
        if crate::tools::find_game_window().is_none() {
            return Err("请先打开 eFootball，停在游戏主菜单。".into());
        }
        let host = app.state::<BotHost>();
        let (run, rx) = Collector::new();
        {
            let mut st = lock(&host.state);
            if st.running
                || st.starting
                || st.stopping
                || st.updating
                || st.worker.as_ref().is_some_and(|h| !h.is_finished())
                || st.collection.as_ref().is_some_and(|r| r.is_running())
            {
                return Err("已有挂机、更新或采集任务；请停止后再开始。".into());
            }
            st.collection = Some(Arc::clone(&run));
        }
        let job = Arc::clone(&run);
        if let Err(e) = thread::Builder::new()
            .name("v2-flow-collection".into())
            .spawn(move || {
                let host = app.state::<BotHost>();
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_collection(&host, &job, rx)
                }))
                .unwrap_or_else(|_| Err("全流程采集异常结束。".into()));
                lock(&job.send).take();
                job.finish(result);
            })
        {
            run.finish(Err(format!("无法启动采集线程：{e}")));
            return Err(format!("无法启动采集线程：{e}"));
        }
        let view = lock(&run.view).clone();
        Ok(view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_uses_registered_scenarios_and_never_reports_start_as_complete() {
        assert!(PLAN.iter().all(|s| find_module(s.id).is_some()));
        assert_eq!(outcome(Goal::OneMatch, 0, None, None).0, "not_verified");
        assert_eq!(outcome(Goal::OneMatch, 1, None, None).0, "covered");
        assert_eq!(
            outcome(Goal::OneMatch, 1, Some("读帧失败"), None).0,
            "failed"
        );
        assert_eq!(
            outcome(
                Goal::ReadOnly,
                0,
                None,
                Some("球员培训任务已完成，自动停止挂机")
            )
            .0,
            "partial"
        );
    }

    #[test]
    fn collection_isolates_teaching_without_changing_saved_preferences() {
        for mode in ["Record", "Replay"] {
            let mut cfg = AppConfig::default();
            cfg.learning.teaching_enabled = true;
            cfg.learning.teaching_mode = mode.into();
            cfg.learning.teaching_trace_name = "saved-demo".into();

            let run = session_config(cfg.clone());

            assert!(!run.learning.teaching_enabled);
            assert_eq!(run.learning.teaching_mode, "Off");
            assert!(run.learning.teaching_trace_name.is_empty());
            assert!(cfg.learning.teaching_enabled);
            assert_eq!(cfg.learning.teaching_mode, mode);
            assert_eq!(cfg.learning.teaching_trace_name, "saved-demo");
        }
    }

    #[test]
    fn overrides_are_in_memory_and_never_spend_or_handoff() {
        let mut cfg = AppConfig::default();
        cfg.my_league.buy_exp_boost = true;
        cfg.stud_training.skill_card_all = true;
        cfg.stud_training.buy_outfield_count = 3;
        cfg.weekly.after_complete_module = "intl".into();
        cfg.close_game_when_done = true;
        cfg.power_action_when_done = "shutdown".into();
        let run = session_config(cfg.clone());
        assert!(cfg.my_league.buy_exp_boost && cfg.stud_training.skill_card_all);
        assert!(!run.my_league.buy_exp_boost && !run.stud_training.skill_card_all);
        assert_eq!(run.stud_training.buy_outfield_count, 0);
        assert!(run.weekly.after_complete_module.is_empty());
        assert_eq!(run.ai_ladder.stop_after_matches, 1);
        assert!(!run.close_game_when_done && run.power_action_when_done.is_empty());
        assert!(cfg.close_game_when_done && cfg.power_action_when_done == "shutdown");
    }
}
