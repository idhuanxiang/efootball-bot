//! Explicit queue entry point, separate from regular single-task starts.
use super::{lock, run_blocking, BotHost};
#[cfg(windows)]
use super::SessionEvent;
use serde::Serialize;
use std::sync::atomic::Ordering;
use tauri::AppHandle;
use v2_core::config::{AppConfig, QueueFailurePolicy};

#[cfg(any(windows, test))]
fn recover(policy: QueueFailurePolicy, task: &str, verified: bool, retries: u8) -> QueueFailurePolicy {
    if !verified || !matches!(task, "intl" | "intlweekly" | "intlladder")
        || (policy == QueueFailurePolicy::Retry && retries >= 3) {
        return QueueFailurePolicy::Stop;
    }
    policy
}

#[cfg(any(windows, test))]
#[derive(Default)]
struct TaskLaunch {
    single_account: bool,
    first_account: bool,
    after_switch: bool,
    resumed: bool,
    handoff: bool,
    at_home: bool,
    retry: bool,
    partial: bool,
}

#[cfg(any(windows, test))]
enum Route {
    Current(&'static str),
    Restart(&'static str),
    AlreadyStarted,
}

#[cfg(any(windows, test))]
fn attempt_task(tasks: &[String], index: usize) -> Result<&str, String> {
    tasks.get(index).map(String::as_str).ok_or_else(|| "待执行任务已不在队列中".into())
}

// Both the live handoff and final drain can see the same completion.
#[cfg(any(windows, test))]
fn accept_completion(tasks: &[String], index: usize, id: &str) -> Result<bool, &'static str> {
    if tasks.get(index).is_some_and(|task| task == id) {
        Ok(true)
    } else if tasks.get(..index).is_some_and(|done| done.iter().any(|task| task == id)) {
        Ok(false)
    } else {
        Err("任务交接顺序与队列不一致，已保留断点。")
    }
}

// A completed workshop batch stays on disk until the host's queue boundary
// has really been persisted. Use the captured queue plan, never live settings.
#[cfg(windows)]
fn acknowledge_queue_stud(
    dir: &std::path::Path, account: u32, task: &str, cfg: &AppConfig,
) -> Result<(), String> {
    if !matches!(task, "intlstud" | "intlstudbuy" | "intlstudtrain") {
        return Ok(());
    }
    let c = &cfg.stud_training;
    v2_bot::scenarios::stud::acknowledge_completed_guard(dir, account, task, (
        c.buy_goalkeeper_count, c.buy_outfield_count, c.train_goalkeepers,
        c.skill_card_count, c.skill_card_all,
    )).map(|_| ())
}

#[cfg(any(windows, test))]
fn queue_prefix(switch_accounts: bool) -> &'static str {
    if switch_accounts { "[Steam 换号]" } else { "[任务接力]" }
}

