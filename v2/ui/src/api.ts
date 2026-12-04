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
  match_id?: string;
}

/** G30 预览帧：帧环最新 1 帧 PNG base64（≤640 宽）；无帧时命令返回 Err。 */
export interface PreviewFrameDto {
  png_base64: string;
  width: number;
  height: number;
  black: boolean;
  at: string;
}

/** G29 LAN 监控服务状态。 */
export interface LanStatus {
  running: boolean;
  url: string;
  port: number;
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
  /** 三通道状态：ok / down / unknown（C 组扩展；老后端缺失时为 undefined）。 */
  game_channel?: string;
  github_channel?: string;
  update_source_channel?: string;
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
  DpadHoldMs?: number;
  OcrIntervalMs?: number;
  HumanJitterMs?: number;
  IdleTapMinMs?: number;
  IdleTapMaxMs?: number;
  HumanPacingEnabled?: boolean;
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
  Repository?: string;
  PrimaryBaseUrl?: string;
  CheckOnStartup?: boolean;
  IncludePrerelease?: boolean;
  AutoDownloadInstall?: boolean;
  [key: string]: unknown;
}

export interface AppearanceConfig {
  MotionMode?: number;
  World?: string;
  Backdrop?: string;
  GlassTint?: number;
  [key: string]: unknown;
}

export interface MyLeagueConfig {
  BuyExpBoost?: boolean;
  ExpBoostLevel?: string;
  BuyCoachBoost?: boolean;
  BuyConditionBoost?: boolean;
  ConditionLevel?: string;
  Difficulty?: string;
  AutoSwapMaxLevel?: boolean;
  AutoSwapEveryMatches?: number;
  StopAfterMatches?: number;
  StopAfterKeyMatches?: number;
  OnlyKeyMatches?: boolean;
  SkipNormalMatchDelaySeconds?: number;
  [key: string]: unknown;
}

export interface WeeklyConfig {
  EventLevel?: string;
  StopAfterMatches?: number;
  AfterCompleteModule?: string;
  [key: string]: unknown;
}

export interface AiLadderConfig {
  StopAtDivision?: number;
  StopAfterMatches?: number;
  StopAtRating?: number;
  [key: string]: unknown;
}

export interface StudTrainingConfig {
  BuyGoalkeeperCount?: number;
  BuyOutfieldCount?: number;
  TrainGoalkeepers?: boolean;
  SkillCardCount?: number;
  SkillCardAll?: boolean;
  [key: string]: unknown;
}

export interface AudioConfig {
  MuteGame?: boolean;
  [key: string]: unknown;
}

export interface BackgroundParkingConfig {
  Enabled?: boolean;
  WatchdogIntervalMs?: number;
  [key: string]: unknown;
}

export interface VirtualDisplayParkConfig {
  Enabled?: boolean;
  DesktopWidth?: number;
  DesktopHeight?: number;
  [key: string]: unknown;
}

export interface ScheduleConfig {
  Enabled?: boolean;
  StartTime?: string;
  EndTime?: string;
  DailyCapHours?: number;
  DriftMinutes?: number;
  RestDayChancePercent?: number;
  [key: string]: unknown;
}

export interface PostMatchActivityConfig {
  AutoAdvanceWeeklyTasks?: boolean;
  [key: string]: unknown;
}

export interface NotifyConfig {
  WebhookUrl?: string;
  InstanceName?: string;
  OnStop?: boolean;
  OnError?: boolean;
  OnMatchDone?: boolean;
  OnMaxLevel?: boolean;
  OnWarnLog?: boolean;
  OnRunningSummary?: boolean;
  SummaryIntervalMinutes?: number;
  DailySendLimit?: number;
  MergeMinutes?: number;
  [key: string]: unknown;
}

export interface FrameDumpConfig {
  Enabled?: boolean;
  IntervalMs?: number;
  [key: string]: unknown;
}

export interface LearningConfig {
  CollectSuspicious?: boolean;
  ThrottleSeconds?: number;
  MaxFramesPerDay?: number;
  TeachingEnabled?: boolean;
  TeachingMode?: string;
  TeachingTraceName?: string;
  [key: string]: unknown;
}

export interface VisionSidecarConfig {
  Enabled?: boolean;
  [key: string]: unknown;
}

