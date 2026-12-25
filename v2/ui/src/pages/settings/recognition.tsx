import { useEffect, useState } from "react";
import {
  friendlyInvokeError,
  inferenceAdapters,
  type DmlAdapter,
  type LexiconOverrideStatus,
  lexiconOverridesStatus,
  openLexiconOverrides,
  reloadLexiconOverrides,
  resetLexiconOverrides,
  syncLexiconOverrides,
} from "../../api";
import { useBotStatus } from "../../botStatus";
import { AccentButton, Dropdown, GhostButton, InlineNotice, NumberField, Toggle } from "../../components/ui";
import type { RowDef } from "./helpers";

const SETTING_LABELS: Record<string, string> = {
  capture_mode: "捕获方式",
  ocr_tier: "OCR 档位",
  vision_runtime: "推理后端",
  ocr_perf: "OCR 性能选项",
  notify: "订阅通知",
  pad_backend: "手柄后端",
};

let cachedAdaptersPromise: Promise<DmlAdapter[]> | null = null;
function getCachedAdapters(): Promise<DmlAdapter[]> {
  if (!cachedAdaptersPromise) {
    cachedAdaptersPromise = inferenceAdapters().catch(() => {
      cachedAdaptersPromise = null;
      return [];
    });
  }
  return cachedAdaptersPromise;
}

function StatusPill({
  label,
  color = "var(--text-primary)",
  dot = false,
}: {
  label: string;
  color?: string;
  dot?: boolean;
}) {
  return (
    <span
      className="inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-xs font-medium"
      style={{
        color,
        background: "var(--surface-subtle)",
        border: "1px solid var(--border)",
      }}
    >
      {dot ? (
        <span className="h-1.5 w-1.5 shrink-0 rounded-full" style={{ background: color }} aria-hidden="true" />
      ) : null}
      {label}
    </span>
  );
}

function ChoiceCard({
  active,
  title,
  badge,
  desc,
  onSelect,
}: {
  active: boolean;
  title: string;
  badge?: string;
  desc: string;
  onSelect: () => void;
}) {
  return (
    <button
      type="button"
      role="radio"
      aria-checked={active}
      onClick={onSelect}
      className="flex min-w-0 flex-col items-start gap-1 rounded-xl p-3 text-left transition-colors outline-none"
      style={{
        background: active
          ? "color-mix(in srgb, var(--accent) 14%, var(--surface-subtle))"
          : "var(--surface-subtle)",
        border: `1px solid ${active ? "var(--accent)" : "var(--border)"}`,
      }}
    >
      <div className="flex w-full items-center justify-between gap-2">
        <span className="flex items-center gap-2 text-sm font-semibold" style={{ color: "var(--text-primary)" }}>
          <span
            className="flex h-3.5 w-3.5 shrink-0 items-center justify-center rounded-full border"
            style={{ borderColor: active ? "var(--accent)" : "var(--text-muted)" }}
            aria-hidden="true"
          >
            {active ? (
              <span className="h-2 w-2 rounded-full" style={{ background: "var(--accent)" }} />
            ) : null}
          </span>
          {title}
        </span>
        {badge ? (
          <span
            className="shrink-0 rounded-full px-2 py-0.5 text-[11px] font-medium"
            style={{
              color: active ? "var(--accent)" : "var(--text-muted)",
              border: "1px solid var(--border)",
            }}
          >
            {badge}
          </span>
        ) : null}
      </div>
      <span className="pl-5 text-xs leading-5" style={{ color: "var(--text-secondary)" }}>
        {desc}
      </span>
    </button>
  );
}

