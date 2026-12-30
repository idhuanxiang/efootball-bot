use super::*;

#[tauri::command(rename_all = "snake_case")]
pub fn list_modules() -> Vec<ModuleDto> {
    MODULES
        .iter()
        .map(|m| ModuleDto {
            id: m.id,
            display_name: m.display_name,
            summary: m.summary,
            handoff_eligible: m.handoff_eligible,
        })
        .collect()
}

/// 启动指定场景；id 不在注册表返回 `Err`；已在跑返回当前状态。
///
/// 这几个命令改成 async + `spawn_blocking`：同步命令跑在窗口消息线程上，
/// Start, stop and scenario switching still run on the blocking pool;
/// pause/resume/step only enqueue a request for the worker.
/// G29：启动成功且 `monitor.enabled` 时自动起 LAN 监控服务（失败只记日志，不挡启动）。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_start(app: AppHandle, scenario_id: String, resume_checkpoint: Option<bool>, resume_queue: Option<bool>, stud_start_token: Option<String>) -> Result<BotStatus, String> {
    run_blocking(app, move |host| {
        let status = if resume_checkpoint == Some(true) {
            host.start_impl(&scenario_id, None, None, true, stud_start_token.as_deref(), None)?
        } else {
            rotation::start_from_button(host, &scenario_id, resume_queue.unwrap_or(false), stud_start_token.as_deref())?
        };
        if status.running {
            if let Err(e) = host.ensure_lan_server() {
                // 未启用 LAN 时 `ensure_lan_server` 返回 Err 是正常情况，不记日志。
                if !e.contains("未启用") {
                    file_log::write("warn", &format!("LAN 监控自动启动失败：{e}"));
                }
            }
        }
        Ok(status)
    })
    .await?
}

/// Summary bound to the current account, pending ledger and session. An
/// opaque process-local token prevents stale confirmation after account or task
/// switching, while keeping the account ID out of the frontend.
#[derive(serde::Serialize)]
pub struct StudGuardReviewSummary {
    #[serde(flatten)]
    summary: v2_bot::scenarios::stud::StudGuardSummary,
    review_token: String,
}

pub(super) type StudConfigKey = (i32, i32, bool, i32, bool);

pub(super) fn is_stud_mode(mode: &str) -> bool {
    matches!(mode, "intlstud" | "intlstudbuy" | "intlstudtrain")
}

pub(super) fn stud_config_key(cfg: &AppConfig) -> StudConfigKey {
    let c = &cfg.stud_training;
    (c.buy_goalkeeper_count, c.buy_outfield_count, c.train_goalkeepers, c.skill_card_count, c.skill_card_all)
}

/// Exactly the same legacy-mode inference as the workshop controls. A
/// concurrent enable/disable change cannot silently reuse an old mode token.
pub(super) fn configured_stud_mode(cfg: &AppConfig) -> Option<&'static str> {
    let c = &cfg.stud_training;
    let saved = cfg.steam_rotation_tasks.iter().find(|id| is_stud_mode(id));
    let buy = c.buy_enabled.or_else(|| c.extra.get("BuyEnabled").and_then(serde_json::Value::as_bool))
        .unwrap_or_else(|| saved.map_or(c.buy_goalkeeper_count.saturating_add(c.buy_outfield_count) > 0, |id| id != "intlstudtrain"));
    let train = c.train_enabled.or_else(|| c.extra.get("TrainEnabled").and_then(serde_json::Value::as_bool))
        .unwrap_or_else(|| saved.map_or(c.skill_card_all || c.skill_card_count > 0, |id| id != "intlstudbuy"));
    match (buy, train) {
        (true, true) => Some("intlstud"),
        (true, false) => Some("intlstudbuy"),
        (false, true) => Some("intlstudtrain"),
        _ => None,
    }
}

fn opaque_stud_token(value: impl std::hash::Hash) -> String {
    use std::hash::BuildHasher;
    static KEY: std::sync::OnceLock<std::collections::hash_map::RandomState> = std::sync::OnceLock::new();
    let key = KEY.get_or_init(std::collections::hash_map::RandomState::new);
    format!("{:016x}", key.hash_one(value))
}

