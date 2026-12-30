import type { BotStatus } from "./api";

/**
 * 共享 bot_status 数据源（卡顿审计 P0）。
 *
 * 此前 RunBar / BotPage / HomePage 各自 1s 轮询 bot_status：每秒 3 次
 * IPC，每次都拿到一个新对象引用、各自无条件 setState，于是三棵子树
 * 每秒全量重渲染一次——即使挂机根本没跑、状态一个字节都没变。
 * 现在全应用只有这里一个 1s 轮询；新值与旧值逐字段比对，不变时复用
 * 旧引用、不触发任何重渲染（与 StatusBar get_readiness 的做法一致）。
 * 挂机静止时（已停止 / 暂停且无动作变化）轮询零渲染；运行中
 * matches_done / last_action 变化时才按 1s 节奏刷新一次。
 */
export function sameBotStatus(a: BotStatus | null, b: BotStatus | null): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.running === b.running &&
    a.paused === b.paused &&
    a.pause_pending === b.pause_pending &&
    a.scenario_pending === b.scenario_pending &&
    a.stop_pending === b.stop_pending &&
    a.finish_current_pending === b.finish_current_pending &&
    a.steam_rotation_active === b.steam_rotation_active &&
    a.next_task_label === b.next_task_label &&
    a.last_fault_hint === b.last_fault_hint &&
    a.session_phase === b.session_phase &&
    a.session_generation === b.session_generation &&
    a.hotkey_active === b.hotkey_active &&
    a.resume_hotkey_active === b.resume_hotkey_active &&
    a.config_pending === b.config_pending &&
    a.capture_active === b.capture_active &&
    a.ocr_tier_active === b.ocr_tier_active &&
    a.yolo_inference_ms === b.yolo_inference_ms &&
    a.ocr_inference_ms === b.ocr_inference_ms &&
    a.inference_backend_active === b.inference_backend_active &&
    a.inference_device_summary === b.inference_device_summary &&
    a.inference_threads_active === b.inference_threads_active &&
    a.inference_fallback_cpu === b.inference_fallback_cpu &&
    a.config_applied?.revision === b.config_applied?.revision &&
    (a.config_applied?.applied ?? []).length === (b.config_applied?.applied ?? []).length &&
    (a.config_applied?.applied ?? []).every((v, i) => v === (b.config_applied?.applied ?? [])[i]) &&
    a.config_applied?.error === b.config_applied?.error &&
    (a.config_applied?.needs_restart ?? []).length === (b.config_applied?.needs_restart ?? []).length &&
    (a.config_applied?.needs_restart ?? []).every((v, i) => v === (b.config_applied?.needs_restart ?? [])[i]) &&
    a.stopped === b.stopped &&
    a.active_scenario === b.active_scenario &&
    a.resume_offer?.scenario === b.resume_offer?.scenario &&
    a.resume_offer?.completed === b.resume_offer?.completed &&
    a.resume_offer?.key === b.resume_offer?.key &&
    a.resume_offer?.limits[0] === b.resume_offer?.limits[0] &&
    a.resume_offer?.limits[1] === b.resume_offer?.limits[1] &&
    a.task_status?.completed === b.task_status?.completed &&
    a.task_status?.key_completed === b.task_status?.key_completed &&
    a.task_status?.target === b.task_status?.target &&
    a.task_status?.key_target === b.task_status?.key_target &&
    a.task_status?.initial_completed === b.task_status?.initial_completed &&
    a.task_status?.started_ms === b.task_status?.started_ms &&
    a.task_status?.last_completed_ms === b.task_status?.last_completed_ms &&
    a.task_status?.paused_ms === b.task_status?.paused_ms &&
    a.stud_progress?.bought === b.stud_progress?.bought &&
    a.stud_progress?.target === b.stud_progress?.target &&
    a.stud_progress?.trained === b.stud_progress?.trained &&
    a.stud_progress?.training === b.stud_progress?.training &&
    a.stud_progress?.expected === b.stud_progress?.expected &&
    a.stud_progress?.status === b.stud_progress?.status &&
    a.stud_progress?.skills === b.stud_progress?.skills &&
    a.task_status?.pre_match === b.task_status?.pre_match &&
    a.task_status?.pressure_sources?.[0] === b.task_status?.pressure_sources?.[0] &&
    a.task_status?.pressure_sources?.[1] === b.task_status?.pressure_sources?.[1] &&
    a.task_status?.pressure_sources?.[2] === b.task_status?.pressure_sources?.[2] &&
    a.task_status?.capture_attempts === b.task_status?.capture_attempts &&
    a.task_status?.capture_reason === b.task_status?.capture_reason &&
    a.task_status?.recovery?.[0] === b.task_status?.recovery?.[0] &&
    a.task_status?.recovery?.[1] === b.task_status?.recovery?.[1] &&
    (a.task_status?.inference_peak_ms ?? []).length === (b.task_status?.inference_peak_ms ?? []).length &&
    (a.task_status?.inference_peak_ms ?? []).every((v, i) => v === (b.task_status?.inference_peak_ms ?? [])[i]) &&
    a.matches_done === b.matches_done &&
    a.key_matches === b.key_matches &&
    a.skipped_matches === b.skipped_matches &&
    a.last_action === b.last_action &&
    a.last_action_info?.kind === b.last_action_info?.kind &&
    a.last_action_info?.wait_ms === b.last_action_info?.wait_ms &&
    a.current_screen === b.current_screen &&
    a.page_kind === b.page_kind &&
    a.decision?.code === b.decision?.code &&
    a.decision?.consecutive === b.decision?.consecutive &&
    a.decision?.frame === b.decision?.frame &&
    a.decision?.task === b.decision?.task &&
    a.decision?.fresh === b.decision?.fresh &&
    a.decision?.notice === b.decision?.notice &&
    a.decision?.detail === b.decision?.detail &&
    a.decision?.input_session_id === b.decision?.input_session_id &&
    a.recent_input?.session_id === b.recent_input?.session_id &&
    a.recent_input?.sequence === b.recent_input?.sequence &&
    a.recent_input?.task === b.recent_input?.task &&
    a.recent_input?.requested_at_ms === b.recent_input?.requested_at_ms &&
    a.recent_input?.at_ms === b.recent_input?.at_ms &&
    a.recent_input?.accepted === b.recent_input?.accepted &&
    a.recent_input?.frame === b.recent_input?.frame &&
    a.recent_input?.action === b.recent_input?.action &&
    a.recent_input?.submitted === b.recent_input?.submitted &&
    a.recent_input?.game_read === b.recent_input?.game_read &&
    a.recent_input?.page_before === b.recent_input?.page_before &&
    a.recent_input?.page_after === b.recent_input?.page_after &&
    a.recent_input?.observed_frame === b.recent_input?.observed_frame &&
    a.recent_input?.delayed_frame === b.recent_input?.delayed_frame &&
    a.recent_input?.delayed_page === b.recent_input?.delayed_page &&
    a.navigation?.scenario === b.navigation?.scenario &&
    a.navigation?.from === b.navigation?.from &&
    a.navigation?.expected === b.navigation?.expected &&
    a.navigation?.observed === b.navigation?.observed &&
    a.navigation?.focus_before === b.navigation?.focus_before &&
    a.navigation?.focus_after === b.navigation?.focus_after &&
    a.navigation?.fresh_ocr === b.navigation?.fresh_ocr &&
    a.navigation?.frame === b.navigation?.frame &&
    a.navigation?.observed_frame === b.navigation?.observed_frame &&
    a.match_id === b.match_id &&
    (a.recent_matches ?? []).length === (b.recent_matches ?? []).length &&
    (a.recent_matches ?? []).every((m, i) => {
      const n = (b.recent_matches ?? [])[i];
      return !!n
        && m.match_id === n.match_id
        && m.scenario === n.scenario
        && m.started_at === n.started_at
        && m.duration_secs === n.duration_secs
        && m.key_match === n.key_match;
    }) &&
    a.recent_issue?.ts === b.recent_issue?.ts &&
    a.recent_issue?.level === b.recent_issue?.level &&
    a.recent_issue?.message === b.recent_issue?.message &&
    a.last_error === b.last_error &&
    a.stop_reason === b.stop_reason &&
    a.hotkey_available === b.hotkey_available &&
    a.maxed_count === b.maxed_count &&
    a.division === b.division &&
    a.pending_power_action === b.pending_power_action &&
    a.pending_power_remaining_secs === b.pending_power_remaining_secs &&
    a.rating === b.rating &&
    a.started_at_ms === b.started_at_ms &&
    (a.warnings ?? []).length === (b.warnings ?? []).length &&
    (a.warnings ?? []).every((w, i) => w === (b.warnings ?? [])[i])
  );
}