#[cfg(any(windows, test))]
impl TaskLaunch {
    fn route(&self) -> Route {
        // A task boundary is not permission to close the current game.
        if self.handoff && !self.retry && !self.partial {
            return Route::Current(if self.at_home { "已回到主菜单，继续下一项" } else { "保留当前游戏，从当前画面定位下一项" });
        }
        if self.single_account {
            return Route::Current("保留当前游戏，核对当前账号并定位任务");
        }
        // Never use a previous task's home evidence for a retry or partial match.
        if self.retry { return Route::Restart("重新启动游戏并定位任务"); }
        if self.partial { return Route::Restart("恢复已结算场次，重新启动游戏以避免重复结算"); }
        if self.resumed && !self.after_switch {
            return Route::Restart("上一项已结束，重新启动游戏并从主菜单定位");
        }
        if self.after_switch { return Route::AlreadyStarted; }
        if self.first_account { return Route::Current("核对当前账号并复用已打开的游戏"); }
        Route::Restart("核对 Steam 账号并启动游戏")
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct QueueTaskSummary {
    pub account_id: String,
    pub account_label: String,
    pub task_id: String,
    pub task_name: String,
    pub outcome: &'static str, // "completed" | "skipped" | "failed" | "stopped"
    pub duration_secs: u64,
    pub matches_done: u32,
    pub key_matches: u32,
    pub maxed_count: u32,
    pub retries: u8,
    pub note: Option<String>,
}

#[derive(Clone, Default, Serialize)]
pub(crate) struct QueueView {
    pub resume_count: usize,
    pub resume_preview: Option<super::queue_progress::Preview>,
    pub resume_issue: Option<String>,
    pub task_summaries: Vec<QueueTaskSummary>,
    #[serde(skip)]
    pub(crate) has_next: bool,
    #[serde(skip)]
    pub(crate) previous_task: Option<serde_json::Value>,
    #[serde(skip)]
    pub(crate) upcoming_tasks: Vec<String>,
    #[serde(skip)]
    pub(crate) seamless_completed: std::collections::VecDeque<String>,
    #[serde(skip)]
    pub(crate) account_label: String,
    #[serde(skip)]
    pub(crate) task_order: Vec<String>,
    pub skipped_tasks: Vec<String>,
    pub skipped_task_count: usize,
    pub task_seconds: std::collections::BTreeMap<String, u64>,
    pub retry_count: u8,
    #[serde(skip)]
    pub(crate) started: Option<std::time::Instant>,
    #[serde(skip)]
    pub(crate) seed: (u32, u32),
    /// 只用于摘要。无缝切换时引擎保留整次会话的累计值。
    #[serde(skip)]
    summary_base: (u32, u32, u32),
    #[serde(skip)]
    pub(crate) recoverable: bool,
    #[serde(skip)]
    pub(crate) at_home: bool,
    pub phase: &'static str,
    pub message: String,
    pub account_id: Option<String>,
    pub account_order: Vec<String>,
    pub task_id: Option<String>,
    pub completed_accounts: Vec<String>,
    pub skipped_accounts: Vec<String>,
    pub login_unconfirmed_accounts: Vec<String>,
    pub completed_tasks: Vec<String>,
    pub total_accounts: usize,
    pub total_tasks: usize,
}

#[derive(Clone, Serialize)]
pub(crate) struct AccountCard {
    pub id: String,
    pub display_name: String,
    pub remembered: bool,
    pub current: bool,
}

#[tauri::command]
pub(crate) async fn steam_queue_accounts() -> Result<Vec<AccountCard>, String> {
    #[cfg(windows)]
    return tauri::async_runtime::spawn_blocking(|| {
        crate::steam_rotation::list_saved().map(|list| {
            list.into_iter()
                .map(|(id, display_name, remembered, current)| AccountCard {
                    id,
                    display_name,
                    remembered,
                    current,
                })
                .collect()
        })
    })
    .await
    .map_err(|e| format!("读取本机 Steam 账号失败：{e}"))?;
    #[cfg(not(windows))]
    Err("本机 Steam 账号列表仅支持 Windows".into())
}

#[tauri::command]
pub(crate) async fn steam_queue_avatar(id: String) -> Result<Option<String>, String> {
    #[cfg(windows)]
    return tauri::async_runtime::spawn_blocking(move || {
        crate::steam_rotation::cached_avatar(&id)
            .map(|png| format!("data:image/png;base64,{}", super::base64_encode(&png)))
    })
    .await
    .map_err(|e| format!("读取 Steam 头像失败：{e}"));
    #[cfg(not(windows))]
    {
        let _ = id;
        Ok(None)
    }
}

#[tauri::command]
pub(crate) async fn steam_queue_status(app: AppHandle, include_resume: Option<bool>, scenario: Option<String>) -> Result<QueueView, String> {
    run_blocking(app, move |host| {
        let mut view = lock(&host.state).rotation_view.clone();
        if let (Some(start), Some(task)) = (view.started, &view.task_id) {
            view.task_seconds.insert(task.clone(), start.elapsed().as_secs());
        }
        if include_resume == Some(true) {
            view.resume_count = super::queue_progress::Progress::offered(&host.data_dir);
            #[cfg(windows)]
            if view.resume_count > 0 {
                match runner::preview(host, scenario.as_deref().unwrap_or("intl")) {
                    Ok(p) => view.resume_preview = Some(p),
                    Err(e) => view.resume_issue = Some(e),
                }
            }
        }
        view
    }).await
}

#[tauri::command]
pub(crate) async fn steam_queue_save(
    app: AppHandle,
    enabled: Option<bool>,
    accounts: Option<Vec<String>>,
    tasks: Option<Vec<String>>,
    manual_order: Option<bool>,
    task_queue_enabled: Option<bool>,
    queue_failure_policy: Option<QueueFailurePolicy>,
) -> Result<QueueView, String> {
    run_blocking(app, move |host| {
        let mut patch = serde_json::json!({});
        if let Some(value) = queue_failure_policy {
            patch["QueueFailurePolicy"] = serde_json::json!(value);
        }
        if let Some(value) = task_queue_enabled {
            patch["TaskQueueEnabled"] = serde_json::json!(value);
        }
        if let Some(manual_order) = manual_order {
            patch["SteamRotationManualOrder"] = serde_json::json!(manual_order);
        }
        if let Some(enabled) = enabled {
            patch["SteamRotationEnabled"] = serde_json::json!(enabled);
        }
        if let Some(accounts) = accounts {
            let joined = accounts.join(",");
            #[cfg(windows)]
            {
                if !accounts.is_empty() {
                    let ids = crate::steam_rotation::account_order(&joined)?;
                    if ids.len() != accounts.len() {
                        return Err("自动换号：每项只能填写一个 Steam 账号".into());
                    }
                }
            }
            patch["SteamRotationAccounts"] = serde_json::json!(joined);
        }
        if let Some(tasks) = tasks {
            if !tasks.is_empty() {
                validate_tasks(&tasks)?;
            }
            patch["SteamRotationTasks"] = serde_json::json!(tasks);
        }
        host.write_config(patch, true)?;
        if enabled == Some(false) && lock(&host.state).rotation_owner.is_some() {
            host.stop();
        }
        Ok(lock(&host.state).rotation_view.clone())
    })
    .await?
}

pub(super) fn start_from_button(
    host: &BotHost,
    scenario: &str,
    resume: bool,
    stud_review: Option<&str>,
) -> Result<super::BotStatus, String> {
    let cfg = host.load_config();
    if cfg.steam_rotation_enabled || cfg.task_queue_enabled {
        #[cfg(windows)]
        {
            host.start_queue(scenario, resume, stud_review)?;
            return Ok(host.status());
        }
        #[cfg(not(windows))]
        return Err("自动换号与任务队列仅支持 Windows".into());
    }
    if resume { return Err("队列已关闭，无法继续上次任务".into()); }
    host.start_impl(scenario, None, None, false, stud_review, None)
}

#[tauri::command]
pub(crate) async fn steam_queue_stop(app: AppHandle) -> Result<QueueView, String> {
    run_blocking(app, |host| {
        if lock(&host.state).rotation_owner.is_some() {
            host.stop();
        }
        lock(&host.state).rotation_view.clone()
    })
    .await
}

#[cfg(any(windows, test))]
fn planned_tasks(cfg: &AppConfig, scenario: &str) -> Option<Vec<String>> {
    if cfg.task_queue_enabled {
        Some(cfg.steam_rotation_tasks.clone())
    } else if cfg.steam_rotation_enabled {
        Some(vec![scenario.to_owned()])
    } else {
        None
    }
}

fn task_key(task: &str) -> Option<&'static str> {
    v2_bot::scenarios::MODULES.iter().find(|m| m.id == task)?.queue_slot
}

fn validate_tasks(tasks: &[String]) -> Result<(), String> {
    if tasks.is_empty() || tasks.len() > 4 {
        return Err("请选择 1–4 项核心任务".into());
    }
    let mut seen = Vec::new();
    for task in tasks {
        let key = task_key(task).ok_or("队列包含未知任务")?;
        if seen.contains(&key) {
            return Err("队列不能重复选择同一项核心任务".into());
        }
        seen.push(key);
    }
    Ok(())
}

#[cfg(any(windows, test))]
fn set_account(view: &mut QueueView, account_id: &str) {
    view.previous_task = None;
    view.summary_base = (0, 0, 0);
    view.account_id = Some(account_id.to_owned());
    view.task_id = None;
    view.completed_tasks.clear();
    view.skipped_tasks.clear();
    view.task_seconds.clear();
    view.retry_count = 0;
    view.upcoming_tasks.clear();
    view.seamless_completed.clear();
    view.task_order.clear();
}

#[cfg(any(windows, test))]
fn completion_title(view: &QueueView) -> &'static str {
    if view.skipped_task_count > 0 {
        "■ 队列部分完成，有任务被跳过"
    } else if view.skipped_accounts.is_empty() {
        "■ 队列/换号已完成"
    } else if view.completed_accounts.is_empty() {
        "■ 队列已结束，所有账号均已跳过"
    } else {
        "■ 队列部分完成，有账号被跳过"
    }
}

pub(crate) fn format_rotation_summary(
    completed: &[String],
    skipped: &[String],
    login_unconfirmed: &[String],
) -> String {
    let mut parts = vec![format!("完成 {} 个账号", completed.len())];
    if !skipped.is_empty() {
        parts.push(format!(
            "跳过 {} 个账号（{}）",
            skipped.len(),
            skipped.join("、")
        ));
    }
    if !login_unconfirmed.is_empty() {
        parts.push(format!(
            "其中 {} 个登录未确认/超时（{}）",
            login_unconfirmed.len(),
            login_unconfirmed.join("、")
        ));
    }
    format!("挂机已停止：{}。", parts.join("；"))
}

#[cfg(any(windows, test))]
fn skip_account(view: &mut QueueView, id: &str, login_unconfirmed: bool) {
    view.skipped_accounts.push(id.to_owned());
    if login_unconfirmed {
        view.login_unconfirmed_accounts.push(id.to_owned());
    }
    view.account_order.retain(|account| account != id);
    view.total_accounts = view.account_order.len();
    if view.account_id.as_deref() == Some(id) {
        view.account_id = None;
        view.task_id = None;
        view.completed_tasks.clear();
    }
}

pub(super) fn task_display_name(task: &str) -> &str {
    if task == "intlweekly" {
        "每周活动"
    } else {
        super::find_module(task).map_or(task, |m| m.display_name)
    }
}

#[cfg(any(windows, test))]
pub(super) fn task_finished(view: &mut QueueView, task: &str) {
    if view.completed_tasks.len() >= view.total_tasks
        || view.completed_tasks.iter().any(|done| done == task)
    {
        return;
    }
    view.completed_tasks.push(task.to_owned());
    if view.completed_tasks.len() == view.total_tasks {
        if let Some(account) = view.account_id.as_ref() {
            view.completed_accounts.push(account.clone());
        }
    }
}