fn stud_ledger_key(summary: &v2_bot::scenarios::stud::StudGuardSummary) -> impl std::hash::Hash + '_ {
    (&summary.mode, summary.config, summary.training, summary.completed, summary.pending,
        summary.gk_left, summary.outfield_left, summary.train_remaining, summary.trained)
}

fn stud_review_token(account: u32, generation: u64, summary: &v2_bot::scenarios::stud::StudGuardSummary) -> String {
    opaque_stud_token(("ledger", account, generation, stud_ledger_key(summary)))
}

fn stud_start_token(account: u32, generation: u64, mode: &str, config: StudConfigKey,
    summary: Option<&v2_bot::scenarios::stud::StudGuardSummary>) -> String
{
    // Account is represented even when there is no record. Two different
    // no-ledger accounts must never share a start review.
    opaque_stud_token(("start", account, generation, mode, config, summary.map(stud_ledger_key)))
}

#[derive(serde::Serialize)]
pub struct StudGuardStartReview {
    summary: Option<StudGuardReviewSummary>,
    start_token: String,
}

#[derive(Clone, Copy)]
pub(super) enum StudAdmissionPolicy {
    ReviewedManual,
    ReviewedQueue,
    VerifiedQueue,
}
pub(super) fn verify_stud_admission(
    generation: u64, mode: &str, key: StudConfigKey, account: u32,
    summary: Option<&v2_bot::scenarios::stud::StudGuardSummary>,
    review_token: Option<&str>, policy: StudAdmissionPolicy,
) -> Result<(), String> {
    if !matches!(policy, StudAdmissionPolicy::VerifiedQueue) && review_token != Some(stud_start_token(account, generation, mode, key, summary).as_str()) {
        return Err("工坊账号、配置、会话或批次记录已变化，请重新核对后再启动".into());
    }
    if let Some(summary) = summary {
        if summary.pending.is_some() {
            return Err("存在未决工坊交易，请先在停止状态下人工核账".into());
        }
        if summary.mode != mode || summary.config != key {
            return Err("当前工坊配置或模式与旧批次不同，请恢复原配置或明确结束旧批次".into());
        }
        if summary.completed && matches!(policy, StudAdmissionPolicy::ReviewedManual) {
            return Err("旧工坊批次已完成；如需重新执行，请先明确结束旧批次".into());
        }
    }
    Ok(())
}

