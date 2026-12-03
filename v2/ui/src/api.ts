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

/**
 * NetStatus：与后端 v2-net 的 net_status 1:1（snake_case JSON 键）。
 * 延迟类字段 -1 表示未知；loss_pct 为 -1 时表示未知。
 */
export interface NetStatus {
  connected: boolean;
  reason: string;
  servers_total: number;
  servers_tested: number;
  monitoring: boolean;
  delay_ms: number;
  delay_source: string;
  loss_pct: number;
  remote: string;
  region: string;
  mode: string;
  jitter_ms: number;
  up_pps: number;
  down_pps: number;
  up_kbps: number;
  down_kbps: number;
  peers: number;
  stun_rtt_ms: number;
  via_relay: boolean;
  server_rtt_ms: number;
  server_label: string;
  bars: number;
  ping_status: string;
  tcping_ms: number;
  direction: string;
  speed_tests: string;
  note: string;
  curve: number[];
  recent_matches: MatchSummaryDto[];
}

export interface MatchSummaryDto {
  started_at: string;
  mode: string;
  remote: string;
  region: string;
  min_ms: number;
  avg_ms: number;
  max_ms: number;
  p95_ms: number;
  jitter_ms: number;
  loss_pct: number;
  samples: number;
  duration_sec: number;
  grade: string;
  bars: number;
  tcping_ms: number;
}

export interface TargetDto {
  id: number;
  label: string;
  kind: string;
  country: string;
  region: string;
  ip: string;
  port: number;
  use_icmp: boolean;
  monitor: boolean;
  last_ms: number;
}

export interface P2pStatus {
  enabled: boolean;
  tcp_enabled: boolean;
  diagnose: string;
}

/** 新增目标的输入（label 可空，后端补默认名）。 */
export interface AddTargetInput {
  label: string;
  kind: string;
  ip: string;
  port: number;
  use_icmp: boolean;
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

export async function netMeasureAll(): Promise<{ id: number; ms: number }[]> {
  return call<{ id: number; ms: number }[]>("net_measure_all");
}

export async function netTargets(): Promise<TargetDto[]> {
  return call<TargetDto[]>("net_targets");
}

export async function netAddTarget(input: AddTargetInput): Promise<TargetDto> {
  return call<TargetDto>("net_add_target", { input });
}

export async function netRemoveTarget(id: number): Promise<void> {
  return call<void>("net_remove_target", { id });
}

export async function netSetMonitor(id: number, on: boolean): Promise<void> {
  return call<void>("net_set_monitor", { id, on });
}

export async function netStartMonitor(csv: boolean): Promise<void> {
  return call<void>("net_start_monitor", { csv });
}

export async function netStopMonitor(): Promise<void> {
  return call<void>("net_stop_monitor");
}

export async function netRecentMatches(): Promise<MatchSummaryDto[]> {
  return call<MatchSummaryDto[]>("net_recent_matches");
}

export async function netP2pStatus(): Promise<P2pStatus> {
  return call<P2pStatus>("net_p2p_status");
}

export async function netP2pEnable(
  exePath: string,
  tcpToo: boolean,
): Promise<string> {
  return call<string>("net_p2p_enable", { exe_path: exePath, tcp_too: tcpToo });
}

export async function netP2pDisable(): Promise<string> {
  return call<string>("net_p2p_disable");
}

export async function netOverlaySetVisible(visible: boolean): Promise<void> {
  return call<void>("net_overlay_set_visible", { visible });
}