#[cfg(any(windows, test))]
pub(super) fn format_queue_summary_lines(view: &QueueView, headline: &str) -> String {
    if view.task_summaries.is_empty() {
        return headline.to_owned();
    }
    let mut lines = vec![headline.to_owned()];
    for s in &view.task_summaries {
        let state = match s.outcome {
            "completed" => "已完成",
            "skipped" => "已跳过",
            "failed" => "失败",
            _ => "已停止",
        };
        let mins = s.duration_secs / 60;
        let secs = s.duration_secs % 60;
        let mut parts = vec![format!("{state} · {mins}分{secs:02}秒")];
        if s.matches_done > 0 || s.key_matches > 0 {
            if s.key_matches > 0 {
                parts.push(format!("{}场(关键{})", s.matches_done, s.key_matches));
            } else {
                parts.push(format!("{}场", s.matches_done));
            }
        }
        if s.maxed_count > 0 {
            parts.push(format!("满级{}", s.maxed_count));
        }
        if s.retries > 0 {
            parts.push(format!("重试{}次", s.retries));
        }
        if let Some(note) = s.note.as_deref().filter(|n| !n.trim().is_empty()) {
            parts.push(note.to_owned());
        }
        let prefix = if view.total_accounts > 1 && !s.account_label.is_empty() {
            format!("[{}] {}", s.account_label, s.task_name)
        } else {
            s.task_name.clone()
        };
        lines.push(format!("• {prefix}：{}", parts.join(" · ")));
    }
    lines.join("\n")
}

#[cfg(any(windows, test))]
fn summary_counts(view: &QueueView, totals: (u32, u32, u32)) -> (u32, u32, u32) {
    (
        totals.0.saturating_sub(view.summary_base.0),
        totals.1.saturating_sub(view.summary_base.1),
        totals.2.saturating_sub(view.summary_base.2),
    )
}

#[cfg(any(windows, test))]
pub(super) fn on_seamless_handoff(
    view: &mut QueueView,
    completed_task: &str,
    next_task: &str,
    totals: (u32, u32, u32),
) -> Result<Option<String>, &'static str> {
    // Validate both ends before altering the live task, timer or checkpoint queue.
    if view.completed_tasks.iter().any(|task| task == completed_task) {
        return Ok(None);
    }
    let index = view.completed_tasks.len() + view.skipped_tasks.len();
    if view.task_id.as_deref() != Some(completed_task)
        || view.task_order.get(index).map(String::as_str) != Some(completed_task)
        || view.task_order.get(index + 1).map(String::as_str) != Some(next_task)
        || view.upcoming_tasks.first().map(String::as_str) != Some(next_task)
    {
        return Err("任务交接顺序与当前队列不一致，已停止并保留原断点。");
    }
    let stats = summary_counts(view, totals);
    view.summary_base = totals;
    let duration_secs = if let Some(start) = view.started.replace(std::time::Instant::now()) {
        let secs = start.elapsed().as_secs();
        view.task_seconds.insert(completed_task.to_owned(), secs);
        secs
    } else {
        0
    };
    let account_id = view.account_id.clone().unwrap_or_default();
    let account_label = if view.account_label.is_empty() {
        account_id.clone()
    } else {
        view.account_label.clone()
    };
    view.task_summaries.push(QueueTaskSummary {
        account_id,
        account_label,
        task_id: completed_task.to_owned(),
        task_name: task_display_name(completed_task).to_owned(),
        outcome: "completed",
        duration_secs,
        matches_done: stats.0,
        key_matches: stats.1,
        maxed_count: stats.2,
        retries: view.retry_count,
        note: None,
    });
    task_finished(view, completed_task);
    view.seamless_completed.push_back(completed_task.to_owned());
    view.upcoming_tasks.remove(0);
    view.has_next = !view.upcoming_tasks.is_empty();
    view.task_id = Some(next_task.to_owned());
    view.retry_count = 0;
    view.seed = (0, 0);
    view.recoverable = false;
    let pos = index + 2;
    let total = view.total_tasks.max(pos);
    let done_label = task_display_name(completed_task);
    let next_label = task_display_name(next_task);
    let account = if view.account_label.is_empty() {
        "当前账号"
    } else {
        view.account_label.as_str()
    };
    view.phase = "running";
    view.message = format!("{account} · 第 {pos}/{total} 项：{next_label}");
    Ok(Some(format!("[任务接力] 无缝衔接：{done_label} 已完成 → 直接进入 {next_label}")))
}

#[cfg(windows)]
mod runner {
    use super::*;
    use crate::steam_rotation as steam;
    use std::{
        sync::{atomic::AtomicBool, Arc},
        thread,
        time::Duration,
    };
    use tauri::Manager;

    pub(super) fn preview(host: &BotHost, scenario: &str) -> Result<super::super::queue_progress::Preview, String> {
        let cfg = host.load_config();
        if cfg.load_failed || cfg.dry_run { return Err("请检查配置或关闭影子模式".into()); }
        let tasks = planned_tasks(&cfg, scenario).ok_or("任务队列已关闭")?;
        validate_tasks(&tasks)?;
        for task in &tasks { has_goal(&cfg, task)?; }
        let current = steam::active_user()?;
        let ids = if cfg.steam_rotation_enabled {
            let selected = steam::account_order(&cfg.steam_rotation_accounts)?;
            let (mut ids, _) = steam::retain_remembered(selected, &steam::remembered_ids()?);
            steam::validate_start_account_count(ids.len())?;
            steam::prioritize_current(&mut ids, current);
            ids
        } else { vec![current.ok_or("请先登录 Steam")?] };
        let mut p = super::super::queue_progress::Progress::new(&cfg, &ids, &tasks);
        p.restore(&host.data_dir, tasks.len())?;
        p.validate_resume(&cfg, &ids, &tasks)
    }

    fn has_goal(cfg: &AppConfig, task: &str) -> Result<(), String> {
        let error = match task {
            "intlweekly" => return Ok(()),
            "intl"
                if cfg.my_league.stop_after_matches > 0
                    || cfg.my_league.stop_after_key_matches > 0 =>
            {
                return Ok(())
            }
            "intlladder"
                if cfg.ai_ladder.stop_after_matches > 0
                    || (1..=10).contains(&cfg.ai_ladder.stop_at_division)
                    || cfg.ai_ladder.stop_at_rating > 0 =>
            {
                return Ok(())
            }
            "intlstudbuy"
                if cfg.stud_training.buy_enabled
                    .or_else(|| cfg.stud_training.extra.get("BuyEnabled").and_then(|v| v.as_bool()))
                    != Some(false)
                    && (cfg.stud_training.buy_outfield_count > 0
                        || cfg.stud_training.buy_goalkeeper_count > 0) =>
            {
                return Ok(())
            }
            "intlstudtrain"
                if cfg.stud_training.train_enabled
                    .or_else(|| cfg.stud_training.extra.get("TrainEnabled").and_then(|v| v.as_bool()))
                    != Some(false)
                    && (cfg.stud_training.skill_card_all || cfg.stud_training.skill_card_count > 0) =>
            {
                return Ok(())
            }
            "intlstud"
                if cfg.stud_training.buy_enabled
                    .or_else(|| cfg.stud_training.extra.get("BuyEnabled").and_then(|v| v.as_bool()))
                    != Some(false)
                    && cfg.stud_training.train_enabled
                        .or_else(|| cfg.stud_training.extra.get("TrainEnabled").and_then(|v| v.as_bool()))
                        != Some(false)
                    && (cfg.stud_training.buy_outfield_count > 0
                        || cfg.stud_training.buy_goalkeeper_count > 0)
                    && (cfg.stud_training.skill_card_all
                        || cfg.stud_training.skill_card_count > 0) =>
            {
                return Ok(())
            }
            "intl" => "请在「我的联赛」设置要完成的场次或关键场次",
            "intlladder" => "请在「AI 天梯联赛」设置场次、目标组别或实力评分",
            "intlstudbuy" => "请在「技巧工坊」设置要购买的数量",
            "intlstudtrain" => "请在「技巧工坊」设置训练卡数量或选择全部",
            "intlstud" => "请在「技巧工坊」同时设置购买数量和训练卡数量（或选择全部）",
            _ => "队列包含未知任务",
        };
        Err(error.into())
    }