/// The state mutex serializes read/check/write with session admission and
/// queue changes. Neither review action sends input or touches game state.
fn stud_review_stopped(st: &HostState) -> Result<(), String> {
    if st.running || st.starting || st.stopping || st.updating || st.rotation_owner.is_some()
        || st.worker.as_ref().is_some_and(|w| !w.is_finished())
        || st.collection.as_ref().is_some_and(|c| c.is_running())
    {
        return Err("请先停止挂机、换号或采集，再人工核对工坊交易".into());
    }
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn stud_guard_summary(app: AppHandle, mode: String, config: StudConfigKey) -> Result<StudGuardStartReview, String> {
    run_blocking(app, move |host| {
        let st = lock(&host.state);
        stud_review_stopped(&st)?;
        if !is_stud_mode(&mode) { return Err("未知工坊模式".into()); }
        let account = checkpoint::account().ok_or("无法确认当前 Steam 账号")?;
        let summary = v2_bot::scenarios::stud::guard_summary(host.data_dir(), account)?;
        let start_token = stud_start_token(account, st.session_generation, &mode, config, summary.as_ref());
        if checkpoint::account() != Some(account) {
            return Err("Steam 账号已变化，请重新核对".into());
        }
        Ok(StudGuardStartReview {
            summary: summary.map(|summary| {
                let review_token = stud_review_token(account, st.session_generation, &summary);
                StudGuardReviewSummary { summary, review_token }
            }),
            start_token,
        })
    }).await?
}

fn stud_guard_review(host: &BotHost, review_token: &str, confirmed: Option<bool>) -> Result<crate::tools::OkMessage, String> {
    let mut st = lock(&host.state);
    stud_review_stopped(&st)?;
    let account = checkpoint::account().ok_or("无法确认当前 Steam 账号")?;
    let summary = v2_bot::scenarios::stud::guard_summary(host.data_dir(), account)?.ok_or("工坊交易记录已变化，请重新核对")?;
    if stud_review_token(account, st.session_generation, &summary) != review_token
        || checkpoint::account() != Some(account)
    {
        return Err("账号、会话或交易记录已变化，请重新读取并核对".into());
    }
    let message = match confirmed {
        Some(value) => {
            v2_bot::scenarios::stud::reconcile_guard(host.data_dir(), account, value)?;
            if value { "已人工核对交易完成，仅更新本地剩余计数" } else { "已人工核对交易未完成，仅清除未决标记" }
        }
        None => {
            v2_bot::scenarios::stud::discard_reconciled_guard(host.data_dir(), account)?;
            "已丢弃已核对的旧批次，下次按当前配置开启新批次"
        }
    };
    st.push_log("info", message);
    Ok(crate::tools::OkMessage { ok: true, message: message.into() })
}

#[tauri::command(rename_all = "snake_case")]
pub async fn stud_guard_reconcile(app: AppHandle, confirmed: bool, review_token: String) -> Result<crate::tools::OkMessage, String> {
    run_blocking(app, move |host| stud_guard_review(host, &review_token, Some(confirmed))).await?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn stud_guard_discard(app: AppHandle, review_token: String) -> Result<crate::tools::OkMessage, String> {
    run_blocking(app, move |host| stud_guard_review(host, &review_token, None)).await?
}

#[test]
fn stud_review_token_rejects_stale_account_session_and_pending_state() {
    let mut summary = v2_bot::scenarios::stud::StudGuardSummary {
        mode:"intlstudbuy".into(), config:(1,0,false,0,false), training:false, completed:false, pending:Some("buy_gk"), gk_left:1, outfield_left:0, train_remaining:0, trained:0
    };
    let token = stud_review_token(1, 9, &summary);
    assert_eq!(token, stud_review_token(1, 9, &summary));
    assert_ne!(token, stud_review_token(2, 9, &summary));
    assert_ne!(token, stud_review_token(1, 10, &summary));
    summary.pending = None;
    assert_ne!(token, stud_review_token(1, 9, &summary));
}

#[test]
fn stud_start_review_rejects_changed_account_no_ledger_mode_config_or_generation() {
    use StudAdmissionPolicy::*;
    let key = (1, 2, false, 3, false);
    let mode = "intlstud";
    let token = stud_start_token(7, 12, mode, key, None);
    let check = |account, generation, mode, key| verify_stud_admission(
        generation, mode, key, account, None, Some(&token), ReviewedManual);
    assert!(check(7, 12, mode, key).is_ok());
    assert!(check(8, 12, mode, key).is_err());
    assert!(check(7, 13, mode, key).is_err());
    assert!(check(7, 12, "intlstudbuy", key).is_err());
    assert!(check(7, 12, mode, (1, 3, false, 3, false)).is_err());
    assert!(verify_stud_admission(12, mode, key, 7, None, None, ReviewedManual).is_err());
}

#[test]
fn stud_start_review_requires_same_partial_batch_and_completed_manual_discard() {
    use StudAdmissionPolicy::*;
    let key = (1, 2, false, 3, false);
    let mode = "intlstud";
    let mut summary = v2_bot::scenarios::stud::StudGuardSummary { mode:mode.into(), config:key,
        training:true, completed:false, pending:None, gk_left:0, outfield_left:0, train_remaining:2, trained:1 };
    let check = |r: &v2_bot::scenarios::stud::StudGuardSummary, policy| {
        let token = stud_start_token(7,12,mode,key,Some(r));
        verify_stud_admission(12,mode,key,7,Some(r),Some(&token),policy)
    };
    assert!(check(&summary,ReviewedManual).is_ok());
    let token = stud_start_token(7,12,mode,key,Some(&summary));
    summary.trained = 2;
    summary.train_remaining = 1;
    assert!(verify_stud_admission(12,mode,key,7,Some(&summary),Some(&token),ReviewedManual).is_err());
    summary.pending = Some("train");
    for policy in [ReviewedManual, ReviewedQueue, VerifiedQueue] { assert!(check(&summary,policy).is_err()); }
    summary.pending = None;
    summary.config.3 = 4;
    assert!(check(&summary,ReviewedManual).is_err());
    summary.config = key;
    summary.completed = true;
    summary.train_remaining = 0;
    summary.trained = 3;
    assert!(check(&summary,ReviewedManual).is_err());
    assert!(check(&summary,ReviewedQueue).is_ok());
    assert!(verify_stud_admission(12,mode,key,7,Some(&summary),None,VerifiedQueue).is_ok());
    assert!(verify_stud_admission(12,mode,key,7,None,Some(&token),ReviewedManual).is_err());
    let discarded = stud_start_token(7,12,mode,key,None);
    assert!(verify_stud_admission(12,mode,key,7,None,Some(&discarded),ReviewedManual).is_ok());
    assert!(verify_stud_admission(12,mode,key,7,Some(&summary),Some(&discarded),ReviewedManual).is_err());
}

#[test]
fn stud_config_mode_reports_explicit_and_legacy_mode_changes() {
    let mut cfg = AppConfig::default();
    cfg.steam_rotation_tasks.clear();
    assert_eq!(configured_stud_mode(&cfg),Some("intlstudbuy"));
    cfg.stud_training.skill_card_count = 3;
    assert_eq!(configured_stud_mode(&cfg),Some("intlstud"));
    cfg.stud_training.buy_enabled = Some(false);
    assert_eq!(configured_stud_mode(&cfg),Some("intlstudtrain"));
    cfg.stud_training.train_enabled = Some(false);
    assert_eq!(configured_stud_mode(&cfg),None);
    cfg.stud_training.buy_enabled = None;
    cfg.stud_training.train_enabled = None;
    cfg.steam_rotation_tasks.push("intlstudtrain".into());
    assert_eq!(configured_stud_mode(&cfg),Some("intlstudtrain"));
}

#[test]
fn stud_start_review_blocks_unreviewed_real_host_start_and_running_queue_review() {
    // The process-wide file logger is shared by the other host tests.
    // Initialize it through the ordinary host before using an isolated config.
    let _logger_host = BotHost::new();
    let dir = std::env::temp_dir().join(format!("efb-stud-admission-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(&dir).unwrap();
    let mut cfg = AppConfig {
        file_log_enabled: true,
        auto_launch_game: false, // A negative admission test must never launch the real game.
        dry_run: false, steam_rotation_enabled: false, task_queue_enabled: false,
        ..Default::default()
    };
    cfg.steam_rotation_tasks.clear();
    cfg.stud_training.buy_enabled = Some(true);
    cfg.stud_training.train_enabled = Some(false);
    cfg.save_to(&config_path(&dir)).unwrap();
    let host = BotHost::with_data_dir(dir.clone());
    let result = host.start("intlstudbuy");
    if result.is_ok() { host.stop(); }
    assert!(result.unwrap_err().contains("核对"));
    {
        let st = lock(&host.state);
        assert!(!st.running && !st.starting && st.worker.is_none());
        assert!(stud_review_stopped(&st).is_ok());
    }
    {
        let mut st = lock(&host.state);
        st.rotation_owner = Some(Arc::new(AtomicBool::new(false)));
        assert!(stud_review_stopped(&st).is_err());
        st.rotation_owner = None;
        st.transition(SessionEvent::Begin);
        assert!(stud_review_stopped(&st).is_err());
        st.transition(SessionEvent::StartFailed);
        assert!(stud_review_stopped(&st).is_ok());
    }
    // Test did not attach a production journal, start a worker or touch game input.
    drop(host);
    let _ = fs::remove_file(config_path(&dir));
    let _ = fs::remove_dir(&dir);
}

/// The running engine belongs to the worker; queue one request for the match
/// shown in the latest published status. Never lock the idle engine from IPC.
pub(super) fn request_finish_current_inner(state: &Arc<Mutex<HostState>>) -> Result<BotStatus, String> {
    {
        let mut st = lock(state);
        if !st.running || st.starting || st.stopping || st.stop.load(Ordering::Acquire)
            || st.paused || st.pending_pause == Some(true) || st.pending_scenario.is_some()
        {
            return Err("仅在比赛中可使用，暂停或停止时请先恢复".into());
        }
        if !st.finish_current_pending {
            let Some(id) = st.current_match_id.clone() else {
                return Err("没有可继续完成的当前比赛".into());
            };
            st.finish_current_pending = true;
            st.finish_current_request = Some(id);
            st.push_log("info", "已提交本场结束后停止请求，等待工作线程确认");
        }
    }
    Ok(status_snapshot(state))
}

/// Only the worker applies this, before the next game action or before publishing
/// a terminal result. A request for an old match must never arm a newer one.
pub(super) fn apply_pending_finish_current(engine: &mut BotEngine, state: &Arc<Mutex<HostState>>) {
    let mut st = lock(state);
    if st.stop.load(Ordering::Acquire) { return; }
    let Some(id) = st.finish_current_request.take() else { return; };
    if engine.request_finish_current_match_for(&id) {
        st.push_log("info", "已确认：本场结束后停止挂机，不再开赛或换号");
    } else {
        st.finish_current_pending = false;
        st.push_log("warn", "本场停止请求已失效：当前比赛已变化或不支持此操作");
    }
}

/// Finish the match without turning it into task completion or advancing the queue.
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_finish_current_match(app: AppHandle) -> Result<BotStatus, String> {
    run_blocking(app, |host| request_finish_current_inner(&host.state)).await?
}

/// 停止挂机。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_stop(app: AppHandle) -> Result<BotStatus, String> {
    run_blocking(app, BotHost::stop).await
}

/// 取消达标后待执行的关机/睡眠倒计时。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_cancel_power_action(app: AppHandle) -> Result<BotStatus, String> {
    run_blocking(app, BotHost::cancel_power_action).await
}

/// 暂停挂机。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_pause(app: AppHandle) -> Result<BotStatus, String> {
    run_blocking(app, BotHost::pause).await
}

/// 从暂停恢复。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_resume(app: AppHandle) -> Result<BotStatus, String> {
    run_blocking(app, BotHost::resume).await
}

