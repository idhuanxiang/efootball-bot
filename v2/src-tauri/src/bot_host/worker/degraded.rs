//! 降级工作循环（从 `worker.rs` 拆出）：Linux 或 Windows 外设装配失败时使用。
//! 只轮询热键、边信道与日志，不伪造动作、不 panic。
use super::*;

pub(super) fn worker_loop_degraded(deps: LoopDeps, reason: String) {
    let LoopDeps {
        engine,
        state,
        stop,
        data_dir: _data_dir,
        ring,
        notify,
        sampling: _sampling,
        diagnostics,
        collection: _collection,
        ..
    } = deps;
    {
        let mut st = lock(&state);
        st.transition(SessionEvent::Activity(WorkerActivity::Degraded));
        st.note_error(reason);
    }
    let mut watcher = NotifyWatcher::from_state(&lock(&state));
    // G31 心跳：每 30 分钟写一行（只写文件，不进内存环），定位死亡时间。
    let mut last_heartbeat = Instant::now();
    let stop_reason = loop {
        if stop.load(Ordering::Relaxed) {
            break if lock(&state).last_error.is_some() {
                StopReason::DegradedExit
            } else {
                StopReason::UserStop
            };
        }
        #[cfg(target_os = "windows")]
        if let Some(outcome) = poll_hotkey(&state) {
            if apply_hotkey_outcome(&state, &stop, outcome) {
                continue;
            }
        }
        if last_heartbeat.elapsed() >= Duration::from_secs(30 * 60) {
            last_heartbeat = Instant::now();
            let line = heartbeat_line(&lock(&state));
            file_log::write("info", &line);
        }
        let tick = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (outcome, stopped, counters, dump, stop_note) = {
                let mut guard = lock(&engine);
                let e = guard.as_mut()?;
                apply_pending_controls(e, &state);
                let outcome = e.poll_side_channels();
                let stopped = e.is_stopped();
                let counters = (
                    e.matches_done(),
                    e.key_matches_done(),
                    e.skipped_matches(),
                    e.maxed_count(),
                    e.is_paused(),
                    e.active_scenario_id().map(str::to_string),
                    e.division_number(),
                    e.rating(),
                    e.last_page_label().to_string(),
                    e.matches_started().max(0) as u32,
                );
                let dump = e.take_failure_dump_request();
                let stop_note = if stopped { e.take_stop_note() } else { None };
                (outcome, stopped, counters, dump, stop_note)
            };
            {
                let mut st = lock(&state);
                st.matches_done = counters.0;
                st.key_matches = counters.1;
                st.skipped_matches = counters.2;
                st.maxed_count = counters.3;
                st.transition(SessionEvent::Pause(counters.4));
                st.active_scenario = counters.5.clone();
                st.division = counters.6 as i32;
                st.rating = counters.7 as i32;
                st.last_screen = Some(counters.8.clone());
                st.engine_stopped = stopped;
            }
            {
                let mut st = lock(&state);
                if let Some(note) = stop_note {
                    st.note_stop_reason(note);
                }
                apply_side_channel(&mut st, &outcome);
            }
            if outcome.restart_requested {
                lock(&state)
                    .note_error("重启游戏仅支持 Windows（降级循环无法执行重启）".to_string());
            }
            let (last_error_snap, stop_reason_snap) = {
                let st = lock(&state);
                (st.last_error.clone(), st.stop_reason.clone())
            };
            let new_starts = watcher.observe(
                &notify,
                counters.0,
                counters.1,
                counters.3,
                counters.9,
                stopped,
                last_error_snap.as_deref(),
                stop_reason_snap.as_deref(),
            );
            if new_starts > 0 {
                lock(&state).push_log(
                    "info",
                    format!("比赛开始（累计开赛 {} 场）", counters.9),
                );
            }
            if dump {
                diagnostics.dump(&ring, &state);
            }
            Some(stopped)
        }));
        match tick {
            Ok(Some(true)) | Ok(None) => break StopReason::EngineStop,
            Ok(Some(false)) => {}
            Err(e) => {
                lock(&state).note_error(format!(
                    "后台线程 panic（已捕获，挂机停止）：{}",
                    panic_payload(&e)
                ));
                break StopReason::WorkerPanic;
            }
        }
        thread::sleep(TICK_INTERVAL);
    };
    wait_for_daily_stats(end_daily_stats(&engine), &state);
    finish_worker(&state, &stop, stop_reason);
}
