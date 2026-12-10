//! Explicit queue entry point, separate from regular single-task starts.
use super::{lock, run_blocking, BotHost};
use serde::Serialize;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, State};

#[derive(Clone, Default, Serialize)]
pub(crate) struct QueueView {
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
pub(crate) fn steam_queue_status(host: State<'_, BotHost>) -> QueueView {
    lock(&host.state).rotation_view.clone()
}

#[tauri::command]
pub(crate) async fn steam_queue_save(
    app: AppHandle,
    enabled: Option<bool>,
    accounts: Option<Vec<String>>,
    tasks: Option<Vec<String>>,
    manual_order: Option<bool>,
) -> Result<QueueView, String> {
    run_blocking(app, move |host| {
        let mut patch = serde_json::json!({});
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
                crate::steam_rotation::validate_saved_account_count(accounts.len())?;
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
) -> Result<super::BotStatus, String> {
    if host.load_config().steam_rotation_enabled {
        #[cfg(windows)]
        {
            host.start_queue()?;
            return Ok(host.status());
        }
        #[cfg(not(windows))]
        return Err("Steam 自动换号仅支持 Windows".into());
    }
    host.start(scenario)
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

fn task_key(task: &str) -> Option<&'static str> {
    Some(match task {
        "intl" => "intl",
        "intlweekly" => "intlweekly",
        "intlladder" => "intlladder",
        "intlstudbuy" | "intlstudtrain" => "stud",
        _ => return None,
    })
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
    view.account_id = Some(account_id.to_owned());
    view.task_id = None;
    view.completed_tasks.clear();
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

#[cfg(any(windows, test))]
fn task_finished(view: &mut QueueView, task: &str) {
    view.completed_tasks.push(task.to_owned());
    if view.completed_tasks.len() == view.total_tasks {
        if let Some(account) = view.account_id.as_ref() {
            view.completed_accounts.push(account.clone());
        }
    }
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
    use v2_core::config::AppConfig;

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
                if cfg.stud_training.buy_outfield_count > 0
                    || cfg.stud_training.buy_goalkeeper_count > 0 =>
            {
                return Ok(())
            }
            "intlstudtrain"
                if cfg.stud_training.skill_card_all || cfg.stud_training.skill_card_count > 0 =>
            {
                return Ok(())
            }
            "intl" => "请在「我的联赛」设置要完成的场次或关键场次",
            "intlladder" => "请在「AI 天梯联赛」设置场次、目标组别或实力评分",
            "intlstudbuy" => "请在「种马培训」设置要购买的数量",
            "intlstudtrain" => "请在「种马培训」设置训练卡数量或选择全部",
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
        assert!(has_goal(&cfg, "intl").is_ok());
        assert!(has_goal(&cfg, "intlladder").is_ok());
    }

    impl BotHost {
        pub(super) fn start_queue(&self) -> Result<QueueView, String> {
            // Match write_config lock order; the saved plan cannot change under reservation.
            let _write = lock(&self.config_write);
            let cfg = self.load_config();
            if !cfg.steam_rotation_enabled {
                return Err("请先开启自动换号总开关".into());
            }
            if cfg.load_failed || cfg.dry_run {
                return Err("自动换号需要有效配置，且不能在影子模式运行".into());
            }
            validate_tasks(&cfg.steam_rotation_tasks)?;
            let missing: Vec<_> = cfg
                .steam_rotation_tasks
                .iter()
                .filter_map(|task| has_goal(&cfg, task).err())
                .collect();
            if !missing.is_empty() {
                return Err(format!("[自动换号/结束条件] {}", missing.join("；")));
            }
            let selected = if cfg.steam_rotation_accounts.trim().is_empty() {
                Vec::new()
            } else {
                steam::account_order(&cfg.steam_rotation_accounts)?
            };
            let (mut ids, skipped) = steam::retain_remembered(selected, &steam::remembered_ids()?);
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
            let current = steam::active_user()?;
            if let Some(current) = current {
                steam::prioritize_current(&mut ids, cfg.steam_rotation_manual_order, current);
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
                let app = st.emitter.clone().ok_or("应用尚未就绪")?;
                st.rotation_owner = Some(Arc::clone(&token));
                st.rotation_view = QueueView {
                    phase: "preparing",
                    message: "正在准备第一个账号".into(),
                    account_order: canonical_ids.clone(),
                    skipped_accounts,
                    total_accounts: ids.len(),
                    total_tasks: cfg.steam_rotation_tasks.len(),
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
                            &cfg.steam_rotation_tasks,
                            &token,
                        )
                    }))
                    .unwrap_or_else(|_| Err("队列后台异常退出".into()));
                    host.notify.session_stop();
                    let mut st = lock(&host.state);
                    if st
                        .rotation_owner
                        .as_ref()
                        .is_some_and(|x| Arc::ptr_eq(x, &token))
                    {
                        st.rotation_owner = None;
                        st.rotation_game_account = None;
                        let (phase, message) = if token.load(Ordering::Acquire) {
                            ("stopped", "队列已停止，已完成的账号仍保留".to_owned())
                        } else {
                            match result {
                                Ok(()) if st.rotation_view.skipped_accounts.is_empty() => {
                                    ("complete", "所有账号的任务已完成，挂机已停止".into())
                                }
                                Ok(()) => (
                                    "complete",
                                    format!(
                                        "挂机已停止：完成 {} 个账号，跳过 {} 个不可运行的账号。",
                                        st.rotation_view.completed_accounts.len(),
                                        st.rotation_view.skipped_accounts.len()
                                    ),
                                ),
                                Err(e) => ("failed", format!("队列已停止：{e}")),
                            }
                        };
                        st.rotation_view.phase = phase;
                        st.rotation_view.message = message.clone();
                        if phase == "failed" {
                            st.note_error(format!("[Steam 换号] {message}"));
                        } else {
                            st.push_log("info", format!("[Steam 换号] {message}"));
                        }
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

        fn queue_message(&self, phase: &'static str, msg: &str) {
            let mut st = lock(&self.state);
            st.rotation_view.phase = phase;
            st.rotation_view.message = msg.into();
            st.push_log("info", format!("[Steam 换号] {msg}"));
        }

        fn run_queue(
            &self,
            mut current: Option<u32>,
            ids: &[u32],
            labels: &[String],
            tasks: &[String],
            cancel: &Arc<AtomicBool>,
        ) -> Result<(), String> {
            for (idx, target) in ids.iter().copied().enumerate() {
                if cancel.load(Ordering::Acquire) {
                    return Ok(());
                }
                // A known unusable entry can be skipped before closing anything.
                // A read error or a login as a different identity is still a hard stop.
                if !steam::remembered_ids()?.contains(&target) {
                    let mut st = lock(&self.state);
                    skip_account(&mut st.rotation_view, &labels[idx], false);
                    st.push_log(
                        "warn",
                        "[Steam 换号] 跳过一个 Steam 不再记住的账号，继续后续队列",
                    );
                    continue;
                }
                set_account(&mut lock(&self.state).rotation_view, &labels[idx]);
                let mut game_ready = false;
                if current != Some(target) {
                    self.queue_message("switching", &format!("正在切换到第 {} 个账号", idx + 1));
                    match steam::switch_and_launch(current, target, cancel, |stage| {
                        self.queue_message("switching", stage)
                    })? {
                        steam::SwitchOutcome::GameStarted => game_ready = true,
                        steam::SwitchOutcome::LoginNotConfirmed => {
                            let mut st = lock(&self.state);
                            skip_account(&mut st.rotation_view, &labels[idx], true);
                            st.push_log("error", format!(
                                "[Steam 换号] 第 {} 个账号未确认登录（可能需要 Steam Guard 或重新登录），已跳过；未启动游戏",
                                idx + 1
                            ));
                            current = None;
                            continue;
                        }
                    }
                }
                current = Some(target);
                for (task_idx, task) in tasks.iter().enumerate() {
                    if cancel.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    lock(&self.state).rotation_view.task_id = Some(task.clone());
                    if !game_ready || task_idx > 0 {
                        self.queue_message(
                            "preparing",
                            if task_idx > 0 {
                                "上一项已完成，正常重开游戏以从干净页面启动下一项"
                            } else {
                                "正在核对 Steam 账号和游戏窗口"
                            },
                        );
                        steam::prepare_game(target, task_idx > 0, cancel)?;
                    }
                    if steam::active_user()? != Some(target) {
                        return Err("账号核对失败，未启动下一项任务".into());
                    }
                    if cancel.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    let title =
                        super::super::find_module(task).map_or(task.as_str(), |m| m.display_name);
                    self.queue_message("running", &format!("第 {} 个账号 · {title}", idx + 1));
                    lock(&self.state).rotation_game_account = Some(target);
                    self.start_impl(task, None, Some(cancel))?;
                    loop {
                        if cancel.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        {
                            let mut st = lock(&self.state);
                            if cancel.load(Ordering::Acquire) {
                                return Ok(());
                            }
                            if !st.worker_live() && !st.starting && !st.stopping {
                                if st.running {
                                    st.running = false;
                                    return Err(format!("{title} 后台提前退出，未记为完成"));
                                }
                                if !st.rotation_completed || st.last_error.is_some() {
                                    let reason = st.last_error.as_ref().or(st.stop_reason.as_ref());
                                    return Err(format!(
                                        "{title} 未正常完成{}",
                                        reason.map(|r| format!("：{r}")).unwrap_or_default()
                                    ));
                                }
                                task_finished(&mut st.rotation_view, task);
                                break;
                            }
                        }
                        thread::sleep(Duration::from_millis(250));
                    }
                    self.notify.session_stop();
                }
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn parser_rejects_repeated_cards_and_unknown_modes() {
        let list = |values: &[&str]| values.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(validate_tasks(&list(&["intlweekly", "intl", "intlstudtrain"])).is_ok());
        assert!(validate_tasks(&list(&["intlstudbuy", "intlstudtrain"])).is_err());
        assert!(validate_tasks(&list(&["custom"])).is_err());
        assert!(validate_tasks(&[]).is_err());
    }
}
