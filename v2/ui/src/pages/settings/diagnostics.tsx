import { friendlyInvokeError, manualSampleSnap, manualSampleStart, manualSampleStop } from "../../api";
import type { ManualSampleStatus } from "../../api";
import { AccentButton, GhostButton, NumberField, Toggle } from "../../components/ui";
import type { RowDef } from "./helpers";
import { Select } from "./fields";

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
      desc: "照常识别与判断，只记录不按键；下次启动挂机生效。",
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
      desc: "按日期保存到 data/captures，自动过滤黑屏过渡与静止重复帧。手动采样共用间隔（最短 800ms），单帧抓拍不受限制。",
      keywords: "采样 素材 帧 收集 frame dump 开发者 YOLO OCR PNG 路径 黑屏",
      paths: ["FrameDump.Enabled", "FrameDump.IntervalMs", "Learning.CollectSuspicious", "Learning.ThrottleSeconds", "Learning.DiagnosticReplay"],
      render: (d, p) => {
        const autoDump = d.FrameDump?.Enabled ?? false;
        const samplingActive = Boolean(manualSampleStatus?.active);
        return (
          <div className="apple-group w-full min-w-0">
            <div className="apple-row">
              <div className="min-w-0">
                <div className="text-[13.5px] font-medium">自动存帧</div>
                <div className="text-xs" style={{ color: "var(--text-muted)" }}>
                  按固定间隔存无损 PNG（手动采样共用此间隔）
                </div>
              </div>
              <div className="flex flex-wrap items-center gap-3">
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
                <Toggle
                  label="自动存帧"
                  checked={autoDump}
                  onChange={(v) =>
                    p((c) => {
                      c.FrameDump = { ...(c.FrameDump ?? {}), Enabled: v };
                    })
                  }
                />
              </div>
            </div>

            <div className="apple-divider" />
            <div className="apple-row">
              <div className="min-w-0">
                <div className="text-[13.5px] font-medium">收集可疑帧</div>
                <div className="text-xs" style={{ color: "var(--text-muted)" }}>
                  未知或卡顿画面自动归档，热生效
                </div>
              </div>
              <Toggle
                label="收集可疑帧（可随时热生效）"
                checked={d.Learning?.CollectSuspicious ?? false}
                onChange={(v) =>
                  p((c) => {
                    c.Learning = { ...(c.Learning ?? {}), CollectSuspicious: v };
                  })
                }
              />
            </div>

            <div className="apple-divider" />
            <div className="apple-row">
              <div className="min-w-0">
                <div className="text-[13.5px] font-medium">多帧故障回放</div>
                <div className="text-xs" style={{ color: "var(--text-muted)" }}>
                  异常时保留最近几帧用于排查
                </div>
              </div>
              <div className="flex flex-wrap items-center gap-3">
                {d.Learning?.DiagnosticReplay || d.Learning?.CollectSuspicious ? (
                  <span className="flex items-center gap-1.5 text-xs" style={{ color: "var(--text-secondary)" }}>
                    同类节流
                    <NumberField
                      value={d.Learning?.ThrottleSeconds ?? 60}
                      ariaLabel="转储节流秒数"
                      min={0}
                      max={3600}
                      suffix="秒"
                      onChange={(v) =>
                        p((c) => {
                          c.Learning = { ...(c.Learning ?? {}), ThrottleSeconds: v };
                        })
                      }
                    />
                  </span>
                ) : null}
                <Toggle
                  label="多帧故障回放"
                  checked={d.Learning?.DiagnosticReplay ?? false}
                  onChange={(v) => p((c) => { c.Learning = { ...c.Learning, DiagnosticReplay: v }; })}
                />
              </div>
            </div>

            <div className="apple-divider" />
            <div className="apple-row">
              <div className="flex flex-wrap items-center gap-2">
                {samplingActive ? (
                  <GhostButton
                    small
                    danger
                    disabled={manualSampleBusy}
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
                    {manualSampleBusy ? "停止中…" : "停止采样"}
                  </GhostButton>
                ) : (
                  <AccentButton
                    size="sm"
                    disabled={manualSampleBusy || snapBusy || clearSamplesBusy}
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
                    {manualSampleBusy ? "启动中…" : "开始手动采样"}
                  </AccentButton>
                )}
                <GhostButton
                  small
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
                  {snapBusy ? "抓拍中…" : "抓拍 1 帧"}
                </GhostButton>
                <GhostButton
                  small
                  disabled={samplingBusy || clearSamplesBusy}
                  onClick={() => void onOpenSamplingDir()}
                >
                  {samplingBusy ? "打开中…" : "打开采样目录"}
                </GhostButton>
              </div>
              <GhostButton
                small
                danger
                disabled={clearSamplesBusy || samplingBusy || manualSampleBusy || snapBusy || samplingActive || (manualSampleStatus?.pending ?? 0) > 0}
                onClick={onRequestClearSamples}
              >
                {clearSamplesBusy ? "清理中…" : "清理样本"}
              </GhostButton>
            </div>

            {(manualSampleStatus && (samplingActive || manualSampleStatus.saved_today > 0 || manualSampleStatus.dropped_today > 0)) || samplingMsg ? (
              <>
                <div className="apple-divider" />
                <div className="flex flex-wrap items-center gap-2 px-4 py-2.5 text-xs">
                  {manualSampleStatus && (samplingActive || manualSampleStatus.saved_today > 0 || manualSampleStatus.dropped_today > 0) ? (
                    <span
                      className="inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 font-medium"
                      style={{
                        border: "1px solid var(--border)",
                        color: samplingActive ? "var(--success)" : "var(--text-secondary)",
                        background: samplingActive
                          ? "color-mix(in srgb, var(--success) 12%, transparent)"
                          : "var(--side-left)",
                      }}
                    >
                      <span
                        aria-hidden="true"
                        className="h-1.5 w-1.5 rounded-full"
                        style={{ background: samplingActive ? "var(--success)" : "var(--text-muted)" }}
                      />
                      {samplingActive ? "采样中" : "未采样"} · 今日 {manualSampleStatus.saved_today} 帧
                      {manualSampleStatus.pending > 0 ? ` · 待写 ${manualSampleStatus.pending}` : ""}
                      {manualSampleStatus.dropped_today > 0 ? ` · 丢弃 ${manualSampleStatus.dropped_today}` : ""}
                    </span>
                  ) : null}
                  {samplingMsg ? (
                    <span className="min-w-0 max-w-full break-words" style={{ color: "var(--text-secondary)" }}>
                      {samplingMsg}
                    </span>
                  ) : null}
                </div>
              </>
            ) : null}
          </div>
        );
      },
    },
  ];
}
