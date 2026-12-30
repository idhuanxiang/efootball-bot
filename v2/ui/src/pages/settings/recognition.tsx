import { useEffect, useState } from "react";
import {
  friendlyInvokeError,
  inferenceAdapters, rerunInferenceCalibration,
  type DmlAdapter,
  type LexiconOverrideStatus,
  lexiconOverridesStatus,
  openLexiconOverrides,
  reloadLexiconOverrides,
  resetLexiconOverrides,
  syncLexiconOverrides,
} from "../../api";
import { useBotStatus } from "../../botStatus";
import { AccentButton, Dropdown, GhostButton, InlineNotice, NumberField, SegmentedControl, Toggle } from "../../components/ui";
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
    <div className="apple-group w-full min-w-0">
      <div className="apple-row">
        <div className="flex flex-wrap items-center gap-2">
          {lexStatus !== null ? (
            <StatusPill
              dot
              color={lexStatus.count > 0 ? "var(--success)" : "var(--text-muted)"}
              label={`已生效 ${lexStatus.count} 条${lexStatus.version > 0 ? ` · v${lexStatus.version}` : ""}`}
            />
          ) : (
            <StatusPill label="正在读取…" color="var(--text-muted)" />
          )}
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <AccentButton size="sm" disabled={busy} onClick={() => void runAction(syncLexiconOverrides, true)}>
            在线同步
          </AccentButton>
          <GhostButton small disabled={busy} onClick={() => void runAction(openLexiconOverrides)}>
            打开
          </GhostButton>
          <GhostButton small disabled={busy} onClick={() => void runAction(reloadLexiconOverrides, true)}>
            重载
          </GhostButton>
          <GhostButton small danger disabled={busy} onClick={() => void runAction(resetLexiconOverrides, true)}>
            恢复默认
          </GhostButton>
        </div>
      </div>

      <div className="apple-divider" />

      <div className="apple-row">
        <span className="text-xs font-medium" style={{ color: "var(--text-secondary)" }}>
          启动时自动同步词典
        </span>
        <Toggle label="启动时自动同步词典" checked={autoSync} onChange={onToggleAutoSync} />
      </div>

      {msg ? (
        <>
          <div className="apple-divider" />
          <p role="status" className="px-4 py-2 text-xs break-words" style={{ color: "var(--text-secondary)" }}>
            {msg}
          </p>
        </>
      ) : null}

      {lexStatus?.preview && lexStatus.preview.length > 0 ? (
        <>
          <div className="apple-divider" />
          <div className="px-4 py-2.5">
            <button
              type="button"
              onClick={() => setPreviewOpen((prev) => !prev)}
              aria-expanded={previewOpen}
              className="flex w-full cursor-pointer items-center justify-between text-left text-xs font-medium"
              style={{ color: "var(--text-secondary)" }}
            >
              <span>查看生效词条（前 {lexStatus.preview.length} 条）</span>
              <span aria-hidden="true" className="text-[11px]">{previewOpen ? "▾" : "▸"}</span>
            </button>
            {previewOpen ? (
              <ul
                className="mt-2 space-y-1 rounded-xl px-3 py-2 text-xs leading-5"
                style={{
                  background: "var(--side-left)",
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
        </>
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
  return <Dropdown width={290} value={value} onChange={onChange} ariaLabel={label} className="h-9 rounded-xl px-3.5 text-sm" options={options} />;
}

function RecheckDevices() {
  const { status } = useBotStatus();
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);
  async function run() {
    if (busy) return;
    setBusy(true);
    try {
      await rerunInferenceCalibration();
      cachedAdaptersPromise = null;
      setMessage("已启动，结果见挂机日志的「视觉」模块。");
    } catch (error) {
      setMessage(String(error));
    } finally {
      setBusy(false);
    }
  }
  return <div className="flex max-w-[290px] flex-col items-end gap-1">
    <GhostButton disabled={busy || !!status?.running} onClick={run}>重新测速</GhostButton>
    {message && <span role="status" className="text-xs text-mut">{message}</span>}
  </div>;
}

export const recognitionRows: RowDef[] = [
  // ---- 1. 画面捕获 ----
  {
    id: "capture",
    section: "画面捕获",
    badge: "下次启动挂机",
    title: "画面捕获方式",
    desc: "WGC 直接抓游戏窗口，被遮挡时通常仍可稳定取帧。",
    descText: "WGC 窗口捕获 DXGI 屏幕捕获 建议游戏使用无边框窗口，保存后下次开始挂机生效。",
    keywords: "捕获 后端 dxgi wgc 画面 截图 窗口捕获 屏幕捕获 capture desktop duplication",
    paths: ["CaptureMode"],
    render: (d, p) => (
      <SegmentedControl<0 | 1>
        layoutId="rec-capture-seg"
        ariaLabel="画面捕获方式"
        value={(d.CaptureMode ?? 1) === 0 ? 0 : 1}
        options={[
          { value: 1, label: "WGC 窗口" },
          { value: 0, label: "DXGI 屏幕" },
        ]}
        onChange={(next) => p((c) => { c.CaptureMode = next; })}
      />
    ),
  },
  // ---- 2. 文字识别与设备选择 ----
  {
    id: "ocr-engine",
    section: "文字识别",
    badge: "下次启动挂机",
    title: "文字识别模型（OCR）",
    desc: "日常使用推荐 Tiny。小字或长文本经常漏读时，可切换到 Small。",
    descText: "PP-OCRv6 Tiny 更快 默认 PP-OCRv6 Small 精度优先 日常选 Tiny 小字长文漏读切换 Small",
    keywords: "ocr gorustocr 瞬读 flashread rust 识别 引擎 模型 离线 tiny small",
    paths: ["OcrTier", "OcrTierMigrated"],
    render: (d, patch) => (
      <SegmentedControl<0 | 1>
        layoutId="rec-ocr-tier-seg"
        ariaLabel="文字识别模型（OCR）"
        value={(d.OcrTier ?? 0) === 1 ? 1 : 0}
        options={[
          { value: 0, label: "Tiny · 速度" },
          { value: 1, label: "Small · 精度" },
        ]}
        onChange={(tier) =>
          patch((c) => {
            c.OcrTier = tier;
            c.OcrTierMigrated = true;
          })
        }
      />
    ),
  },
  ...(["Ep", "OcrEp"] as const).map((key): RowDef => ({
    id: "inference-" + key,
    section: "推理设备与测速",
    badge: "下次启动挂机",
    title: key === "Ep" ? "YOLO 推理设备" : "OCR 推理设备",
    desc:
      key === "Ep"
        ? "检测比赛与菜单元素。自动模式会在后台测速，比较 CPU 和显卡。"
        : "选用显卡时，DirectML 检测文字位置，CPU 识别文字。显卡不可用时回退到 CPU。",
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
    id: "inference-recheck",
    section: "推理设备与测速",
    title: "重新比较 CPU 与显卡",
    desc: "空闲时按已保存的自动选项测速，分别比较 YOLO 和 OCR。手动指定的设备保持不变。",
    keywords: "DirectML GPU 显卡 推理 CPU 测速",
    paths: ["VisionSidecar.Ep", "VisionSidecar.OcrEp"],
    render: () => <RecheckDevices />,
  },
  {
    id: "ocr-interval",
    section: "文字识别",
    title: "识别间隔",
    desc: "比赛平稳时至少 4 秒；弹窗提前识别，相同菜单自动复用。",
    keywords: "识别 频率 间隔 ocr 屏幕 帧率",
    paths: ["Timing.OcrIntervalMs"],
    render: (d, p) => {
      const current = d.Timing?.OcrIntervalMs ?? 900;
      return (
        <div className="flex flex-wrap items-center justify-end gap-2">
          <SegmentedControl<number>
            layoutId="rec-ocr-interval-seg"
            ariaLabel="识别间隔预设"
            value={current}
            options={[
              { value: 600, label: "600ms" },
              { value: 900, label: "900ms" },
              { value: 1500, label: "1500ms" },
            ]}
            onChange={(value) => p((c) => { c.Timing = { ...(c.Timing ?? {}), OcrIntervalMs: value }; })}
          />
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
    desc: "默认优先识别精度；选「提速」可降低计算量，小字可能漏读。下次挂机生效。",
    keywords: "ocr 性能 提速 640 检测",
    paths: ["OcrPerf.DetLimitSideLength"],
    hideReset: true,
    render: (d, p) => (
      <SegmentedControl<number>
        layoutId="rec-ocr-perf-seg"
        ariaLabel="OCR 性能档"
        equalWidth
        value={(d.OcrPerf?.DetLimitSideLength ?? 0) === 640 ? 640 : 0}
        options={[
          { value: 0, label: "默认" },
          { value: 640, label: "提速" },
        ]}
        onChange={(value) => p((c) => { c.OcrPerf = { ...(c.OcrPerf ?? {}), DetLimitSideLength: value }; })}
      />
    ),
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