export interface UnlimitedOcrConfig {
  Endpoint?: string;
  [key: string]: unknown;
}

export interface OcrPerfConfig {
  DetLimitSideLength?: number;
  LineReread?: boolean;
  [key: string]: unknown;
}

export interface PadConfig {
  Backend?: number;
  [key: string]: unknown;
}

export interface PadTakeoverConfig {
  HidePhysicalGamepad?: boolean;
  [key: string]: unknown;
}

export interface MonitorConfig {
  Enabled?: boolean;
  Port?: number;
  Token?: string;
  [key: string]: unknown;
}

export interface LogConfigFields {
  MaxLogFiles?: number;
  LogRetentionDays?: number;
  FileLogLevel?: string;
}

export interface AppConfig {
  SchemaVersion?: number;
  Theme?: string;
  CaptureMode?: number;
  OcrEngine?: number;
  AutoLaunchGame?: boolean;
  AutoCloseWhenDone?: boolean;
  FileLogEnabled?: boolean;
  MaxLogFiles?: number;
  LogRetentionDays?: number;
  FileLogLevel?: string;
  PreviewIntervalMs?: number;
  ShowRuntimeLog?: boolean;
  DryRun?: boolean;
  Timing?: TimingConfig;
  Hotkey?: HotkeyConfig;
  Update?: UpdateConfig;
  Appearance?: AppearanceConfig;
  MyLeague?: MyLeagueConfig;
  Weekly?: WeeklyConfig;
  AiLadder?: AiLadderConfig;
  StudTraining?: StudTrainingConfig;
  Audio?: AudioConfig;
  BackgroundParking?: BackgroundParkingConfig;
  VirtualDisplayPark?: VirtualDisplayParkConfig;
  Schedule?: ScheduleConfig;
  PostMatchActivity?: PostMatchActivityConfig;
  Notify?: NotifyConfig;
  Monitor?: MonitorConfig;
  FrameDump?: FrameDumpConfig;
  Learning?: LearningConfig;
  VisionSidecar?: VisionSidecarConfig;
  UnlimitedOcr?: UnlimitedOcrConfig;
  OcrPerf?: OcrPerfConfig;
  Pad?: PadConfig;
  HidHide?: PadTakeoverConfig;
  GamePaths?: { IntlSettingsTool?: string; [key: string]: unknown };
  [key: string]: unknown;
}

/** C 组工具命令的 DTO（snake_case，与 v2/src-tauri/src/tools.rs 1:1）。 */
export interface OkMessage {
  ok: boolean;
  message: string;
}

export interface Readiness {
  pad_ok: boolean;
  capture_ok: boolean;
  ocr_ok: boolean;
  game_found: boolean;
  schedule_summary: string;
  note: string;
}

export interface GamePathResult {
  found: boolean;
  path: string | null;
  message: string;
}

export interface UpdateInfo {
  available: boolean;
  current_version: string;
  latest_version: string;
  notes: string;
  is_prerelease: boolean;
}

export interface Changelog {
  versions: string[];
  body: string;
}

export interface PadBackendStatus {
  backend: string;
  proxy_installed: boolean;
  proxy_path: string | null;
  message: string;
}

export interface ManualStopReport {
  shot_path: string;
  zip_path: string;
  message: string;
}

export interface DiagReport {
  zip_path: string;
  file_count: number;
}