/// 暂停中单步执行一拍。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_step_once(app: AppHandle) -> Result<BotStatus, String> {
    run_blocking(app, BotHost::step_once).await
}

/// 切换当前场景；id 不在注册表或尚未启动返回 `Err`。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_switch_scenario(app: AppHandle, scenario_id: String) -> Result<BotStatus, String> {
    run_blocking(app, move |host| host.switch_scenario(&scenario_id)).await?
}

/// `spawn_blocking` 的 Join 结果 → `Result<T, String>`（P1-7：阻塞任务 panic
/// 也要变成 `Err`，让前端 `invoke()` 收到 reject，而不是 async 命令的
/// future 直接 panic 导致调用永久挂起）。
pub(super) async fn join_blocking<T>(handle: tauri::async_runtime::JoinHandle<T>) -> Result<T, String> {
    handle
        .await
        .map_err(|e| format!("阻塞任务失败：{e}"))
}

/// 在阻塞线程池里跑一段要等锁/等线程的宿主操作，避免挡住 webview 的消息循环。
/// P1-7：返回 `Result`——阻塞任务 panic 时返回 `Err`（前端收到 reject），
/// 不再 `.expect` 让 future 直接 panic 导致 `invoke()` 永久挂起。
pub(crate) async fn run_blocking<T, F>(app: AppHandle, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&BotHost) -> T + Send + 'static,
{
    join_blocking(tauri::async_runtime::spawn_blocking(move || {
        let host = app.state::<BotHost>();
        f(host.inner())
    }))
    .await
}

