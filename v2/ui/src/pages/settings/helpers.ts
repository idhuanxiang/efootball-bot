import type { ReactNode } from "react";
import type { AppConfig } from "../../api";
import type { MotionMode } from "../../motion";

export const MOTION_ID_TO_MODE: Record<MotionMode, number> = {
  system: 0,
  full: 1,
  reduced: 2,
};

export const MOTION_MODE_TO_ID: Record<number, MotionMode> = {
  0: "system",
  1: "full",
  2: "reduced",
};

/** C# HotkeyConfig.SpecDisplay：修饰键顺序 Win/Ctrl/Shift/Alt。 */
export function keyName(vk: number): string {
  if ((vk >= 0x41 && vk <= 0x5a) || (vk >= 0x30 && vk <= 0x39))
    return String.fromCharCode(vk);
  if (vk >= 0x70 && vk <= 0x87) return `F${vk - 0x6f}`;
  switch (vk) {
    case 0x0d: return "Enter";
    case 0x1b: return "Esc";
    case 0x09: return "Tab";
    case 0x20: return "空格";
    case 0x21: return "PageUp";
    case 0x22: return "PageDown";
    case 0x23: return "End";
    case 0x24: return "Home";
    case 0x2d: return "Insert";
    case 0x2e: return "Delete";
    default: return `0x${vk.toString(16).toUpperCase().padStart(2, "0")}`;
  }
}

export function specDisplay(vk: number, modifiers: number, isMouse: boolean): string {
  let out = "";
  if (modifiers & 8) out += "Win+";
  if (modifiers & 2) out += "Ctrl+";
  if (modifiers & 4) out += "Shift+";
  if (modifiers & 1) out += "Alt+";
  if (isMouse) {
    out +=
      vk === 1 ? "鼠标左键"
      : vk === 2 ? "鼠标右键"
      : vk === 4 ? "鼠标中键"
      : vk === 5 ? "鼠标侧键1"
      : vk === 6 ? "鼠标侧键2"
      : `鼠标键${vk}`;
  } else {
    out += keyName(vk);
  }
  return out;
}

/** 把用户输入的键名（A / T / F5 / Enter …）解析为虚拟键码，解析失败返回 null。 */
export function parseKeyText(text: string): number | null {
  const t = text.trim().toUpperCase();
  if (/^[A-Z0-9]$/.test(t)) return t.charCodeAt(0);
  const f = /^F([1-9]|1[0-2])$/.exec(t);
  if (f) return 0x6f + Number(f[1]);
  switch (t) {
    case "ENTER": return 0x0d;
    case "ESC": case "ESCAPE": return 0x1b;
    case "TAB": return 0x09;
    case "SPACE": case "空格": return 0x20;
    case "PAGEUP": return 0x21;
    case "PAGEDOWN": return 0x22;
    case "END": return 0x23;
    case "HOME": return 0x24;
    case "INSERT": return 0x2d;
    case "DELETE": return 0x2e;
    default: return null;
  }
}

/** 捕获式录制：把 KeyboardEvent.code 解析为虚拟键码（F7）。 */
export function parseKeyCode(code: string): number | null {
  if (/^Key[A-Z]$/.test(code)) return code.charCodeAt(3);
  if (/^Digit[0-9]$/.test(code)) return code.charCodeAt(5);
  const f = /^F([1-9]|1[0-2])$/.exec(code);
  if (f) return 0x6f + Number(f[1]);
  switch (code) {
    case "Enter": case "NumpadEnter": return 0x0d;
    case "Escape": return 0x1b;
    case "Tab": return 0x09;
    case "Space": return 0x20;
    case "PageUp": return 0x21;
    case "PageDown": return 0x22;
    case "End": return 0x23;
    case "Home": return 0x24;
    case "Insert": return 0x2d;
    case "Delete": return 0x2e;
    case "ArrowLeft": return 0x25;
    case "ArrowUp": return 0x26;
    case "ArrowRight": return 0x27;
    case "ArrowDown": return 0x28;
    default: return null;
  }
}

