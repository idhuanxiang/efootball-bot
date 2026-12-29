use super::*;

impl BotHost {
    /// 配置原样 JSON（PascalCase，与 `AppConfig` 的落盘形状一致）。
    /// 文件缺失返回默认配置；损坏时 `load_from` 已改名 `.bad` 留档，
    /// 返回默认配置（并记一条 warn 日志）。
    #[must_use]
    pub fn config_json(&self) -> serde_json::Value {
        let path = config_path(&self.data_dir);
        match AppConfig::load_from(&path, false) {
            Ok(cfg) => serde_json::to_value(cfg).unwrap_or(serde_json::Value::Null),
            Err(e) => {
                self.log(
                    "warn",
                    format!("config.json 损坏，已改名 .bad 留档，返回默认配置：{e}"),
                );
                serde_json::to_value(AppConfig::default()).unwrap_or(serde_json::Value::Null)
            }
        }
    }

    /// 写回配置：`AppConfig::from_json` 校验（含迁移）后写盘。
    /// 入参须是 `get_config` 返回的那种 PascalCase `AppConfig` JSON；
    /// 写坏旧文件前先备份为 `config.json.bak`。
    /// 写盘后，把可热更新的设置交给工作线程在拍与拍之间应用。
    pub fn save_config(&self, config: serde_json::Value) -> Result<SetConfigResult, String> {
        self.write_config(config, false)
    }

