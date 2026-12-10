//! Owns the whole queue across fresh per-account workers, not the OCR loop.
use super::{lock, BotHost, BotStatus};
use crate::steam_rotation as steam;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};
use tauri::Manager;
use v2_core::config::AppConfig;

fn has_goal(cfg: &AppConfig, scenario: &str) -> bool {
    match scenario {
        "intlweekly" => true,
        "intl" => cfg.my_league.stop_after_matches > 0 || cfg.my_league.stop_after_key_matches > 0,
        "intlladder" => cfg.ai_ladder.stop_after_matches > 0,
        _ => false,
    }
}

impl BotHost {
    pub(super) fn start_with_rotation(&self, scenario: &str) -> Result<BotStatus, String> {
        let cfg = self.load_config();
        if !cfg.steam_rotation_enabled {
            return self.start(scenario);
        }
        if cfg.dry_run || !has_goal(&cfg, scenario) {
            return Err("自动换号仅支持实机周活动，或设置了场次上限的我的联赛／AI 联赛".into());
        }
        let ids = steam::account_order(&cfg.steam_rotation_accounts)?;
        if !cfg.weekly.after_complete_module.trim().is_empty() && scenario == "intlweekly" {
            return Err("自动换号与周活动完成后接力不能同时启用，请先关闭接力".into());
        }
        steam::validate_saved(&ids)?;
        if steam::active_user()? != ids.first().copied() {
            return Err("请先在 Steam 登录清单里的第一号，再开始自动换号".into());
        }
        let token = Arc::new(AtomicBool::new(false));
        let app = {
            let mut st = lock(&self.state);
            if st.running
                || st.starting
                || st.stopping
                || st.worker_live()
                || st.updating
                || st.rotation_owner.is_some()
                || st.collection.as_ref().is_some_and(|r| r.is_running())
            {
                return Err("有其他任务正在运行，暂不能开始自动换号".into());
            }
            let app = st.emitter.clone().ok_or("应用尚未就绪，不能开始自动换号")?;
            st.rotation_owner = Some(Arc::clone(&token));
            app
        };
        let config_order = cfg.steam_rotation_accounts.clone();
        let scenario_owned = scenario.to_string();
        self.log(
            "info",
            format!(
                "[Steam 换号] 已启用，按顺序运行 {} 个账号，完成最后一号即停",
                ids.len()
            ),
        );
        let started = match self.start_impl(scenario, None, Some(&token)) {
            Ok(status) => status,
            Err(e) => {
                lock(&self.state).rotation_owner = None;
                return Err(e);
            }
        };
        let cancel = Arc::clone(&token);
        let spawned = thread::Builder::new()
            .name("steam-rotation".into())
            .spawn(move || {
                let host = app.state::<BotHost>();
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    host.run_rotation(&scenario_owned, &ids, &config_order, &cancel)
                }))
                .unwrap_or_else(|_| Err("换号后台异常退出，未继续启动任务".into()));
                let mut st = lock(&host.state);
                if st
                    .rotation_owner
                    .as_ref()
                    .is_some_and(|x| Arc::ptr_eq(x, &cancel))
                {
                    st.rotation_owner = None;
                    if cancel.load(Ordering::Acquire) {
                        st.push_log("info", "[Steam 换号] 已取消，不再启动下一号");
                    } else {
                        match result {
                            Ok(()) => st.push_log("info", "[Steam 换号] 所有账号任务已完成"),
                            Err(msg) => st.note_error(format!("[Steam 换号] 已停止：{msg}")),
                        }
                    }
                }
            });
        if let Err(e) = spawned {
            self.stop();
            lock(&self.state).rotation_owner = None;
            return Err(format!("无法启动自动换号后台：{e}"));
        }
        Ok(started)
    }

    fn run_rotation(
        &self,
        scenario: &str,
        ids: &[u32],
        config_order: &str,
        cancel: &Arc<AtomicBool>,
    ) -> Result<(), String> {
        for (index, current) in ids.iter().copied().enumerate() {
            // Wait for all of the preceding worker's cleanup, not just running=false.
            loop {
                if cancel.load(Ordering::Acquire) {
                    return Ok(());
                }
                {
                    let st = lock(&self.state);
                    if !st.running && !st.starting && !st.stopping && !st.worker_live() {
                        if !st.rotation_completed || st.last_error.is_some() {
                            return Err("本号未正常完成任务或收尾未完成，未切换账号".into());
                        }
                        break;
                    }
                }
                thread::sleep(Duration::from_millis(250));
            }
            let Some(next) = ids.get(index + 1).copied() else {
                return Ok(());
            };
            let cfg = self.load_config();
            if cfg.load_failed
                || !cfg.steam_rotation_enabled
                || cfg.steam_rotation_accounts != config_order
                || cfg.dry_run
                || !has_goal(&cfg, scenario)
                || (scenario == "intlweekly" && !cfg.weekly.after_complete_module.trim().is_empty())
            {
                return Err("自动换号或任务设置已更改，未继续切换；请重新开始".into());
            }
            self.log(
                "info",
                format!(
                    "[Steam 换号] 第 {} 号任务完成，准备切第 {} 号",
                    index + 1,
                    index + 2
                ),
            );
            steam::switch_and_launch(current, next, cancel, |stage| {
                self.log("info", format!("[Steam 换号] {stage}"));
            })?;
            if cancel.load(Ordering::Acquire) {
                return Ok(());
            }
            if steam::active_user()? != Some(next) {
                return Err("恢复任务前账号已变化，未启动任务".into());
            }
            self.start_impl(scenario, None, Some(cancel))?;
        }
        Ok(())
    }
}