/// 当前挂机状态。
#[tauri::command(rename_all = "snake_case")]
pub async fn bot_status(app: AppHandle) -> Result<BotStatus, String> {
    run_blocking(app, BotHost::status).await
}

/// 每日统计（B1：`days` 区间天数省略时默认 7，`mode` 模式 id 省略时
/// 默认全模式；文件缺失或损坏返回全零区间，不报错）。
/// async：每次调用都读盘 + 解析 `daily-stats-v2.json`，放阻塞线程池，
/// 不占 UI 线程（前端首页每 5s 轮询一次）。
#[tauri::command(rename_all = "snake_case")]
pub async fn get_daily_stats(
    app: AppHandle,
    days: Option<u32>,
    mode: Option<String>,
) -> Result<DailyStatsDto, String> {
    let days = days.unwrap_or(7) as usize;
    let mode = mode.unwrap_or_default();
    run_blocking(app, move |host| host.daily_stats(days, &mode)).await
}

/// 配置原样 JSON（`AppConfig` PascalCase）。
/// async：每次调用都读盘 + 解析 `config.json`，放阻塞线程池。
#[tauri::command(rename_all = "snake_case")]
pub async fn get_config(app: AppHandle) -> Result<serde_json::Value, String> {
    run_blocking(app, BotHost::config_json).await
}

