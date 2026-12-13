import { useEffect, useState } from "react";
import {
  friendlyInvokeError,
  type LexiconOverrideStatus,
  lexiconOverridesStatus,
  openLexiconOverrides,
  reloadLexiconOverrides,
  resetLexiconOverrides,
  syncLexiconOverrides,
} from "../../api";
import { useBotStatus } from "../../botStatus";
import { Dropdown, GhostButton, NumberField, Toggle } from "../../components/ui";
import type { RowDef } from "./helpers";
import { Select } from "./fields";

const CAPTURE_NOTES = [
  "WGC · Windows Graphics Capture（窗口捕获）：直接抓游戏窗口，其他窗口盖在上面时通常仍能抓到。推荐默认使用。",
  "DXGI · Desktop Duplication（屏幕捕获）：从屏幕取游戏区域，游戏需保持可见；被挡住时也会抓到遮挡内容。",
  "建议游戏使用无边框窗口。保存后，下次开始挂机时生效。",
];

const OCR_INTERVAL_NOTES = [
  "此项是常规识别间隔。比赛平稳时至少间隔 4 秒；检测到关键弹窗或过场可提前识别。",
  "菜单中文字区域完全相同时可复用识别结果。归位后会重新识别并检查焦点。",
];

const SETTING_LABELS: Record<string, string> = {
  capture_mode: "捕获方式",
  ocr_tier: "OCR 档位",
  ocr_perf: "OCR 性能选项",
  notify: "订阅通知",
  pad_backend: "手柄后端",
};

