import { invoke } from "@tauri-apps/api/core";

/**
 * v2 M3 — 全部 Tauri 命令集中在这里，页面只调 api.ts，不直接散写 invoke。
 * 命令名与字段名与后端工人约定一致（见任务书），一字不差。
 *
 * 后端命令除 ping 外尚未接线（M3 后端接线中）：invoke 失败时抛错，
 * 页面捕获后友好降级，绝不白屏、绝不编造数据。
 */

/** 是否在 Tauri webview 内运行（纯浏览器打开时为 false）。 */
export function isTauri(): boolean {
  return (
    typeof window !== "undefined" && "__TAURI_INTERNALS__" in window
  );
}

export interface BotModule {
  id: string;
  display_name: string;
  summary: string;
  handoff_eligible: boolean;
}

export interface BotStatus {
  running: boolean;
  paused: boolean;
  stopped: boolean;
  active_scenario: string | null;
  matches_done: number;
  key_matches: number;
  skipped_matches: number;
  last_action: string | null;
  last_error: string | null;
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

export interface NetStatus {
  connected: boolean;
  reason: string;
  servers_total: number;
  servers_tested: number;
}

/**
 * AppConfig：与 v2-core config.rs 1:1（PascalCase 键名、枚举按数字）。
 * 这里只给设置页用到的段落强类型；其余字段经索引签名原样保留，
 * set_config 回传整份对象时未知字段不丢失。
 */
export interface TimingConfig {
  TapHoldMs?: number;
  TapGapMs?: number;
  OcrIntervalMs?: number;
  [key: string]: unknown;
}

export interface HotkeyConfig {
  VirtualKey?: number;
  IsMouse?: boolean;
  Modifiers?: number;
  Enabled?: boolean;
  ResumeVirtualKey?: number;
  ResumeIsMouse?: boolean;
  ResumeModifiers?: number;
  [key: string]: unknown;
}

export interface UpdateConfig {
  CheckOnStartup?: boolean;
  IncludePrerelease?: boolean;
  AutoDownloadInstall?: boolean;
  [key: string]: unknown;
}

export interface AppearanceConfig {
  MotionMode?: number;
  [key: string]: unknown;
}

export interface AppConfig {
  SchemaVersion?: number;
  Theme?: string;
  CaptureMode?: number;
  OcrEngine?: number;
  AutoLaunchGame?: boolean;
  AutoCloseWhenDone?: boolean;
  FileLogEnabled?: boolean;
  PreviewIntervalMs?: number;
  ShowRuntimeLog?: boolean;
  Timing?: TimingConfig;
  Hotkey?: HotkeyConfig;
  Update?: UpdateConfig;
  Appearance?: AppearanceConfig;
  [key: string]: unknown;
}

/** 把 invoke 失败翻译成一句人话；调用方直接展示。 */
export function friendlyInvokeError(err: unknown): string {
  if (!isTauri()) return "未在 Tauri 内运行（纯浏览器打开，后端命令不可用）";
  const msg = err instanceof Error ? err.message : String(err);
  if (/not found|no command|unknown/i.test(msg))
    return "后端命令尚未接入（M3 后端接线中）";
  return `后端调用失败：${msg}`;
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  return invoke<T>(cmd, args);
}

export async function ping(): Promise<string> {
  return call<string>("ping");
}

export async function listModules(): Promise<BotModule[]> {
  return call<BotModule[]>("list_modules");
}

export async function botStatus(): Promise<BotStatus> {
  return call<BotStatus>("bot_status");
}

export async function botStart(scenarioId: string): Promise<BotStatus> {
  return call<BotStatus>("bot_start", { scenario_id: scenarioId });
}

export async function botStop(): Promise<BotStatus> {
  return call<BotStatus>("bot_stop");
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

export async function getDailyStats(): Promise<DailyStats> {
  return call<DailyStats>("get_daily_stats");
}

export async function getConfig(): Promise<AppConfig> {
  return call<AppConfig>("get_config");
}

export async function setConfig(config: AppConfig): Promise<void> {
  return call<void>("set_config", { config });
}

export async function getLogs(limit: number): Promise<LogEntry[]> {
  return call<LogEntry[]>("get_logs", { limit });
}

export async function netStatus(): Promise<NetStatus> {
  return call<NetStatus>("net_status");
}