    pub(super) fn write_config(&self, mut config: serde_json::Value, patch: bool) -> Result<SetConfigResult, String> {
        let _write = lock(&self.config_write);
        let path = config_path(&self.data_dir);
        let old = AppConfig::load_from(&path, false);
        if patch {
            let mut saved = serde_json::to_value(old.as_ref().map_err(|e| format!("读取现有配置失败：{e}"))?)
                .map_err(|e| format!("读取现有配置失败：{e}"))?;
            let change_mode = config.get("SteamRotationTasks").is_none()
                && ["BuyEnabled", "TrainEnabled"].iter().any(|&k| {
                    config["StudTraining"][k].is_boolean()
                        && config["StudTraining"][k] != saved["StudTraining"][k]
                });
            merge_config_fields(&mut saved, config);
            // Only explicit switch edits may change a queued workshop task.
            // Apply to the current disk order in the same write, never a stale UI copy.
            if change_mode {
                let flags = &saved["StudTraining"];
                let mode = match (flags["BuyEnabled"].as_bool(), flags["TrainEnabled"].as_bool()) {
                    (Some(true), Some(true)) => Some("intlstud"),
                    (Some(true), Some(false)) => Some("intlstudbuy"),
                    (Some(false), Some(true)) => Some("intlstudtrain"),
                    _ => None,
                };
                if let (Some(mode), Some(tasks)) = (mode, saved["SteamRotationTasks"].as_array_mut()) {
                    for task in tasks {
                        if matches!(task.as_str(), Some("intlstud" | "intlstudbuy" | "intlstudtrain")) {
                            *task = serde_json::Value::from(mode);
                        }
                    }
                }
            }
            config = saved;
        }
        // 右栏宽由 `set_right_panel_width` 独占写入。设置页保存时前端拿到的
        // 是 getConfig 的旧值，若在这之间拖了右栏，整份回写会把刚拖好的宽度
        // 改回去。这里强制保留磁盘现值，与其余字段的编辑互不干扰。
        if let Ok(old) = &old {
            if let Some(obj) = config.as_object_mut() {
                let appearance = obj
                    .entry("Appearance")
                    .or_insert_with(|| serde_json::json!({}));
                if let Some(a) = appearance.as_object_mut() {
                    a.insert(
                        "RightPanelWidth".to_string(),
                        serde_json::json!(old.appearance.right_panel_width),
                    );
                }
            }
        }
        let text = serde_json::to_string(&config).map_err(|e| format!("配置序列化失败：{e}"))?;
        let cfg = AppConfig::from_json(&text).map_err(|e| format!("配置校验失败：{e}"))?;
        // N3：静音开关拨动即生效（原版 `MainWindow.Audio.cs` `ChkMuteGame_Toggled`）——
        // 拨动时前端已直接调 `set_config` 落盘；这里对比旧值，翻转才有动作。
        // 旧配置读不到时按默认配置比对（不因此报错）。
        let old = old.unwrap_or_default();
        #[cfg(windows)]
        if cfg.steam_rotation_enabled && !old.steam_rotation_enabled {
            let selected = crate::steam_rotation::account_order(&cfg.steam_rotation_accounts)?;
            crate::steam_rotation::validate_start_account_count(selected.len())?;
            let (eligible, _) = crate::steam_rotation::retain_remembered(
                selected,
                &crate::steam_rotation::remembered_ids()?,
            );
            crate::steam_rotation::validate_start_account_count(eligible.len())?;
        }
        if lock(&self.state).rotation_owner.is_some() && (
            cfg.steam_rotation_accounts != old.steam_rotation_accounts
            || cfg.task_queue_enabled != old.task_queue_enabled
            || cfg.queue_failure_policy != old.queue_failure_policy
            || cfg.steam_rotation_tasks != old.steam_rotation_tasks
            || cfg.steam_rotation_manual_order != old.steam_rotation_manual_order
            || cfg.weekly != old.weekly || cfg.my_league != old.my_league
            || cfg.ai_ladder != old.ai_ladder || cfg.stud_training != old.stud_training
            || cfg.dry_run != old.dry_run
        ) {
            return Err("队列运行中，请先停止再修改任务开关、参数或顺序".into());
        }
        if old.hotkey != cfg.hotkey {
            input_hotkey_config(&cfg.hotkey)?;
        }
        let old_mute = old.audio.mute_game;
        // Reserve a new port before publishing either the configuration or the
        // listener. config_write serializes LAN start/stop without holding the
        // LAN status lock across filesystem I/O.
        let desired_port = Self::lan_port(&cfg.monitor);
        let live_port = {
            let lan = lock(&self.lan);
            if let Some(live) = lan.as_ref() {
                if cfg.monitor.enabled && live.port() == desired_port
                    && !live.same_bind_scope(&cfg.monitor.token)
                {
                    // A wildcard and loopback socket cannot safely coexist on
                    // the same port. Don't drop the live socket to test a bind.
                    return Err("同端口切换本机/局域网模式，请先停止 LAN 监控；旧服务和配置未更改。".into());
                }
            }
            lan.as_ref().map(LanServer::port)
        };
        let replacement = if cfg.monitor.enabled
            && live_port.is_some_and(|port| port != desired_port)
        {
            Some(LanServer::prepare(
                self.lan_control(), desired_port, cfg.monitor.token.clone(),
            ).map_err(|e| format!("{e}；旧服务和配置未更改。"))?)
        } else {
            None
        };
        if path.exists() {
            let v2_bak = v2_core::migration::backup_path_for(&path);
            if !v2_bak.exists() {
                if let Ok(raw_bytes) = fs::read(&path) {
                    let raw_text = String::from_utf8_lossy(&raw_bytes);
                    let raw_text = raw_text.trim_start_matches('\u{feff}');
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw_text) {
                        let ver = val
                            .get("SchemaVersion")
                            .and_then(serde_json::Value::as_i64)
                            .unwrap_or(0);
                        if ver < i64::from(v2_core::config::CURRENT_SCHEMA_VERSION) {
                            let _ = fs::write(&v2_bak, &raw_bytes);
                        }
                    }
                }
            }
            let bak = PathBuf::from(format!("{}.bak", path.display()));
            fs::copy(&path, &bak).map_err(|e| format!("备份旧配置失败：{e}"))?;
        }
        cfg.save_to(&path)
            .map_err(|e| format!("写回配置失败：{e}"))?;
        let mut lan_message = None;
        let retired = {
            let mut lan = lock(&self.lan);
            if let Some(next) = replacement {
                if let Some(old) = lan.as_ref() {
                    old.request_stop();
                }
                next.activate();
                lan_message = Some(format!("LAN 监控已切换（端口 {desired_port}）"));
                lan.replace(next)
            } else if !cfg.monitor.enabled {
                if let Some(old) = lan.as_ref() {
                    old.request_stop();
                    lan_message = Some("LAN 监控已停止".into());
                }
                lan.take()
            } else {
                if let Some(live) = lan.as_mut() {
                    live.replace_token(cfg.monitor.token.clone());
                }
                None
            }
        };
        drop(retired);
        self.log("info", "配置已保存");
        if let Some(message) = lan_message {
            self.log("info", message);
        }
        if old_mute != cfg.audio.mute_game {
            let (running, policy, stop_token) = {
                let st = lock(&self.state);
                let active = st.running && !st.stopping;
                st.audio_maintain.store(cfg.audio.mute_game && active, Ordering::Release);
                (active, Arc::clone(&st.audio_maintain), Arc::clone(&st.stop))
            };
            if running {
                // 运行中拨动：立即静音/恢复（`apply_hot_config` 不同步 audio，
                // 这里直接调才有即时效果；Linux 无 Core Audio 时跳过，不刷 warn）。
                #[cfg(target_os = "windows")]
                {
                    let (ok, msg) = if cfg.audio.mute_game {
                        audio::set_game_muted_if(true,
                            || policy.load(Ordering::Acquire) && !stop_token.load(Ordering::Acquire))
                    } else {
                        // An explicit OFF means restore game sound, even for a session
                        // already muted before the bot started. Policy is disabled above
                        // before scanning, so an in-flight maintainer cannot re-mute it.
                        audio::restore_all_game_audio()
                    };
                    {
                        let mut st = lock(&self.state);
                        if cfg.audio.mute_game {
                            if ok {
                                st.game_muted_by_bot = true;
                            }
                        } else {
                            st.game_muted_by_bot = false;
                        }
                    }
                    let level = if ok || msg.contains("原本已静音") || msg.contains("无需取消静音") {
                        "info"
                    } else {
                        "warn"
                    };
                    self.log(level, msg);
                }
            } else if cfg.audio.mute_game {
                // 未运行时拨开：只记原版日志行，开始挂机后自动生效。
                self.log(
                    "info",
                    "[设置] 挂机时静音游戏：已开启（开始挂机后自动生效）",
                );
            }
        }
        let pending = queue_hot_config(&self.state, cfg);
        Ok(SetConfigResult {
            applied: Vec::new(),
            needs_restart: Vec::new(),
            pending,
            message: if pending {
                "配置已保存，等待挂机线程应用"
            } else {
                "配置已保存，下次启动挂机时生效"
            }.to_string(),
        })
    }

    /// 运行日志：环形缓冲倒序取 `limit` 条（最新在前）。
    #[must_use]
    pub fn logs(&self, limit: usize) -> Vec<LogEntry> {
        logs_inner(&self.state, limit)
    }

    pub(crate) fn resource_samples(&self) -> Vec<(u64, u32, u32)> {
        lock(&self.state).resource_samples.iter().copied().collect()
    }

    pub(crate) fn memory_samples(&self) -> Vec<(u64, u64)> {
        lock(&self.state).memory_samples.iter().copied().collect()
    }

    pub(crate) fn performance_summary(&self) -> Option<String> {
        let performance = lock(&self.frame_ring).performance.clone()?;
        performance.render()
    }


}
