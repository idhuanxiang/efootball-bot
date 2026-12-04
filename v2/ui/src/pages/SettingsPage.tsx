import { useCallback, useEffect, useMemo, useState } from "react";
import type { ReactNode } from "react";
import {
  friendlyInvokeError,
  getConfig,
  listLogFiles,
  notifyTest,
  openPath,
  padBackendStatus,
  proxyInstall,
  proxyRemove,
  setConfig,
} from "../api";
import type { AppConfig, PadBackendStatus } from "../api";
import { useTheme } from "../theme";
import { THEME_ID_TO_NAME } from "../theme";
import type { ThemeId } from "../theme";
import { useMotion } from "../motion";
import type { MotionMode } from "../motion";
import { LanPanel } from "../components/LanPanel";
import {
  AccentButton,
  Card,
  Checkbox,
  GhostButton,
  Muted,
  NumberField,
  PageContainer,
  SectionTitle,
  SettingRow,
  Toggle,
} from "../components/ui";
import { MotionGate, ThemePicker } from "../components/ThemeControls";

/**
 * 设置页。搜索行为参考 C# MainWindow.SettingsSearch.cs：
 * 空格分隔多词全命中、150ms 防抖；仅过滤本页的精选子集。
 * 字段名与 v2-core config.rs 的 AppConfig（PascalCase）逐一对过，
 * 不确定的字段不放进本页；保存时回传整份 get_config 的对象，
 * 未知字段原样保留。
 *
 * F 组已按缺口表补齐（F1–F13、F15–F19；F14 局域网监控 UI 在第四波接
 * lan_start/lan_stop/lan_status，服务本身由后端 lan_server.rs 提供）。
 * 以加载时的配置为快照，dirty = 当前值与快照不同；“仅显示改动”
 * 开关过滤只显示 dirty 行；每行恢复按钮把该项恢复为 schema 默认值。
 */

const THEME_NAME_TO_ID: Record<string, ThemeId> = {
  Obsidian: "obsidian",
  Silver: "silver",
  Violet: "violet",
  Emerald: "emerald",
  Crimson: "crimson",
  Sky: "sky",
};

const MOTION_ID_TO_MODE: Record<MotionMode, number> = {
  system: 0,
  full: 1,
  reduced: 2,
};