/// 只改右栏宽度：与整份 `set_config` 分开，避免拖动宽度时把别处正在
/// 编辑的配置一起写回去。前端拖完调用，写盘前仍从磁盘读最新配置。
#[tauri::command(rename_all = "snake_case")]
pub async fn set_right_panel_width(
    app: AppHandle,
    width: f64,
) -> Result<crate::tools::OkMessage, String> {
    let width = width.clamp(280.0, 520.0);
    run_blocking(app, move |host| {
        let _write = lock(&host.config_write);
        let path = config_path(&host.data_dir);
        let mut cfg = AppConfig::load_from(&path, false)
            .map_err(|e| format!("读配置失败：{e}"))?;
        cfg.appearance.right_panel_width = width;
        cfg.save_to(&path)
            .map_err(|e| format!("写回配置失败：{e}"))?;
        host.log("info", format!("右栏宽度已保存：{width:.0}"));
        Ok(crate::tools::OkMessage {
            ok: true,
            message: format!("右栏宽度已保存：{width:.0}"),
        })
    })
    .await?
}

/// Configuration file IO runs on the blocking pool. Hot application never
/// waits for a worker that is processing native capture or inference.
#[tauri::command(rename_all = "snake_case")]
pub async fn set_config(
    app: AppHandle,
    config: serde_json::Value,
    patch: Option<bool>,
) -> Result<SetConfigResult, String> {
    // Glass：World/Backdrop 变了要切窗口材质（Glass→Acrylic，Fluent→Mica），
    // 否则卡片换了世界、窗口底纹还停在旧材质。先读旧外观，保存成功后再比对。
    #[cfg(target_os = "windows")]
    let old_appearance = app.state::<BotHost>().load_config().appearance;
    let result = run_blocking(app.clone(), move |host| {
        if patch.unwrap_or(false) {
            host.write_config(config, true)
        } else {
            host.save_config(config)
        }
    }).await?;
    #[cfg(target_os = "windows")]
    if result.is_ok() {
        let new_appearance = app.state::<BotHost>().load_config().appearance;
        if old_appearance.world != new_appearance.world
            || old_appearance.backdrop != new_appearance.backdrop
        {
            if let Some(window) = app.get_webview_window("main") {
                crate::apply_appearance_vibrancy(
                    &window,
                    &new_appearance.world,
                    &new_appearance.backdrop,
                );
            }
        }
    }
    result
}

/// G30：预览帧（帧环里的最新 1 帧 PNG，base64；无帧返回 Err）。
#[tauri::command(rename_all = "snake_case")]
pub async fn preview_frame(app: AppHandle) -> Result<PreviewFrameDto, String> {
    let host = app.state::<BotHost>();
    let app = app.clone();
    host.preview_frame_read.run(move || app.state::<BotHost>().preview_frame()).await?
}

/// 条件取帧：帧时间戳与前端带来的一致时返回 `None`，不编码、不传大对象。
#[tauri::command(rename_all = "snake_case")]
pub async fn preview_frame_if_new(
    app: AppHandle,
    last_at: Option<String>,
) -> Result<Option<PreviewFrameDto>, String> {
    let host = app.state::<BotHost>();
    let app = app.clone();
    host.preview_frame_read.run(move || {
        app.state::<BotHost>().preview_frame_if_new(last_at.as_deref())
    }).await
}

