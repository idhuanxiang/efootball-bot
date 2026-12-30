import { invoke } from "@tauri-apps/api/core";
import { singleFlight } from "../statusPolling";
import { hasBlockingQueueSaveFailure } from "../steamQueueSaveGate";
import { call, type OkMessage } from "./core";
import { getConfig } from "./config";
import { steamQueueSaveGate } from "./steamQueue";

export interface BotModule {
  id: string;
  display_name: string;
  summary: string;
  handoff_eligible: boolean;
}

export interface MatchRecord {
  match_id: string;
  scenario: string;
  started_at: string;
  duration_secs: number;
  key_match: boolean;
}

export interface ActionInfoDto {
  kind: string;
  wait_ms?: number | null;
}

export interface BotStatus {
  resume_offer?: { scenario: string; completed: number; key: number; limits: [number, number] } | null;
  steam_rotation_active?: boolean;
  next_task_label?: string | null;
  running: boolean;
  paused: boolean;
  pause_pending?: boolean | null;
  finish_current_pending?: boolean;
  scenario_pending?: string | null;
  stop_pending?: boolean;
  session_phase?: string;
  session_generation?: number;
  task_status?: {
    pre_match?: string | null;
    inference_peak_ms?: [number, number];
    completed: number;
    key_completed: number;
    target: number;
    key_target: number;
    initial_completed: number;
    started_ms: number | null;
    last_completed_ms?: number | null;
    paused_ms?: number;
    pressure_sources?: [boolean, boolean, boolean] | null;
    capture_attempts: number;
    capture_reason?: string | null;
    recovery: ["menu_review" | "step_retry" | "vision_reload", number] | null;
  } | null;
  hotkey_active?: string | null;
  resume_hotkey_active?: string | null;
  config_pending?: boolean;
  capture_active?: string | null;
  ocr_tier_active?: string | null;
  inference_backend_active?: string | null;
  inference_device_summary?: string | null;
  yolo_inference_ms?: number | null;
  ocr_inference_ms?: number | null;
  inference_threads_active?: number | null;
  inference_fallback_cpu?: boolean;
  config_applied?: {
    revision: number;
    applied: string[];
    needs_restart: string[];
    error?: string | null;
  } | null;
  stopped: boolean;
  stud_progress?: {
    bought: number; target: number; trained: number; training: boolean;
    expected: string; status: string; skills: string;
  } | null;
  active_scenario: string | null;
  matches_done: number;
  key_matches: number;
  skipped_matches: number;
  decision?: { code?: string | null; consecutive?: number; frame: number; input_session_id: number; task: string | null; fresh: boolean; notice: string | null; detail: string | null } | null;
  recent_input?: { frame: number; session_id: number; sequence: number; task: string | null; requested_at_ms: number; at_ms: number; action: string; submitted: boolean; accepted: boolean; game_read: boolean | null; page_before: string; page_after: string; observed_frame: number | null; delayed_frame?: number | null; delayed_page?: string | null } | null;
  last_action: string | null;
  last_action_info?: ActionInfoDto | null;
  current_screen?: string | null;
  page_kind?: string | null;
  recent_issue?: LogEntry | null;
  navigation?: {
    scenario?: string;
    from?: string;
    observed?: string | null;
    focus_before?: number | null;
    focus_after?: number | null;
    fresh_ocr?: boolean;
    frame: number;
    expected: string;
    observed_frame: number | null;
  } | null;
  last_error: string | null;
  /** 本次停机的可读原因（用户自己按停止时为 null）。 */
  stop_reason?: string | null;
  /** 最近一次停滞故障的人话提示（仅运行中且触发过停滞诊断时有值）。 */
  last_fault_hint?: string | null;
  /** 当前对局 id（对局进行中才有；`null` = 不在比赛中）。 */
  match_id?: string | null;
  /** 最近对局（上限 20，新的在前）。 */
  recent_matches?: MatchRecord[];
  /** 全局热键是否可用（后端新增字段；未落地时为 undefined，不展示提示）。 */
  hotkey_available?: boolean;
  /**
   * 后端已扩展但目前恒为 0 / 空数组（引擎无满级/组别/评分计数，HDR 未接线）：
   * 界面上 0 按未知显示为 —，不要显示成真实 0。
   */
  maxed_count?: number;
  division?: number;
  rating?: number;
  warnings?: string[];
  /** 本次会话启动时刻（Unix 毫秒，仅运行中才有；前端据此算运行时长）。 */
  started_at_ms?: number | null;
  pending_power_action?: "shutdown" | "sleep" | null;
  pending_power_remaining_secs?: number | null;
}