/** C# HotkeyConfig.SpecDisplay：修饰键顺序 Win/Ctrl/Shift/Alt。 */
function keyName(vk: number): string {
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

function specDisplay(vk: number, modifiers: number, isMouse: boolean): string {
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
function parseKeyText(text: string): number | null {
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
function parseKeyCode(code: string): number | null {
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

function modifiersFromEvent(e: { ctrlKey: boolean; shiftKey: boolean; altKey: boolean; metaKey: boolean }): number {
  let m = 0;
  if (e.altKey) m |= 1;
  if (e.ctrlKey) m |= 2;
  if (e.shiftKey) m |= 4;
  if (e.metaKey) m |= 8;
  return m;
}

/** schema 默认值（v2-core config.rs 的 Default 实现），供“单项恢复默认”用。 */
const SCHEMA_DEFAULTS: AppConfig = {
  CaptureMode: 1,
  OcrEngine: 2,
  AutoLaunchGame: false,
  AutoCloseWhenDone: false,
  FileLogEnabled: true,
  MaxLogFiles: 10,
  LogRetentionDays: 7,
  FileLogLevel: "Debug",
  PreviewIntervalMs: 50,
  ShowRuntimeLog: true,
  DryRun: false,
  Timing: {
    TapHoldMs: 130,
    TapGapMs: 220,
    OcrIntervalMs: 900,
    HumanJitterMs: 90,
    IdleTapMinMs: 1000,
    IdleTapMaxMs: 4000,
    HumanPacingEnabled: true,
  },
  Hotkey: { VirtualKey: 0x54, IsMouse: false, Modifiers: 2, Enabled: true },
  Update: { CheckOnStartup: true, IncludePrerelease: false, AutoDownloadInstall: false },
  Appearance: { World: "Glass", Backdrop: "Acrylic", GlassTint: 50 },
  BackgroundParking: { Enabled: true },
  VirtualDisplayPark: { Enabled: false },
  Schedule: { Enabled: false, StartTime: "09:00", EndTime: "23:30", DailyCapHours: 6, DriftMinutes: 20 },
  PostMatchActivity: { AutoAdvanceWeeklyTasks: false },
  VisionSidecar: { Enabled: false },
  UnlimitedOcr: { Endpoint: "http://127.0.0.1:10000/v1/chat/completions" },
  OcrPerf: { DetLimitSideLength: 0, LineReread: false },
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
  },
  FrameDump: { Enabled: false, IntervalMs: 10000 },
  Learning: { CollectSuspicious: false, ThrottleSeconds: 60, TeachingEnabled: false, TeachingMode: "Off", TeachingTraceName: "demo" },
};

function getByPath(obj: AppConfig, path: string): unknown {
  let cur: unknown = obj;
  for (const part of path.split(".")) {
    if (cur === null || typeof cur !== "object") return undefined;
    cur = (cur as Record<string, unknown>)[part];
  }
  return cur;
}

function setByPath(obj: AppConfig, path: string, value: unknown): void {
  const parts = path.split(".");
  let cur: Record<string, unknown> = obj as unknown as Record<string, unknown>;
  for (let i = 0; i < parts.length - 1; i++) {
    const p = parts[i];
    if (cur[p] === null || typeof cur[p] !== "object") cur[p] = {};
    cur = cur[p] as Record<string, unknown>;
  }
  cur[parts[parts.length - 1]] = value;
}

interface RowDef {
  id: string;
  section: string;
  title: string;
  desc: string;
  keywords: string;
  /** 参与 dirty 比较与恢复默认的配置路径（点分，如 Timing.HumanPacingEnabled）。 */
  paths?: string[];
  /** 条件行：不满足时整行隐藏（如 UnlimitedOcr 地址框只在选 UnlimitedOcr 时展开）。 */
  show?: (d: AppConfig) => boolean;
  render: (draft: AppConfig, patch: (fn: (d: AppConfig) => void) => void) => ReactNode;
}

function Select({
  value,
  onChange,
  options,
  ariaLabel,
}: {
  value: number | string;
  onChange: (v: string) => void;
  options: { value: number | string; label: string }[];
  ariaLabel: string;
}) {
  return (
    <select
      value={value}
      aria-label={ariaLabel}
      onChange={(e) => onChange(e.target.value)}
      className="rounded-lg px-2 py-1.5 text-sm outline-none"
      style={{
        background: "var(--side-left)",
        color: "var(--text-primary)",
        border: "1px solid var(--border)",
      }}
    >
      {options.map((o) => (
        <option key={String(o.value)} value={o.value}>
          {o.label}
        </option>
      ))}
    </select>
  );
}

function TextInput({
  value,
  onChange,
  ariaLabel,
  placeholder,
  widthClass = "w-64",
}: {
  value: string;
  onChange: (v: string) => void;
  ariaLabel: string;
  placeholder?: string;
  widthClass?: string;
}) {
  return (
    <input
      value={value}
      onChange={(e) => onChange(e.target.value)}
      aria-label={ariaLabel}
      placeholder={placeholder}
      className={`${widthClass} rounded-lg px-2 py-1.5 text-sm outline-none`}
      style={{
        background: "var(--side-left)",
        color: "var(--text-primary)",
        border: "1px solid var(--border)",
      }}
    />
  );
}

/** 小数数字框（作息每日上限·小时，0.5 步进；失焦时 clamp，与 NumberField 同款不打架规则）。 */
function DecimalField({
  value,
  onChange,
  min,
  max,
  suffix,
  ariaLabel,
}: {
  value: number;
  onChange: (next: number) => void;
  min?: number;
  max?: number;
  suffix?: string;
  ariaLabel: string;
}) {
  const [text, setText] = useState(String(value));
  useEffect(() => {
    setText((prev) => {
      const n = Number(prev);
      return prev !== "" && Number.isFinite(n) && n === value ? prev : String(value);
    });
  }, [value]);
  const commit = (raw: string) => {
    const n = Number(raw);
    if (raw.trim() === "" || !Number.isFinite(n)) {
      setText(String(value));
      return;
    }
    const clamped = Math.min(max ?? Infinity, Math.max(min ?? -Infinity, n));
    onChange(clamped);
    setText(String(clamped));
  };
  return (
    <span className="inline-flex items-center gap-1">
      <input
        type="number"
        step={0.5}
        value={text}
        min={min}
        max={max}
        aria-label={ariaLabel}
        onChange={(e) => {
          const raw = e.target.value;
          setText(raw);
          if (raw.trim() === "" || raw === "-" || raw.endsWith(".")) return;
          const n = Number(raw);
          if (Number.isFinite(n)) onChange(n);
        }}
        onBlur={(e) => commit(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") commit((e.target as HTMLInputElement).value);
        }}
        className="w-20 rounded-lg px-2 py-1.5 text-sm outline-none"
        style={{
          background: "var(--side-left)",
          color: "var(--text-primary)",
          border: "1px solid var(--border)",
        }}
      />
      {suffix ? (
        <span className="text-sm" style={{ color: "var(--text-muted)" }}>
          {suffix}
        </span>
      ) : null}
    </span>
  );
}

export default function SettingsPage({
  focusSection,
}: {
  /** 外部导航带入的分组（如底部状态栏作息胶囊 → “重要设定”）；只作初始过滤，可手动清除。 */
  focusSection?: string | null;
}) {
  const { theme, setTheme } = useTheme();
  const { mode: motionMode } = useMotion();
  const [draft, setDraft] = useState<AppConfig | null>(null);
  const [snapshot, setSnapshot] = useState<AppConfig | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [saveMsg, setSaveMsg] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [query, setQuery] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState("");
  const [hotkeyText, setHotkeyText] = useState("T");
  const [hotkeyInvalid, setHotkeyInvalid] = useState(false);
  const [showDirtyOnly, setShowDirtyOnly] = useState(false);
  const [sectionOnly, setSectionOnly] = useState<string | null>(null);
  // F7 捕获式录制
  const [capturing, setCapturing] = useState(false);
  const [captureMsg, setCaptureMsg] = useState<string | null>(null);
  // F11 手柄后端
  const [padStatus, setPadStatus] = useState<PadBackendStatus | null>(null);
  const [padMsg, setPadMsg] = useState<string | null>(null);
  const [padBusy, setPadBusy] = useState<string | null>(null);
  const [gameDir, setGameDir] = useState("");
  // F13 通知测试（带草稿值测，不脏写配置）
  const [notifyMsg, setNotifyMsg] = useState<string | null>(null);
  const [notifyBusy, setNotifyBusy] = useState(false);
  // F17 打开采样目录
  const [samplingMsg, setSamplingMsg] = useState<string | null>(null);
  const [samplingBusy, setSamplingBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      const cfg = await getConfig();
      setDraft(cfg);
      setSnapshot(structuredClone(cfg));
      setLoadError(null);
      // 配置里的主题与本地主题同步（配置为准，只在不一致时应用一次）。
      if (cfg.Theme && THEME_NAME_TO_ID[cfg.Theme]) {
        const id = THEME_NAME_TO_ID[cfg.Theme];
        if (id !== theme) setTheme(id);
      }
      const vk = cfg.Hotkey?.VirtualKey;
      if (typeof vk === "number") setHotkeyText(keyName(vk));
    } catch (err) {
      setLoadError(friendlyInvokeError(err));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    if (focusSection) setSectionOnly(focusSection);
  }, [focusSection]);

  const loadPadStatus = useCallback(async () => {
    try {
      setPadStatus(await padBackendStatus());
    } catch {
      setPadStatus(null);
    }
  }, []);

  useEffect(() => {
    void loadPadStatus();
  }, [loadPadStatus]);

  // F7：捕获式录制监听（keydown / mousedown，支持鼠标键；Esc 取消）。
  useEffect(() => {
    if (!capturing) return;
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      if (e.key === "Escape" && e.code === "Escape") {
        setCapturing(false);
        setCaptureMsg("已取消录制");
        return;
      }
      const vk = parseKeyCode(e.code);
      if (vk === null) {
        setCaptureMsg(`该按键无法录制（${e.code}），请换一个键或按 Esc 取消`);
        return;
      }
      const mods = modifiersFromEvent(e);
      setDraft((prev) => {
        if (!prev) return prev;
        const next = structuredClone(prev);
        next.Hotkey = { ...(next.Hotkey ?? {}), VirtualKey: vk, IsMouse: false, Modifiers: mods };
        return next;
      });
      setHotkeyText(keyName(vk));
      setHotkeyInvalid(false);
      setCapturing(false);
      setCaptureMsg(`已录制：${specDisplay(vk, mods, false)}`);
    };
    const onMouse = (e: MouseEvent) => {
      if ((e.target as HTMLElement | null)?.closest?.("[data-capture-ui]")) return;
      e.preventDefault();
      const vk = e.button === 0 ? 1 : e.button === 2 ? 2 : e.button === 1 ? 4 : null;
      if (vk === null) {
        setCaptureMsg("该鼠标键无法录制，请换一个键或按 Esc 取消");
        return;
      }
      const mods = modifiersFromEvent(e);
      setDraft((prev) => {
        if (!prev) return prev;
        const next = structuredClone(prev);
        next.Hotkey = { ...(next.Hotkey ?? {}), VirtualKey: vk, IsMouse: true, Modifiers: mods };
        return next;
      });
      setHotkeyText("");
      setCapturing(false);
      setCaptureMsg(`已录制：${specDisplay(vk, mods, true)}`);
    };
    const onCtx = (e: MouseEvent) => e.preventDefault();
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("mousedown", onMouse, true);
    window.addEventListener("contextmenu", onCtx, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("mousedown", onMouse, true);
      window.removeEventListener("contextmenu", onCtx, true);
    };
  }, [capturing]);

  // 搜索防抖 150ms（与 C# SettingsSearch 同款）。
  useEffect(() => {
    const t = window.setTimeout(() => setDebouncedQuery(query.trim()), 150);
    return () => window.clearTimeout(t);
  }, [query]);

  const patch = useCallback((fn: (d: AppConfig) => void) => {
    setDraft((prev) => {
      if (!prev) return prev;
      const next = structuredClone(prev);
      fn(next);
      return next;
    });
  }, []);

  const save = useCallback(async () => {
    if (!draft) return;
    setSaving(true);
    setSaveMsg(null);
    // 主题与减弱动态是本地状态，保存时同步写入配置（与 C# 回写 PageTransition 镜像同理）。
    const toSave: AppConfig = structuredClone(draft);
    toSave.Theme = THEME_ID_TO_NAME[theme];
    toSave.Appearance = {
      ...(toSave.Appearance ?? {}),
      MotionMode: MOTION_ID_TO_MODE[motionMode],
    };
    try {
      await setConfig(toSave);
      setDraft(toSave);
      setSnapshot(structuredClone(toSave));
      setSaveMsg("已保存");
    } catch (err) {
      setSaveMsg(`保存失败：${friendlyInvokeError(err)}`);
    } finally {
      setSaving(false);
    }
  }, [draft, theme, motionMode]);

  const isDirty = useCallback(
    (row: RowDef): boolean => {
      if (!draft || !snapshot || !row.paths) return false;
      return row.paths.some(
        (p) =>
          JSON.stringify(getByPath(draft, p)) !==
          JSON.stringify(getByPath(snapshot, p)),
      );
    },
    [draft, snapshot],
  );

  const resetRow = useCallback(
    (row: RowDef) => {
      if (!row.paths) return;
      patch((c) => {
        for (const p of row.paths ?? []) {
          const def = getByPath(SCHEMA_DEFAULTS, p);
          if (def !== undefined) setByPath(c, p, structuredClone(def));
        }
      });
    },
    [patch],
  );

  const onProxyInstall = async () => {
    setPadBusy("install");
    setPadMsg(null);
    try {
      const r = await proxyInstall(gameDir.trim() ? gameDir : undefined);
      setPadMsg(r.message);
      await loadPadStatus();
    } catch (err) {
      setPadMsg(friendlyInvokeError(err));
    } finally {
      setPadBusy(null);
    }
  };

  const onProxyRemove = async () => {
    setPadBusy("remove");
    setPadMsg(null);
    try {
      const r = await proxyRemove();
      setPadMsg(r.message);
      await loadPadStatus();
    } catch (err) {
      setPadMsg(friendlyInvokeError(err));
    } finally {
      setPadBusy(null);
    }
  };

  const onNotifyTest = async (d: AppConfig) => {
    const url = d.Notify?.WebhookUrl?.trim() ?? "";
    if (!url) {
      setNotifyMsg("请先填写 Webhook URL");
      return;
    }
    setNotifyBusy(true);
    setNotifyMsg(null);
    try {
      const r = await notifyTest(url, d.Notify?.InstanceName ?? "");
      setNotifyMsg(r.message || "测试通知已发送");
    } catch (err) {
      setNotifyMsg(friendlyInvokeError(err));
    } finally {
      setNotifyBusy(false);
    }
  };

  const onOpenSamplingDir = async () => {
    setSamplingBusy(true);
    setSamplingMsg(null);
    try {
      const files = await listLogFiles();
      const first = files[0]?.path ?? "";
      const i = Math.max(first.lastIndexOf("/"), first.lastIndexOf("\\"));
      // 日志在 data/logs 下；data 目录 = 日志目录的上级。
      const logsDir = i > 0 ? first.slice(0, i) : "";
      const j = Math.max(logsDir.lastIndexOf("/"), logsDir.lastIndexOf("\\"));
      const dataDir = j > 0 ? logsDir.slice(0, j) : "";
      if (!dataDir) throw new Error("暂无日志文件，无法定位 data 目录");
      try {
        const r = await openPath(`${dataDir}/samples`, false);
        setSamplingMsg(r.message || "已打开采样目录");
      } catch {
        const r = await openPath(dataDir, false);
        setSamplingMsg(`采样目录（data/samples）不存在，已打开 data 目录：${r.message || ""}`);
      }
    } catch (err) {
      setSamplingMsg(friendlyInvokeError(err));
    } finally {
      setSamplingBusy(false);
    }
  };

  const rows: RowDef[] = useMemo(
    () => [
      // ---- 重要设定 F1–F5 ----
      {
        id: "background-parking",
        section: "重要设定",
        title: "后台停靠",
        desc: "挂机开始时把游戏窗口移出屏幕停靠，停止时还原原位置。",
        keywords: "后台 停靠 移出屏幕 background parking",
        paths: ["BackgroundParking.Enabled"],
        render: (d, p) => (
          <Toggle
            label="后台停靠"
            checked={d.BackgroundParking?.Enabled ?? true}
            onChange={(v) =>
              p((c) => {
                c.BackgroundParking = { ...(c.BackgroundParking ?? {}), Enabled: v };
              })
            }
          />
        ),
      },
      {
        id: "human-pacing",
        section: "重要设定",
        title: "拟人节奏",
        desc: "按键时长/间隔改用随机化分布，并按小概率插入「犹豫」停顿；抖动幅度（毫秒）越大越像人。",
        keywords: "拟人 节奏 抖动 human pacing jitter",
        paths: ["Timing.HumanPacingEnabled", "Timing.HumanJitterMs"],
        render: (d, p) => (
          <span className="flex items-center gap-2">
            <Toggle
              label="拟人节奏"
              checked={d.Timing?.HumanPacingEnabled ?? true}
              onChange={(v) =>
                p((c) => {
                  c.Timing = { ...(c.Timing ?? {}), HumanPacingEnabled: v };
                })
              }
            />
            <NumberField
              value={d.Timing?.HumanJitterMs ?? 90}
              ariaLabel="拟人抖动毫秒"
              min={0}
              max={1000}
              suffix="ms"
              onChange={(v) =>
                p((c) => {
                  c.Timing = { ...(c.Timing ?? {}), HumanJitterMs: v };
                })
              }
            />
          </span>
        ),
      },
      {
        id: "schedule",
        section: "重要设定",
        title: "作息调度",
        desc: "只在每日活跃时段内挂机；到每日上限或时段外自动停；启停时间每天随机漂移。",
        keywords: "作息 调度 时间 上限 漂移 schedule 休息",
        paths: ["Schedule.Enabled", "Schedule.StartTime", "Schedule.EndTime", "Schedule.DailyCapHours", "Schedule.DriftMinutes"],
        render: (d, p) => (
          <span className="flex flex-wrap items-center gap-2">
            <Toggle
              label="作息调度"
              checked={d.Schedule?.Enabled ?? false}
              onChange={(v) =>
                p((c) => {
                  c.Schedule = { ...(c.Schedule ?? {}), Enabled: v };
                })
              }
            />
            <TextInput
              value={d.Schedule?.StartTime ?? "09:00"}
              ariaLabel="作息开始时间"
              placeholder="09:00"
              widthClass="w-20"
              onChange={(v) =>
                p((c) => {
                  c.Schedule = { ...(c.Schedule ?? {}), StartTime: v };
                })
              }
            />
            <span style={{ color: "var(--text-muted)" }}>–</span>
            <TextInput
              value={d.Schedule?.EndTime ?? "23:30"}
              ariaLabel="作息结束时间"
              placeholder="23:30"
              widthClass="w-20"
              onChange={(v) =>
                p((c) => {
                  c.Schedule = { ...(c.Schedule ?? {}), EndTime: v };
                })
              }
            />
            <DecimalField
              value={d.Schedule?.DailyCapHours ?? 6}
              ariaLabel="每日挂机上限小时"
              min={0}
              max={24}
              suffix="h/天"
              onChange={(v) =>
                p((c) => {
                  c.Schedule = { ...(c.Schedule ?? {}), DailyCapHours: v };
                })
              }
            />
            <NumberField
              value={d.Schedule?.DriftMinutes ?? 20}
              ariaLabel="漂移分钟"
              min={0}
              max={120}
              suffix="分钟漂移"
              onChange={(v) =>
                p((c) => {
                  c.Schedule = { ...(c.Schedule ?? {}), DriftMinutes: v };
                })
              }
            />
          </span>
        ),
      },
      {
        id: "virtual-display-park",
        section: "重要设定",
        title: "虚拟显示器后台",
        desc: "启用虚拟显示器停靠（替代「移出屏幕」式后台停靠）。仅测试版生效。",
        keywords: "虚拟显示器 后台 virtual display",
        paths: ["VirtualDisplayPark.Enabled"],
        render: (d, p) => (
          <Toggle
            label="虚拟显示器后台"
            checked={d.VirtualDisplayPark?.Enabled ?? false}
            onChange={(v) =>
              p((c) => {
                c.VirtualDisplayPark = { ...(c.VirtualDisplayPark ?? {}), Enabled: v };
              })
            }
          />
        ),
      },
      {
        id: "post-match-activity",
        section: "重要设定",
        title: "赛后活动任务",
        desc: "赛后自动完成（推进）周任务；关闭时只执行退出。",
        keywords: "赛后 活动 任务 周任务 post match activity",
        paths: ["PostMatchActivity.AutoAdvanceWeeklyTasks"],
        render: (d, p) => (
          <Toggle
            label="赛后自动完成周任务"
            checked={d.PostMatchActivity?.AutoAdvanceWeeklyTasks ?? false}
            onChange={(v) =>
              p((c) => {
                c.PostMatchActivity = { ...(c.PostMatchActivity ?? {}), AutoAdvanceWeeklyTasks: v };
              })
            }
          />
        ),
      },
      // ---- 挂机节奏 F6 ----
      {
        id: "idle-tap",
        section: "挂机节奏",
        title: "比赛中点按间隔",
        desc: "比赛中挂机按 A 的间隔区间（秒），0.2s–30s。",
        keywords: "点按 间隔 比赛 idle tap",
        paths: ["Timing.IdleTapMinMs", "Timing.IdleTapMaxMs"],
        render: (d, p) => (
          <span className="flex items-center gap-2">
            <NumberField
              value={Math.round((d.Timing?.IdleTapMinMs ?? 1000) / 1000)}
              ariaLabel="比赛中点按间隔下限秒"
              min={0}
              max={30}
              suffix="s –"
              onChange={(v) =>
                p((c) => {
                  c.Timing = { ...(c.Timing ?? {}), IdleTapMinMs: v * 1000 };
                })
              }
            />
            <NumberField
              value={Math.round((d.Timing?.IdleTapMaxMs ?? 4000) / 1000)}
              ariaLabel="比赛中点按间隔上限秒"
              min={0}
              max={30}
              suffix="s"
              onChange={(v) =>
                p((c) => {
                  c.Timing = { ...(c.Timing ?? {}), IdleTapMaxMs: v * 1000 };
                })
              }
            />
          </span>
        ),
      },
      // ---- 捕获与识别 F8–F10 ----
      {
        id: "capture",
        section: "捕获与识别",
        title: "画面捕获后端",
        desc: "WGC 为默认；DXGI 为旧后端。",
        keywords: "捕获 后端 dxgi wgc 画面 截图 capture",
        paths: ["CaptureMode"],
        render: (d, p) => (
          <Select
            value={d.CaptureMode ?? 1}
            ariaLabel="画面捕获后端"
            options={[
              { value: 1, label: "WGC（默认）" },
              { value: 0, label: "DXGI" },
            ]}
            onChange={(v) =>
              p((c) => {
                c.CaptureMode = Number(v);
              })
            }
          />
        ),
      },
      {
        id: "ocr-engine",
        section: "捕获与识别",
        title: "OCR 识别引擎",
        desc: "SimdPaddle 为默认；Windows 引擎已删除。",
        keywords: "ocr 识别 引擎 rapid simdpaddle unlimited sidecar",
        paths: ["OcrEngine"],
        render: (d, p) => (
          <Select
            value={d.OcrEngine ?? 2}
            ariaLabel="OCR 识别引擎"
            options={[
              { value: 2, label: "SimdPaddle（默认）" },
              { value: 0, label: "RapidV6" },
              { value: 3, label: "UnlimitedOcr" },
              { value: 4, label: "Sidecar" },
            ]}
            onChange={(v) =>
              p((c) => {
                c.OcrEngine = Number(v);
              })
            }
          />
        ),
      },
      {
        id: "unlimited-ocr-endpoint",
        section: "捕获与识别",
        title: "Unlimited-OCR 服务地址",
        desc: "OpenAI 兼容 chat/completions 地址；仅当 OCR 引擎为 UnlimitedOcr 时展开。",
        keywords: "unlimited ocr 服务 地址 endpoint vllm",
        paths: ["UnlimitedOcr.Endpoint"],
        show: (d) => d.OcrEngine === 3,
        render: (d, p) => (
          <TextInput
            value={d.UnlimitedOcr?.Endpoint ?? "http://127.0.0.1:10000/v1/chat/completions"}
            ariaLabel="Unlimited-OCR 服务地址"
            onChange={(v) =>
              p((c) => {
                c.UnlimitedOcr = { ...(c.UnlimitedOcr ?? {}), Endpoint: v };
              })
            }
          />
        ),
      },
      {
        id: "vision-sidecar",
        section: "捕获与识别",
        title: "交给 vision-svc",
        desc: "把画面捕获/推理交给 vision-svc 进程（sidecar）；关闭则走进程内推理。",
        keywords: "vision sidecar 视觉 进程",
        paths: ["VisionSidecar.Enabled"],
        render: (d, p) => (
          <Toggle
            label="交给 vision-svc"
            checked={d.VisionSidecar?.Enabled ?? false}
            onChange={(v) =>
              p((c) => {
                c.VisionSidecar = { ...(c.VisionSidecar ?? {}), Enabled: v };
              })
            }
          />
        ),
      },
      {
        id: "ocr-perf",
        section: "捕获与识别",
        title: "OCR 性能档",
        desc: "默认 = 历史行为；提速 640 = 检测长边上限 640px，更快但可能略损精度。",
        keywords: "ocr 性能 提速 640 检测",
        paths: ["OcrPerf.DetLimitSideLength"],
        render: (d, p) => (
          <Select
            value={d.OcrPerf?.DetLimitSideLength ?? 0}
            ariaLabel="OCR 性能档"
            options={[
              { value: 0, label: "默认" },
              { value: 640, label: "提速 640" },
            ]}
            onChange={(v) =>
              p((c) => {
                c.OcrPerf = { ...(c.OcrPerf ?? {}), DetLimitSideLength: Number(v) };
              })
            }
          />
        ),
      },
      // ---- 按键时序（已有） ----
      {
        id: "tap-hold",
        section: "按键时序",
        title: "单键保持时长",
        desc: "每次按键按住的时间。",
        keywords: "按键 保持 时长 tap hold 按住",
        paths: ["Timing.TapHoldMs"],
        render: (d, p) => (
          <NumberField
            value={d.Timing?.TapHoldMs ?? 130}
            ariaLabel="单键保持时长（毫秒）"
            min={50}
            max={5000}
            suffix="ms"
            onChange={(v) =>
              p((c) => {
                // F3：clamp 不在这里做（NumberField 失焦时才 clamp），
                // 否则逐位输入 130 会被每敲一键截断。
                c.Timing = { ...(c.Timing ?? {}), TapHoldMs: v };
              })
            }
          />
        ),
      },
      {
        id: "tap-gap",
        section: "按键时序",
        title: "按键间隔",
        desc: "两次按键之间的间隔。",
        keywords: "按键 间隔 tap gap",
        paths: ["Timing.TapGapMs"],
        render: (d, p) => (
          <NumberField
            value={d.Timing?.TapGapMs ?? 220}
            ariaLabel="按键间隔（毫秒）"
            min={50}
            max={5000}
            suffix="ms"
            onChange={(v) =>
              p((c) => {
                c.Timing = { ...(c.Timing ?? {}), TapGapMs: v };
              })
            }
          />
        ),
      },
      {
        id: "ocr-interval",
        section: "按键时序",
        title: "屏幕识别间隔",
        desc: "每隔多久识别一次画面。",
        keywords: "识别 间隔 ocr 屏幕 帧率",
        paths: ["Timing.OcrIntervalMs"],
        render: (d, p) => (
          <NumberField
            value={d.Timing?.OcrIntervalMs ?? 900}
            ariaLabel="屏幕识别间隔（毫秒）"
            min={100}
            max={10000}
            suffix="ms"
            onChange={(v) =>
              p((c) => {
                c.Timing = { ...(c.Timing ?? {}), OcrIntervalMs: v };
              })
            }
          />
        ),
      },
      // ---- 启动与结束（已有） ----
      {
        id: "auto-launch",
        section: "启动与结束",
        title: "自动启动游戏",
        desc: "挂机开始时自动启动游戏本体。",
        keywords: "启动 游戏 自动 launch game",
        paths: ["AutoLaunchGame"],
        render: (d, p) => (
          <Toggle
            label="自动启动游戏"
            checked={d.AutoLaunchGame ?? false}
            onChange={(v) => p((c) => { c.AutoLaunchGame = v; })}
          />
        ),
      },
      {
        id: "auto-close",
        section: "启动与结束",
        title: "完成后自动关闭",
        desc: "挂机全部完成后自动关闭程序。",
        keywords: "关闭 完成 结束 自动 close",
        paths: ["AutoCloseWhenDone"],
        render: (d, p) => (
          <Toggle
            label="完成后自动关闭"
            checked={d.AutoCloseWhenDone ?? false}
            onChange={(v) => p((c) => { c.AutoCloseWhenDone = v; })}
          />
        ),
      },
      // ---- 手柄 F11–F12 ----
      {
        id: "pad-backend",
        section: "手柄",
        title: "手柄后端",
        desc: "进程内代理（默认，投放 xinput 代理 DLL）或 ViGEmBus 驱动后端。",
        keywords: "手柄 后端 代理 vigem xinput pad",
        paths: ["Pad.Backend"],
        render: (d, p) => (
          <span className="flex min-w-0 max-w-full flex-col items-end gap-2">
            <Select
              value={d.Pad?.Backend ?? 1}
              ariaLabel="手柄后端"
              options={[
                { value: 1, label: "进程内代理（默认）" },
                { value: 0, label: "ViGEmBus" },
              ]}
              onChange={(v) =>
                p((c) => {
                  c.Pad = { ...(c.Pad ?? {}), Backend: Number(v) };
                })
              }
            />
            <span
              className="max-w-full break-all text-right text-xs"
              style={{ color: "var(--text-secondary)" }}
            >
              {padStatus ? padStatus.message : "正在读取手柄后端状态…"}
            </span>
            <span className="flex flex-wrap items-center gap-2">
              <TextInput
                value={gameDir}
                onChange={setGameDir}
                ariaLabel="游戏目录（手动输入）"
                placeholder="游戏目录（留空自动定位，如 …\Binaries\Win64）"
                widthClass="w-72"
              />
              <GhostButton
                disabled={padBusy !== null}
                onClick={() => void onProxyInstall()}
              >
                {padBusy === "install" ? "投放中…" : "投放代理"}
              </GhostButton>
              <GhostButton
                disabled={padBusy !== null}
                onClick={() => void onProxyRemove()}
              >
                {padBusy === "remove" ? "撤回中…" : "撤回代理"}
              </GhostButton>
              <GhostButton
                disabled={padBusy !== null}
                onClick={() => {
                  setPadBusy("status");
                  void loadPadStatus().finally(() => setPadBusy(null));
                }}
              >
                重新检测
              </GhostButton>
            </span>
            {padMsg ? (
              <span
                className="max-w-full break-all text-right text-xs"
                style={{ color: "var(--text-secondary)" }}
              >
                {padMsg}
              </span>
            ) : null}
          </span>
        ),
      },
      {
        id: "pad-takeover",
        section: "手柄",
        title: "手柄接管",
        desc: "挂机时禁止真实手柄输入，把 XInput 玩家 1 完全交给虚拟手柄。",
        keywords: "手柄 接管 真实手柄 禁用 hide pad takeover",
        paths: ["HidHide.HidePhysicalGamepad"],
        render: (d, p) => (
          <Toggle
            label="挂机时禁止真实手柄输入"
            checked={d.HidHide?.HidePhysicalGamepad ?? true}
            onChange={(v) =>
              p((c) => {
                c.HidHide = { ...(c.HidHide ?? {}), HidePhysicalGamepad: v };
              })
            }
          />
        ),
      },
      // ---- 热键 F7 ----
      {
        id: "hotkey-enabled",
        section: "热键",
        title: "启用全局热键",
        desc: "主热键：第一次按暂停，暂停中再按彻底停止。",
        keywords: "热键 全局 暂停 停止 hotkey ctrl t",
        paths: ["Hotkey.Enabled"],
        render: (d, p) => (
          <Toggle
            label="启用全局热键"
            checked={d.Hotkey?.Enabled ?? true}
            onChange={(v) =>
              p((c) => {
                c.Hotkey = { ...(c.Hotkey ?? {}), Enabled: v };
              })
            }
          />
        ),
      },
      {
        id: "hotkey-main",
        section: "热键",
        title: "主热键",
        desc: "输入键名（如 T、F5、Enter），勾选修饰键；或点「点击记录」后按一次键/鼠标键直接录制。",
        keywords: "热键 主热键 按键 ctrl shift alt win 录制 鼠标",
        paths: ["Hotkey.VirtualKey", "Hotkey.IsMouse", "Hotkey.Modifiers"],
        render: (d, p) => {
          const mods = d.Hotkey?.Modifiers ?? 2;
          const vk = d.Hotkey?.VirtualKey ?? 0x54;
          const isMouse = d.Hotkey?.IsMouse ?? false;
          const toggleMod = (bit: number) =>
            p((c) => {
              const cur = c.Hotkey?.Modifiers ?? 2;
              c.Hotkey = { ...(c.Hotkey ?? {}), Modifiers: cur ^ bit };
            });
          return (
            <span className="flex flex-wrap items-center gap-2">
              <input
                value={hotkeyText}
                aria-label="主热键键名"
                onChange={(e) => {
                  const text = e.target.value;
                  setHotkeyText(text);
                  const parsed = parseKeyText(text);
                  if (parsed !== null) {
                    setHotkeyInvalid(false);
                    p((c) => {
                      c.Hotkey = { ...(c.Hotkey ?? {}), VirtualKey: parsed, IsMouse: false };
                    });
                  } else {
                    setHotkeyInvalid(text.trim().length > 0);
                  }
                }}
                className="w-20 rounded-lg px-2 py-1.5 text-sm outline-none"
                style={{
                  background: "var(--side-left)",
                  color: "var(--text-primary)",
                  border: hotkeyInvalid
                    ? "1px solid var(--danger)"
                    : "1px solid var(--border)",
                }}
              />
              {(
                [
                  ["Ctrl", 2],
                  ["Shift", 4],
                  ["Alt", 1],
                  ["Win", 8],
                ] as const
              ).map(([label, bit]) => (
                <label
                  key={label}
                  className="flex cursor-pointer items-center gap-1 text-sm"
                >
                  <Checkbox
                    checked={(mods & bit) !== 0}
                    onChange={() => toggleMod(bit)}
                    label={label}
                  />
                  {label}
                </label>
              ))}
              <span data-capture-ui>
                <GhostButton
                  onClick={() => {
                    setCaptureMsg(null);
                    setCapturing((c) => !c);
                  }}
                >
                  {capturing ? "录制中…点此取消" : "点击记录"}
                </GhostButton>
              </span>
              <span
                className="text-sm"
                style={{ color: "var(--text-secondary)" }}
              >
                {capturing
                  ? "请按一次键或点一次鼠标键（Esc 取消）…"
                  : specDisplay(vk, mods, isMouse)}
              </span>
              {captureMsg ? (
                <span className="text-xs" style={{ color: "var(--text-secondary)" }}>
                  {captureMsg}
                </span>
              ) : null}
            </span>
          );
        },
      },
      // ---- 通知 F13 ----
      {
        id: "notify",
        section: "通知与远程监控",
        title: "Webhook 通知",
        desc: "挂机停止 / 异常 / 每场完成 / 满级检出 / 警告日志 / 运行摘要的推送开关与合并规则。",
        keywords: "通知 webhook 推送 远程 监控 notify",
        paths: [
          "Notify.WebhookUrl", "Notify.InstanceName", "Notify.OnStop", "Notify.OnError",
          "Notify.OnMatchDone", "Notify.OnMaxLevel", "Notify.OnWarnLog",
          "Notify.OnRunningSummary", "Notify.SummaryIntervalMinutes",
          "Notify.DailySendLimit", "Notify.MergeMinutes",
        ],
        render: (d, p) => {
          const n = d.Notify ?? {};
          const sw = (
            key: "OnStop" | "OnError" | "OnMatchDone" | "OnMaxLevel" | "OnWarnLog" | "OnRunningSummary",
            label: string,
          ) => (
            <label className="flex cursor-pointer items-center gap-1.5 text-sm">
              <Checkbox
                checked={(n[key] as boolean | undefined) ?? false}
                onChange={(v) =>
                  p((c) => {
                    c.Notify = { ...(c.Notify ?? {}), [key]: v };
                  })
                }
                label={label}
              />
              {label}
            </label>
          );
          return (
            <span className="flex max-w-md flex-col items-end gap-2">
              <TextInput
                value={n.WebhookUrl ?? ""}
                ariaLabel="Webhook URL"
                placeholder="Webhook URL（留空不发送）"
                widthClass="w-72"
                onChange={(v) =>
                  p((c) => {
                    c.Notify = { ...(c.Notify ?? {}), WebhookUrl: v };
                  })
                }
              />
              <TextInput
                value={n.InstanceName ?? ""}
                ariaLabel="实例名"
                placeholder="实例名（多开时区分是哪个号）"
                widthClass="w-72"
                onChange={(v) =>
                  p((c) => {
                    c.Notify = { ...(c.Notify ?? {}), InstanceName: v };
                  })
                }
              />
              <span className="flex flex-wrap justify-end gap-x-3 gap-y-2">
                {sw("OnStop", "停止时推送")}
                {sw("OnError", "异常时推送")}
                {sw("OnMatchDone", "每场完成推送")}
                {sw("OnMaxLevel", "满级检出推送")}
                {sw("OnWarnLog", "警告日志推送")}
                {sw("OnRunningSummary", "运行摘要推送")}
              </span>
              <span className="flex flex-wrap items-center gap-2 text-sm" style={{ color: "var(--text-secondary)" }}>
                合并
                <NumberField
                  value={n.MergeMinutes ?? 5}
                  ariaLabel="同类事件合并分钟"
                  min={0}
                  max={60}
                  suffix="分钟"
                  onChange={(v) =>
                    p((c) => {
                      c.Notify = { ...(c.Notify ?? {}), MergeMinutes: v };
                    })
                  }
                />
                每日上限
                <NumberField
                  value={n.DailySendLimit ?? 50}
                  ariaLabel="每日推送上限条数"
                  min={0}
                  max={1000}
                  suffix="条"
                  onChange={(v) =>
                    p((c) => {
                      c.Notify = { ...(c.Notify ?? {}), DailySendLimit: v };
                    })
                  }
                />
                摘要间隔
                <NumberField
                  value={n.SummaryIntervalMinutes ?? 60}
                  ariaLabel="运行摘要间隔分钟"
                  min={1}
                  max={1440}
                  suffix="分钟"
                  onChange={(v) =>
                    p((c) => {
                      c.Notify = { ...(c.Notify ?? {}), SummaryIntervalMinutes: v };
                    })
                  }
                />
              </span>
              <span className="flex items-center gap-2">
                <GhostButton
                  disabled={notifyBusy}
                  onClick={() => void onNotifyTest(d)}
                >
                  {notifyBusy ? "发送中…" : "测试发送"}
                </GhostButton>
                {notifyMsg ? (
                  <span className="text-xs" style={{ color: "var(--text-secondary)" }}>
                    {notifyMsg}
                  </span>
                ) : (
                  <span className="text-xs" style={{ color: "var(--text-muted)" }}>
                    用当前输入的草稿值测试，不脏写配置
                  </span>
                )}
              </span>
            </span>
          );
        },
      },
      // ---- 局域网监控 F14（第四波；服务由后端 lan_server.rs 提供） ----
      {
        id: "lan",
        section: "通知与远程监控",
        title: "局域网监控",
        desc: "手机同 WiFi 打开地址查看运行状态与日志、远程暂停/继续；Token 为空时只允许查看、禁止操作。服务随挂机启动自动开启（需先保存开启）。",
        keywords: "局域网 LAN 监控 手机 远程 monitor",
        paths: ["Monitor.Enabled", "Monitor.Port", "Monitor.Token"],
        render: (d, p) => (
          <LanPanel
            monitor={d.Monitor}
            onPatch={(fn) =>
              p((c) => {
                c.Monitor = fn({ ...(c.Monitor ?? {}) });
              })
            }
          />
        ),
      },
      // ---- 日志与预览 F15 ----
      {
        id: "file-log",
        section: "日志与预览",
        title: "文件日志",
        desc: "把运行日志写入 data/logs 文件。",
        keywords: "日志 文件 log",
        paths: ["FileLogEnabled"],
        render: (d, p) => (
          <Toggle
            label="文件日志"
            checked={d.FileLogEnabled ?? true}
            onChange={(v) => p((c) => { c.FileLogEnabled = v; })}
          />
        ),
      },
      {
        id: "log-retention",
        section: "日志与预览",
        title: "日志保留",
        desc: "最多保留的日志文件数与天数；文件日志级别低于该级别的不写入文件。",
        keywords: "日志 保留 天数 文件数 级别 log",
        paths: ["MaxLogFiles", "LogRetentionDays", "FileLogLevel"],
        render: (d, p) => (
          <span className="flex flex-wrap items-center gap-2">
            <NumberField
              value={d.MaxLogFiles ?? 10}
              ariaLabel="最大日志文件数"
              min={1}
              max={100}
              suffix="个文件"
              onChange={(v) => p((c) => { c.MaxLogFiles = v; })}
            />
            <NumberField
              value={d.LogRetentionDays ?? 7}
              ariaLabel="日志保留天数"
              min={1}
              max={365}
              suffix="天"
              onChange={(v) => p((c) => { c.LogRetentionDays = v; })}
            />
            <Select
              value={d.FileLogLevel ?? "Debug"}
              ariaLabel="文件日志级别"
              options={["Debug", "Info", "Warn", "Error"].map((l) => ({
                value: l,
                label: l,
              }))}
              onChange={(v) => p((c) => { c.FileLogLevel = v; })}
            />
          </span>
        ),
      },
      {
        id: "preview-interval",
        section: "日志与预览",
        title: "预览刷新间隔",
        desc: "右侧实时画面的刷新间隔，50ms ≈ 20fps。",
        keywords: "预览 刷新 间隔 画面 preview",
        paths: ["PreviewIntervalMs"],
        render: (d, p) => (
          <NumberField
            value={d.PreviewIntervalMs ?? 50}
            ariaLabel="预览刷新间隔（毫秒）"
            min={16}
            max={1000}
            suffix="ms"
            onChange={(v) =>
              p((c) => { c.PreviewIntervalMs = v; })
            }
          />
        ),
      },
      {
        id: "show-runtime-log",
        section: "日志与预览",
        title: "显示运行日志",
        desc: "界面上显示实时运行日志。",
        keywords: "日志 显示 运行 runtime",
        paths: ["ShowRuntimeLog"],
        render: (d, p) => (
          <Toggle
            label="显示运行日志"
            checked={d.ShowRuntimeLog ?? true}
            onChange={(v) => p((c) => { c.ShowRuntimeLog = v; })}
          />
        ),
      },
      // ---- 影子模式 F16 ----
      {
        id: "dry-run",
        section: "影子模式",
        title: "影子模式 DryRun",
        desc: "只识别、不按键：跑一遍流程看决策是否正确，用于排障。",
        keywords: "影子 dry run 干跑 测试",
        paths: ["DryRun"],
        render: (d, p) => (
          <Toggle
            label="影子模式"
            checked={d.DryRun ?? false}
            onChange={(v) => p((c) => { c.DryRun = v; })}
          />
        ),
      },
      // ---- 开发者 F17–F18 ----
      {
        id: "frame-dump",
        section: "开发者",
        title: "智能素材与路径采样",
        desc: "自动收集可疑帧用于训练素材；同一类问题按节流间隔转储，避免刷屏。手动采样启停命令尚未落地，本波只保留启用 / 节流 / 打开目录。",
        keywords: "采样 素材 帧 收集 frame dump 开发者",
        paths: ["FrameDump.Enabled", "FrameDump.IntervalMs", "Learning.CollectSuspicious", "Learning.ThrottleSeconds"],
        render: (d, p) => (
          <span className="flex min-w-0 max-w-full flex-col items-end gap-2">
            <span className="flex flex-wrap items-center gap-2">
              <label className="flex cursor-pointer items-center gap-1.5 text-sm">
                <Checkbox
                  checked={d.FrameDump?.Enabled ?? false}
                  onChange={(v) =>
                    p((c) => {
                      c.FrameDump = { ...(c.FrameDump ?? {}), Enabled: v };
                    })
                  }
                  label="自动存帧"
                />
                自动存帧
              </label>
              <NumberField
                value={d.FrameDump?.IntervalMs ?? 10000}
                ariaLabel="存帧间隔毫秒"
                min={2000}
                max={600000}
                suffix="ms"
                onChange={(v) =>
                  p((c) => {
                    c.FrameDump = { ...(c.FrameDump ?? {}), IntervalMs: v };
                  })
                }
              />
              <label className="flex cursor-pointer items-center gap-1.5 text-sm">
                <Checkbox
                  checked={d.Learning?.CollectSuspicious ?? false}
                  onChange={(v) =>
                    p((c) => {
                      c.Learning = { ...(c.Learning ?? {}), CollectSuspicious: v };
                    })
                  }
                  label="收集可疑帧"
                />
                收集可疑帧
              </label>
              <NumberField
                value={d.Learning?.ThrottleSeconds ?? 60}
                ariaLabel="转储节流秒数"
                min={0}
                max={3600}
                suffix="秒节流"
                onChange={(v) =>
                  p((c) => {
                    c.Learning = { ...(c.Learning ?? {}), ThrottleSeconds: v };
                  })
                }
              />
            </span>
            <span className="flex items-center gap-2">
              <GhostButton
                disabled={samplingBusy}
                onClick={() => void onOpenSamplingDir()}
              >
                {samplingBusy ? "打开中…" : "打开采样目录"}
              </GhostButton>
              {samplingMsg ? (
                <span className="text-xs" style={{ color: "var(--text-secondary)" }}>
                  {samplingMsg}
                </span>
              ) : null}
            </span>
          </span>
        ),
      },
      {
        id: "teaching",
        section: "开发者",
        title: "自学习",
        desc: "录制操作轨迹并按模式复现；模式：关闭 / 录制 / 顺序复现 / 规则库复现。",
        keywords: "自学习 轨迹 录制 复现 teaching 开发者",
        paths: ["Learning.TeachingEnabled", "Learning.TeachingMode", "Learning.TeachingTraceName"],
        render: (d, p) => (
          <span className="flex flex-wrap items-center gap-2">
            <Toggle
              label="自学习"
              checked={d.Learning?.TeachingEnabled ?? false}
              onChange={(v) =>
                p((c) => {
                  c.Learning = { ...(c.Learning ?? {}), TeachingEnabled: v };
                })
              }
            />
            <Select
              value={d.Learning?.TeachingMode ?? "Off"}
              ariaLabel="自学习模式"
              options={[
                { value: "Off", label: "关闭" },
                { value: "Record", label: "录制" },
                { value: "ReplaySequential", label: "顺序复现" },
                { value: "ReplayRuleBook", label: "规则库复现" },
              ]}
              onChange={(v) =>
                p((c) => {
                  c.Learning = { ...(c.Learning ?? {}), TeachingMode: v };
                })
              }
            />
            <TextInput
              value={d.Learning?.TeachingTraceName ?? "demo"}
              ariaLabel="轨迹名"
              placeholder="轨迹名"
              widthClass="w-32"
              onChange={(v) =>
                p((c) => {
                  c.Learning = { ...(c.Learning ?? {}), TeachingTraceName: v };
                })
              }
            />
          </span>
        ),
      },
      // ---- 外观 F19 / A6 ----
      {
        id: "appearance-world",
        section: "外观",
        title: "视觉世界",
        desc: "Glass（毛玻璃）或 Fluent（流畅设计）两套视觉世界。",
        keywords: "外观 世界 glass fluent 视觉",
        paths: ["Appearance.World"],
        render: (d, p) => (
          <Select
            value={d.Appearance?.World ?? "Glass"}
            ariaLabel="视觉世界"
            options={[
              { value: "Glass", label: "Glass（毛玻璃）" },
              { value: "Fluent", label: "Fluent" },
            ]}
            onChange={(v) =>
              p((c) => {
                c.Appearance = { ...(c.Appearance ?? {}), World: v };
              })
            }
          />
        ),
      },
      {
        id: "appearance-backdrop",
        section: "外观",
        title: "窗口材质",
        desc: "窗口底纹材质：Acrylic（默认）/ Mica / Tabbed / Auto / None。",
        keywords: "外观 材质 acrylic mica 背景",
        paths: ["Appearance.Backdrop"],
        render: (d, p) => (
          <Select
            value={d.Appearance?.Backdrop ?? "Acrylic"}
            ariaLabel="窗口材质"
            options={["Acrylic", "Mica", "Tabbed", "Auto", "None"].map((v) => ({
              value: v,
              label: v,
            }))}
            onChange={(v) =>
              p((c) => {
                c.Appearance = { ...(c.Appearance ?? {}), Backdrop: v };
              })
            }
          />
        ),
      },
      {
        id: "appearance-glass-tint",
        section: "外观",
        title: "玻璃浓度",
        desc: "液态玻璃浓度 0–100，越大越不透明。",
        keywords: "外观 玻璃 浓度 glass tint 透明",
        paths: ["Appearance.GlassTint"],
        render: (d, p) => (
          <span className="flex items-center gap-2">
            <input
              type="range"
              min={0}
              max={100}
              value={d.Appearance?.GlassTint ?? 50}
              aria-label="玻璃浓度"
              onChange={(e) =>
                p((c) => {
                  c.Appearance = {
                    ...(c.Appearance ?? {}),
                    GlassTint: Number(e.target.value),
                  };
                })
              }
              className="w-32"
            />
            <span className="text-sm" style={{ color: "var(--text-secondary)" }}>
              {d.Appearance?.GlassTint ?? 50}
            </span>
          </span>
        ),
      },
      // ---- 更新（已有） ----
      {
        id: "update-startup",
        section: "更新",
        title: "启动时检查更新",
        desc: "启动时自动检查新版本。",
        keywords: "更新 检查 启动 update",
        paths: ["Update.CheckOnStartup"],
        render: (d, p) => (
          <Toggle
            label="启动时检查更新"
            checked={d.Update?.CheckOnStartup ?? true}
            onChange={(v) =>
              p((c) => {
                c.Update = { ...(c.Update ?? {}), CheckOnStartup: v };
              })
            }
          />
        ),
      },
      {
        id: "update-prerelease",
        section: "更新",
        title: "包含预发布版本",
        desc: "检查更新时使用 pre-release tag。",
        keywords: "更新 预发布 prerelease beta",
        paths: ["Update.IncludePrerelease"],
        render: (d, p) => (
          <Toggle
            label="包含预发布版本"
            checked={d.Update?.IncludePrerelease ?? false}
            onChange={(v) =>
              p((c) => {
                c.Update = { ...(c.Update ?? {}), IncludePrerelease: v };
              })
            }
          />
        ),
      },
      {
        id: "update-auto",
        section: "更新",
        title: "自动下载并安装",
        desc: "发现新版本后自动下载并安装，无需手动点更新。",
        keywords: "更新 自动 下载 安装 auto",
        paths: ["Update.AutoDownloadInstall"],
        render: (d, p) => (
          <Toggle
            label="自动下载并安装"
            checked={d.Update?.AutoDownloadInstall ?? false}
            onChange={(v) =>
              p((c) => {
                c.Update = { ...(c.Update ?? {}), AutoDownloadInstall: v };
              })
            }
          />
        ),
      },
    ],
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [
      hotkeyText, hotkeyInvalid, capturing, captureMsg,
      padStatus, padMsg, padBusy, gameDir,
      notifyMsg, notifyBusy, samplingMsg, samplingBusy,
    ],
  );

  // 外观两行（主题 / 减弱动态）是 M0 本地组件，同样参与搜索过滤。
  const appearanceRows: RowDef[] = useMemo(
    () => [
      {
        id: "theme",
        section: "外观",
        title: "主题",
        desc: "6 套主题，切换即时生效并立即写入配置 Theme（无需点保存）。",
        keywords: "主题 颜色 外观 theme 黑曜 霜银 玄夜 翡翠 绯焰 天蓝",
        render: () => <ThemePicker />,
      },
      {
        id: "motion",
        section: "外观",
        title: "减弱动态",
        desc: "三档可选：跟随系统 / 强制关闭 / 强制开启。",
        keywords: "减弱动态 动画 动效 motion 动画开关",
        render: () => <MotionGate />,
      },
    ],
    [],
  );

  const allRows = useMemo(
    () => [...appearanceRows, ...rows],
    [appearanceRows, rows],
  );

  const tokens = useMemo(
    () =>
      debouncedQuery
        .split(/\s+/)
        .map((t) => t.toLowerCase())
        .filter(Boolean),
    [debouncedQuery],
  );

  const dirtyCount = useMemo(
    () => (draft && snapshot ? allRows.filter((r) => isDirty(r)).length : 0),
    [allRows, draft, snapshot, isDirty],
  );

  const visibleRows = useMemo(() => {
    let list = allRows;
    if (sectionOnly) list = list.filter((r) => r.section === sectionOnly);
    if (draft) list = list.filter((r) => !r.show || r.show(draft));
    if (showDirtyOnly) list = list.filter((r) => isDirty(r));
    if (tokens.length === 0) return list;
    return list.filter((r) => {
      const hay = `${r.section} ${r.title} ${r.desc} ${r.keywords}`.toLowerCase();
      return tokens.every((t) => hay.includes(t));
    });
  }, [allRows, tokens, showDirtyOnly, sectionOnly, draft, isDirty]);

  const sections = useMemo(() => {
    const order: string[] = [];
    const map = new Map<string, RowDef[]>();
    for (const r of visibleRows) {
      if (!map.has(r.section)) {
        map.set(r.section, []);
        order.push(r.section);
      }
      map.get(r.section)?.push(r);
    }
    return order.map((s) => ({ name: s, rows: map.get(s) ?? [] }));
  }, [visibleRows]);

  return (
    <PageContainer>
      <Card>
        <SectionTitle>设置</SectionTitle>
        <Muted>
          关键字搜索（空格分隔可搜多个词）；改动后点「保存设置」保存。
        </Muted>
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="搜索设置，例如：热键 OCR 更新…"
          aria-label="搜索设置"
          className="mt-3 w-full rounded-lg px-3 py-2 text-sm outline-none"
          style={{
            background: "var(--side-left)",
            color: "var(--text-primary)",
            border: "1px solid var(--border)",
          }}
        />
        <div className="mt-4 flex flex-wrap items-center gap-3">
          <AccentButton onClick={() => void save()} disabled={saving || !draft}>
            {saving ? "保存中…" : "保存设置"}
          </AccentButton>
          <label className="flex cursor-pointer items-center gap-2 text-sm">
            <Toggle
              label="仅显示改动"
              checked={showDirtyOnly}
              onChange={setShowDirtyOnly}
            />
            仅显示改动
            {dirtyCount > 0 ? (
              <span style={{ color: "var(--text-secondary)" }}>
                （{dirtyCount} 项）
              </span>
            ) : null}
          </label>
          {sectionOnly ? (
            <span className="flex items-center gap-2 text-sm">
              <span style={{ color: "var(--text-secondary)" }}>
                仅看「{sectionOnly}」分组
              </span>
              <GhostButton onClick={() => setSectionOnly(null)}>
                显示全部
              </GhostButton>
            </span>
          ) : null}
          {saveMsg && (
            <span className="text-sm" style={{ color: "var(--text-secondary)" }}>
              {saveMsg}
            </span>
          )}
        </div>
        {loadError && (
          <>
            <p className="mt-3 text-sm" style={{ color: "var(--danger)" }}>
              {loadError}
            </p>
            <div className="mt-2">
              <GhostButton onClick={() => void load()}>重试</GhostButton>
            </div>
          </>
        )}
        {!draft && !loadError && (
          <Muted>正在读取配置…</Muted>
        )}
      </Card>

      {draft &&
        (visibleRows.length === 0 ? (
          <Card>
            <Muted>
              {showDirtyOnly
                ? "没有改动项（与加载时的配置一致）。"
                : `没有匹配「${debouncedQuery || sectionOnly}」的设置。`}
            </Muted>
          </Card>
        ) : (
          sections.map((sec) => (
            <Card key={sec.name}>
              <SectionTitle>{sec.name}</SectionTitle>
              <div>
                {sec.rows.map((r) =>
                  r.id === "theme" || r.id === "motion" ? (
                    <div
                      key={r.id}
                      className="border-b py-3 last:border-b-0"
                      style={{ borderColor: "var(--border)" }}
                    >
                      {r.render(draft, patch)}
                    </div>
                  ) : (
                    <SettingRow key={r.id} title={r.title} desc={r.desc}>
                      {r.render(draft, patch)}
                      {isDirty(r) ? (
                        <GhostButton
                          onClick={() => resetRow(r)}
                          title="恢复为默认值"
                        >
                          恢复默认
                        </GhostButton>
                      ) : null}
                    </SettingRow>
                  ),
                )}
              </div>
            </Card>
          ))
        ))}

      {/* 后端未接入时仍可调主题与减弱动态（M0 本地组件，不依赖后端）。 */}
      {!draft && loadError && (
        <Card>
          <SectionTitle>外观</SectionTitle>
          <div>
            <div
              className="border-b py-3"
              style={{ borderColor: "var(--border)" }}
            >
              <ThemePicker />
            </div>
            <div className="py-3">
              <MotionGate />
            </div>
          </div>
        </Card>
      )}
    </PageContainer>
  );
}