    #[cfg(test)]
    #[test]
    fn league_queue_preflight_defaults_to_disabled_and_requires_existing_goals() {
        let mut cfg = AppConfig::default();
        assert!(!cfg.steam_rotation_enabled);
        assert!(cfg.steam_rotation_manual_order);
        assert!(has_goal(&cfg, "intl").is_err());
        assert!(has_goal(&cfg, "intlladder").is_err());
        assert!(has_goal(&cfg, "intlweekly").is_ok());
        cfg.my_league.stop_after_key_matches = 1;
        cfg.ai_ladder.stop_at_division = 3;
        let mut stud_cfg = AppConfig::default();
        stud_cfg.stud_training.buy_outfield_count = 1;
        stud_cfg.stud_training.skill_card_count = 0;
        assert!(has_goal(&stud_cfg, "intlstud").is_err());
        stud_cfg.stud_training.skill_card_count = 2;
        assert!(has_goal(&stud_cfg, "intlstud").is_ok());
        stud_cfg.stud_training.extra.insert("BuyEnabled".into(), serde_json::json!(false));
        assert!(has_goal(&stud_cfg, "intlstudbuy").is_err());
        assert!(has_goal(&stud_cfg, "intlstud").is_err());
        assert!(has_goal(&stud_cfg, "intlstudtrain").is_ok());
        stud_cfg.stud_training.extra.insert("TrainEnabled".into(), serde_json::json!(false));
        assert!(has_goal(&stud_cfg, "intlstudtrain").is_err());
        assert!(has_goal(&cfg, "intl").is_ok());
        assert!(has_goal(&cfg, "intlladder").is_ok());
    }