export function SettingsApplyStatus() {
  const { status } = useBotStatus();
  if (!status?.running) return null;
  const backendLabel = status.inference_backend_active
    ? `${status.inference_backend_active}${status.inference_threads_active ? `（${status.inference_threads_active} 线程）` : ""}`
    : null;
  const latencyParts: string[] = [];
  if (status.yolo_inference_ms != null) latencyParts.push(`YOLO ${status.yolo_inference_ms.toFixed(1)} ms`);
  if (status.ocr_inference_ms != null) latencyParts.push(`OCR ${status.ocr_inference_ms.toFixed(1)} ms`);

  return (
    <div className="surface-stat space-y-2 rounded-xl px-3.5 py-2.5 text-xs" role="status">
      <div className="flex flex-wrap items-center gap-2">
        {status.capture_active ? <StatusPill dot color="var(--success)" label={status.capture_active.toUpperCase()} /> : null}
        {status.ocr_tier_active ? <StatusPill dot color="var(--success)" label={`OCR ${status.ocr_tier_active}`} /> : null}
        {backendLabel ? <StatusPill dot color="var(--success)" label={`推理 ${backendLabel}`} /> : null}
        {status.inference_device_summary ? (
          <StatusPill label={status.inference_device_summary} color="var(--text-secondary)" />
        ) : null}
        {latencyParts.length > 0 ? (
          <StatusPill label={latencyParts.join(" · ")} color="var(--text-secondary)" />
        ) : null}
        <StatusPill label={`暂停／停止 ${status.hotkey_active ?? "关闭"}`} color="var(--text-muted)" />
        {status.resume_hotkey_active ? (
          <StatusPill label={`继续 ${status.resume_hotkey_active}`} color="var(--text-muted)" />
        ) : null}
        {status.config_pending ? (
          <StatusPill dot color="var(--warn)" label="等待后台应用设置" />
        ) : null}
      </div>

      {status.inference_fallback_cpu ? (
        <InlineNotice level="warn">
          有推理引擎初始化失败，已回退 CPU；若感觉桌面或鼠标卡顿，建议在「性能调节」开启「桌面流畅优先」。
        </InlineNotice>
      ) : null}
      {status.config_applied?.error ? (
        <InlineNotice level="warn">{status.config_applied.error}</InlineNotice>
      ) : null}
      {!!status.config_applied?.needs_restart.length && (
        <InlineNotice level="info">
          下次启动挂机生效：{status.config_applied.needs_restart.map((name) => SETTING_LABELS[name] ?? name).join("、")}
        </InlineNotice>
      )}
    </div>
  );
}