/// 独立预览：开启（不依赖挂机会话；会话在跑时复用会话帧环，只回提示）。
#[tauri::command(rename_all = "snake_case")]
pub async fn preview_start(app: AppHandle) -> Result<String, String> {
    run_blocking(app, BotHost::preview_start).await?
}

/// 独立预览：停止。
#[tauri::command(rename_all = "snake_case")]
pub async fn preview_stop(app: AppHandle) -> Result<(), String> {
    run_blocking(app, BotHost::preview_stop).await?
}

/// 独立预览：状态（在跑/最近错误/有无帧/黑帧/陈旧；面板分态显示的依据）。
#[tauri::command(rename_all = "snake_case")]
pub async fn preview_status(app: AppHandle) -> Result<PreviewStatusDto, String> {
    let host = app.state::<BotHost>();
    let app = app.clone();
    host.preview_status_read.run(move || app.state::<BotHost>().preview_status()).await
}

/// G36：满级换人一次性测试（启动 `intlswaptest` 模块；未注册返回 Err）。
/// async：`start` 要等引擎锁（与 `bot_start` 同理），不能跑在 UI 线程上。
#[tauri::command(rename_all = "snake_case")]
pub async fn test_swap(app: AppHandle) -> Result<BotStatus, String> {
    run_blocking(app, move |host| host.start("intlswaptest")).await?
}

/// G29：启动 LAN 监控服务（已在跑时返回当前地址）。
#[tauri::command(rename_all = "snake_case")]
pub async fn lan_start(app: AppHandle) -> Result<String, String> {
    run_blocking(app, BotHost::ensure_lan_server).await?
}

/// G29：停止 LAN 监控服务。
#[tauri::command(rename_all = "snake_case")]
pub async fn lan_stop(app: AppHandle) -> Result<(), String> {
    run_blocking(app, BotHost::stop_lan_server).await?
}

/// G29：LAN 监控服务状态。
#[tauri::command(rename_all = "snake_case")]
pub async fn lan_status(app: AppHandle) -> Result<LanStatus, String> {
    run_blocking(app, BotHost::lan_status).await
}

/// 运行日志（环形缓冲倒序取 `limit` 条，最新在前）。
#[tauri::command(rename_all = "snake_case")]
pub async fn get_logs(app: AppHandle, limit: usize) -> Result<Vec<LogEntry>, String> {
    run_blocking(app, move |host| host.logs(limit)).await
}

#[tauri::command]
pub fn rerun_inference_calibration(host: State<'_, BotHost>) -> Result<(), String> {
    host.recalibrate()
}

/// 打开外部词典覆盖文件（不存在时自动生成空模板）。
#[tauri::command(rename_all = "snake_case")]
pub fn lexicon_overrides_open(host: State<'_, BotHost>) -> Result<crate::tools::OkMessage, String> {
    let path = ensure_lexicon_override_template(&host.data_dir)?;
    let display = path.display().to_string();
    crate::tools::open_path(display.clone(), false)?;
    Ok(crate::tools::OkMessage {
        ok: true,
        message: format!("已打开词典覆盖文件：{display}"),
    })
}

/// 立即重载外部词典覆盖规则（无需重启）。
#[tauri::command(rename_all = "snake_case")]
pub fn lexicon_overrides_reload(host: State<'_, BotHost>) -> Result<crate::tools::OkMessage, String> {
    let count = v2_bot::ocr_norm::load_lexicon_overrides(&host.data_dir)?;
    let msg = if count == 0 {
        "词典覆盖规则已重载（当前 0 条，仅使用内置词典）".to_string()
    } else {
        format!("已重载外部词典覆盖规则：{count} 条")
    };
    host.log("info", format!("[词典] {msg}"));
    Ok(crate::tools::OkMessage {
        ok: true,
        message: msg,
    })
}