export function modifiersFromEvent(e: { ctrlKey: boolean; shiftKey: boolean; altKey: boolean; metaKey: boolean }): number {
  let m = 0;
  if (e.altKey) m |= 1;
  if (e.ctrlKey) m |= 2;
  if (e.shiftKey) m |= 4;
  if (e.metaKey) m |= 8;
  return m;
}

/** 可编辑设置的 schema 默认值，供“单项恢复默认”用。旧 OCR 引擎字段由后端兼容。 */
export const SCHEMA_DEFAULTS: AppConfig = {
  CaptureMode: 1,
  OcrTier: 0,
  OcrTierMigrated: true,
  AutoLaunchGame: false,
  AutoCloseWhenDone: false,
  CloseGameWhenDone: false,
  PowerActionWhenDone: "",
  SleepOnOutage: false,
  PreventSleep: false,
  AutoWindowMode: true,
  BotWindowResolution: "1280x720",
  RestoreWindowOnStop: true,
  MinimizeToTrayOnDone: false,
  FileLogEnabled: true,
  MaxLogFiles: 10,
  LogRetentionDays: 7,
  FileLogLevel: "Debug",
  PreviewIntervalMs: 50,
  ShowRuntimeLog: true,
  DryRun: false,
  Timing: {
    MenuInputPace: "Smooth",
    TapHoldMs: 130,
    TapGapMs: 220,
    OcrIntervalMs: 900,
    HumanJitterMs: 90,
    IdleTapMode: "Smart",
    IdleTapMinMs: 1000,
    IdleTapMaxMs: 4000,
    HumanPacingEnabled: true,
    CompatMode: false,
  },
  Hotkey: {
    VirtualKey: 0x54,
    IsMouse: false,
    Modifiers: 2,
    Enabled: true,
    ResumeVirtualKey: 0,
    ResumeModifiers: 0,
    ResumeIsMouse: false,
  },
  Update: { CheckOnStartup: true, IncludePrerelease: false, AutoDownloadInstall: false },
  Appearance: { World: "Glass", Backdrop: "Acrylic", GlassTint: 50 },
  BackgroundParking: { Enabled: true, TransparentClickThrough: false },
  VirtualDisplayPark: { Enabled: false },
  Schedule: { Enabled: false, StartTime: "09:00", EndTime: "23:30", DailyCapHours: 6, DriftMinutes: 20 },
  PostMatchActivity: { AutoAdvanceWeeklyTasks: false },
  VisionSidecar: { ModelsDir: "", Ep: "auto", OcrEp: "auto" },
  OcrPerf: {
    DetLimitSideLength: 0,
    LineReread: false,
    DesktopSmoothMode: false,
    AutoSyncLexicon: false,
  },
  Monitor: {
    Enabled: false,
    Port: 8787,
    Token: "",
  },
  Pad: { Backend: 1 },
  HidHide: { HidePhysicalGamepad: true },
  Notify: {
    WebhookUrl: "",
    InstanceName: "",
    OnStop: true,
    OnError: true,
    OnMatchDone: true,
    OnMaxLevel: true,
    OnWarnLog: true,
    OnRunningSummary: false,
    SummaryIntervalMinutes: 60,
    DailySendLimit: 50,
    MergeMinutes: 5,
    SystemNotifications: true,
  },
  FrameDump: { Enabled: false, IntervalMs: 10000 },
  Learning: {
    CollectSuspicious: false,
    ThrottleSeconds: 60,
    TeachingEnabled: false,
    TeachingMode: "Off",
    TeachingTraceName: "demo",
    DiagnosticReplay: false,
    TeachingSimilarity: 0.75,
    TeachingMaxMisses: 3,
  },
};

export function getByPath(obj: AppConfig, path: string): unknown {
  let cur: unknown = obj;
  for (const part of path.split(".")) {
    if (cur === null || typeof cur !== "object") return undefined;
    cur = (cur as Record<string, unknown>)[part];
  }
  return cur;
}