function LexiconOverridesControl({
  autoSync,
  onToggleAutoSync,
}: {
  autoSync: boolean;
  onToggleAutoSync: (v: boolean) => void;
}) {
  const [msg, setMsg] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [lexStatus, setLexStatus] = useState<LexiconOverrideStatus | null>(null);
  const [previewOpen, setPreviewOpen] = useState(false);

  const refreshCount = () => {
    void lexiconOverridesStatus()
      .then((s) => setLexStatus(s))
      .catch(() => {});
  };

  useEffect(() => {
    refreshCount();
  }, []);

  const runAction = async (fn: () => Promise<{ message: string }>, refresh = false) => {
    setBusy(true);
    try {
      const res = await fn();
      setMsg(res.message);
      if (refresh) refreshCount();
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="surface-stat w-full min-w-0 max-w-[56rem] space-y-3 rounded-xl p-3.5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          {lexStatus !== null ? (
            <StatusPill
              dot
              color={lexStatus.count > 0 ? "var(--success)" : "var(--text-muted)"}
              label={`已生效 ${lexStatus.count} 条${lexStatus.version > 0 ? ` · v${lexStatus.version}` : ""}`}
            />
          ) : (
            <StatusPill label="正在读取词典状态…" color="var(--text-muted)" />
          )}
        </div>
        <label className="flex items-center gap-2 text-xs" style={{ color: "var(--text-secondary)" }}>
          <span>启动时自动同步词典</span>
          <Toggle label="启动时自动同步词典" checked={autoSync} onChange={onToggleAutoSync} />
        </label>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <AccentButton disabled={busy} onClick={() => void runAction(syncLexiconOverrides, true)}>
            在线同步词典
          </AccentButton>
          <GhostButton small disabled={busy} onClick={() => void runAction(openLexiconOverrides)}>
            打开词典文件
          </GhostButton>
          <GhostButton small disabled={busy} onClick={() => void runAction(reloadLexiconOverrides, true)}>
            立即重载
          </GhostButton>
        </div>
        <button
          type="button"
          disabled={busy}
          onClick={() => void runAction(resetLexiconOverrides, true)}
          className="min-h-[30px] rounded-lg px-2.5 py-1 text-xs font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-45"
          style={{
            color: busy ? "var(--text-muted)" : "var(--danger)",
            background: "var(--surface-subtle)",
            border: "1px solid var(--border)",
          }}
        >
          恢复默认
        </button>
      </div>

      {msg ? (
        <p role="status" className="text-xs break-words" style={{ color: "var(--text-secondary)" }}>
          {msg}
        </p>
      ) : null}

      {lexStatus?.preview && lexStatus.preview.length > 0 ? (
        <div className="border-t pt-2" style={{ borderColor: "var(--border)" }}>
          <button
            type="button"
            onClick={() => setPreviewOpen((prev) => !prev)}
            aria-expanded={previewOpen}
            className="flex w-full items-center justify-between text-left text-xs font-medium"
            style={{ color: "var(--text-secondary)" }}
          >
            <span>查看生效词条（前 {lexStatus.preview.length} 条）</span>
            <span aria-hidden="true" className="text-[11px]">{previewOpen ? "▾" : "▸"}</span>
          </button>
          {previewOpen ? (
            <ul
              className="mt-2 space-y-1 rounded-lg px-3 py-2 text-xs leading-5"
              style={{
                background: "var(--surface-subtle)",
                color: "var(--text-secondary)",
                border: "1px solid var(--border)",
              }}
            >
              {lexStatus.preview.map((item, idx) => (
                <li key={idx} className="break-words">{item}</li>
              ))}
            </ul>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

function InferenceChoice({
  value,
  onChange,
  label,
}: {
  value: string;
  onChange: (v: string) => void;
  label: string;
}) {
  const [adapters, setAdapters] = useState<DmlAdapter[]>([]);
  useEffect(() => {
    let active = true;
    void getCachedAdapters().then((v) => {
      if (active) setAdapters(v);
    });
    return () => { active = false; };
  }, []);
  const options = [
    { value: "auto", label: "自动测速选择" },
    { value: "cpu", label: "CPU" },
    { value: "dml", label: "DirectML（系统选显卡）" },
    ...adapters.map((a) => ({
      value: "dml:" + a.index,
      label: a.index + " · " + a.name + " (" + (a.kind === "dedicated" ? "独显类" : "共享显存") + ")",
    })),
  ];
  if (!options.find((o) => o.value === value)) {
    options.push({ value, label: value === "cuda" ? "CUDA" : value + "（当前未检测到）" });
  }
  return <Dropdown width={290} value={value} onChange={onChange} ariaLabel={label} options={options} />;
}

export const recognitionRows: RowDef[] = [
  // ---- 1. 画面捕获 ----
  {
    id: "capture",
    section: "画面捕获",
    badge: "下次启动挂机",
    title: "画面捕获方式",
    stack: true,
    desc: "建议游戏使用无边框窗口，保存后下次开始挂机生效。",
    descText: "WGC 窗口捕获 DXGI 屏幕捕获 建议游戏使用无边框窗口，保存后下次开始挂机生效。",
    keywords: "捕获 后端 dxgi wgc 画面 截图 窗口捕获 屏幕捕获 capture desktop duplication",
    paths: ["CaptureMode"],
    render: (d, p) => {
      const current = d.CaptureMode ?? 1;
      return (
        <div
          className="grid w-full max-w-[56rem] grid-cols-1 gap-2.5 sm:grid-cols-2"
          role="radiogroup"
          aria-label="画面捕获方式"
        >
          <ChoiceCard
            active={current === 1}
            title="WGC 窗口捕获"
            badge="推荐"
            desc="直接抓游戏窗口，其他窗口遮挡时通常仍可捕获。"
            onSelect={() => p((c) => { c.CaptureMode = 1; })}
          />
          <ChoiceCard
            active={current === 0}
            title="DXGI 屏幕捕获"
            badge="兼容"
            desc="从屏幕抓取可见区域，被遮挡时会抓到遮挡内容。"
            onSelect={() => p((c) => { c.CaptureMode = 0; })}
          />
        </div>
      );
    },
  },
  // ---- 2. 识别模型与设备 ----
  {
    id: "ocr-engine",
    section: "识别模型与设备",
    badge: "下次启动挂机",
    title: "文字识别模型（OCR）",
    stack: true,
    desc: "选择文字识别精度档位，下次开始挂机生效。",
    descText: "PP-OCRv6 Tiny 更快 默认 PP-OCRv6 Small 精度优先 日常选 Tiny 小字长文漏读切换 Small",
    keywords: "ocr gorustocr 瞬读 flashread rust 识别 引擎 模型 离线 tiny small",
    paths: ["OcrTier", "OcrTierMigrated"],
    render: (d, patch) => {
      const current = d.OcrTier ?? 0;
      const setTier = (tier: 0 | 1) =>
        patch((c) => {
          c.OcrTier = tier;
          c.OcrTierMigrated = true;
        });
      return (
        <div
          className="grid w-full max-w-[56rem] grid-cols-1 gap-2.5 sm:grid-cols-2"
          role="radiogroup"
          aria-label="文字识别模型（OCR）"
        >
          <ChoiceCard
            active={current === 0}
            title="PP-OCRv6 Tiny"
            badge="默认"
            desc="速度快、占用低，适合日常挂机。"
            onSelect={() => setTier(0)}
          />
          <ChoiceCard
            active={current === 1}
            title="PP-OCRv6 Small"
            badge="精度优先"
            desc="小字或长文本经常漏读时切换。"
            onSelect={() => setTier(1)}
          />
        </div>
      );
    },
  },
  ...(["Ep", "OcrEp"] as const).map((key): RowDef => ({
    id: "inference-" + key,
    section: "识别模型与设备",
    badge: "下次启动挂机",
    title: key === "Ep" ? "YOLO 推理设备" : "OCR 推理设备",
    desc:
      key === "Ep"
        ? "检测比赛与菜单元素；自动模式在启动后后台测速，显卡更稳更快时才切换。"
        : "DirectML 负责文字检测、CPU 识别文字；自动模式测速后按需切换，失败自动回退 CPU。",
    keywords: "DirectML GPU 显卡 推理 CPU",
    paths: ["VisionSidecar." + key],
    render: (d, p) => (
      <InferenceChoice
        label={key === "Ep" ? "YOLO 推理设备" : "OCR 推理设备"}
        value={d.VisionSidecar?.[key] ?? "auto"}
        onChange={(value) => p((c) => { c.VisionSidecar = { ...c.VisionSidecar, [key]: value }; })}
      />
    ),
  })),
  {
    id: "ocr-interval",
    section: "识别模型与设备",
    title: "识别间隔",
    desc: "比赛平稳时至少 4 秒；弹窗提前识别，相同菜单自动复用。",
    keywords: "识别 频率 间隔 ocr 屏幕 帧率",
    paths: ["Timing.OcrIntervalMs"],
    render: (d, p) => {
      const current = d.Timing?.OcrIntervalMs ?? 900;
      const presets = [
        { value: 600, label: "600ms 灵敏" },
        { value: 900, label: "900ms 默认" },
        { value: 1500, label: "1500ms 省电" },
      ];
      return (
        <div className="flex flex-wrap items-center justify-end gap-2">
          <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="识别间隔预设">
            {presets.map((preset) => {
              const active = current === preset.value;
              return (
                <button
                  key={preset.value}
                  type="button"
                  onClick={() => p((c) => { c.Timing = { ...(c.Timing ?? {}), OcrIntervalMs: preset.value }; })}
                  className="rounded-md px-2.5 py-1 text-xs font-medium transition-colors"
                  style={{
                    background: active
                      ? "color-mix(in srgb, var(--accent) 18%, var(--surface-subtle))"
                      : "var(--surface-subtle)",
                    color: active ? "var(--text-primary)" : "var(--text-secondary)",
                    border: `1px solid ${active ? "var(--accent)" : "var(--border)"}`,
                  }}
                >
                  {preset.label}
                </button>
              );
            })}
          </div>
          <NumberField
            value={current}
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
        </div>
      );
    },
  },
  // ---- 3. 性能调节 ----
  {
    id: "ocr-perf",
    section: "性能调节",
    title: "OCR 性能档",
    desc: "默认检测长边 Tiny 800 / Small 832；选 640 可降低计算量，小字可能漏读。下次挂机生效。",
    keywords: "ocr 性能 提速 640 检测",
    paths: ["OcrPerf.DetLimitSideLength"],
    render: (d, p) => {
      const current = d.OcrPerf?.DetLimitSideLength ?? 0;
      const options = [
        { value: 0, label: "默认（随模型）" },
        { value: 640, label: "提速（长边 640）" },
      ];
      return (
        <div
          className="inline-flex rounded-lg p-0.5"
          style={{ background: "var(--surface-subtle)", border: "1px solid var(--border)" }}
          role="radiogroup"
          aria-label="OCR 性能档"
        >
          {options.map((opt) => {
            const active = current === opt.value;
            return (
              <button
                key={opt.value}
                type="button"
                role="radio"
                aria-checked={active}
                onClick={() => p((c) => { c.OcrPerf = { ...(c.OcrPerf ?? {}), DetLimitSideLength: opt.value }; })}
                className="rounded-md px-3 py-1 text-xs font-medium transition-colors"
                style={{
                  background: active
                    ? "color-mix(in srgb, var(--accent) 20%, var(--card))"
                    : "transparent",
                  color: active ? "var(--text-primary)" : "var(--text-secondary)",
                  border: `1px solid ${active ? "var(--accent)" : "transparent"}`,
                }}
              >
                {opt.label}
              </button>
            );
          })}
        </div>
      );
    },
  },
  {
    id: "desktop-smooth-mode",
    section: "性能调节",
    badge: "下次启动挂机",
    title: "桌面流畅优先（低占用模式）",
    desc: "挂机时鼠标或切窗卡顿时开启。仅 CPU 时最多用 4 个推理线程，识别可能变慢。",
    keywords: "桌面 流畅 鼠标 卡顿 低占用 兼容 模式 cpu 自旋 线程 smooth",
    paths: ["OcrPerf.DesktopSmoothMode"],
    render: (d, p) => (
      <Toggle
        label="桌面流畅优先"
        checked={d.OcrPerf?.DesktopSmoothMode ?? false}
        onChange={(v) =>
          p((c) => {
            c.OcrPerf = { ...(c.OcrPerf ?? {}), DesktopSmoothMode: v };
          })
        }
      />
    ),
  },
  // ---- 4. 识别词典 ----
  {
    id: "lexicon-overrides",
    section: "识别词典",
    title: "自定义纠错词典",
    stack: true,
    desc: "在线同步会替换本地词典。手动编辑 lexicon-overrides.json 后，点「立即重载」生效。",
    keywords: "词典 热更 覆盖 lexicon overrides phrase 别名 重载 同步 补丁 在线 自动 静默 启动",
    paths: ["OcrPerf.AutoSyncLexicon"],
    render: (d, p) => (
      <LexiconOverridesControl
        autoSync={d.OcrPerf?.AutoSyncLexicon ?? false}
        onToggleAutoSync={(v) =>
          p((c) => {
            c.OcrPerf = { ...(c.OcrPerf ?? {}), AutoSyncLexicon: v };
          })
        }
      />
    ),
  },
];