export interface DayStatPoint {
  date: string;
  label: string;
  matches: number;
  key_matches: number;
  minutes: number;
}

export interface DailyStats {
  days: DayStatPoint[];
  week_total_matches: number;
  week_total_minutes: number;
  last_mode: string;
}

export interface LogEntry {
  ts: string;
  level: string;
  message: string;
}

/**
 * B2 结构化事件（契约）：后端 `bot-event` 推送的 LogEntry 扩展。
 * 后端 Rust 代理并行在做 emit；目前全仓尚无 emit 调用，事件未到之前
 * 前端按此契约写好监听，get_logs 的 3 字段条目仍可当作事件用
 * （扩展字段缺失时为 undefined，不展示）。
 */
export interface BotEvent extends LogEntry {
  module?: string;
  kind?: string;
  action?: string;
  session?: string;
  session_id?: string;
  match_id?: string;
}

/** The current real Steam account's guarded local workshop batch; null means no batch. */
export type StudConfigKey = [number, number, boolean, number, boolean];
export interface StudGuardSummary {
  mode: string;
  pending: string | null;
  review_token: string;
  config: StudConfigKey;
  completed: boolean;
  training: boolean;
  gk_left: number;
  outfield_left: number;
  train_remaining: number;
  trained: number;
}

export interface StudGuardStartReview {
  summary: StudGuardSummary | null;
  start_token: string;
}
export function studGuardSummary(mode: string, config: StudConfigKey): Promise<StudGuardStartReview> {
  return call<StudGuardStartReview>("stud_guard_summary", {mode, config});
}

/** Reconcile the local transaction journal only; neither action operates the game. */
export function studGuardReconcile(confirmed: boolean, review_token: string): Promise<OkMessage> {
  return call<OkMessage>("stud_guard_reconcile", { confirmed, review_token });
}

export function studGuardDiscard(review_token: string): Promise<OkMessage> {
  return call<OkMessage>("stud_guard_discard", { review_token });
}

export async function listModules(): Promise<BotModule[]> {
  return call<BotModule[]>("list_modules");
}

/** Specialized tools have their own entry points; keep them out of the general picker. */
export async function listSwitchableModules(): Promise<BotModule[]> {
  return (await listModules()).filter((module) => module.id !== "intlmanualsample" && module.id !== "intlswaptest");
}

export const botStatus = singleFlight(() => call<BotStatus>("bot_status"));

export async function botStart(scenarioId: string, resumeCheckpoint = false, resumeQueue = false, studStartToken: string | null = null): Promise<BotStatus> {
  const failed = await steamQueueSaveGate.wait();
  if (failed.size > 0) {
    const cfg = await getConfig();
    if (hasBlockingQueueSaveFailure(failed, cfg.SteamRotationEnabled ?? false, cfg.TaskQueueEnabled ?? false)) {
      throw new Error("自动切换或换号设置未保存成功，请检查后再开始。");
    }
  }
  return call<BotStatus>("bot_start", { scenario_id: scenarioId, resume_checkpoint: resumeCheckpoint, resume_queue: resumeQueue, stud_start_token: studStartToken });
}

export async function botFinishCurrentMatch(): Promise<BotStatus> {
  return invoke<BotStatus>("bot_finish_current_match");
}

export async function botStop(): Promise<BotStatus> {
  return call<BotStatus>("bot_stop");
}

export async function botCancelPowerAction(): Promise<BotStatus> {
  return call<BotStatus>("bot_cancel_power_action");
}

export async function botPause(): Promise<BotStatus> {
  return call<BotStatus>("bot_pause");
}

export async function botResume(): Promise<BotStatus> {
  return call<BotStatus>("bot_resume");
}

export async function botStepOnce(): Promise<BotStatus> {
  return call<BotStatus>("bot_step_once");
}

export async function botSwitchScenario(
  scenarioId: string,
): Promise<BotStatus> {
  return call<BotStatus>("bot_switch_scenario", { scenario_id: scenarioId });
}

/** B1：`days` 区间天数（默认 7）、`mode` 模式 id（默认 "all" 全模式）。 */
export async function getDailyStats(
  days = 7,
  mode = "all",
): Promise<DailyStats> {
  return call<DailyStats>("get_daily_stats", { days, mode });
}

export async function getLogs(limit: number): Promise<LogEntry[]> {
  return call<LogEntry[]>("get_logs", { limit });
}

/**
 * G36：满级换人一次性测试——后端启动 `intlswaptest` 场景做一次巡检，
 * 返回切换后的 BotStatus；会切换当前运行场景，调用前应在 UI 里说明。
 */
export async function testSwap(): Promise<BotStatus> {
  return call<BotStatus>("test_swap");
}