export function setByPath(obj: AppConfig, path: string, value: unknown): void {
  const parts = path.split(".");
  let cur: Record<string, unknown> = obj as unknown as Record<string, unknown>;
  for (let i = 0; i < parts.length - 1; i++) {
    const p = parts[i];
    if (cur[p] === null || typeof cur[p] !== "object") cur[p] = {};
    cur = cur[p] as Record<string, unknown>;
  }
  cur[parts[parts.length - 1]] = value;
}

/** 设置子页签 id（与 ToolsPage 的 SettingsTab 同构；跳转用）。 */
export type SettingsTabId =
  | "anti"
  | "tasks"
  | "capture"
  | "pad"
  | "log";

/** 行 → 所属子页签（B2 全局搜索命中后“前往「X」”用；无页签的行不跳转）。 */
export const ROW_TAB: Record<string, SettingsTabId> = {
  "background-parking": "anti",
  "compat-mode": "anti",
  "config-backup": "anti",
  "menu-input-pace": "pad",
  "pad-human-pacing": "pad",
  "tap-hold": "pad",
  "tap-gap": "pad",
  schedule: "tasks",
  "prevent-sleep": "tasks",
  "auto-close": "tasks",
  "minimize-tray": "tasks",
  "close-game-done": "tasks",
  "power-action-done": "tasks",
  "sleep-on-outage": "tasks",
  "virtual-display-park": "anti",
  "hotkey-enabled": "anti",
  "hotkey-main": "anti",
  "hotkey-resume": "anti",
  "post-match-activity": "tasks",
  "idle-tap": "tasks",
  "inference-Ep": "capture",
  "inference-OcrEp": "capture",
  "inference-recheck": "capture",
  capture: "capture",
  "ocr-engine": "capture",
  "ocr-interval": "capture",
  "ocr-perf": "capture",
  "desktop-smooth-mode": "capture",
  "lexicon-overrides": "capture",
  "preview-interval": "capture",
  motion: "anti",
  "pad-backend": "pad",
  "pad-takeover": "pad",

  notify: "log",
  lan: "log",
  "file-log": "log",
  "log-retention": "log",
  "file-log-level": "log",
  "show-runtime-log": "log",
};

export const TAB_NAMES: Record<SettingsTabId, string> = {
  anti: "通用",
  tasks: "作息与任务",
  capture: "画面与识别",
  pad: "手柄与输入",
  log: "通知与日志",
};

export interface RowDef {
  id: string;
  section: string;
  title: string;
  /** 行说明：字符串或富文本（如高亮词、bullet 列表）。 */
  desc: ReactNode;
  /** desc 为富文本时供搜索用的纯文本（默认用 desc 的字符串形态）。 */
  descText?: string;
  /** 原版「建议保持/建议开启/仅测试版」类小徽标。 */
  badge?: string;
  /** 原版黄色警告行（如“全屏模式无法移出”）。 */
  warn?: string;
  /** 宽表单条目：说明在上、控件在下（C# 版整块卡片形态）。 */
  stack?: boolean;
  details?: RowDef["render"];
  keywords: string;
  /** 参与 dirty 比较与恢复默认的配置路径（点分，如 Timing.HumanPacingEnabled）。 */
  paths?: string[];
  /** 条件行：不满足时整行隐藏（v1.2.6 跟进后暂无条件行，字段保留备用）。 */
  show?: (d: AppConfig) => boolean;
  render: (draft: AppConfig, patch: (fn: (d: AppConfig) => void) => void) => ReactNode;
}

/** 递归合并：以 `snap`（旧快照）为准，把 `draft` 里与它不同的字段写进 `target`。 */
export function mergeDirty<T>(target: T, snap: T, draft: T): T {
  if (snap === draft) return target;
  if (
    snap === null ||
    draft === null ||
    typeof snap !== "object" ||
    typeof draft !== "object" ||
    Array.isArray(snap) ||
    Array.isArray(draft)
  ) {
    return draft;
  }
  const out: Record<string, unknown> = { ...(target as Record<string, unknown>) };
  for (const k of Object.keys(draft as Record<string, unknown>)) {
    out[k] = mergeDirty(
      (target as Record<string, unknown>)?.[k],
      (snap as Record<string, unknown>)[k],
      (draft as Record<string, unknown>)[k],
    );
  }
  return out as T;
}
