import { useCallback, useEffect, useMemo, useState } from "react";
import type { ReactNode } from "react";
import {
  friendlyInvokeError,
  getConfig,
  setConfig,
} from "../api";
import type { AppConfig } from "../api";
import { useTheme } from "../theme";
import type { ThemeId } from "../theme";
import { useMotion } from "../motion";
import type { MotionMode } from "../motion";
import {
  AccentButton,
  Card,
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
 */

const THEME_NAME_TO_ID: Record<string, ThemeId> = {
  Obsidian: "obsidian",
  Silver: "silver",
  Violet: "violet",
  Emerald: "emerald",
  Crimson: "crimson",
  Sky: "sky",
};

const THEME_ID_TO_NAME: Record<ThemeId, string> = {
  obsidian: "Obsidian",
  silver: "Silver",
  violet: "Violet",
  emerald: "Emerald",
  crimson: "Crimson",
  sky: "Sky",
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

interface RowDef {
  id: string;
  section: string;
  title: string;
  desc: string;
  keywords: string;
  render: (draft: AppConfig, patch: (fn: (d: AppConfig) => void) => void) => ReactNode;
}

function Select({
  value,
  onChange,
  options,
  ariaLabel,
}: {
  value: number;
  onChange: (v: number) => void;
  options: { value: number; label: string }[];
  ariaLabel: string;
}) {
  return (
    <select
      value={value}
      aria-label={ariaLabel}
      onChange={(e) => onChange(Number(e.target.value))}
      className="rounded-lg px-2 py-1.5 text-sm outline-none"
      style={{
        background: "var(--side-left)",
        color: "var(--text-primary)",
        border: "1px solid var(--border)",
      }}
    >
      {options.map((o) => (
        <option key={o.value} value={o.value}>
          {o.label}
        </option>
      ))}
    </select>
  );
}

export default function SettingsPage() {
  const { theme, setTheme } = useTheme();
  const { mode: motionMode } = useMotion();
  const [draft, setDraft] = useState<AppConfig | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [saveMsg, setSaveMsg] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [query, setQuery] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState("");
  const [hotkeyText, setHotkeyText] = useState("T");
  const [hotkeyInvalid, setHotkeyInvalid] = useState(false);

  const load = useCallback(async () => {
    try {
      const cfg = await getConfig();
      setDraft(cfg);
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
      setSaveMsg("已保存");
    } catch (err) {
      setSaveMsg(`保存失败：${friendlyInvokeError(err)}`);
    } finally {
      setSaving(false);
    }
  }, [draft, theme, motionMode]);

  const rows: RowDef[] = useMemo(
    () => [
      {
        id: "capture",
        section: "捕获与识别",
        title: "画面捕获后端",
        desc: "WGC 为默认；DXGI 为旧后端。",
        keywords: "捕获 后端 dxgi wgc 画面 截图 capture",
        render: (d, p) => (
          <Select
            value={d.CaptureMode ?? 1}
            ariaLabel="画面捕获后端"
            options={[
              { value: 1, label: "WGC（默认）" },
              { value: 0, label: "DXGI" },
            ]}
            onChange={(v) => p((c) => { c.CaptureMode = v; })}
          />
        ),
      },
      {
        id: "ocr-engine",
        section: "捕获与识别",
        title: "OCR 识别引擎",
        desc: "SimdPaddle 为默认；Windows 引擎已删除。",
        keywords: "ocr 识别 引擎 rapid simdpaddle unlimited sidecar",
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
            onChange={(v) => p((c) => { c.OcrEngine = v; })}
          />
        ),
      },
      {
        id: "tap-hold",
        section: "按键时序",
        title: "单键保持时长",
        desc: "每次按键按住的时间。",
        keywords: "按键 保持 时长 tap hold 按住",
        render: (d, p) => (
          <NumberField
            value={d.Timing?.TapHoldMs ?? 130}
            ariaLabel="单键保持时长（毫秒）"
            min={50}
            max={5000}
            suffix="ms"
            onChange={(v) =>
              p((c) => {
                c.Timing = { ...(c.Timing ?? {}), TapHoldMs: Math.min(5000, Math.max(50, v)) };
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
        render: (d, p) => (
          <NumberField
            value={d.Timing?.TapGapMs ?? 220}
            ariaLabel="按键间隔（毫秒）"
            min={50}
            max={5000}
            suffix="ms"
            onChange={(v) =>
              p((c) => {
                c.Timing = { ...(c.Timing ?? {}), TapGapMs: Math.min(5000, Math.max(50, v)) };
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
        render: (d, p) => (
          <NumberField
            value={d.Timing?.OcrIntervalMs ?? 900}
            ariaLabel="屏幕识别间隔（毫秒）"
            min={100}
            max={10000}
            suffix="ms"
            onChange={(v) =>
              p((c) => {
                c.Timing = { ...(c.Timing ?? {}), OcrIntervalMs: Math.min(10000, Math.max(100, v)) };
              })
            }
          />
        ),
      },
      {
        id: "auto-launch",
        section: "启动与结束",
        title: "自动启动游戏",
        desc: "挂机开始时自动启动游戏本体。",
        keywords: "启动 游戏 自动 launch game",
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
        render: (d, p) => (
          <Toggle
            label="完成后自动关闭"
            checked={d.AutoCloseWhenDone ?? false}
            onChange={(v) => p((c) => { c.AutoCloseWhenDone = v; })}
          />
        ),
      },
      {
        id: "file-log",
        section: "日志与预览",
        title: "文件日志",
        desc: "把运行日志写入 data/logs 文件。",
        keywords: "日志 文件 log",
        render: (d, p) => (
          <Toggle
            label="文件日志"
            checked={d.FileLogEnabled ?? true}
            onChange={(v) => p((c) => { c.FileLogEnabled = v; })}
          />
        ),
      },
      {
        id: "preview-interval",
        section: "日志与预览",
        title: "预览刷新间隔",
        desc: "右侧实时画面的刷新间隔，50ms ≈ 20fps。",
        keywords: "预览 刷新 间隔 画面 preview",
        render: (d, p) => (
          <NumberField
            value={d.PreviewIntervalMs ?? 50}
            ariaLabel="预览刷新间隔（毫秒）"
            min={16}
            max={1000}
            suffix="ms"
            onChange={(v) =>
              p((c) => { c.PreviewIntervalMs = Math.min(1000, Math.max(16, v)); })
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
        render: (d, p) => (
          <Toggle
            label="显示运行日志"
            checked={d.ShowRuntimeLog ?? true}
            onChange={(v) => p((c) => { c.ShowRuntimeLog = v; })}
          />
        ),
      },
      {
        id: "hotkey-enabled",
        section: "热键",
        title: "启用全局热键",
        desc: "主热键：第一次按暂停，暂停中再按彻底停止。",
        keywords: "热键 全局 暂停 停止 hotkey ctrl t",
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
        desc: "输入键名（如 T、F5、Enter），勾选修饰键。",
        keywords: "热键 主热键 按键 ctrl shift alt win",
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
                      c.Hotkey = { ...(c.Hotkey ?? {}), VirtualKey: parsed };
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
                    ? "1px solid #f87171"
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
                  <input
                    type="checkbox"
                    checked={(mods & bit) !== 0}
                    onChange={() => toggleMod(bit)}
                  />
                  {label}
                </label>
              ))}
              <span
                className="text-sm"
                style={{ color: "var(--text-secondary)" }}
              >
                {specDisplay(vk, mods, isMouse)}
              </span>
            </span>
          );
        },
      },
      {
        id: "update-startup",
        section: "更新",
        title: "启动时检查更新",
        desc: "启动时自动检查新版本。",
        keywords: "更新 检查 启动 update",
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
    [hotkeyText, hotkeyInvalid],
  );

  // 外观两行（主题 / 减弱动态）是 M0 本地组件，同样参与搜索过滤。
  const appearanceRows: RowDef[] = useMemo(
    () => [
      {
        id: "theme",
        section: "外观",
        title: "主题",
        desc: "6 套主题，切换即时生效；保存时写入配置 Theme。",
        keywords: "主题 颜色 外观 theme 黑曜 霜银 玄夜 翡翠 绯焰 天蓝",
        render: () => <ThemePicker />,
      },
      {
        id: "motion",
        section: "外观",
        title: "减弱动态",
        desc: "三态门控；保存时同步写入配置 Appearance.MotionMode。",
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

  const visibleRows = useMemo(() => {
    if (tokens.length === 0) return allRows;
    return allRows.filter((r) => {
      const hay = `${r.section} ${r.title} ${r.desc} ${r.keywords}`.toLowerCase();
      return tokens.every((t) => hay.includes(t));
    });
  }, [allRows, tokens]);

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
          关键字搜索（空格分隔多词全命中）；改动后点「保存设置」写入后端
          set_config。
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
          {saveMsg && (
            <span className="text-sm" style={{ color: "var(--text-secondary)" }}>
              {saveMsg}
            </span>
          )}
        </div>
        {loadError && (
          <p className="mt-3 text-sm" style={{ color: "#f87171" }}>
            {loadError}
          </p>
        )}
        {!draft && !loadError && (
          <Muted>正在读取配置…</Muted>
        )}
      </Card>

      {draft &&
        (visibleRows.length === 0 ? (
          <Card>
            <Muted>没有匹配「{debouncedQuery}」的设置。</Muted>
          </Card>
        ) : (
          sections.map((sec) => (
            <Card key={sec.name}>
              <SectionTitle>{sec.name}</SectionTitle>
              <div className="mt-1">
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
          <div className="mt-1">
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