export interface LogFileEntry {
  name: string;
  path: string;
  size: number;
  created_at: string;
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

/**
 * F20：后端返回 null/非对象时不再让调用方拿到 null 去读 cfg.Theme
 * （旧报错会被误读为别的错），直接抛一句明确的错。
 */
export async function getConfig(): Promise<AppConfig> {
  const cfg = await call<AppConfig | null>("get_config");
  if (cfg === null || cfg === undefined || typeof cfg !== "object") {
    throw new Error("后端 get_config 未返回有效配置（返回为空）");
  }
  return cfg;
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

export async function netMeasureCancel(): Promise<void> {
  return call<void>("net_measure_cancel");
}

// --- C 组工具命令（E 波 UI 迁移接线） ---------------------------------------

export async function getReadiness(): Promise<Readiness> {
  return call<Readiness>("get_readiness");
}

export async function launchGame(): Promise<OkMessage> {
  return call<OkMessage>("launch_game");
}

export async function openGameSettings(): Promise<OkMessage> {
  return call<OkMessage>("open_game_settings");
}

export async function openGameDir(): Promise<OkMessage> {
  return call<OkMessage>("open_game_dir");
}

export async function detectGamePath(): Promise<GamePathResult> {
  return call<GamePathResult>("detect_game_path");
}

export async function openPath(path: string, reveal: boolean): Promise<OkMessage> {
  return call<OkMessage>("open_path", { path, reveal });
}

export async function openUrl(url: string): Promise<OkMessage> {
  return call<OkMessage>("open_url", { url });
}

export async function rescueGameWindow(): Promise<OkMessage> {
  return call<OkMessage>("rescue_game_window");
}

export async function fixFullscreen(): Promise<OkMessage> {
  return call<OkMessage>("fix_fullscreen");
}

export async function checkUpdate(): Promise<UpdateInfo> {
  return call<UpdateInfo>("check_update");
}

export async function getChangelog(version?: string): Promise<Changelog> {
  return call<Changelog>("get_changelog", { version: version ?? null });
}

export async function padBackendStatus(): Promise<PadBackendStatus> {
  return call<PadBackendStatus>("pad_backend_status");
}

export async function proxyInstall(gameDir?: string): Promise<OkMessage> {
  return call<OkMessage>("proxy_install", {
    game_dir: gameDir && gameDir.trim() ? gameDir.trim() : null,
  });
}

export async function proxyRemove(): Promise<OkMessage> {
  return call<OkMessage>("proxy_remove");
}

export async function notifyTest(
  webhookUrl: string,
  instanceName: string,
): Promise<OkMessage> {
  return call<OkMessage>("notify_test", {
    webhook_url: webhookUrl,
    instance_name: instanceName,
  });
}

export async function manualStopReport(note?: string): Promise<ManualStopReport> {
  return call<ManualStopReport>("manual_stop_report", {
    note: note && note.trim() ? note.trim() : null,
  });
}

export async function generateDiagReport(note?: string): Promise<DiagReport> {
  return call<DiagReport>("generate_diag_report", {
    note: note && note.trim() ? note.trim() : null,
  });
}

export async function listLogFiles(): Promise<LogFileEntry[]> {
  return call<LogFileEntry[]>("list_log_files");
}

export async function readLogFile(path: string, limit?: number): Promise<string[]> {
  const r = await call<{ lines: string[] }>("read_log_file", {
    path,
    limit: limit ?? null,
  });
  return r.lines;
}

export async function deleteLogFile(path: string): Promise<OkMessage> {
  return call<OkMessage>("delete_log_file", { path });
}

// --- 第四波前端补齐：预览 / 换人测试 / LAN / 手动采样 -----------------------

/** G30：帧环最新 1 帧（PNG base64）；无帧时抛错，调用方按“暂无预览帧”展示。 */
export async function previewFrame(): Promise<PreviewFrameDto> {
  return call<PreviewFrameDto>("preview_frame");
}

/**
 * G36：满级换人一次性测试——后端启动 `intlswaptest` 场景做一次巡检，
 * 返回切换后的 BotStatus；会切换当前运行场景，调用前应在 UI 里说明。
 */
export async function testSwap(): Promise<BotStatus> {
  return call<BotStatus>("test_swap");
}

/** G29：启动 LAN 监控服务；已在跑时返回当前地址。需 Monitor.Enabled 已保存开启。 */
export async function lanStart(): Promise<string> {
  return call<string>("lan_start");
}

/** G29：停止 LAN 监控服务。 */
export async function lanStop(): Promise<void> {
  return call<void>("lan_stop");
}

/** G29：LAN 监控服务状态（未启动时 running=false、url/port 为空/0）。 */
export async function lanStatus(): Promise<LanStatus> {
  return call<LanStatus>("lan_status");
}

/** G25：开始手动采样（按 FrameDump.IntervalMs 把帧环最新帧存到 data/captures/<日期>/）。 */
export async function manualSampleStart(): Promise<OkMessage> {
  return call<OkMessage>("manual_sample_start");
}

/** G25：停止手动采样，返回本次已存帧数。 */
export async function manualSampleStop(): Promise<OkMessage> {
  return call<OkMessage>("manual_sample_stop");
}