    impl BotHost {
        pub(super) fn start_queue(&self, scenario: &str, resume: bool, stud_review: Option<&str>) -> Result<QueueView, String> {
            // Match write_config lock order; the saved plan cannot change under reservation.
            let _write = lock(&self.config_write);
            let cfg = self.load_config();
            let tasks = planned_tasks(&cfg, scenario).ok_or("任务队列已关闭")?;
            let switch_accounts = cfg.steam_rotation_enabled;
            if cfg.load_failed || cfg.dry_run {
                return Err("任务队列需要有效配置，且不能在影子模式运行".into());
            }
            validate_tasks(&tasks)?;
            let missing: Vec<_> = tasks
                .iter()
                .filter_map(|task| has_goal(&cfg, task).err())
                .collect();
            if !missing.is_empty() {
                return Err(format!("[自动换号/结束条件] {}", missing.join("；")));
            }
            let current = steam::active_user()?;
            let (ids, skipped_accounts) = if switch_accounts {
                let selected = steam::account_order(&cfg.steam_rotation_accounts)?;
                steam::validate_start_account_count(selected.len())?;
                let (mut ids, skipped) =
                    steam::retain_remembered(selected, &steam::remembered_ids()?);
                let skipped_accounts: Vec<String> =
                    skipped.into_iter().map(steam::steam_id64).collect();
                if let Err(message) = steam::validate_start_account_count(ids.len()) {
                    let mut st = lock(&self.state);
                    if st.rotation_owner.is_none() && !st.running && !st.starting {
                        st.rotation_view = QueueView {
                            phase: "failed",
                            message: message.clone(),
                            skipped_accounts,
                            ..QueueView::default()
                        };
                    }
                    return Err(message);
                }
                steam::prioritize_current(&mut ids, current);
                (ids, skipped_accounts)
            } else {
                (
                    vec![current.ok_or("请先登录 Steam，任务将只在当前账号运行")?],
                    Vec::new(),
                )
            };
            let mut saved = super::super::queue_progress::Progress::new(&cfg, &ids, &tasks);
            if resume {
                saved.restore(&self.data_dir, tasks.len())?;
                saved.validate_resume(&cfg, &ids, &tasks)?;
            }
            let canonical_ids: Vec<String> = ids.iter().map(|id| steam::steam_id64(*id)).collect();
            let token = Arc::new(AtomicBool::new(false));
            let (app, view) = {
                let mut st = lock(&self.state);
                if st.running
                    || st.starting
                    || st.stopping
                    || st.worker_live()
                    || st.updating
                    || st.rotation_owner.is_some()
                    || st.collection.as_ref().is_some_and(|r| r.is_running())
                {
                    return Err("请结束当前挂机、采集或更新后再开始队列".into());
                }
                // A workshop button is reviewed before the queue reservation;
                // bind its current account, requested mode and exact saved
                // config even when the old ledger is absent. Other entry
                // points review each verified account before its task starts.
                if super::super::commands::is_stud_mode(scenario) {
                    if let Some(mode) = tasks.iter().find(|mode| super::super::commands::is_stud_mode(mode)) {
                        if super::super::commands::configured_stud_mode(&cfg) != Some(mode.as_str()) {
                            return Err("工坊模式已变化，请重新核对后再启动".into());
                        }
                        let account = current.ok_or("无法确认已核对的工坊 Steam 账号")?;
                        if super::super::checkpoint::account() != Some(account) { return Err("Steam 账号已变化，请重新核对工坊".into()); }
                        let summary = v2_bot::scenarios::stud::guard_summary(self.data_dir(), account)?;
                        super::super::commands::verify_stud_admission(st.session_generation, mode,
                            super::super::commands::stud_config_key(&cfg), account, summary.as_ref(), stud_review, super::super::commands::StudAdmissionPolicy::ReviewedQueue)?;
                        if super::super::checkpoint::account() != Some(account) { return Err("Steam 账号已变化，请重新核对工坊".into()); }
                    }
                }
                let app = st.emitter.clone().ok_or("应用尚未就绪")?;
                if !resume { super::super::queue_progress::Progress::clear(&self.data_dir)?; }
                st.rotation_owner = Some(Arc::clone(&token));
                st.rotation_view = QueueView {
                    phase: "preparing",
                    message: if switch_accounts {
                        "正在准备第一个账号"
                    } else {
                        "正在准备当前账号的任务"
                    }
                    .into(),
                    account_order: canonical_ids.clone(),
                    skipped_accounts,
                    total_accounts: ids.len(),
                    total_tasks: tasks.len(),
                    ..QueueView::default()
                };
                (app, st.rotation_view.clone())
            };
            let spawned = thread::Builder::new()
                .name("steam-queue".into())
                .spawn(move || {
                    let host = app.state::<BotHost>();
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        host.run_queue(
                            current,
                            &ids,
                            &canonical_ids,
                            &tasks,
                            switch_accounts,
                            &cfg,
                            saved,
                            &token,
                        )
                    }))
                    .unwrap_or_else(|_| Err("队列后台异常退出".into()));
                    host.notify.session_stop();
                    let mut terminal_notice: Option<(crate::notifier::NotifyKind, &'static str, String)> = None;
                    {
                        let mut st = lock(&host.state);
                        if st
                            .rotation_owner
                            .as_ref()
                            .is_some_and(|x| Arc::ptr_eq(x, &token))
                        {
                            if let (Some(start), Some(task)) = (st.rotation_view.started.take(), st.rotation_view.task_id.clone()) {
                                st.rotation_view.task_seconds.insert(task, start.elapsed().as_secs());
                            }
                            st.rotation_owner = None;
                            st.rotation_game_account = None;
                            let (phase, message) = if !switch_accounts && token.load(Ordering::Acquire) {
                                ("stopped", "已停止当前账号的任务队列".to_string())
                            } else if token.load(Ordering::Acquire) {
                                (
                                    "stopped",
                                    format!(
                                        "队列收到停止请求：已完成 {} 个账号，已跳过 {} 个账号",
                                        st.rotation_view.completed_accounts.len(),
                                        st.rotation_view.skipped_accounts.len()
                                    ),
                                )
                            } else {
                                match result {
                                    Ok(()) if st.rotation_view.skipped_task_count > 0 => (
                                        "complete", format!("队列结束，完整完成 {} 个账号，跳过 {} 项任务、{} 个账号",
                                            st.rotation_view.completed_accounts.len(), st.rotation_view.skipped_task_count,
                                            st.rotation_view.skipped_accounts.len())),
                                    Ok(()) if !switch_accounts => {
                                        ("complete", "当前账号的任务已全部完成，挂机已停止".into())
                                    }
                                    Ok(()) if st.rotation_view.skipped_accounts.is_empty() => {
                                        ("complete", "所有账号的任务已完成，挂机已停止".into())
                                    }
                                    Ok(()) => (
                                        "complete",
                                        format_rotation_summary(
                                            &st.rotation_view.completed_accounts,
                                            &st.rotation_view.skipped_accounts,
                                            &st.rotation_view.login_unconfirmed_accounts,
                                        ),
                                    ),
                                    Err(e) => ("failed", format!("队列已停止：{e}")),
                                }
                            };
                            st.rotation_view.phase = phase;
                            st.rotation_view.message = message.clone();
                            if phase == "failed" {
                                st.note_error(format!("{} {message}", queue_prefix(switch_accounts)));
                                terminal_notice = Some((
                                    crate::notifier::NotifyKind::Error,
                                    "‼ 队列/换号异常停止",
                                    message,
                                ));
                            } else {
                                st.push_log("info", format!("{} {message}", queue_prefix(switch_accounts)));
                                let title = if phase == "complete" {
                                    completion_title(&st.rotation_view)
                                } else {
                                    "■ 队列/换号已停止"
                                };
                                terminal_notice = Some((
                                    crate::notifier::NotifyKind::Stop,
                                    title,
                                    message,
                                ));
                            }
                        }
                    }
                    if let Some((kind, title, message)) = terminal_notice {
                        let summary_body = {
                            let st = lock(&host.state);
                            format_queue_summary_lines(&st.rotation_view, &message)
                        };
                        let cfg = host.load_config();
                        host.notify.notify_with_config(&cfg, kind, title, &summary_body);
                    }
                });
            if let Err(e) = spawned {
                let mut st = lock(&self.state);
                st.rotation_owner = None;
                st.rotation_view.phase = "failed";
                st.rotation_view.message = format!("无法启动队列：{e}");
                return Err(st.rotation_view.message.clone());
            }
            Ok(view)
        }

        fn queue_message(&self, switch_accounts: bool, phase: &'static str, msg: &str) {
            let mut st = lock(&self.state);
            st.rotation_view.phase = phase;
            st.rotation_view.message = msg.into();
            st.push_log("info", format!("{} {msg}", queue_prefix(switch_accounts)));
        }

        #[allow(clippy::too_many_arguments)]
        fn run_queue(
            &self,
            mut current: Option<u32>,
            ids: &[u32],
            labels: &[String],
            tasks: &[String],
            switch_accounts: bool,
            cfg: &AppConfig,
            mut saved: super::super::queue_progress::Progress,
            cancel: &Arc<AtomicBool>,
        ) -> Result<(), String> {
            let initially_logged_in = current;
            for (idx, target) in ids.iter().copied().enumerate() {
                if cancel.load(Ordering::Acquire) {
                    return Ok(());
                }
                let completed = saved.completed(ids, target);
                let skipped = saved.skipped(ids, target);
                lock(&self.state).rotation_view.skipped_task_count += skipped.count_ones() as usize;
                if completed == tasks.len() {
                    if skipped == 0 { lock(&self.state).rotation_view.completed_accounts.push(labels[idx].clone()); }
                    continue;
                }
                // A known unusable entry can be skipped before closing anything.
                // A read error or a login as a different identity is still a hard stop.
                if switch_accounts && !steam::remembered_ids()?.contains(&target) {
                    let mut st = lock(&self.state);
                    skip_account(&mut st.rotation_view, &labels[idx], false);
                    st.push_log(
                        "warn",
                        format!(
                            "[Steam 换号] 第 {}/{} 个账号已跳过：Steam 不再记住该账号",
                            idx + 1,
                            ids.len()
                        ),
                    );
                    continue;
                }
                {
                    let mut st = lock(&self.state);
                    set_account(&mut st.rotation_view, &labels[idx]);
                    for (n, id) in tasks[..completed].iter().enumerate() {
                        if skipped & (1 << n) != 0 { st.rotation_view.skipped_tasks.push(id.clone()); }
                        else { st.rotation_view.completed_tasks.push(id.clone()); }
                    }
                    if completed > 0 {
                        st.push_log("info", format!("[队列续跑] 本账号已处理 {completed} 项，从下一项继续"));
                    }
                }
                let mut game_ready = false;
                if current != Some(target) {
                    if !switch_accounts {
                        return Err("当前 Steam 账号已变化，未启动任务".into());
                    }
                    self.queue_message(switch_accounts,
                        "switching",
                        &format!("正在切换到第 {}/{} 个账号", idx + 1, ids.len()),
                    );
                    match steam::switch_and_launch(current, target, cancel, |stage| {
                        self.queue_message(switch_accounts, "switching", stage)
                    })? {
                        steam::SwitchOutcome::GameStarted => game_ready = true,
                        steam::SwitchOutcome::LoginNotConfirmed => {
                            let mut st = lock(&self.state);
                            skip_account(&mut st.rotation_view, &labels[idx], true);
                            st.push_log(
                                "error",
                                format!(
                                "[Steam 换号] 第 {}/{} 个账号已跳过：未确认 Steam 登录，未启动游戏",
                                idx + 1, ids.len()
                            ),
                            );
                            current = None;
                            continue;
                        }
                    }
                }
                current = Some(target);
                let account = if switch_accounts {
                    format!("第 {}/{} 个账号", idx + 1, ids.len())
                } else {
                    "当前账号".into()
                };
                let mut task_idx = completed;
                while task_idx < tasks.len() {
                    if cancel.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    let initial_task = &tasks[task_idx];
                    let mut retries = 0;
                    let mut started = std::time::Instant::now();
                    let mut limits = super::super::find_module(initial_task).and_then(|m| m.resume_limits(cfg));
                    let mut title =
                        super::super::find_module(initial_task).map_or(initial_task.as_str(), |m| m.display_name);
                    let mut progress = format!(
                        "{account} · 第 {}/{} 项：{}",
                        task_idx + 1,
                        tasks.len(),
                        task_display_name(initial_task)
                    );
                    let skipped_task = 'attempt: loop {
                        if cancel.load(Ordering::Acquire) { return Ok(()); }
                        // An in-session handoff can advance task_idx before a retry.
                        let task = attempt_task(tasks, task_idx)?;
                        let seed = saved.partial(ids, target);
                        {
                            let mut st = lock(&self.state);
                            let v = &mut st.rotation_view;
                            v.task_id = Some(task.to_owned());
                            v.started = Some(started);
                            v.retry_count = retries;
                            v.seed = seed;
                            v.summary_base = (0, 0, 0);
                            v.upcoming_tasks = tasks[task_idx + 1..].to_vec();
                            v.seamless_completed.clear();
                            v.account_label = account.clone();
                            v.task_order = tasks.to_vec();
                            v.has_next = !v.upcoming_tasks.is_empty();
                            v.recoverable = false;
                        }
                        let launch = TaskLaunch {
                            single_account: !switch_accounts,
                            first_account: idx == 0 && initially_logged_in == Some(target),
                            after_switch: game_ready,
                            resumed: completed > 0,
                            handoff: task_idx > completed,
                            at_home: lock(&self.state).rotation_view.at_home,
                            retry: retries > 0,
                            partial: seed.0 > 0,
                        };
                        match launch.route() {
                            Route::Current(message) => {
                                self.queue_message(switch_accounts, "preparing", message);
                                steam::prepare_current_game(target, cancel)?;
                            }
                            Route::Restart(message) => {
                                self.queue_message(switch_accounts, "preparing", message);
                                steam::prepare_game(target, cancel)?;
                            }
                            Route::AlreadyStarted => {}
                        }
                        if steam::active_user()? != Some(target) {
                            return Err("账号核对失败，未启动下一项任务".into());
                        }
                        if cancel.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        self.queue_message(switch_accounts, "running", &progress);
                        lock(&self.state).rotation_game_account = Some(target);
                        let stud_key = tasks.iter().any(|mode| super::super::commands::is_stud_mode(mode))
                            .then(|| super::super::commands::stud_config_key(cfg));
                        self.start_impl(task, None, Some(cancel), false, None, stud_key)?;
                        loop {
                            // Keep disk writes and Steam queries outside the state lock.
                            let (seamless, sampled_status, finished, completed_ok) = {
                                let mut st = lock(&self.state);
                                let drained: Vec<String> =
                                    st.rotation_view.seamless_completed.drain(..).collect();
                                let terminal = !st.worker_live() && !st.starting && !st.stopping;
                                // Preserve the sample's task identity until after
                                // the completion events from this same poll are applied.
                                let sampled_status = st.task_status.counts_for(st.active_scenario.as_deref())
                                    .map(|_| st.task_status);
                                (
                                    drained,
                                    sampled_status,
                                    terminal,
                                    terminal && st.rotation_completed && st.last_error.is_none(),
                                )
                            };
                            for done_id in seamless {
                                match accept_completion(tasks, task_idx, &done_id) {
                                    Ok(true) => {}
                                    Ok(false) => continue,
                                    Err(reason) => { self.stop(); return Err(reason.into()); }
                                }
                                if steam::active_user().ok().flatten() != Some(target) {
                                    self.stop();
                                    return Err("完成时账号已变化，未更新队列断点".into());
                                }
                                task_idx += 1;
                                if let Err(e) = saved.record_then_ack(&self.data_dir, ids, target, task_idx, false,
                                    || acknowledge_queue_stud(&self.data_dir, target, &done_id, cfg)) {
                                    self.stop();
                                    return Err(e);
                                }
                                if let Some(next_task) = tasks.get(task_idx) {
                                    retries = 0; // Retry budget belongs to the newly active task.
                                    started = std::time::Instant::now();
                                    limits = super::super::find_module(next_task)
                                        .and_then(|m| m.resume_limits(cfg));
                                    title = super::super::find_module(next_task)
                                        .map_or(next_task.as_str(), |m| m.display_name);
                                    progress = format!(
                                        "{account} · 第 {}/{} 项：{}",
                                        task_idx + 1,
                                        tasks.len(),
                                        task_display_name(next_task)
                                    );
                                }
                            }
                            let matches = sampled_status.and_then(|sample|
                                sample.counts_for(tasks.get(task_idx).map(String::as_str)));
                            if let (Some((games, key)), Some(matches)) = (limits, matches) {
                                // Do not replace a valid checkpoint with a sample
                                // the explicit resume path would have to reject.
                                let reached = match super::super::queue_progress::reached(matches, (games, key)) {
                                    Ok(reached) => reached,
                                    Err(reason) => { self.stop(); return Err(reason); }
                                };
                                if matches != saved.partial(ids, target) {
                                    if steam::active_user().ok().flatten() != Some(target) {
                                        self.stop();
                                        return Err("账号变化，未写入场次断点".into());
                                    }
                                    if reached {
                                        lock(&self.state).push_log("info", "[任务接力] 场次已达标，等待结算并保存断点");
                                    }
                                    if let Err(e) = saved.save_matches(&self.data_dir, ids, target, task_idx, matches) {
                                        self.stop();
                                        return Err(format!("写入场次断点失败：{e}"));
                                    }
                                }
                            }
                            if cancel.load(Ordering::Acquire) && !completed_ok { return Ok(()); }
                            if finished {
                                let trailing: Vec<String> = lock(&self.state)
                                    .rotation_view
                                    .seamless_completed
                                    .drain(..)
                                    .collect();
                                let mut task_advanced = false;
                                for done_id in trailing {
                                    match accept_completion(tasks, task_idx, &done_id) {
                                        Ok(true) => {}
                                        Ok(false) => continue,
                                        Err(reason) => { self.stop(); return Err(reason.into()); }
                                    }
                                    if steam::active_user()? != Some(target) {
                                        return Err("完成时账号已变化，未更新队列断点".into());
                                    }
                                    task_idx += 1;
                                    task_advanced = true;
                                    saved.record_then_ack(&self.data_dir, ids, target, task_idx, false,
                                        || acknowledge_queue_stud(&self.data_dir, target, &done_id, cfg))?;
                                }
                                if task_idx >= tasks.len() {
                                    break 'attempt false;
                                }
                                let active_task = &tasks[task_idx];
                                let matches = if task_advanced {
                                    started = std::time::Instant::now();
                                    title = super::super::find_module(active_task)
                                        .map_or(active_task.as_str(), |m| m.display_name);
                                    limits = super::super::find_module(active_task)
                                        .and_then(|m| m.resume_limits(cfg));
                                    retries = 0;
                                    progress = format!(
                                        "{account} · 第 {}/{} 项：{}",
                                        task_idx + 1,
                                        tasks.len(),
                                        task_display_name(active_task)
                                    );
                                    None
                                } else {
                                    matches
                                };
                                let mut st = lock(&self.state);
                                if st.running {
                                    st.transition(SessionEvent::Finished);
                                    return Err(format!("{title} 后台提前退出，未记为完成"));
                                }
                                if st.rotation_completed && st.last_error.is_none() { break 'attempt false; }
                                let reason = st.last_error.as_ref().or(st.stop_reason.as_ref()).cloned().unwrap_or_default();
                                let at_limit = limits.zip(matches).is_some_and(|((games, keys), m)| {
                                    (games > 0 && m.0 >= games as u32)
                                        || (keys > 0 && m.1 >= keys as u32)
                                });
                                let allowed = !at_limit && st.rotation_view.recoverable && st.last_error.is_none();
                                match recover(cfg.queue_failure_policy, active_task, allowed, retries) {
                                    QueueFailurePolicy::Stop => return Err(format!("{title} 未正常完成：{reason}")),
                                    QueueFailurePolicy::Skip => {
                                        st.push_log("warn", format!("[任务接力] 跳过 {progress}：{reason}"));
                                        break 'attempt true;
                                    }
                                    QueueFailurePolicy::Retry => {
                                        retries += 1;
                                        st.push_log("warn", format!("[任务接力] 重试 {retries}/3 · {progress}：{reason}"));
                                        drop(st);
                                        self.notify.session_stop();
                                        if steam::active_user()? != Some(target) { return Err("账号变化，取消重试".into()); }
                                        continue 'attempt;
                                    }
                                }
                            }
                            thread::sleep(Duration::from_millis(250));
                        }
                    };
                    self.notify.session_stop();
                    if task_idx >= tasks.len() {
                        break;
                    }
                    let finished_task = &tasks[task_idx];
                    if steam::active_user()? != Some(target) {
                        return Err("完成时账号已变化，未更新队列断点".into());
                    }
                    task_idx += 1;
                    saved.record_then_ack(&self.data_dir, ids, target, task_idx, skipped_task,
                        || acknowledge_queue_stud(&self.data_dir, target, finished_task, cfg))?;
                    let mut st = lock(&self.state);
                    let (matches_done, key_matches, maxed_count) = summary_counts(
                        &st.rotation_view, (st.matches_done, st.key_matches, st.maxed_count),
                    );
                    let note = st.last_error.clone().or_else(|| st.stop_reason.clone());
                    st.rotation_view.previous_task = Some(serde_json::json!({
                        "task": finished_task, "page": st.last_screen, "action": st.last_action,
                        "reason": st.stop_reason, "inputs": st.diagnostic_telemetry.recent_inputs,
                    }));
                    let view = &mut st.rotation_view;
                    view.started = None;
                    let duration_secs = started.elapsed().as_secs();
                    view.task_seconds.insert(finished_task.clone(), duration_secs);
                    let account_id = view.account_id.clone().unwrap_or_default();
                    let account_label = if view.account_label.is_empty() {
                        account_id.clone()
                    } else {
                        view.account_label.clone()
                    };
                    view.task_summaries.push(QueueTaskSummary {
                        account_id,
                        account_label,
                        task_id: finished_task.clone(),
                        task_name: task_display_name(finished_task).to_owned(),
                        outcome: if skipped_task { "skipped" } else { "completed" },
                        duration_secs,
                        matches_done,
                        key_matches,
                        maxed_count,
                        retries,
                        note: if skipped_task { note } else { None },
                    });
                    if skipped_task {
                        view.skipped_tasks.push(finished_task.clone());
                        view.skipped_task_count += 1;
                    } else {
                        task_finished(view, finished_task);
                        st.push_log("info", format!("[任务接力] {progress}已完成"));
                    }
                }
            }
            super::super::queue_progress::Progress::clear(&self.data_dir)?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_accepts_only_the_current_task_and_ignores_completed_ids() {
        let tasks = ["intlweekly", "intl", "intlladder"].map(str::to_owned);
        assert_eq!(accept_completion(&tasks, 1, "intl"), Ok(true));
        assert_eq!(accept_completion(&tasks, 1, "intlweekly"), Ok(false));
        assert_eq!(accept_completion(&tasks, 3, "intlladder"), Ok(false));
        assert!(accept_completion(&tasks, 1, "intlladder").is_err());
        assert!(accept_completion(&tasks, 1, "unknown").is_err());
        assert!(accept_completion(&tasks, 4, "intl").is_err());
    }

    #[test]
    fn handoff_retry_uses_current_task_and_cannot_wrap_to_first() {
        let tasks = vec!["intlweekly".to_string(), "intl".to_string(), "intlladder".to_string()];
        for (index, expected) in ["intlweekly", "intl", "intlladder"].into_iter().enumerate() {
            let task = attempt_task(&tasks, index).unwrap();
            assert_eq!(task, expected);
            assert!(matches!(recover(QueueFailurePolicy::Retry, task, true, 0), QueueFailurePolicy::Retry));
            assert!(matches!(recover(QueueFailurePolicy::Retry, task, true, 3), QueueFailurePolicy::Stop));
        }
        assert!(attempt_task(&tasks, tasks.len()).is_err());
    }

    #[test]
    fn single_account_never_closes_game_or_labels_as_rotation() {
        assert_eq!(queue_prefix(false), "[任务接力]");
        for mask in 0..16 {
            let plan = TaskLaunch { single_account: true, retry: mask & 1 != 0, partial: mask & 2 != 0,
                resumed: mask & 4 != 0, handoff: mask & 8 != 0, ..Default::default() };
            assert!(matches!(plan.route(), Route::Current(_)));
        }
    }

    #[test]
    fn queue_launches_reuse_only_verified_boundaries() {
        for switched in [false, true] {
            let mut plan = TaskLaunch { first_account: !switched, after_switch: switched, ..Default::default() };
            assert_eq!(matches!(plan.route(), Route::AlreadyStarted), switched);
            plan.handoff = true;
            assert!(matches!(plan.route(), Route::Current(_)));
            plan.at_home = true;
            assert!(matches!(plan.route(), Route::Current(_)));
            plan.partial = true;
            assert!(matches!(plan.route(), Route::Restart(_)));
            plan.partial = false;
            plan.retry = true;
            assert!(matches!(plan.route(), Route::Restart(_)));
            plan.retry = false;
            plan.handoff = false;
            plan.resumed = true;
            assert_eq!(matches!(plan.route(), Route::Restart(_)), !switched);
        }
    }

    #[test]
    fn queue_recovery_requires_explicit_safe_failure_and_caps_retries() {
        use QueueFailurePolicy::*;
        assert_eq!(AppConfig::default().queue_failure_policy, Stop);
        let cfg = AppConfig::from_json(r#"{"QueueFailurePolicy":"retry"}"#).unwrap();
        assert_eq!(cfg.queue_failure_policy, Retry);
        assert!(AppConfig::from_json(r#"{"QueueFailurePolicy":"unknown"}"#).is_err());
        for policy in [Stop, Retry, Skip] {
            assert_eq!(recover(policy, "intlweekly", false, 0), Stop);
            assert_eq!(recover(policy, "intlstudbuy", true, 0), Stop);
            assert_eq!(recover(policy, "intlstudtrain", true, 0), Stop);
            assert_eq!(recover(policy, "intlstud", true, 0), Stop);
            assert_eq!(recover(policy, "intl", true, 2), policy);
        }
        assert_eq!(recover(Retry, "intlladder", true, 3), Stop);
        let mut v = QueueView { total_tasks: 2, skipped_task_count: 1, ..Default::default() };
        set_account(&mut v, "A");
        v.skipped_tasks.push("intl".into());
        task_finished(&mut v, "intlweekly");
        assert!(v.completed_accounts.is_empty());
        assert!(completion_title(&v).contains("部分"));
    }

    #[test]
    fn terminal_title_distinguishes_skips_from_success() {
        let mut view = QueueView::default();
        view.completed_accounts.push("a".into());
        assert_eq!(completion_title(&view), "■ 队列/换号已完成");
        skip_account(&mut view, "b", true);
        assert!(completion_title(&view).contains("部分完成"));
        view.completed_accounts.clear();
        assert!(completion_title(&view).contains("均已跳过"));
    }

    #[test]
    fn login_skip_removes_only_that_account_and_preserves_the_next_one() {
        let mut view = QueueView {
            account_order: ["a", "b", "c"].into_iter().map(str::to_owned).collect(),
            completed_accounts: vec!["a".to_owned()],
            total_accounts: 3,
            ..QueueView::default()
        };
        set_account(&mut view, "b");
        skip_account(&mut view, "b", true);
        assert_eq!(view.account_order, ["a", "c"]);
        assert_eq!(view.completed_accounts, ["a"]);
        assert_eq!(view.login_unconfirmed_accounts, ["b"]);
        assert_eq!(view.skipped_accounts, ["b"]);
        assert_eq!(view.total_accounts, 2);
        assert_eq!(view.account_id, None);
        let summary = format_rotation_summary(
            &view.completed_accounts,
            &view.skipped_accounts,
            &view.login_unconfirmed_accounts,
        );
        assert!(summary.contains("完成 1 个账号"));
        assert!(summary.contains("跳过 1 个账号（b）"));
        assert!(summary.contains("登录未确认/超时（b）"));
    }

    #[test]
    fn card_completion_waits_for_all_selected_tasks() {
        let mut view = QueueView {
            total_tasks: 2,
            ..QueueView::default()
        };
        set_account(&mut view, "one");
        task_finished(&mut view, "intlweekly");
        assert!(view.completed_accounts.is_empty());
        task_finished(&mut view, "intl");
        set_account(&mut view, "two");
        assert_eq!(view.completed_accounts, ["one"]);
        assert!(view.completed_tasks.is_empty());
        task_finished(&mut view, "intlweekly");
        assert_eq!(view.completed_accounts, ["one"]);
        task_finished(&mut view, "intl");
        assert_eq!(view.completed_accounts, ["one", "two"]);
    }

    #[test]
    fn task_and_account_switches_are_independent() {
        let mut cfg =
            AppConfig::from_json(r#"{"SteamRotationTasks":["intlweekly","intl"]}"#).unwrap();
        assert!(!cfg.task_queue_enabled);
        assert_eq!(planned_tasks(&cfg, "intlladder"), None);
        cfg.steam_rotation_enabled = true;
        assert_eq!(planned_tasks(&cfg, "intlstudbuy").unwrap(), ["intlstudbuy"]);
        cfg.task_queue_enabled = true;
        assert_eq!(
            planned_tasks(&cfg, "intlladder").unwrap(),
            ["intlweekly", "intl"]
        );
        cfg.steam_rotation_enabled = false;
        assert_eq!(
            planned_tasks(&cfg, "intlladder").unwrap(),
            ["intlweekly", "intl"]
        );
        let restored = AppConfig::from_json(&cfg.to_json_pretty().unwrap()).unwrap();
        assert!(restored.task_queue_enabled);
        assert_eq!(restored.steam_rotation_tasks, ["intlweekly", "intl"]);
    }

    #[test]
    fn parser_rejects_repeated_cards_and_unknown_modes() {
        let list = |values: &[&str]| values.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(validate_tasks(&list(&["intlweekly", "intl", "intlstudtrain"])).is_ok());
        assert!(validate_tasks(&list(&["intlweekly", "intlstud"])).is_ok());
        assert!(validate_tasks(&list(&["intlstudbuy", "intlstudtrain"])).is_err());
        assert!(validate_tasks(&list(&["intlstud", "intlstudtrain"])).is_err());
        assert!(validate_tasks(&list(&["intlstud", "intlstudbuy"])).is_err());
        assert!(validate_tasks(&list(&["custom"])).is_err());
        for id in ["intlswaptest", "intlmanualsample"] {
            assert!(validate_tasks(&list(&[id])).is_err());
        }
        let mut view = QueueView { total_tasks: 2, ..Default::default() };
        set_account(&mut view, "1");
        for task in ["intl", "intl", "intlweekly", "intlweekly"] {
            task_finished(&mut view, task);
        }
        assert_eq!(view.completed_tasks, ["intl", "intlweekly"]);
        assert_eq!(view.completed_accounts, ["1"]);
        assert!(validate_tasks(&[]).is_err());
    }

    #[test]
    fn on_seamless_handoff_updates_view_progress_and_upcoming_tasks() {
        let mut view = QueueView {
            total_tasks: 3,
            total_accounts: 1,
            started: Some(std::time::Instant::now()),
            account_label: "当前账号".into(),
            task_order: vec!["intlweekly".into(), "intl".into(), "intlstudtrain".into()],
            upcoming_tasks: vec!["intl".into(), "intlstudtrain".into()],
            has_next: true,
            ..Default::default()
        };
        set_account(&mut view, "acct1");
        view.account_label = "当前账号".into();
        view.task_order = vec!["intlweekly".into(), "intl".into(), "intlstudtrain".into()];
        view.upcoming_tasks = vec!["intl".into(), "intlstudtrain".into()];
        view.has_next = true;
        view.started = Some(std::time::Instant::now());
        view.task_id = Some("intlweekly".into());

        assert!(on_seamless_handoff(&mut view, "intlweekly", "intlstudtrain", (2, 0, 0)).is_err());
        assert!(on_seamless_handoff(&mut view, "intl", "intlstudtrain", (2, 0, 0)).is_err());
        assert!(view.task_summaries.is_empty() && view.seamless_completed.is_empty());
        let log1 = on_seamless_handoff(&mut view, "intlweekly", "intl", (2, 0, 0)).unwrap().unwrap();
        assert!(log1.contains("无缝衔接"));
        assert_eq!(on_seamless_handoff(&mut view, "intlweekly", "intl", (99, 1, 1)), Ok(None));
        assert_eq!(view.task_summaries.len(), 1);
        assert_eq!(view.completed_tasks, ["intlweekly"]);
        assert_eq!(view.seamless_completed.iter().cloned().collect::<Vec<_>>(), ["intlweekly"]);
        assert_eq!(view.task_id.as_deref(), Some("intl"));
        assert_eq!(view.upcoming_tasks, ["intlstudtrain"]);
        assert!(view.has_next);
        assert!(view.task_seconds.contains_key("intlweekly"));
        assert!(view.message.contains("第 2/3 项"));

        let log2 = on_seamless_handoff(&mut view, "intl", "intlstudtrain", (10, 2, 1)).unwrap().unwrap();
        assert!(log2.contains("无缝衔接"));
        assert_eq!(view.task_summaries[0].matches_done, 2);
        assert_eq!(view.task_summaries[1].matches_done, 8);
        assert_eq!(view.task_summaries[1].key_matches, 2);
        assert_eq!(summary_counts(&view, (10, 2, 2)), (0, 0, 1));
        assert_eq!(view.completed_tasks, ["intlweekly", "intl"]);
        assert_eq!(view.task_id.as_deref(), Some("intlstudtrain"));
        assert!(view.upcoming_tasks.is_empty());
        assert!(!view.has_next);
        assert!(view.task_seconds.contains_key("intl"));
        assert!(view.message.contains("第 3/3 项"));
        set_account(&mut view, "acct2");
        assert_eq!(summary_counts(&view, (3, 1, 0)), (3, 1, 0));
    }

    #[test]
    fn recovery_boundaries_prevent_accidental_switch_restart_and_cross_task_bleed() {
        // Single-account mode stays on current game without restarting or switching.
        let single = TaskLaunch { single_account: true, ..Default::default() };
        assert!(matches!(single.route(), Route::Current(_)));

        // Normal completion handoff keeps current game even without being at home.
        let handoff = TaskLaunch { handoff: true, at_home: false, ..Default::default() };
        assert!(matches!(handoff.route(), Route::Current(_)));

        // Out-of-order / cross-task completion IDs are rejected; duplicates are ignored.
        let tasks = vec!["intlweekly".to_string(), "intl".to_string(), "intlstudtrain".to_string()];
        assert_eq!(accept_completion(&tasks, 1, "intl"), Ok(true));
        assert_eq!(accept_completion(&tasks, 1, "intlweekly"), Ok(false));
        assert!(accept_completion(&tasks, 1, "intlstudtrain").is_err());
        assert!(accept_completion(&tasks, 1, "intlladder").is_err());

        // Recovery policy stops on unverified account, non-retryable stud task, or retry cap.
        assert_eq!(recover(QueueFailurePolicy::Retry, "intl", false, 0), QueueFailurePolicy::Stop);
        assert_eq!(recover(QueueFailurePolicy::Retry, "intlstudtrain", true, 0), QueueFailurePolicy::Stop);
        assert_eq!(recover(QueueFailurePolicy::Retry, "intlstudbuy", true, 0), QueueFailurePolicy::Stop);
        assert_eq!(recover(QueueFailurePolicy::Retry, "intl", true, 3), QueueFailurePolicy::Stop);
        assert_eq!(recover(QueueFailurePolicy::Retry, "intl", true, 2), QueueFailurePolicy::Retry);
    }
}