/// 从远端仓库拉取最新词典覆盖补丁，校验通过后原子替换本地文件并立即热重载。
#[tauri::command(rename_all = "snake_case")]
pub async fn lexicon_overrides_sync(app: AppHandle) -> Result<crate::tools::OkMessage, String> {
    run_blocking(app, move |host| {
        let urls = lexicon_sync_urls();
        let (count, _used_url, changed) = sync_lexicon_overrides_from_urls(&host.data_dir, &urls)?;
        let (_c, version, _updated_at) = v2_bot::ocr_norm::lexicon_override_meta();
        let ver_tag = if version > 0 { format!("v{version}，") } else { String::new() };
        let msg = if !changed {
            format!("已是最新词典补丁（{ver_tag}当前 {count} 条）")
        } else if count == 0 {
            "在线词典补丁已同步（当前 0 条，仅使用内置词典）".to_string()
        } else {
            format!("已同步并重载在线词典补丁：{count} 条")
        };
        host.log("info", format!("[词典] {msg}"));
        Ok(crate::tools::OkMessage {
            ok: true,
            message: msg,
        })
    })
    .await?
}

/// 清空外部词典覆盖文件并恢复仅使用内置词典。
#[tauri::command(rename_all = "snake_case")]
pub fn lexicon_overrides_reset(host: State<'_, BotHost>) -> Result<crate::tools::OkMessage, String> {
    v2_bot::ocr_norm::reset_lexicon_overrides(&host.data_dir)?;
    let msg = "已恢复默认内置词典（外部覆盖已清空）".to_string();
    host.log("info", format!("[词典] {msg}"));
    Ok(crate::tools::OkMessage {
        ok: true,
        message: msg,
    })
}

/// 返回当前生效的外部词典覆盖规则条数、版本元数据与预览列表。
#[tauri::command(rename_all = "snake_case")]
pub fn lexicon_overrides_status() -> LexiconOverrideStatus {
    let (count, version, updated_at) = v2_bot::ocr_norm::lexicon_override_meta();
    LexiconOverrideStatus {
        count,
        version,
        updated_at,
        preview: v2_bot::ocr_norm::lexicon_override_preview(20),
    }
}

/// 导出脱敏后的配置 JSON（清除 WebhookUrl 与 LAN 监控 Token）。
#[tauri::command(rename_all = "snake_case")]
pub async fn config_export_file(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let dialog_app = app.clone();
    run_blocking(app, move |host| {
        let mut dialog = dialog_app.dialog().file()
            .set_title("导出脱敏配置")
            .set_file_name("efootball-bot-config-sanitized.json")
            .add_filter("JSON", &["json"]);
        if let Some(window) = dialog_app.get_webview_window("main") {
            dialog = dialog.set_parent(&window);
        }
        let Some(file) = dialog.blocking_save_file() else {
            return Ok(None);
        };
        let path = file.into_path().map_err(|e| format!("无效的导出路径：{e}"))?;
        let raw = serde_json::to_string_pretty(&host.config_json())
            .map_err(|e| format!("序列化配置失败：{e}"))?;
        lexicon_io::write_config_export(&host.data_dir, &path, &raw)?;
        Ok(Some(format!("配置已导出：{}", path.display())))
    })
    .await?
}

/// 只读取用户在原生窗口中选择的配置，取消不会触发导入或覆盖。
#[tauri::command(rename_all = "snake_case")]
pub async fn config_pick_import_file(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    tauri::async_runtime::spawn_blocking(move || {
        let mut dialog = app.dialog().file()
            .set_title("导入配置")
            .add_filter("JSON", &["json"]);
        if let Some(window) = app.get_webview_window("main") {
            dialog = dialog.set_parent(&window);
        }
        let Some(file) = dialog.blocking_pick_file() else {
            return Ok(None);
        };
        let path = file.into_path().map_err(|e| format!("无效的导入路径：{e}"))?;
        lexicon_io::read_config_transfer_file(&path).map(Some)
    })
    .await
    .map_err(|e| format!("选择配置文件失败：{e}"))?
}

/// 导入配置 JSON（先校验 schema，自动备份旧配置并保留本机私密字段）。
#[tauri::command(rename_all = "snake_case")]
pub async fn config_import(app: AppHandle, raw_json: String) -> Result<crate::tools::OkMessage, String> {
    run_blocking(app, move |host| {
        let _write = lock(&host.config_write);
        let msg = import_config_json(&host.data_dir, &raw_json)?;
        host.log("info", format!("[配置] {msg}"));
        Ok(crate::tools::OkMessage {
            ok: true,
            message: msg,
        })
    })
    .await?
}
