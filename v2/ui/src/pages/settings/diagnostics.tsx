import { friendlyInvokeError, manualSampleSnap, manualSampleStart, manualSampleStop } from "../../api";
import type { ManualSampleStatus } from "../../api";
import { Checkbox, GhostButton, NumberField, Toggle } from "../../components/ui";
import type { RowDef } from "./helpers";
import { DecimalField, Select, TextInput } from "./fields";

interface Context {
  samplingMsg: string | null;
  samplingBusy: boolean;
  clearSamplesBusy: boolean;
  manualSampleBusy: boolean;
  snapBusy: boolean;
  manualSampleStatus: ManualSampleStatus | null;
  logFolderMsg: string | null;
  logFolderBusy: boolean;
  onOpenLogFolder: () => Promise<void>;
  onOpenSamplingDir: () => Promise<void>;
  onRequestClearSamples: () => void;
  onRefreshManualSampleStatus: () => Promise<void>;
  setManualSampleBusy: (value: boolean) => void;
  setSnapBusy: (value: boolean) => void;
  setSamplingMsg: (value: string | null) => void;
}

export function diagnosticsRows({
  samplingMsg,
  samplingBusy,
  clearSamplesBusy,
  manualSampleBusy,
  snapBusy,
  manualSampleStatus,
  logFolderMsg,
  logFolderBusy,
  onOpenLogFolder,
  onOpenSamplingDir,
  onRequestClearSamples,
  onRefreshManualSampleStatus,
  setManualSampleBusy,
  setSnapBusy,
  setSamplingMsg,
}: Context): RowDef[] {
  return [
    // ---- 日志与预览 F15 ----
    {
      id: "file-log",
      section: "日志",
      title: "文件日志",
      desc: "将运行记录保存到 data/logs 文件夹，方便排查问题。",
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
      section: "日志",
      title: "日志保留",
      desc: "超过保留天数或文件数量上限时，自动清理最早的日志。",
      keywords: "日志 保留 天数 文件数 log",
      paths: ["MaxLogFiles", "LogRetentionDays"],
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
          <span className="text-xs" style={{ color: "var(--text-secondary)" }}>
            超过
          </span>
          <NumberField
            value={d.LogRetentionDays ?? 7}
            ariaLabel="日志保留天数"
            min={1}
            max={365}
            suffix="天"
            onChange={(v) => p((c) => { c.LogRetentionDays = v; })}
          />
          <span className="text-xs" style={{ color: "var(--text-secondary)" }}>
            自动清理
          </span>
        </span>
      ),
    },
    {
      id: "file-log-level",
      section: "日志",
      title: "文件日志级别",
      desc: "低于该级别的日志只留在界面，不写文件。Debug 最详细，排查问题用。",
      keywords: "日志 级别 debug info warn error level",
      paths: ["FileLogLevel"],
      render: (d, p) => (
        <span className="flex flex-wrap items-center gap-2">
          <Select
            value={d.FileLogLevel ?? "Debug"}
            ariaLabel="文件日志级别"
            options={["Debug", "Info", "Warn", "Error"].map((l) => ({
              value: l,
              label: l,
            }))}
            onChange={(v) => p((c) => { c.FileLogLevel = v; })}
          />
          <GhostButton
            disabled={logFolderBusy}
            onClick={() => void onOpenLogFolder()}
          >
            {logFolderBusy ? "打开中…" : "打开日志文件夹"}
          </GhostButton>
          {logFolderMsg ? (
            <span className="min-w-0 max-w-full break-words text-xs" style={{ color: "var(--text-secondary)" }}>
              {logFolderMsg}
            </span>
          ) : null}
        </span>
      ),
    },
    {
      id: "preview-interval",
      section: "画面捕获",
      title: "预览刷新间隔",
      desc: "数值越小，预览刷新越快。设为 50 毫秒时，每秒最多刷新约 20 次。",
      keywords: "预览 刷新 间隔 画面 preview",
      paths: ["PreviewIntervalMs"],
      render: (d, p) => {
        const current = d.PreviewIntervalMs ?? 50;
        const presets = [
          { value: 50, label: "50ms 流畅" },
          { value: 100, label: "100ms 均衡" },
          { value: 250, label: "250ms 省电" },
        ];
        return (
          <div className="flex flex-wrap items-center justify-end gap-2">
            <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="预览刷新间隔预设">
              {presets.map((preset) => {
                const active = current === preset.value;
                return (
                  <button
                    key={preset.value}
                    type="button"
                    onClick={() => p((c) => { c.PreviewIntervalMs = preset.value; })}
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
              ariaLabel="预览刷新间隔（毫秒）"
              min={16}
              max={1000}
              suffix="ms"
              onChange={(v) =>
                p((c) => { c.PreviewIntervalMs = v; })
              }
            />
          </div>
        );
      },
    },
    {
      id: "show-runtime-log",
      section: "日志",
      title: "显示运行日志",
      desc: "在挂机页显示实时日志。关闭后不影响文件日志设置。",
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
      title: "影子模式（干跑验证）",
      desc: (
        <span className="block space-y-1">
          <span className="block">识别和判断照常运行，只记录「本来会按什么」，不实际发送虚拟手柄按键。</span>
          <span className="block">保存后，下次开始挂机时生效。适合更新后先检查识别和动作。</span>
        </span>
      ),
      keywords: "影子 dry run 干跑 测试 虚拟手柄",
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
      title: "游戏画面采集",
      stack: true,
      desc: (
        <span className="block space-y-1">
          <span className="block"><strong>保存内容：</strong>保留原始分辨率的无损 PNG（最高 2560 宽，兼容 720p / 1080p / 2K，可用于 YOLO 标注与 OCR 回归）及同帧 YOLO/OCR 标注，按日期放到 <code>data\captures\&lt;日期&gt;</code>。</span>
          <span className="block"><strong>自动整理：</strong>过滤黑屏过渡、静止重复帧和误标为返回的「跳过」。未知页面归类后生成识别提示和路径图。</span>
          <span className="block"><strong>手动采样 / 单帧抓拍：</strong>自行操作游戏，助手只采集画面。自动存帧和手动连续采样共用间隔（最短 800 ms），单帧抓拍不受此设置影响。到「采集建议」查看值得补拍的画面，无需手动标注。</span>
        </span>
      ),
      keywords: "采样 素材 帧 收集 frame dump 开发者 YOLO OCR PNG 路径 黑屏",
      paths: ["FrameDump.Enabled", "FrameDump.IntervalMs", "Learning.CollectSuspicious", "Learning.ThrottleSeconds", "Learning.DiagnosticReplay"],
      render: (d, p) => (
        <span className="flex w-full min-w-0 flex-col items-start gap-2">
          <span className="flex w-full min-w-0 flex-wrap items-center gap-x-3 gap-y-2">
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
              value={Math.max(800, d.FrameDump?.IntervalMs ?? 10000)}
              ariaLabel="连续存帧间隔毫秒，最短 800"
              min={800}
              max={600000}
              suffix="ms"
              onChange={(v) => {
                // NumberField emits intermediate typing values; only persist valid intervals.
                if (v < 800 || v > 600000) return;
                p((c) => {
                  c.FrameDump = { ...(c.FrameDump ?? {}), IntervalMs: v };
                });
              }}
            />
            <label className="flex cursor-pointer items-center gap-1.5 text-sm">
              <Checkbox
                checked={d.Learning?.CollectSuspicious ?? false}
                onChange={(v) =>
                  p((c) => {
                    c.Learning = { ...(c.Learning ?? {}), CollectSuspicious: v };
                  })
                }
                label="收集可疑帧（可随时热生效）"
              />
              收集可疑帧（可随时热生效）
            </label>
            <label className="flex cursor-pointer items-center gap-1.5 text-sm" title="在内存中保留最近几帧，发生异常时保存到诊断转储目录">
              <Checkbox
                checked={d.Learning?.DiagnosticReplay ?? false}
                onChange={(v) => p((c) => { c.Learning = { ...c.Learning, DiagnosticReplay: v }; })}
                label="多帧故障回放"
              />
              多帧故障回放
            </label>
            <span className="flex items-center gap-1 text-sm">
              <span style={{ color: "var(--text-muted)" }}>同类节流</span>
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
          </span>
          <span className="flex w-full min-w-0 flex-wrap items-center gap-2">
            <GhostButton
              disabled={samplingBusy || clearSamplesBusy}
              onClick={() => void onOpenSamplingDir()}
            >
              {samplingBusy ? "打开中…" : "打开采样目录"}
            </GhostButton>
            <GhostButton
              disabled={manualSampleBusy || snapBusy || clearSamplesBusy}
              onClick={() => {
                setSnapBusy(true);
                void manualSampleSnap()
                  .then(async (r) => {
                    setSamplingMsg(r.message || "已抓拍原图");
                    await onRefreshManualSampleStatus();
                  })
                  .catch((err) => setSamplingMsg(friendlyInvokeError(err)))
                  .finally(() => setSnapBusy(false));
              }}
            >
              {snapBusy ? "抓拍中…" : "抓拍当前 1 帧（原图）"}
            </GhostButton>
            <GhostButton
              disabled={manualSampleBusy || snapBusy || clearSamplesBusy || Boolean(manualSampleStatus?.active)}
              onClick={() => {
                setManualSampleBusy(true);
                void manualSampleStart()
                  .then(async (r) => {
                    setSamplingMsg(r.message || "手动采样已开始");
                    await onRefreshManualSampleStatus();
                  })
                  .catch((err) => setSamplingMsg(friendlyInvokeError(err)))
                  .finally(() => setManualSampleBusy(false));
              }}
            >
              {manualSampleBusy ? "开始中…" : manualSampleStatus?.active ? "手动采样中…" : "开始手动采样"}
            </GhostButton>
            <GhostButton
              disabled={manualSampleBusy || !manualSampleStatus?.active}
              onClick={() => {
                setManualSampleBusy(true);
                void manualSampleStop()
                  .then(async (r) => {
                    setSamplingMsg(r.message || "手动采样已停止");
                    await onRefreshManualSampleStatus();
                  })
                  .catch((err) => setSamplingMsg(friendlyInvokeError(err)))
                  .finally(() => setManualSampleBusy(false));
              }}
            >
              停止手动采样
            </GhostButton>
            <GhostButton
              danger
              disabled={clearSamplesBusy || samplingBusy || manualSampleBusy || snapBusy || Boolean(manualSampleStatus?.active) || (manualSampleStatus?.pending ?? 0) > 0}
              onClick={onRequestClearSamples}
            >
              {clearSamplesBusy ? "清理中…" : "一键清理训练样本"}
            </GhostButton>
            {manualSampleStatus && (manualSampleStatus.active || manualSampleStatus.saved_today > 0 || manualSampleStatus.dropped_today > 0) ? (
              <span
                className="inline-flex items-center rounded-full px-2.5 py-0.5 text-xs font-medium"
                style={{
                  border: "1px solid var(--border)",
                  color: manualSampleStatus.active ? "var(--success)" : "var(--text-secondary)",
                  background: manualSampleStatus.active ? "color-mix(in srgb, var(--success) 12%, transparent)" : "transparent",
                }}
              >
                {manualSampleStatus.active ? "采样中" : "未采样"} · 今日已存 {manualSampleStatus.saved_today} 帧
                {manualSampleStatus.pending > 0 ? ` · 待写 ${manualSampleStatus.pending}` : ""}
                {manualSampleStatus.dropped_today > 0 ? ` · 丢弃 ${manualSampleStatus.dropped_today}` : ""}
              </span>
            ) : null}
            {samplingMsg ? (
              <span className="min-w-0 max-w-full break-words text-xs" style={{ color: "var(--text-secondary)" }}>
                {samplingMsg}
              </span>
            ) : null}
          </span>
        </span>
      ),
    },
    {
      id: "teaching",
      section: "轨迹录制",
      title: "录制与回放手柄操作",
      stack: true,
      desc: (
        <span className="block space-y-1">
          <span className="block"><strong>录制：</strong>仅游戏在前台时记录支持的实体手柄按键（含 RT）。</span>
          <span className="block"><strong>保存：</strong>在 <code>data\traces</code> 保存识别文字、检测数量和按键，不保存截图、不上传。</span>
          <span className="block"><strong>复现：</strong>画面不匹配就停手；达到下方设定的连续失配次数后，交回正常挂机。</span>
        </span>
      ),
      keywords: "自学习 轨迹 录制 复现 teaching 开发者 手柄 失配",
      paths: [
        "Learning.TeachingEnabled",
        "Learning.TeachingMode",
        "Learning.TeachingTraceName",
        "Learning.TeachingSimilarity",
        "Learning.TeachingMaxMisses",
      ],
      render: (d, p) => (
        <span className="flex w-full min-w-0 flex-wrap items-center gap-x-3 gap-y-2">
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
              { value: "Record", label: "录制（Record）" },
              { value: "ReplaySequential", label: "顺序复现（Sequential）" },
              { value: "ReplayRuleBook", label: "规则库复现（RuleBook）" },
            ]}
            onChange={(v) =>
              p((c) => {
                c.Learning = { ...(c.Learning ?? {}), TeachingMode: v };
              })
            }
          />
          <span className="flex items-center gap-1 text-sm">
            <span style={{ color: "var(--text-muted)" }}>轨迹名</span>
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
          {/* 复现时的两道门：画面相似度低于阈值就停手；连续不匹配
              `TeachingMaxMisses` 次自动交回正常挂机。默认 0.82 / 3 与
              C# 一致，之前这两项只能改配置文件。 */}
          <span className="flex items-center gap-1 text-sm">
            <span style={{ color: "var(--text-muted)" }}>相似度</span>
            <DecimalField
              value={d.Learning?.TeachingSimilarity ?? 0.82}
              ariaLabel="画面相似度阈值"
              min={0.5}
              max={1}
              onChange={(v) =>
                p((c) => {
                  c.Learning = { ...(c.Learning ?? {}), TeachingSimilarity: v };
                })
              }
            />
          </span>
          <span className="flex items-center gap-1 text-sm">
            <span style={{ color: "var(--text-muted)" }}>连续失配</span>
            <NumberField
              value={d.Learning?.TeachingMaxMisses ?? 3}
              ariaLabel="连续失配次数上限"
              min={1}
              max={20}
              suffix="次后交回"
              onChange={(v) =>
                p((c) => {
                  c.Learning = { ...(c.Learning ?? {}), TeachingMaxMisses: v };
                })
              }
            />
          </span>
        </span>
      ),
    },
  ];
}
