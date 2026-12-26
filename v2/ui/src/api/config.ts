import { call, callTimed, type OkMessage } from "./core";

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
  IdleTapMode?: "Smart" | "Custom";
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
  AutoSkipDivision?: boolean;
  StopAtDivision?: number;
  StopAfterMatches?: number;
  StopAtRating?: number;
  [key: string]: unknown;
}

export interface StudTrainingConfig {
  BuyEnabled?: boolean;
  TrainEnabled?: boolean;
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
export function rerunInferenceCalibration() { return call<void>("rerun_inference_calibration"); }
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
  SleepOnOutage?: boolean;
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

export async function exportConfigFile(): Promise<string | null> {
  return call<string | null>("config_export_file");
}

export async function pickConfigImportFile(): Promise<string | null> {
  return call<string | null>("config_pick_import_file");
}

export async function importConfigJson(rawJson: string): Promise<OkMessage> {
  return call<OkMessage>("config_import", { raw_json: rawJson });
}