export function SettingsApplyStatus() {
  const { status } = useBotStatus();
  if (!status?.running) return null;
  return (
    <div className="text-sm text-sec" role="status">
      {status.capture_active && <span>当前捕获 {status.capture_active.toUpperCase()} · </span>}
      {status.ocr_tier_active && <span>OCR {status.ocr_tier_active} · </span>}
      {status.inference_backend_active && (
        <span>
          推理 {status.inference_backend_active}
          {status.inference_threads_active ? `（${status.inference_threads_active} 线程）` : ""}
          {" · "}
        </span>
      )}
      <span>暂停／停止 {status.hotkey_active ?? "关闭"}</span>
      {status.resume_hotkey_active && <span> · 继续 {status.resume_hotkey_active}</span>}
      {status.config_pending ? <span> · 等待后台应用设置</span> : null}
      {status.inference_fallback_cpu && (
        <span className="block" style={{ color: "var(--warn)" }}>
          DirectML 不可用，已回退 CPU 推理；若感觉桌面或鼠标卡顿，建议在「设置 → 捕获与识别」开启「桌面流畅优先」
        </span>
      )}
      {status.config_applied?.error ? <span className="block" style={{ color: "var(--warn)" }}>{status.config_applied.error}</span> : null}
      {!!status.config_applied?.needs_restart.length && (
        <span className="block">
          下次启动挂机生效 · {status.config_applied.needs_restart.map((name) => SETTING_LABELS[name] ?? name).join("、")}
        </span>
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

  const refreshCount = () => {
    void lexiconOverridesStatus()
      .then((s) => setLexStatus(s))
      .catch(() => {});
  };

  useEffect(() => {
    refreshCount();
  }, []);

  const handleOpen = async () => {
    setBusy(true);
    try {
      const res = await openLexiconOverrides();
      setMsg(res.message);
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
      setBusy(false);
    }
  };

  const handleReload = async () => {
    setBusy(true);
    try {
      const res = await reloadLexiconOverrides();
      setMsg(res.message);
      refreshCount();
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
      setBusy(false);
    }
  };

  const handleSync = async () => {
    setBusy(true);
    try {
      const res = await syncLexiconOverrides();
      setMsg(res.message);
      refreshCount();
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
      setBusy(false);
    }
  };

  const handleReset = async () => {
    setBusy(true);
    try {
      const res = await resetLexiconOverrides();
      setMsg(res.message);
      refreshCount();
    } catch (err) {
      setMsg(friendlyInvokeError(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <span className="flex min-w-0 max-w-full flex-col items-end gap-2">
      <span className="flex flex-wrap items-center justify-end gap-2">
        {lexStatus !== null && (
          <span className="text-xs" style={{ color: "var(--text-muted)" }}>
            当前已生效 {lexStatus.count} 条{lexStatus.version > 0 ? `（v${lexStatus.version}）` : ""}
          </span>
        )}
        <GhostButton disabled={busy} onClick={() => void handleOpen()}>
          打开/生成模板
        </GhostButton>
        <GhostButton disabled={busy} onClick={() => void handleReload()}>
          立即重载
        </GhostButton>
        <GhostButton disabled={busy} onClick={() => void handleSync()}>
          在线同步补丁
        </GhostButton>
        <GhostButton disabled={busy} onClick={() => void handleReset()}>
          恢复默认
        </GhostButton>
      </span>
      <Toggle
        label="启动时静默同步"
        checked={autoSync}
        onChange={onToggleAutoSync}
      />
      {lexStatus?.preview && lexStatus.preview.length > 0 && (
        <details className="w-full max-w-xs text-right text-xs" style={{ color: "var(--text-muted)" }}>
          <summary className="cursor-pointer select-none">查看生效词条（前 {lexStatus.preview.length} 条）</summary>
          <ul className="mt-1 space-y-0.5 text-left" style={{ color: "var(--text-secondary)" }}>
            {lexStatus.preview.map((item, idx) => (
              <li key={idx} className="break-all">{item}</li>
            ))}
          </ul>
        </details>
      )}
      {msg && (
        <span className="max-w-xs break-all text-right text-xs" style={{ color: "var(--text-muted)" }}>
          {msg}
        </span>
      )}
    </span>
  );
}

export const recognitionRows: RowDef[] = [
  // ---- 捕获与识别 F8–F10 ----
  {
    id: "capture",
    section: "捕获与识别",
    badge: "下次启动挂机",
    title: "画面捕获后端",
    desc: (
      <>
        {CAPTURE_NOTES.map((note) => (
          <span className="block" key={note}>{note}</span>
        ))}
      </>
    ),
    descText: CAPTURE_NOTES.join(" "),
    keywords: "捕获 后端 dxgi wgc 画面 截图 窗口捕获 屏幕捕获 capture desktop duplication",
    paths: ["CaptureMode"],
    render: (d, p) => (
      <Select
        value={d.CaptureMode ?? 1}
        ariaLabel="画面捕获后端"
        options={[
          { value: 1, label: "窗口捕获 / WGC（默认）" },
          { value: 0, label: "屏幕捕获 / DXGI" },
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
    badge: "下次启动挂机",
    title: "GoRustOcr 模型档位",
    desc: "GoRustOcr 是 V2 内置的 Rust 离线识别引擎。Tiny 更快、更省资源（默认）；Small 优先保障小字和长文本的识别。保存后，下次开始挂机时生效。",
    keywords: "ocr 瞬读 flashread rust 识别 引擎 模型 离线 tiny small",
    paths: ["OcrTier", "OcrTierMigrated"],
    render: (d, patch) => (
      <Dropdown
        value={String(d.OcrTier ?? 0)}
        ariaLabel="GoRustOcr 模型档位"
        width={230}
        options={[
          { value: "0", label: "PP-OCRv6 Tiny（更快，默认）" },
          { value: "1", label: "PP-OCRv6 Small（精度优先）" },
        ]}
        onChange={(v) =>
          patch((c) => {
            c.OcrTier = Number(v);
            c.OcrTierMigrated = true;
          })
        }
      />
    ),
  },
  {
    id: "ocr-interval",
    section: "捕获与识别",
    title: "OCR 识别频率",
    desc: (
      <>
        {OCR_INTERVAL_NOTES.map((note) => (
          <span className="block" key={note}>• {note}</span>
        ))}
      </>
    ),
    descText: OCR_INTERVAL_NOTES.join(" "),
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
  {
    id: "ocr-perf",
    section: "捕获与识别",
    title: "OCR 性能档",
    desc: "默认检测长边上限：Tiny 800、Small 832 像素。640 档只降低文字检测分辨率，不换模型；可能提速，也可能漏读小字。保存后，下次开始挂机时生效。",
    keywords: "ocr 性能 提速 640 检测",
    paths: ["OcrPerf.DetLimitSideLength"],
    render: (d, p) => (
      <Select
        value={d.OcrPerf?.DetLimitSideLength ?? 0}
        ariaLabel="OCR 性能档"
        options={[
          { value: 0, label: "默认（随模型）" },
          { value: 640, label: "提速（检测长边 640）" },
        ]}
        onChange={(v) =>
          p((c) => {
            c.OcrPerf = { ...(c.OcrPerf ?? {}), DetLimitSideLength: Number(v) };
          })
        }
      />
    ),
  },
  {
    id: "desktop-smooth-mode",
    section: "捕获与识别",
    badge: "下次启动挂机",
    title: "桌面流畅优先（低占用模式）",
    desc: "纯 CPU 推理时关闭 ONNX 忙等自旋并将推理线程上限限制为 4，可显著减轻鼠标移动或切窗口时的卡顿感；单次识别耗时可能略增（约 20~40 ms）。保存后，下次开始挂机时生效。",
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
  {
    id: "lexicon-overrides",
    section: "捕获与识别",
    title: "外部词典与纠错覆盖",
    desc: "在数据目录维护 lexicon-overrides.json（支持 phrase_aliases、extra_lexicon、never_rewrite），游戏微调文案时无需重新编译，支持「在线同步补丁」或手动修改后点击「立即重载」即时生效。",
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
