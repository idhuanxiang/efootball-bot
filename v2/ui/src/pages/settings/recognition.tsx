import { useBotStatus } from "../../botStatus";
import { Dropdown, NumberField, Toggle } from "../../components/ui";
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
      <span>暂停／停止 {status.hotkey_active ?? "关闭"}</span>
      {status.resume_hotkey_active && <span> · 继续 {status.resume_hotkey_active}</span>}
      {status.config_pending ? <span> · 等待后台应用设置</span> : null}
      {status.config_applied?.error ? <span className="block" style={{ color: "var(--warn)" }}>{status.config_applied.error}</span> : null}
      {!!status.config_applied?.needs_restart.length && (
        <span className="block">
          下次启动挂机生效 · {status.config_applied.needs_restart.map((name) => SETTING_LABELS[name] ?? name).join("、")}
        </span>
      )}
    </div>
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
];
