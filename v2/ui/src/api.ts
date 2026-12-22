import { invoke } from "@tauri-apps/api/core";
import { singleFlight } from "./statusPolling";
import { createSteamQueueSaveGate, hasBlockingQueueSaveFailure } from "./steamQueueSaveGate";

/**
 * v2 M3 — 全部 Tauri 命令集中在这里，页面只调 api.ts，不直接散写 invoke。
 * 命令名与字段名与后端工人约定一致（见任务书），一字不差。
 *
 * invoke 失败时抛错，
 * 页面捕获后友好降级，绝不白屏、绝不编造数据。
 */

/** 是否在 Tauri webview 内运行（纯浏览器打开时为 false）。 */
export function isTauri(): boolean {
  return (
    typeof window !== "undefined" && "__TAURI_INTERNALS__" in window
  );
}

/** Local build version, identical to the updater and startup log. No network. */
export function getAppVersion(): Promise<string> {
  return call<string>("get_app_version");
}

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

export interface BotStatus {
  resume_offer?: { scenario: string; completed: number; key: number; limits: [number, number] } | null;
  steam_rotation_active?: boolean;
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
    capture_attempts: number;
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
  active_scenario: string | null;
  matches_done: number;
  key_matches: number;
  skipped_matches: number;
  last_action: string | null;
  current_screen?: string | null;
  recent_issue?: LogEntry | null;
  navigation?: {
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

/** G30 预览帧：帧环最新 1 帧 PNG base64（≤640 宽）；无帧时命令返回 Err。 */
export interface PreviewFrameDto {
  png_base64: string;
  width: number;
  height: number;
  black: boolean;
  at: string;
  /** 引擎最近一次分类出的游戏画面中文名（H5 预览芯片；未分类过为 null）。 */
  screen?: string | null;
}

/** 独立预览状态（`preview_status`）：面板按无帧原因分态显示的依据。 */
export interface PreviewStatusDto {
  /** 独立预览线程在跑，或挂机会话在跑（会话帧环同样喂预览）。 */
  running: boolean;
  /** 独立预览最近一次捕获错误（会话运行时为 null）。 */
  error: string | null;
  /** 帧环里是否有帧。 */
  has_frame: boolean;
  /** 最新帧是否基本全黑。 */
  black: boolean;
  /** 最新帧是否陈旧（>10s 无新帧）。 */
  stale: boolean;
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

/** net_status 1s 轮询：不变时复用旧引用，不拖着网络页（155 行目标表）
 * 全量重渲染。曲线只比长度 + 最后一个点（监控每秒追加一点）；最近
 * 对局只比条数 + 首条标识（10s 才刷一次，本就是同一份快照）。 */
export function sameNetStatus(a: NetStatus | null, b: NetStatus): boolean {
  if (!a) return false;
  const curveSame =
    a.curve.length === b.curve.length &&
    (a.curve.length === 0 ||
      a.curve[a.curve.length - 1] === b.curve[b.curve.length - 1]);
  const matchesSame =
    a.recent_matches.length === b.recent_matches.length &&
    a.recent_matches.every(
      (m, i) =>
        m.started_at === b.recent_matches[i].started_at &&
        m.avg_ms === b.recent_matches[i].avg_ms,
    );
  return (
    a.connected === b.connected &&
    a.reason === b.reason &&
    a.servers_total === b.servers_total &&
    a.servers_tested === b.servers_tested &&
    a.monitoring === b.monitoring &&
    a.delay_ms === b.delay_ms &&
    a.delay_source === b.delay_source &&
    a.loss_pct === b.loss_pct &&
    a.remote === b.remote &&
    a.region === b.region &&
    a.mode === b.mode &&
    a.jitter_ms === b.jitter_ms &&
    a.up_pps === b.up_pps &&
    a.down_pps === b.down_pps &&
    a.up_kbps === b.up_kbps &&
    a.down_kbps === b.down_kbps &&
    a.peers === b.peers &&
    a.stun_rtt_ms === b.stun_rtt_ms &&
    a.via_relay === b.via_relay &&
    a.server_rtt_ms === b.server_rtt_ms &&
    a.server_label === b.server_label &&
    a.bars === b.bars &&
    a.ping_status === b.ping_status &&
    a.tcping_ms === b.tcping_ms &&
    a.direction === b.direction &&
    a.speed_tests === b.speed_tests &&
    a.note === b.note &&
    a.game_channel === b.game_channel &&
    a.github_channel === b.github_channel &&
    a.update_source_channel === b.update_source_channel &&
    curveSame &&
    matchesSame
  );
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
  /** 定位到的 eFootball.exe 完整路径（未定位到为 null；W6 游戏本体行用）。 */
  exe_path: string | null;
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
  MenuInputPace?: "Smooth" | "Stable";
  TapHoldMs?: number;
  TapGapMs?: number;
  DpadHoldMs?: number;
  OcrIntervalMs?: number;
  HumanJitterMs?: number;
  IdleTapMinMs?: number;
  IdleTapMaxMs?: number;
  HumanPacingEnabled?: boolean;
  CompatMode?: boolean;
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
  /** 右栏记忆宽度（像素，0 = 用默认比例）。 */
  RightPanelWidth?: number;
  [key: string]: unknown;
}

export interface MyLeagueConfig {
  BuyExpBoost?: boolean;
  ExpBoostLevel?: string;
  BuyCoachBoost?: boolean;
  BuyConditionBoost?: boolean;
  ConditionLevel?: string;
  Difficulty?: string;
  KeyMatchDifficulty?: string;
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
  TransparentClickThrough?: boolean;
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
  /** 系统通知总开关（B5）：关 = 不发任何 OS 级通知。 */
  SystemNotifications?: boolean;
  [key: string]: unknown;
}

export interface FrameDumpConfig {
  Enabled?: boolean;
  IntervalMs?: number;
  [key: string]: unknown;
}

export interface LearningConfig {
  CollectSuspicious?: boolean;
  DiagnosticReplay?: boolean;
  ThrottleSeconds?: number;
  MaxFramesPerDay?: number;
  TeachingEnabled?: boolean;
  TeachingMode?: string;
  TeachingTraceName?: string;
  /** 复现时画面相似度下限（0.5–1，默认 0.82）。 */
  TeachingSimilarity?: number;
  /** 连续失配多少次自动交回正常挂机（默认 3）。 */
  TeachingMaxMisses?: number;
  [key: string]: unknown;
}

export interface DmlAdapter { index: number; name: string; kind: string }
export function inferenceAdapters() { return call<DmlAdapter[]>("inference_adapters"); }

export interface VisionRuntimeConfig {
  ModelsDir?: string;
  Ep?: string;
  OcrEp?: string;
  [key: string]: unknown;
}

export interface OcrPerfConfig {
  DetLimitSideLength?: number;
  LineReread?: boolean;
  PreferInt8?: boolean;
  DesktopSmoothMode?: boolean;
  AutoSyncLexicon?: boolean;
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
  OcrTier?: number;
  OcrTierMigrated?: boolean;
  AutoLaunchGame?: boolean;
  AutoCloseWhenDone?: boolean;
  CloseGameWhenDone?: boolean;
  PowerActionWhenDone?: string;
  PreventSleep?: boolean;
  AutoWindowMode?: boolean;
  BotWindowResolution?: string;
  RestoreWindowOnStop?: boolean;
  MinimizeToTrayOnDone?: boolean;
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
  SteamRotationEnabled?: boolean;
  SteamRotationManualOrder?: boolean;
  SteamRotationAccounts?: string;
  SteamRotationTasks?: string[];
  TaskQueueEnabled?: boolean;
  QueueFailurePolicy?: "stop" | "retry" | "skip";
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
  /** 历史 JSON 段名，设置实际用于进程内推理。 */
  VisionSidecar?: VisionRuntimeConfig;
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
  can_install: boolean;
  release_url: string | null;
  current_version: string;
  latest_version: string;
  notes: string;
  is_prerelease: boolean;
  channel: string;
  source: string;
  download_url: string;
  size: number | null;
  expected_sha256: string | null;
  /** B7：FastGithub 加速是否已应用（hosts 标记段非空即 true）。 */
  accelerated: boolean;
  /** B7：已加速的域名数（未加速时为 0）。 */
  accelerated_domains: number;
}

export interface UpdateProgress {
  phase: string;
  downloaded: number;
  total: number | null;
  version: string;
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
  /** 与 C# `PadBackendInfo.DisplayName` 同款的下拉展示名（G1）。 */
  backend_display: string;
  /** 程序目录代理 DLL 状态文案（G1 第 2 行）。 */
  program_proxy: string;
  /** 游戏进程是否正在运行（G1 第 3 行）。 */
  game_running: boolean;
  /** 定位到的游戏 Binaries\Win64 目录（未定位到为 null，G1 第 4 行）。 */
  game_dir: string | null;
  /** 游戏目录中已投放的代理 DLL 是否旧于随包自带版本（或缺少 xinput1_4.dll）。 */
  proxy_outdated?: boolean;
  /** 旧版代理或缺失原因说明。 */
  proxy_outdated_reason?: string | null;
  /** 游戏进程当前是否已实际加载代理 DLL（仅游戏运行时探测）。 */
  proxy_loaded?: boolean | null;
  /** 游戏当前窗口模式与尺寸。 */
  game_window_mode?: string | null;
}

export interface ManualStopReport {
  summary?: string;
  /** Legacy field; new feedback packages keep the PNG inside the ZIP. */
  shot_path: string;
  has_screenshot?: boolean;
  zip_path: string;
  message: string;
}

export interface DiagReport {
  screenshot_count: number;
  screenshot_requested: boolean;
  summary?: string;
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

/**
 * 带超时的调用：后端个别命令可能一直不返回（更新检查走网络，目标表
 * 懒加载播种、P2P 检测都可能 hang 住），前端此前会无限停在
 * “检查中… / 读取中… / 目标加载中…”。
 * 超时只结束“等待”，不等到的后端调用本身不取消；调用方按失败处理，
 * 显示原因 + 重试按钮。轮询类（bot_status / net_status / get_logs /
 * preview_frame）不走这里：它们失败静默、下一轮重试，超时反而刷屏。
 */
async function callTimed<T>(
  cmd: string,
  ms: number,
  args?: Record<string, unknown>,
): Promise<T> {
  let timer: number | undefined;
  try {
    return await Promise.race([
      invoke<T>(cmd, args),
      new Promise<never>((_, reject) => {
        timer = window.setTimeout(
          () => reject(new Error(`请求超时（${Math.round(ms / 1000)} 秒无响应），请检查网络后重试`)),
          ms,
        );
      }),
    ]);
  } finally {
    if (timer !== undefined) window.clearTimeout(timer);
  }
}

export async function listModules(): Promise<BotModule[]> {
  const modules = await call<BotModule[]>("list_modules");
  return modules.map((module) => {
    if (module.id === "intlweekly") return { ...module, display_name: "每周活动" };
    if (module.id === "intlladder") return { ...module, display_name: "AI排位" };
    return module;
  });
}

/** Specialized tools have their own entry points; keep them out of the general picker. */
export async function listSwitchableModules(): Promise<BotModule[]> {
  return (await listModules()).filter((module) => module.id !== "intlmanualsample" && module.id !== "intlswaptest");
}

export const botStatus = singleFlight(() => call<BotStatus>("bot_status"));

const steamQueueSaveGate = createSteamQueueSaveGate();

export async function getSteamQueueConfig(): Promise<AppConfig> {
  await steamQueueSaveGate.wait();
  return getConfig();
}

export async function botStart(scenarioId: string, resumeCheckpoint = false, resumeQueue = false): Promise<BotStatus> {
  const failed = await steamQueueSaveGate.wait();
  if (failed.size > 0) {
    const cfg = await getConfig();
    if (hasBlockingQueueSaveFailure(failed, cfg.SteamRotationEnabled ?? false, cfg.TaskQueueEnabled ?? false)) {
      throw new Error("自动切换或换号设置未保存成功，请检查后再开始。");
    }
  }
  return call<BotStatus>("bot_start", { scenario_id: scenarioId, resume_checkpoint: resumeCheckpoint, resume_queue: resumeQueue });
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

export function changedConfigFields(before: unknown, after: object): Record<string, unknown> {
  const previous = isConfigObject(before) ? before : {};
  const changes: Record<string, unknown> = {};
  for (const [name, value] of Object.entries(after)) {
    if (JSON.stringify(previous[name]) === JSON.stringify(value)) continue;
    changes[name] = isConfigObject(value)
      ? changedConfigFields(previous[name], value)
      : value;
  }
  return changes;
}

function isConfigObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

export async function patchConfig(config: Record<string, unknown>): Promise<{ pending?: boolean; message: string }> {
  return call("set_config", { config, patch: true });
}

/** 只改右栏宽度，避免整份配置回写覆盖设置页正在编辑的字段。 */
export async function setRightPanelWidth(width: number): Promise<void> {
  return call<void>("set_right_panel_width", { width });
}

export async function getLogs(limit: number): Promise<LogEntry[]> {
  return call<LogEntry[]>("get_logs", { limit });
}

export const netStatus = singleFlight(() => call<NetStatus>("net_status"));

/** 打开游戏内延迟悬浮窗（贴着游戏画面右上角，边打边看）。 */
export async function overlayOpen(): Promise<string> {
  return call<string>("overlay_open");
}

/** 关闭游戏内延迟悬浮窗。 */
export async function overlayClose(): Promise<void> {
  return call<void>("overlay_close");
}

/** 悬浮窗当前是否开着。 */
export async function overlayStatus(): Promise<boolean> {
  return call<boolean>("overlay_status");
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

export async function netMeasureCancel(): Promise<void> {
  return call<void>("net_measure_cancel");
}

// --- C 组工具命令（E 波 UI 迁移接线） ---------------------------------------

/**
 * 环境就绪检查。后端按「配置 + 游戏窗口」指纹缓存 15 秒，避免重复
 * 创建捕获器；用户手动点「重新检测」时传 force=true 立即重测。
 */
export async function getReadiness(force = false): Promise<Readiness> {
  return call<Readiness>("get_readiness", { force });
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

export async function openSamplingDir(): Promise<OkMessage> {
  return call<OkMessage>("open_sampling_dir");
}

export async function openLexiconOverrides(): Promise<OkMessage> {
  return call<OkMessage>("lexicon_overrides_open");
}

export async function reloadLexiconOverrides(): Promise<OkMessage> {
  return call<OkMessage>("lexicon_overrides_reload");
}

export async function syncLexiconOverrides(): Promise<OkMessage> {
  return callTimed<OkMessage>("lexicon_overrides_sync", 15000);
}

export interface LexiconOverrideStatus {
  count: number;
  version: number;
  updated_at?: string | null;
  preview?: string[];
}

export async function lexiconOverridesStatus(): Promise<LexiconOverrideStatus> {
  return call<LexiconOverrideStatus>("lexicon_overrides_status");
}

export async function resetLexiconOverrides(): Promise<OkMessage> {
  return call<OkMessage>("lexicon_overrides_reset");
}

export async function exportConfigSanitized(): Promise<string> {
  return call<string>("config_export_sanitized");
}

export async function importConfigJson(rawJson: string): Promise<OkMessage> {
  return call<OkMessage>("config_import", { raw_json: rawJson });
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
  // 走网络（GitHub Releases API）：后端最坏 30 秒（R2 15s + GitHub 15s 串行），
  // 前端给 35 秒，20 秒会先超时、后端其实还在跑。
  return callTimed<UpdateInfo>("check_update", 35000);
}

/** 启动时自动检查更新的结果（`startup_update_check`）。 */
export interface StartupUpdateCheck {
  checked: boolean;
  available: boolean;
  can_install: boolean;
  latest_version: string;
  auto_download_install: boolean;
  message: string;
}

/**
 * 启动时自动检查更新：C# `AutoCheckUpdateOnStartupAsync` 同款——
 * `CheckOnStartup` 开时本次启动即检查；检查失败不抛错（静默，仅记日志）。
 * 发现新版且 `auto_download_install` 开时，调用方应立即调 `applyUpdate`
 * 安装并重启（本次启动即执行，不是“下次启动生效”）。
 */
export async function startupUpdateCheck(): Promise<StartupUpdateCheck> {
  return callTimed<StartupUpdateCheck>("startup_update_check", 35000);
}

/**
 * 应用更新：后端下载→SHA256 校验→安装→重启。成功时进程退出并拉起新
 * 实例，invoke 本身不会 resolve（webview 随进程一起没了）；失败时
 * reject，原因即后端返回的拒绝/失败文案。下载最长 300 秒，前端给
 * 330 秒超时；进度走 `update-progress` 事件（见 UpdatePage/HomePage）。
 */
export async function applyUpdate(): Promise<string> {
  return callTimed<string>("apply_update", 330000);
}

export async function getChangelog(version?: string): Promise<Changelog> {
  return callTimed<Changelog>("get_changelog", 20000, {
    version: version ?? null,
  });
}

export async function padBackendStatus(): Promise<PadBackendStatus> {
  return call<PadBackendStatus>("pad_backend_status");
}

/** 选目录（系统选目录框；用户取消返回错误）。 */
export interface PickDir {
  path: string;
}

export async function pickDir(initialDir?: string): Promise<PickDir> {
  return call<PickDir>(
    "pick_dir",
    initialDir ? { initial_dir: initialDir } : undefined,
  );
}

/** FastGithub 应用/校验结果（`fastgithub_apply` / `fastgithub_verify`）。 */
export interface FastGithubResult {
  ok: boolean;
  count: number;
  notes: string[];
}

/** 一键加速：测速内核 21 个域名并写入 hosts 标记段。 */
export async function fastgithubApply(): Promise<FastGithubResult> {
  return call<FastGithubResult>("fastgithub_apply");
}

/** 校验修复：逐个关键域名真实验收，失效的换 IP 或摘掉。 */
export async function fastgithubVerify(): Promise<FastGithubResult> {
  return call<FastGithubResult>("fastgithub_verify");
}

/** 还原 hosts：清除 FastGithub 标记段并刷新 DNS。 */
export async function fastgithubRestore(): Promise<string> {
  return call<string>("fastgithub_restore");
}

/** 当前标记段：域名→IP 的 map（空 = 未应用）。 */
export async function fastgithubStatus(): Promise<Record<string, string>> {
  return call<Record<string, string>>("fastgithub_status");
}

/** 域名测速结果行（D5）。 */
export interface GithubHostResult {
  domain: string;
  ip: string | null;
  latency_ms: number | null;
  status: string;
}

/** 域名测速：DNS + TCP 443；`probe` 为真时追加 HTTPS 复验（只测速不改 hosts）。 */
export async function measureGithubHosts(
  domains: string[],
  probe: boolean,
): Promise<GithubHostResult[]> {
  return call<GithubHostResult[]>("measure_github_hosts", { domains, probe });
}

/** 取消正在进行的域名测速。 */
export async function measureGithubHostsCancel(): Promise<void> {
  return call<void>("measure_github_hosts_cancel");
}

export async function proxyInstall(gameDir?: string, forceBackup = false): Promise<OkMessage> {
  return call<OkMessage>("proxy_install", {
    force_backup: forceBackup,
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

/** 系统通知测试（B5）：按已保存的配置发送；开关未开启时后端直接拒绝。 */
export async function systemNotifyTest(): Promise<OkMessage> {
  return call<OkMessage>("system_notify_test");
}

export async function manualStopReport(note?: string, includeScreenshot = true): Promise<ManualStopReport> {
  return call<ManualStopReport>("manual_stop_report", {
    include_screenshot: includeScreenshot,
    note: note && note.trim() ? note.trim() : null,
  });
}

export async function generateDiagReport(note?: string, includeScreenshot = false): Promise<DiagReport> {
  return call<DiagReport>("generate_diag_report", {
    include_screenshot: includeScreenshot,
    note: note && note.trim() ? note.trim() : null,
  });
}

export async function listLogFiles(): Promise<LogFileEntry[]> {
  return callTimed<LogFileEntry[]>("list_log_files", 15000);
}

export async function readLogFile(path: string, limit?: number): Promise<string[]> {
  const r = await callTimed<{ lines: string[] }>("read_log_file", 15000, {
    path,
    limit: limit ?? null,
  });
  return r.lines;
}

export async function deleteLogFile(path: string): Promise<OkMessage> {
  return call<OkMessage>("delete_log_file", { path });
}

// --- 第四波前端补齐：预览 / 换人测试 / LAN / 手动采样 -----------------------

/**
 * 条件取帧：把上一次的时间戳带回去，帧没换时后端返回 null。
 * 预览 200ms 一拍但帧 500ms 才更新一次，这样能省掉重复 PNG 编码和
 * 100–300KB 的 IPC 传输（界面卡顿的主要来源之一）。
 */
export async function previewFrameIfNew(
  lastAt: string | null,
): Promise<PreviewFrameDto | null> {
  return call<PreviewFrameDto | null>("preview_frame_if_new", {
    last_at: lastAt,
  });
}

/**
 * 独立预览：开启（不依赖挂机会话，按游戏窗口取帧进同一帧环）。
 * 会话在跑时只回提示“会话运行中，预览复用会话帧环”，不另开线程。
 */
export async function previewStart(): Promise<string> {
  return call<string>("preview_start");
}

/** 独立预览：停止。 */
export async function previewStop(): Promise<void> {
  return call<void>("preview_stop");
}

/** 独立预览：状态（在跑/最近错误/有无帧/黑帧/陈旧）。 */
export const previewStatus = singleFlight(() => call<PreviewStatusDto>("preview_status"));

/**
 * 实时画面：DWM 零拷贝缩略图（对齐 C# `DwmLivePreview`）。
 * `x/y/w/h` 是预览框在窗口客户区的物理像素矩形（CSS 值 × devicePixelRatio）。
 * 成功返回一句状态文案；找不到游戏窗口 / DWM 拒绝注册时抛错，调用方回退帧流。
 */
export interface DwmSyncInfo {
  message: string;
  source_width: number;
  source_height: number;
}

export async function previewDwmSync(
  x: number,
  y: number,
  w: number,
  h: number,
): Promise<DwmSyncInfo> {
  return call<DwmSyncInfo>("preview_dwm_sync", { x, y, w, h });
}

/** 注销 DWM 缩略图（关预览 / 切页 / 卸载时调用）。 */
export async function previewDwmDetach(): Promise<void> {
  return call<void>("preview_dwm_detach");
}

/** DWM 那一路是否还健康（源窗口有合成表面）。 */
export async function previewDwmStatus(): Promise<boolean> {
  return call<boolean>("preview_dwm_status");
}

/** 临时隐藏/恢复 DWM 缩略图（拖动窗口或滚出可视区时防飘移）。 */
export async function previewDwmSetVisible(visible: boolean): Promise<void> {
  return call<void>("preview_dwm_set_visible", { visible });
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

export interface ManualSampleStatus {
  active: boolean;
  interval_ms: number;
  saved_today: number;
  pending: number;
  dropped_today: number;
}

/** G25：查询当前手动采样状态。 */
export async function manualSampleStatus(): Promise<ManualSampleStatus> {
  return call<ManualSampleStatus>("manual_sample_status");
}

export interface FlowCollectionStatus {
  running: boolean;
  message: string;
  output_dir: string | null;
  steps: Array<{
    id: string;
    name: string;
    result: string;
    detail: string;
    samples: number;
    training_samples: number;
    review_samples: number;
    matches: number;
    dropped: number;
  }>;
}

export function startFlowCollection() {
  return call<FlowCollectionStatus>("collection_start");
}

export function cancelFlowCollection() {
  return call<FlowCollectionStatus>("collection_cancel");
}

export function flowCollectionStatus() {
  return callTimed<FlowCollectionStatus>("collection_status", 5000);
}

export interface SteamAccountCard {
  id: string;
  display_name: string;
  remembered: boolean;
  current: boolean;
}
export interface SteamQueueView {
  resume_count?: number;
  resume_issue?: string | null;
  resume_preview?: { account: number; task: string; played: number; key: number; games: number; keys: number; settled: boolean } | null;
  skipped_tasks?: string[];
  skipped_task_count?: number;
  task_seconds?: Record<string, number>;
  retry_count?: number;
  account_order?: string[];
  phase: "" | "preparing" | "switching" | "running" | "complete" | "failed" | "stopped";
  message: string;
  account_id: string | null;
  task_id: string | null;
  completed_accounts: string[];
  skipped_accounts?: string[];
  login_unconfirmed_accounts?: string[];
  completed_tasks: string[];
  total_accounts: number;
  total_tasks: number;
}
export const steamQueueAccounts = () => call<SteamAccountCard[]>("steam_queue_accounts");
export const steamQueueAvatar = (id: string) => call<string | null>("steam_queue_avatar", { id });
export const steamQueueStatus = () => call<SteamQueueView>("steam_queue_status");
export const queueResumeInfo = (scenario: string) => call<SteamQueueView>("steam_queue_status", { includeResume: true, scenario });
export const steamQueueSave = (enabled?: boolean, accounts?: string[], tasks?: string[], manualOrder?: boolean,
  expected?: { ids: string[]; manual: boolean }, taskQueueEnabled?: boolean,
  queueFailurePolicy?: AppConfig["QueueFailurePolicy"]) => {
  const args = { enabled, accounts, tasks, manualOrder, taskQueueEnabled, queueFailurePolicy };
  const fields = (Object.keys(args) as (keyof typeof args)[]).filter((key) => args[key] !== undefined);
  return steamQueueSaveGate.write(fields, async () => {
    if (expected) {
      const cfg = await getConfig();
      const ids = (cfg.SteamRotationAccounts ?? "").split(/[\s,，]+/).filter(Boolean);
      if (JSON.stringify(ids) !== JSON.stringify(expected.ids) || (cfg.SteamRotationManualOrder ?? true) !== expected.manual) {
        throw new Error("账号选择或顺序已在别处变更，未覆盖。请重新打开此页再排序。");
      }
    }
    return call<SteamQueueView>("steam_queue_save", args);
  });
};
export const steamQueueStop = () => call<SteamQueueView>("steam_queue_stop");
