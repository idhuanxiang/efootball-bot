use super::*;

pub(super) fn should_refuse_missing_game(
    auto_launch_game: bool,
    in_rotation: bool,
    dry_run: bool,
    has_game_window: bool,
    game_process_running: bool,
) -> bool {
    !auto_launch_game && !in_rotation && !dry_run && !has_game_window && !game_process_running
}

/// Dedicated collector has a read-only engine guard and zero workshop
/// quotas. Keep it isolated from production ledger even on completion.
fn bind_workshop_session_guard(
    scenario: &mut dyn v2_bot::Scenario, dir: &Path,
    account_reader: Arc<dyn Fn() -> Option<u32> + Send + Sync>,
    key: commands::StudConfigKey, read_only_collection: bool,
) {
    if !read_only_collection {
        scenario.configure_stud_guard(dir.to_path_buf(), account_reader);
        scenario.bind_stud_start_config(key);
    }
}

#[test]
fn stud_read_only_collection_does_not_attach_production_ledger_or_request_debit() {
    use std::sync::atomic::AtomicUsize;
    let root = std::env::temp_dir().join(format!("efb-stud-collection-isolation-{}-{}",std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let journal = root.join("stud-journal");
    fs::create_dir_all(&journal).unwrap();
    let record = journal.join("123.json");
    let prior = serde_json::json!({
        "version":1,"account":123,"mode":"intlstudbuy","config":[1,2,false,3,false],
        "training":false,"gk_left":1,"outfield_left":2,"train_remaining":3,
        "trained":0,"pending":"BuyGk","completed":false,
    }).to_string();
    fs::write(&record,&prior).unwrap();
    assert!(v2_bot::scenarios::stud::guard_summary(&root,123).unwrap().is_some());
    let mut real = AppConfig::default();
    real.stud_training.buy_goalkeeper_count = 1;
    real.stud_training.buy_outfield_count = 2;
    real.stud_training.skill_card_count = 3;
    real.stud_training.skill_card_all = true;
    let cfg = collection::session_config(real);
    let key = commands::stud_config_key(&cfg);
    assert_eq!((key.0,key.1,key.3,key.4),(0,0,0,false));
    let reads = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&reads);
    let reader: Arc<dyn Fn() -> Option<u32> + Send + Sync> = Arc::new(move || {
        count.fetch_add(1,Ordering::Relaxed); Some(123)
    });
    for mode in ["intlstudbuy","intlstudtrain"] {
        let mut scenario = all_scenarios().into_iter().find(|s| s.id()==mode).unwrap();
        bind_workshop_session_guard(scenario.as_mut(),&root,Arc::clone(&reader),key,true);
        for _ in 0..2 {
            scenario.step(&v2_bot::Observation::default(),&cfg);
            assert!(!scenario.stud_debit_requested());
        }
    }
    assert_eq!(reads.load(Ordering::Relaxed),0);
    assert_eq!(fs::read_to_string(&record).unwrap(),prior);
    // Control: real-mode registration attaches the ledger and detects the
    // unresolved transaction instead of using the zeroed collection config.
    let mut direct = all_scenarios().into_iter().find(|s|s.id()=="intlstudbuy").unwrap();
    bind_workshop_session_guard(direct.as_mut(),&root,reader,key,false);
    direct.step(&v2_bot::Observation::default(),&cfg);
    assert!(reads.load(Ordering::Relaxed)>0);
    assert!(direct.should_stop());
    assert!(!direct.stud_debit_requested());
    assert_eq!(fs::read_to_string(&record).unwrap(),prior);
    fs::remove_file(record).unwrap();
    fs::remove_dir(journal).unwrap();
    fs::remove_dir(root).unwrap();
}

impl BotHost {
    /// Serialize manual recovery with session admission and terminal cleanup
    /// without holding `self.state` across blocking Win32/sleep/I/O calls.
    pub(crate) fn rescue_window_checked(&self) -> Result<crate::tools::OkMessage, String> {
        {
            let mut st = lock(&self.state);
            if st.running || st.starting || st.stopping || st.updating || st.rescuing || st.rotation_owner.is_some()
                || st.worker.as_ref().is_some_and(|w| !w.is_finished())
            {
                return Err("任务正在运行、启动、停止或换号，请结束后恢复窗口".into());
            }
            st.rescuing = true;
        }
        struct RescueGuard<'a>(&'a Mutex<HostState>);
        impl Drop for RescueGuard<'_> {
            fn drop(&mut self) {
                lock(self.0).rescuing = false;
            }
        }
        let _guard = RescueGuard(&self.state);
        let result = crate::tools::rescue_game_window_inner(self.data_dir(), false);
        let mut st = lock(&self.state);
        match &result {
            Ok(msg) => st.push_log("info", msg.message.clone()),
            Err(e) => st.note_error(format!("手动恢复窗口失败：{e}")),
        }
        result
    }

    /// 启动：读 `data/config.json`（损坏时 `load_from` 已改名 `.bad` 留档，
    /// 本次用默认配置继续跑，不把启动挡死）→ 注册全部场景 →
    /// `set_active(scenario_id)` → `reset_session` → 起后台线程。
    /// 已在跑时返回当前状态，不重启。
    ///
    /// N2：check→spawn 在同一把 `state` 锁内用 `starting` 标志原子化——
    /// 两次并发 `start` 只有第一次能置起 `starting` 并继续，第二
    /// 次直接返回当前状态，不会起两个 worker 线程跑同一个 engine。
    pub fn start(&self, scenario_id: &str) -> Result<BotStatus, String> {
        self.start_impl(scenario_id, None, None, false, None, None)
    }

    #[cfg(target_os = "windows")]
    pub(super) fn start_collecting(
        &self,
        scenario_id: &str,
        run: Arc<collection::Collector>,
    ) -> Result<BotStatus, String> {
        self.start_impl(scenario_id, Some(run), None, false, None, None)
    }

    pub(super) fn start_impl(
        &self,
        scenario_id: &str,
        run: Option<Arc<collection::Collector>>,
        rotation_owner: Option<&Arc<AtomicBool>>,
        resume: bool,
        stud_review: Option<&str>,
        queue_stud_key: Option<commands::StudConfigKey>,
    ) -> Result<BotStatus, String> {
        if find_module(scenario_id).is_none() {
            return Err(format!("未注册的场景 id：{scenario_id}"));
        }
        // Hold the same write/reservation lock order as config writes. The
        // reviewed on-disk snapshot is also the exact engine startup config.
        let config_write = lock(&self.config_write);
        let cfg = if commands::is_stud_mode(scenario_id) {
            let loaded = AppConfig::load_from(&config_path(self.data_dir()), false)
                .map_err(|_| "工坊配置读取失败，请核对后重新启动")?;
            if loaded.load_failed { return Err("工坊配置无法核实，请重新保存".into()); }
            loaded
        } else { self.load_config() };
        let (stop, stud_account) = {
            let mut st = lock(&self.state);
            if st.updating {
                return Err("正在安装更新，暂不能启动挂机".to_string());
            }
            match (st.rotation_owner.as_ref(), rotation_owner) {
                (None, None) => (),
                (Some(owned), Some(token))
                    if Arc::ptr_eq(owned, token) && !token.load(Ordering::Acquire) => (),
                _ => return Err("Steam 自动换号正在运行或已取消".into()),
            }
            let owner = st.collection.as_ref().filter(|r| r.is_running());
            match (owner, run.as_ref()) {
                (None, None) => (),
                (Some(owner), Some(run)) if Arc::ptr_eq(owner, run) && !run.is_cancelled() => (),
                _ => return Err("全流程采集正在运行或已取消。".to_string()),
            }
            if st.running || st.starting || st.stopping {
                // 注意：先放锁再调 `status()`（它也要拿 `state` 锁）。
                drop(st);
                return Ok(self.status());
            }
            // 回收上一轮残留的已结束 worker；还在退出的直接报错，不并行起两个线程。
            if let Some(handle) = st.worker.take() {
                if handle.is_finished() {
                    // N3：不要静默丢弃 join 错误——线程 panic 过就记一条日志。
                    if let Err(e) = handle.join() {
                        let msg = format!("上一后台线程以 panic 结束：{}", panic_payload(&e));
                        st.push_log("error", msg);
                    }
                } else {
                    st.worker = Some(handle);
                    return Err("上一后台线程仍在退出，请稍后再试".to_string());
                }
            }
            let previous_generation = st.session_generation;
            let queue = st.rotation_owner.is_some();
            if queue_stud_key.is_some_and(|key| key != commands::stud_config_key(&cfg)) {
                return Err("队列工坊配置已变化，请停止并核对后重新开始".into());
            }
            #[cfg(windows)]
            let bound_account = if queue { st.rotation_game_account } else if commands::is_stud_mode(scenario_id) {
                checkpoint::account()
            } else { None };
            #[cfg(not(windows))]
            let bound_account = None;
            if commands::is_stud_mode(scenario_id) && !cfg.dry_run && run.is_none() {
                let validate = || -> Result<(), String> {
                    if !queue && stud_review.is_none() {
                        return Err("请先在技巧工坊页面核对当前账号及批次后重新启动".into());
                    }
                    if commands::configured_stud_mode(&cfg) != Some(scenario_id) {
                        return Err("工坊模式已变化，请重新核对后再启动".into());
                    }
                    let account = bound_account.ok_or("无法确认当前工坊 Steam 账号")?;
                    if checkpoint::account() != Some(account) { return Err("Steam 账号已变化，未启动工坊".into()); }
                    let summary = v2_bot::scenarios::stud::guard_summary(self.data_dir(), account)?;
                    commands::verify_stud_admission(previous_generation, scenario_id,
                        commands::stud_config_key(&cfg), account, summary.as_ref(), stud_review,
                        if queue { commands::StudAdmissionPolicy::VerifiedQueue } else { commands::StudAdmissionPolicy::ReviewedManual })?;
                    if checkpoint::account() != Some(account) { return Err("Steam 账号已变化，未启动工坊".into()); }
                    Ok(())
                };
                if let Err(message) = validate() {
                    st.transition(SessionEvent::Begin);
                    st.note_start_refusal(message.clone());
                    st.transition(SessionEvent::StartFailed);
                    return Err(message);
                }
            }
            st.pending_pause = None;
            st.pending_step = false;
            st.pending_hot_config = None;
            st.config_pending = false;
            st.config_applied = None;
            st.transition(SessionEvent::Begin);
            st.capture_active = None;
            st.ocr_tier_active = None;
            st.pending_scenario = None;
            st.power_ctrl.cancel();
            st.pending_power_action = None;
            st.pending_power_remaining_secs = None;
            // Non-queue standalone starts must go through an explicit review
            // before entering workshop; a queue binds every seamless task to
            // its already verified account.
            let stud_account = if !cfg.dry_run && (queue || commands::is_stud_mode(scenario_id)) { bound_account } else { None };
            (Arc::clone(&st.stop), stud_account)
        };
        drop(config_write);
        // 先停独立预览再进 start_inner，避免 worker_loop 与预览线程并发抢占游戏窗口捕获器。
        let outcome = self.stop_standalone_preview();
        lock(&self.sampling).set_standalone_stop(None);
        let outcome = outcome
            .and_then(|()| self.start_inner(scenario_id, run, &stop, resume, cfg, stud_account));
        if outcome.is_err() {
            let mut st = lock(&self.state);
            st.transition(SessionEvent::StartFailed);
            st.pending_hot_config = None;
            st.config_pending = false;
        }
        outcome
    }

    /// R1 启动门禁拒绝：原因同时写进日志与 `last_error`（前端挂机页/首页
    /// 以“最近错误”展示），再随 `Err` 返回给前端（启动按钮处显示“启动失败：…”）。
    /// 每次实际启动尝试只写一次：`note_start_refusal` 进环、写文件、发事件，
    /// 同文案跨尝试仍保留；前端按内容合并短时间内的 toast。
    /// 只在 `start_inner` 开头、引擎/工作线程
    /// 建出来之前调——拒绝后无半启动状态。
    /// Windows-only（门禁本身只在 Windows 编译），Linux 上无调用方。
    #[cfg(target_os = "windows")]
    pub(super) fn refuse_start(&self, msg: &str) -> String {
        lock(&self.state).note_start_refusal(msg.to_string());
        msg.to_string()
    }

    /// `start` 的后半段（`starting` 已置起）：建引擎 → 注册热键 →
    /// 起 worker 线程。成功时在 `state` 锁内落 `running=true` 并清
    /// `starting`；失败时由调用方清 `starting`。
    ///
    /// R1 启动门禁（Windows）：最小化拒绝 + 手柄后端可用性校验都落在这里、
    /// 引擎与工作线程建出来之前——拒绝后无半启动状态，`running` 仍为 false。
    pub(super) fn start_inner(
        &self,
        scenario_id: &str,
        run: Option<Arc<collection::Collector>>,
        stop: &Arc<AtomicBool>,
        resume: bool,
        mut cfg: AppConfig,
        stud_account: Option<u32>,
    ) -> Result<BotStatus, String> {
        let check_cancel = |st: &HostState| {
            startup_result(st, stop, run.as_deref().is_some_and(collection::Collector::is_cancelled))
        };
        check_cancel(&lock(&self.state))?;
        let check_stud_account = || {
            if stud_account.is_some_and(|expected| checkpoint::account() != Some(expected)) {
                return Err("Steam 账号已变化，未启动工坊或队列".to_string());
            }
            Ok(())
        };
        check_stud_account()?;
        if lock(&self.state).rotation_owner.is_some()
            && (cfg.load_failed || cfg.dry_run || !(cfg.steam_rotation_enabled || cfg.task_queue_enabled))
        {
            return Err("任务队列已关闭，或影子模式／配置错误阻止了启动".into());
        }
        let saved = if resume {
            let cp = lock(&self.state).resume_checkpoint.clone();
            Some(cp.filter(|p| p.valid(&cfg, scenario_id))
                .ok_or("断点已失效，请核对 Steam 账号和停止场次后重新开始")?)
        } else { None };
        // Ignore already saved legacy handoff without deleting it from older configs.
        cfg.weekly.after_complete_module.clear();
        if let Some(run) = run.as_ref() {
            if run.is_cancelled() {
                return Err("采集已取消。".into());
            }
            if cfg.dry_run {
                return Err("影子模式已开启，关闭后才能开始实机采集。".into());
            }
            cfg = collection::session_config(cfg);
        }
        // R1 启动门禁（Windows）：最小化拒绝 + 手柄后端可用性校验。
        #[cfg(target_os = "windows")]
        {
            // Resolve an earlier recovery before publishing a running session,
            // muting audio, taking input ownership, or rejecting minimized
            // windows. A verified recovery may bring the original window back.
            if let Err(message) = crate::window720::recover_pending_windows(self.data_dir()) {
                return Err(self.refuse_start(&format!("[窗口恢复] 启动拦截：{message}")));
            }
            check_cancel(&lock(&self.state))?;
            // ① 游戏窗口已最小化：WGC 抓不到最小化窗口，带 hwnd=0 启动
            // 只会 20s 一次重建失败、运行条却显示“运行中”空转（复验报告 §二附注）。
            // 游戏根本没启动时不拦（hwnd=0 + auto 探测链是既有容忍行为，
            // 用户可先启动挂机再拉起游戏）；只拦“已判定最小化”这一态。
            if crate::tools::find_game_window().is_none() && crate::tools::game_window_minimized() {
                return Err(self.refuse_start(
                    "游戏窗口已最小化（WGC 无法捕获最小化窗口），请先还原窗口再启动挂机",
                ));
            }
            #[cfg(not(test))]
            if should_refuse_missing_game(
                cfg.auto_launch_game,
                lock(&self.state).rotation_owner.is_some(),
                cfg.dry_run,
                crate::tools::find_game_window().is_some(),
                crate::restart::is_game_running(),
            ) {
                return Err(self.refuse_start(
                    "未检测到 eFootball 游戏进程，请先启动游戏（或在设置中开启「自动启动游戏」）",
                ));
            }
        }
        // ② 手柄后端可用性（见 `check_pad_backend_gate` 的核实注释）：
        // `Err` = 不可用，直接拦启动；`Ok(Some(warn))` = 无法核实（如定位不到
        // 游戏目录），放行但把警告顶到状态栏（下面与 GPU 警告合并进 `st.warnings`）。
        #[cfg(target_os = "windows")]
        let pad_gate_warning = match check_pad_backend_gate(self, cfg.pad.backend) {
            Ok(warn) => warn,
            Err(msg) => return Err(self.refuse_start(&msg)),
        };
        // G-虚拟显示器：确保显示器在工作循环（后台线程）里做，不在
        // start_inner（UI 线程）里做——安装/激活最长等 35s+，不能卡界面。
        // 工作循环的 G24 停靠块里按配置决定虚拟屏还是屏外停靠。
        // G35：AutoLaunchGame——启动时自动拉起游戏（失败只记 warn，不挡启动）。
        // Rotation already prepared a game under the verified target session.
        check_cancel(&lock(&self.state))?;
        check_stud_account()?;
        if cfg.auto_launch_game && !cfg.dry_run && lock(&self.state).rotation_owner.is_none() {
            match crate::tools::try_launch_game(&cfg) {
                Ok(msg) => self.log("info", format!("自动拉起游戏：{msg}")),
                Err(e) => self.log("warn", format!("自动拉起游戏失败（挂机继续）：{e}")),
            }
        }
        let muted_notice = !cfg.notify.system_notifications;
        let cfg_for_notify = cfg.clone();
        let stud_key = commands::stud_config_key(&cfg);
        let mut engine = BotEngine::new(cfg);
        if let Some(run) = run.as_ref() {
            engine.enable_collection_guard(run.is_first_step());
        }
        for mut scenario in all_scenarios() {
            bind_workshop_session_guard(scenario.as_mut(),self.data_dir(), Arc::new(move ||
                stud_account.filter(|&account| checkpoint::account() == Some(account))
            ),stud_key,run.is_some());
            engine.register(scenario);
        }
        if !engine.set_active(scenario_id) {
            return Err(format!("场景 {scenario_id} 已注册但切换失败"));
        }
        engine.reset_session();
        #[cfg(windows)]
        {
            let st = lock(&self.state);
            if st.rotation_owner.is_some() && !st.rotation_view.upcoming_tasks.is_empty() {
                engine.set_queue_chain(st.rotation_view.upcoming_tasks.clone());
            } else if st.rotation_owner.is_some() && st.rotation_view.has_next {
                engine.enable_queue_return();
            }
        }
        if let Some(cp) = &saved {
            if !cp.valid(engine.config(), scenario_id) || !engine.restore_completed_matches(cp.completed, cp.key) {
                return Err("断点与当前任务不匹配".into());
            }
        }
        #[cfg(windows)]
        let seed = {
            let st = lock(&self.state);
            st.rotation_owner.as_ref().map(|_| st.rotation_view.seed).unwrap_or_default()
        };
        #[cfg(windows)]
        if seed != (0, 0) {
            let limits = find_module(scenario_id).and_then(|m| m.resume_limits(engine.config()));
            if !limits.is_some_and(|(games, key)| (games <= 0 || seed.0 < games as u32)
                && (key <= 0 || seed.1 < key as u32))
                || !engine.restore_completed_matches(seed.0, seed.1) {
                return Err("队列断点与当前场次目标不符，已停止".into());
            }
            self.log("info", format!("[队列续跑] 恢复 {} 场，其中关键比赛 {} 场", seed.0, seed.1));
        }
        // G12: restore pending totals across sessions, not a stale disk copy.
        // No filesystem writes on the engine thread.
        if run.is_none() {
            let writer = self.stats_writer.get_or_init(|| {
                match DailyStatsWriter::new(&daily_stats_path(&self.data_dir)) {
                    Ok(writer) => Some(writer),
                    Err(err) => {
                        self.log("warn", format!("无法启动每日统计写盘线程：{err}"));
                        None
                    }
                }
            });
            if let Some(writer) = writer {
                engine.set_daily_stats_writer(writer.clone(), local_utc_offset_secs());
            }
        }
        // N17：热键注册。Windows 上调 `GlobalHotkey::register`
        //（WH_KEYBOARD_LL + 消息泵线程）；实例留在 `state.hotkey` 里随
        // 会话存活，worker 循环每拍 `poll_hotkey` 消费；失败记 Warn 日志
        // 并 `hotkey_available=false` 供前端显示提示芯片。
        // Linux 上没有全局热键钩子，同样 false。
        // G35：HDR/独显检测（Windows DXGI，一次；检测不到保持空数组并注明）。
        // G35：GameAudioMute（挂机静音游戏；失败只记 warn，不挡启动）。
        let (warnings, gpu_note) = {
            let exe = std::env::current_exe()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            gpu::detect_warnings(&exe)
        };
        if !gpu_note.is_empty() {
            self.log("info", gpu_note);
        }
        // R1-①：门禁无法核实游戏目录时的警告也顶到状态栏（与 GPU 警告同口径；
        // `mut` 只在 Windows 用得上，写成 cfg 块内 shadowing，避免 Linux 下 unused-mut）。
        #[cfg(target_os = "windows")]
        let warnings = match pad_gate_warning {
            Some(w) => {
                let mut warnings = warnings;
                warnings.push(w);
                warnings
            }
            None => warnings,
        };
        for w in &warnings {
            self.log("warn", w.clone());
        }
        // N5：与 v2-bot 约定的接口已落地——把 `execute` 里的长 Wait
        // 切成 ≤50ms 小片检查同一份 stop flag：`bot_stop` 置位后，
        // 当前动作最晚 50ms 内中断并先发中性状态，线程不再被最长 4s
        // 的 Wait 拖住；worker 循环的退出条件也用同一份 flag。
        engine.set_stop_flag(Arc::clone(stop));
        let pause_signal = Arc::new(AtomicBool::new(false));
        engine.set_pause_requested_flag(Arc::clone(&pause_signal));
        // 任务 7：PerfTrace 接线——引擎每 60s 的分段耗时经宿主日志通道
        // 进内存环（UI 日志页可见）+ 文件日志。锁序与现有代码一致
        //（引擎 → state，`apply_hot_config` 处同序嵌套）；`push_log` 内
        // 只做入环 + 事件发射 + 写盘入队，不阻塞 worker 线程。
        let perf_state = Arc::clone(&self.state);
        engine.set_perf_trace_sink(Box::new(move |line: &str| {
            // 与 C 版一样，原文只在 Debug 文件里，实时面板不刷 OCR。
            if line.starts_with("[OCR原文] ") || line.starts_with("[决策] ") {
                file_log::write("debug", line);
            } else {
                lock(&perf_state).push_log("info", line);
            }
        }));
        let worker_phase = engine.phase_probe();
        {
            let mut st = lock(&self.state);
            check_cancel(&st)?;
            check_stud_account()?;
            {
                let mut ring = lock(&self.frame_ring);
                ring.begin_session(st.session_generation, engine.config().learning.diagnostic_replay);
                if let Some(perf) = &ring.performance {
                    engine.set_session_performance(Arc::clone(perf));
                }
            }
            st.pause_signal = pause_signal;
            st.worker_phase = worker_phase;
            st.transition(SessionEvent::Pause(false));
            st.engine_stopped = false;
            #[cfg(windows)]
            { st.rotation_completed = false; }
            st.memory_samples.clear();
            st.resource_samples.clear();
            st.active_scenario = Some(scenario_id.to_string());
            st.resume_account = saved.as_ref().map(checkpoint::Checkpoint::account_id).or(stud_account);
            st.resume_checkpoint = None;
            st.matches_done = engine.matches_done();
            st.key_matches = engine.key_matches_done();
            if saved.is_some() {
                st.push_log("info", format!("已恢复 {scenario_id} 场次进度，重新识别当前页面"));
            }
            st.skipped_matches = 0;
            st.maxed_count = 0;
            st.division = 0;
            st.rating = 0;
            st.last_action = None;
            #[cfg(windows)]
            if st.rotation_owner.is_none() { st.rotation_view.previous_task = None; }
            st.diagnostic_telemetry = Default::default();
            st.last_screen = None;
            st.stud_progress = None;
            st.task_status = Default::default();
            st.current_match_id = None;
            st.navigation.clear();
            st.last_error = None;
            st.stop_reason = None;
            st.warnings = warnings;
            st.session_start = Some(SystemTime::now());
            st.session_terminal_written = false;
            st.pending_power_action = None;
            st.pending_power_remaining_secs = None;
            st.push_log_full(
                "info",
                LogFields {
                    module: Some("bot_host"),
                    kind: Some("lifecycle"),
                    action: Some("start"),
                    session_id: Some(scenario_id.to_string()),
                    ..Default::default()
                },
                format!("启动场景 {scenario_id}"),
            );
            // G31 会话开始行（与终态行配对，检测非正常退出用）：
            // 进环 + 发事件 + 写文件，随后 fsync（终态锚点不能丢）。
            st.push_log_full(
                "info",
                LogFields {
                    module: Some("bot_host"),
                    kind: Some("lifecycle"),
                    action: Some("start"),
                    session_id: Some(scenario_id.to_string()),
                    ..Default::default()
                },
                format!(
                    "{}：场景 {scenario_id} · 版本 {} · pid {} ===",
                    file_log::SESSION_START_MARKER,
                    crate::app_version::current(),
                    std::process::id()
                ),
            );
        }
        if !resume { checkpoint::clear(&self.data_dir); }
        file_log::sync();
        // G23：通知会话开始（摘要正文由宿主拼：当前状态快照）。
        let state_for_summary = Arc::clone(&self.state);
        self.notify.session_start(
            cfg_for_notify,
            Arc::new(move || {
                let st = lock(&state_for_summary);
                let mut parts = vec![
                    format!("状态：{}", if st.running { "运行中" } else { "已停" }),
                    format!("场次 {}（关键 {}）", st.matches_done, st.key_matches),
                    format!("满级 {}", st.maxed_count),
                ];
                if let Some(screen) = st.last_screen.as_deref().filter(|s| !s.is_empty()) {
                    parts.push(format!("画面：{screen}"));
                }
                if let Some(action) = st.last_action.as_deref().filter(|s| !s.is_empty()) {
                    parts.push(format!("动作：{action}"));
                }
                if st.rotation_owner.is_some() {
                    let v = &st.rotation_view;
                    let done = v.completed_tasks.len();
                    let total = v.total_tasks.max(done);
                    parts.push(format!("队列：{done}/{total} 项已完成"));
                }
                if !st.running {
                    if let Some(reason) = st.stop_reason.as_deref().filter(|s| !s.is_empty()) {
                        parts.push(format!("原因：{reason}"));
                    }
                }
                parts.join(" · ")
            }),
            Arc::new(|level, msg| {
                // 推送层的 warn 回落到运行日志（不递归进 Feed）。
                file_log::write(level, msg);
            }),
        );
        let idle_engine = Arc::clone(&self.engine);
        let state = Arc::clone(&self.state);
        let data_dir = self.data_dir.clone();
        let ring = Arc::clone(&self.frame_ring);
        let notify = Arc::clone(&self.notify);
        let sampling = Arc::clone(&self.sampling);
        let diagnostics = Arc::clone(self.diagnostics.get_or_init(|| {
            Arc::new(diagnostics::DiagnosticWriter::new(data_dir.clone(), &state))
        }));
        #[cfg(windows)]
        let archive = self.match_archive.get_or_init(|| {
            let status = Arc::downgrade(&state);
            match match_archive::MatchArchive::start(data_dir.join("matches.jsonl"), move |msg| {
                if let Some(status) = status.upgrade() {
                    lock(&status).push_log("warn", msg);
                } else {
                    file_log::write("warn", &msg);
                }
            }) {
                Ok(writer) => Some(writer),
                Err(err) => {
                    self.log("warn", format!("无法启动对局归档线程：{err}"));
                    None
                }
            }
        }).clone();
        let mute_game = engine.config().audio.mute_game;
        let policy = Arc::clone(&lock(&self.state).audio_maintain);
        policy.store(mute_game, Ordering::Release);
        let (registered, muted_ok) = if check_cancel(&lock(&self.state)).is_ok() {
            let registered = self.register_hotkey(&engine);
            let muted_ok = if mute_game && check_cancel(&lock(&self.state)).is_ok() {
                #[cfg(windows)]
                let (ok, msg) = audio::set_game_muted_if(true, || policy.load(Ordering::Acquire) && !stop.load(Ordering::Acquire));
                #[cfg(not(windows))]
                let (ok, msg) = audio::set_game_muted(true);
                if ok {
                    lock(&self.state).game_muted_by_bot = true;
                }
                let level = if ok || msg.contains("原本已静音") { "info" } else { "warn" };
                self.log(level, msg);
                ok
            } else {
                false
            };
            (registered, muted_ok)
        } else {
            (false, false)
        };
        let spawned = {
            let mut st = lock(&self.state);
            // The final check and publication use the same mutex as stop.
            let admission = check_cancel(&st);
            admission.and_then(|()| {
                let worker_state = Arc::clone(&state);
                let worker_stop = Arc::clone(stop);
                let handle = thread::Builder::new()
                    .name("v2-bot-worker".into())
                    .spawn(move || {
                        let panic_state = Arc::clone(&worker_state);
                        let panic_stop = Arc::clone(&worker_stop);
                        let idle_for_loop = Arc::clone(&idle_engine);
                        #[cfg(windows)]
                        let recovery_dir = data_dir.clone();
                        let owned = Arc::new(Mutex::new(Some(engine)));
                        let owned_for_loop = Arc::clone(&owned);
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let previous_engine = { lock(&idle_for_loop).take() };
                            drop(previous_engine);
                            worker_loop(
                                owned_for_loop, worker_state, worker_stop, data_dir, ring, notify,
                                sampling, diagnostics, run,
                                #[cfg(windows)]
                                archive,
                            );
                        }));
                        if let Err(payload) = result {
                            // Startup may unwind between hiding a controller
                            // and constructing the normal session guards.
                            #[cfg(windows)]
                            {
                                worker_pad::restore_pads_logged(&panic_state, &recovery_dir, "工作线程异常退出");
                                if let Err(err) = crate::window720::recover_pending_windows(&recovery_dir) {
                                    lock(&panic_state).push_log("warn", format!("[窗口恢复] 异常退出后恢复未核实：{err}"));
                                }
                            }
                            let detail = payload
                                .downcast_ref::<&str>()
                                .map(|s| (*s).to_string())
                                .or_else(|| payload.downcast_ref::<String>().cloned())
                                .unwrap_or_else(|| "未知 panic".to_string());
                            let msg = format!("挂机线程异常崩溃：{detail}");
                            {
                                let mut st = lock(&panic_state);
                                st.push_log("error", msg.clone());
                                st.note_error(msg);
                            }
                            finish_worker(&panic_state, &panic_stop, StopReason::WorkerPanic);
                        }
                        if let Ok(mut guard) = owned.lock() {
                            *lock(&idle_engine) = guard.take();
                        };
                    })
                    .map_err(|e| format!("无法启动挂机线程：{e}"))?;
                st.transition(SessionEvent::Started);
                st.game_muted_by_bot = st.game_muted_by_bot || muted_ok;
                st.hotkey_available = registered;
                st.worker = Some(handle);
                Ok(())
            })
        };
        if let Err(error) = spawned {
            let restore_audio = std::mem::take(&mut lock(&self.state).game_muted_by_bot);
            if restore_audio {
                let (ok, msg) = audio::set_game_muted(false);
                self.log(if ok { "info" } else { "warn" }, msg);
            }
            self.notify.session_stop();
            let cancelled = stop.load(Ordering::Acquire)
                || lock(&self.state).rotation_owner.as_ref()
                    .is_some_and(|owner| owner.load(Ordering::Acquire))
                || error == "采集已取消。";
            if !cancelled {
                lock(&self.state).note_error(error.clone());
            }
            let reason = if cancelled { StopReason::UserStop } else { StopReason::WorkerStartFailed };
            finish_worker(&state, stop, reason);
            return Err(error);
        }
        self.notify
            .session_started(&format!("场景 {scenario_id} 已启动"));
        // B5：开始事件直发一条系统通知（用户主动操作、每会话一次，
        // 不走 Feed 的合并/配额；只受 SystemNotifications 总开关管辖）。
        if !muted_notice {
            self.notify_system("▶ 挂机已启动", &format!("场景 {scenario_id} 已启动"));
        }
        Ok(self.status())
    }

    pub(super) fn register_hotkey(&self, engine: &BotEngine) -> bool {
        match refresh_session_hotkey(&self.state, &engine.config().hotkey) {
            Ok(()) => lock(&self.state).hotkey_available,
            Err(error) => {
                self.log("warn", error);
                false
            }
        }
    }

    /// 停止：置停止标志 → 最多等 `STOP_JOIN_TIMEOUT` join 线程（超时则放弃
    /// join 但标记已停，线程靠停止标志自行退出——N5：`set_stop_flag` 已接线，
    /// `execute` 里的长 Wait 切成 ≤50ms 小片检查同一份 flag，置位后最晚
    /// 50ms 内中断；`run_step` 的感知段（OCR+YOLO）在取帧后/执行前各有
    /// 一次停标志检查，不会刚置位又花一拍才退出；`do_restart_game` 的
    /// 等窗 120s 也已改为可打断，join 不用再为重启兜底；超时仍未退出的
    /// 线程靠 flag 自行退出，句柄留待下次 `bot_start` 时回收）。
    /// 未在跑时直接返回当前状态。另推停机通知 + 结束通知会话 + 取消游戏静音。
    pub fn stop(&self) -> BotStatus {
        if let Some(run) = lock(&self.state).collection.as_ref().filter(|r| r.is_running()) {
            run.cancel();
        }
        self.stop_game_session()
    }

    pub(super) fn stop_game_session(&self) -> BotStatus {
        {
            let mut st = lock(&self.state);
            let cancelled = st.power_ctrl.cancel();
            let had_pending = st.pending_power_action.take().is_some() || cancelled.is_some();
            st.pending_power_remaining_secs = None;
            if had_pending {
                st.stop.store(true, Ordering::Release);
                st.push_log("info", "已取消待执行的自动关机/睡眠倒计时");
            }
        }
        let status = stop_inner(&self.state, &self.notify);
        // The active startup/worker still owns resources. Do not restore
        // physical devices from a stop request that has not finished.
        if status.stop_pending {
            return status;
        }
        // 终态行由 `finish_worker` 按原因写，这里不再事后补孤零零的“已停止”。
        // G10-③：工作循环结束时也会恢复一次（引擎自停路径）；这里再调一次
        // 是幂等的（无记录直接返回），覆盖降级循环 / 循环已提前退出的路径。
        self.restore_pending_pads("停止后");
        status
    }

    #[cfg(target_os = "windows")]
    pub(super) fn collection_worker_busy(&self) -> bool {
        let st = lock(&self.state);
        st.running || st.stopping || st.starting || st.worker_live() || st.rotation_owner.is_some()
    }

    pub(crate) fn begin_update_quiesce(&self) -> Result<UpdateQuiesce<'_>, String> {
        let mut st = lock(&self.state);
        if st.updating || st.starting || st.stopping || st.rotation_owner.is_some()
            || st.collection.as_ref().is_some_and(|r| r.is_running())
        {
            return Err("挂机或采集正在运行，请稍后再安装更新".to_string());
        }
        st.updating = true;
        Ok(UpdateQuiesce(self))
    }

    pub(crate) fn quiesced_for_update(&self) -> bool {
        let st = lock(&self.state);
        if !st.updating || st.running || st.starting || st.stopping
            || st.worker_live()
        {
            return false;
        }
        // Same state → preview order as preview_start.
        lock(&self.preview).as_ref().is_none_or(|entry| entry.handle.is_finished())
    }

    /// Check after the gameplay worker has exited, while the update quiesce
    /// guard prevents new sessions. Never wait under a host lock.
    pub(crate) fn stats_write_pending(&self) -> bool {
        #[cfg(windows)]
        if self.match_archive.get().and_then(Option::as_ref)
            .is_some_and(|archive| !archive.wait_until_empty(Duration::ZERO))
        {
            return true;
        }
        self.stats_writer.get().and_then(Option::as_ref)
            .is_some_and(|writer| !writer.wait_until_saved(Duration::ZERO))
    }

    /// 关闭应用前的完整收尾（主窗口关闭时由 `main.rs` 调用）。
    ///
    /// 之前点关闭后进程还留在任务管理器里：只要还有别的窗口（独立预览 /
    /// 日志窗口）没关，"最后一个窗口关闭即退出"就不会触发，进程连同后台
    /// 线程（工作循环 / 独立预览 / LAN 服务 / 网络监控）一起挂在那里，
    /// 下次安装还会被它占住 exe。这里把该停的都停掉、把停靠在屏外的游戏
    /// 窗口拉回来，再由调用方 `app.exit(0)` 结束进程。
    pub fn shutdown(&self) {
        // 工作循环：置停止位并等它收尾（停靠还原在 worker 退出路径里做，
        // 单次最长等 5s，超时只记日志不卡死）。
        let _ = self.stop();
        if let Some(Some(writer)) = self.stats_writer.get() {
            if !writer.wait_until_saved(Duration::from_millis(300)) {
                self.log("warn", "关闭前等待每日统计写盘超时");
            }
        }
        #[cfg(windows)]
        if let Some(Some(archive)) = self.match_archive.get() {
            if !archive.wait_until_empty(Duration::from_millis(300)) {
                self.log("warn", "关闭前等待对局归档写盘超时");
            }
        }
        // 独立预览线程与手动采样线程各自持着捕获器，不停会一直抓帧。
        let _ = self.stop_standalone_preview();
        lock(&self.sampling).set_standalone_stop(None);
        // LAN 监控服务 + 网络监控线程。
        let _ = self.stop_lan_server();
        let _ = self.stop_net_monitor();
        // 手柄：把临时禁用的物理手柄恢复回去（未运行过也调一次，幂等）。
        self.restore_pending_pads("关闭应用时");
        // A failed stop restoration may already have cleared the host flag.
        // The audio tracker, not the flag, is the source of ownership.
        lock(&self.state).game_muted_by_bot = false;
        if let Some((ok, msg)) = audio::restore_pending_game_audio() {
            self.log(if ok { "info" } else { "warn" }, msg);
        }
        // 兜底：worker 若在 join 超时内没退，停靠的窗口可能还停在屏外。
        #[cfg(target_os = "windows")]
        {
            let _ = crate::tools::rescue_game_window_inner(self.data_dir(), false);
        }
    }

    /// Requests are acknowledged by the worker, never by assuming the engine responded.
    pub fn pause(&self) -> BotStatus {
        request_pause_inner(&self.state, true)
    }

    pub fn resume(&self) -> BotStatus {
        request_pause_inner(&self.state, false)
    }

    /// 单步：仅暂停确认后有效，最多保留一个待处理请求。
    pub fn step_once(&self) -> BotStatus {
        step_inner(&self.state)
    }

    /// 切场景（运行中或已停机但引擎还在时均可；未启动过则报错）。
    pub fn switch_scenario(&self, scenario_id: &str) -> Result<BotStatus, String> {
        if find_module(scenario_id).is_none() {
            return Err(format!("未注册的场景 id：{scenario_id}"));
        }
        if commands::is_stud_mode(scenario_id) {
            return Err("请停止挂机，在技巧工坊核对当前账号及批次后重新启动".into());
        }
        let mut st = lock(&self.state);
        if st.finish_current_pending {
            return Err("正在等待本场结束，请等结算后再切换场景。".into());
        }
        if st.rotation_owner.is_some() {
            return Err("自动换号期间请先停止，再切换场景。".into());
        }
        if st.collection.as_ref().is_some_and(|run| run.is_running()) {
            return Err("全流程采集运行中，不能切换场景。".to_string());
        }
        if st.starting || st.stopping || st.updating
            || (st.running && st.stop.load(Ordering::Acquire))
        {
            return Err("挂机正在切换状态，请稍后再试".to_string());
        }
        if st.running {
            st.pending_scenario = Some(scenario_id.to_string());
            st.pending_step = false;
            st.pause_signal.store(true, Ordering::Release);
        } else {
            if st.worker_live() {
                return Err("后台线程仍在退出，请稍后再试".to_string());
            }
            let mut guard = lock(&self.engine);
            let Some(e) = guard.as_mut() else {
                return Err("尚未启动，请先启动".to_string());
            };
            let from = e.active_scenario_id().map(str::to_string);
            if !e.set_active(scenario_id) {
                return Err(format!("场景 {scenario_id} 已注册但切换失败"));
            }
            st.confirm_scenario_switch(scenario_id, from.as_deref());
        }
        drop(st);
        Ok(self.status())
    }
}
