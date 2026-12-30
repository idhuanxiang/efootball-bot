import { useState } from "react";
import {
  botPause,
  botResume,
  botStepOnce,
  friendlyInvokeError,
  generateDiagReport,
  openGameDir,
  openPath,
  openSamplingDir,
  reloadLexiconOverrides,
  rerunInferenceCalibration,
} from "../api";
import type { BotStatus, DiagReport } from "../api";
import { useBotStatus } from "../botStatus";
import { AccentButton, GhostButton, SectionTitle } from "../components/ui";
import { Card } from "../components/ui";

function StatusPill({
  label,
  color = "var(--text-secondary)",
  dot = false,
}: {
  label: string;
  color?: string;
  dot?: boolean;
}) {
  return (
    <span
      className="inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-xs font-medium tabular-nums"
      style={{
        color,
        border: "1px solid var(--border)",
        background: "var(--side-left)",
      }}
    >
      {dot ? (
        <span
          aria-hidden="true"
          className="h-1.5 w-1.5 shrink-0 rounded-full"
          style={{ background: color }}
        />
      ) : null}
      {label}
    </span>
  );
}

/** 开发者工作台：实时快照 + 单步调试 + 常用诊断与维护快捷入口。 */
export default function DeveloperDebugCard() {
  const { status, updateStatus } = useBotStatus();
  const [busy, setBusy] = useState<string | null>(null);
  const [msg, setMsg] = useState<{ text: string; failed?: boolean } | null>(null);
  const [copied, setCopied] = useState(false);
  const [diagReport, setDiagReport] = useState<DiagReport | null>(null);
  const [stepResult, setStepResult] = useState<string | null>(null);

  const running = Boolean(status?.running);
  const paused = Boolean(status?.paused);

  const runAction = async (key: string, fn: () => Promise<string | void>) => {
    if (busy !== null) return;
    setBusy(key);
    setMsg(null);
    try {
      const text = await fn();
      if (text) setMsg({ text });
    } catch (err) {
      setMsg({ text: friendlyInvokeError(err), failed: true });
    } finally {
      setBusy(null);
    }
  };

  const onCopySnapshot = async () => {
    const payload = {
      active_scenario: status?.active_scenario ?? null,
      session_phase: status?.session_phase ?? null,
      running,
      paused,
      current_screen: status?.current_screen ?? null,
      last_action: status?.last_action ?? null,
      decision: status?.decision ?? null,
      recent_input: status?.recent_input ?? null,
      capture_active: status?.capture_active ?? null,
      inference_backend_active: status?.inference_backend_active ?? null,
      yolo_inference_ms: status?.yolo_inference_ms ?? null,
      ocr_inference_ms: status?.ocr_inference_ms ?? null,
      last_error: status?.last_error ?? null,
      stop_reason: status?.stop_reason ?? null,
    };
    try {
      await navigator.clipboard.writeText(JSON.stringify(payload, null, 2));
      setCopied(true);
      window.setTimeout(() => setCopied(false), 2000);
    } catch {
      setMsg({ text: "复制失败：未授予剪贴板权限", failed: true });
    }
  };

  const onStep = () =>
    runAction("step", async () => {
      const s: BotStatus = await botStepOnce();
      updateStatus(s);
      const parts = [
        s.current_screen ? `画面：${s.current_screen}` : null,
        s.last_action ? `动作：${s.last_action}` : "无动作",
        s.decision?.detail ? s.decision.detail : null,
      ].filter(Boolean);
      setStepResult(parts.join(" · "));
    });

  const onTogglePause = () =>
    runAction("pause-toggle", async () => {
      const s = paused ? await botResume() : await botPause();
      updateStatus(s);
      return paused ? "已继续运行" : "已暂停挂机";
    });

  const onExportDiag = () =>
    runAction("diag", async () => {
      const report = await generateDiagReport("开发者页导出", true);
      setDiagReport(report);
      return `已生成诊断包（${report.file_count} 个文件，截图 ${report.screenshot_count} 张）`;
    });

  return (
    <Card>
      <SectionTitle>实时调试与快捷诊断</SectionTitle>
      <div className="apple-group mt-2.5">
        {/* 实时运行快照 */}
        <div className="apple-row">
          <div className="flex min-w-0 flex-wrap items-center gap-1.5">
            {running ? (
              <>
                <StatusPill
                  dot
                  color={paused ? "var(--warn)" : "var(--success)"}
                  label={paused ? "已暂停" : status?.session_phase || "运行中"}
                />
                {status?.active_scenario ? <StatusPill label={`场景 ${status.active_scenario}`} /> : null}
                {status?.current_screen ? <StatusPill label={`画面 ${status.current_screen}`} /> : null}
                {status?.capture_active ? <StatusPill label={status.capture_active.toUpperCase()} /> : null}
                {status?.inference_backend_active ? (
                  <StatusPill label={`推理 ${status.inference_backend_active}`} />
                ) : null}
                {status?.yolo_inference_ms != null ? (
                  <StatusPill label={`YOLO ${status.yolo_inference_ms.toFixed(1)}ms`} />
                ) : null}
                {status?.ocr_inference_ms != null ? (
                  <StatusPill label={`OCR ${status.ocr_inference_ms.toFixed(1)}ms`} />
                ) : null}
              </>
            ) : (
              <StatusPill dot color="var(--text-muted)" label="未运行" />
            )}
          </div>
          <GhostButton small onClick={() => void onCopySnapshot()}>
            {copied ? "已复制" : "复制快照"}
          </GhostButton>
        </div>

        {/* 单步调试 */}
        <div className="apple-divider" />
        <div className="apple-row">
          <div className="min-w-0">
            <div className="text-[13.5px] font-medium">单步调试（试走一步）</div>
            <div className="text-xs" style={{ color: "var(--text-muted)" }}>
              暂停挂机时执行一拍「观察 + 决策」，查看当前识别与动作。
            </div>
          </div>
          <div className="flex shrink-0 flex-wrap items-center gap-2">
            {running ? (
              <GhostButton small disabled={busy !== null} onClick={() => void onTogglePause()}>
                {paused ? "继续" : "暂停"}
              </GhostButton>
            ) : null}
            <AccentButton
              size="sm"
              disabled={busy !== null || !paused}
              onClick={() => void onStep()}
            >
              {busy === "step" ? "执行中…" : "试走一步"}
            </AccentButton>
          </div>
        </div>
        {stepResult ? (
          <>
            <div className="apple-divider" />
            <div className="px-4 py-2 text-xs break-words" style={{ color: "var(--text-secondary)" }}>
              最近单步：{stepResult}
            </div>
          </>
        ) : null}

        {/* 常用开发工具 */}
        <div className="apple-divider" />
        <div className="apple-row">
          <div className="flex flex-wrap items-center gap-2">
            <GhostButton small disabled={busy !== null} onClick={() => void onExportDiag()}>
              {busy === "diag" ? "导出中…" : "生成诊断包"}
            </GhostButton>
            {diagReport ? (
              <GhostButton
                small
                disabled={busy !== null}
                onClick={() =>
                  void runAction("open-diag", async () => {
                    await openPath(diagReport.zip_path, true);
                  })
                }
              >
                定位 ZIP
              </GhostButton>
            ) : null}
            <GhostButton
              small
              disabled={busy !== null}
              onClick={() =>
                void runAction("lexicon", async () => {
                  const res = await reloadLexiconOverrides();
                  return res.message || "已重载纠错词典";
                })
              }
            >
              {busy === "lexicon" ? "重载中…" : "重载词典"}
            </GhostButton>
            <GhostButton
              small
              disabled={busy !== null || running}
              onClick={() =>
                void runAction("recheck", async () => {
                  await rerunInferenceCalibration();
                  return "已启动推理设备测速，结果见挂机日志";
                })
              }
            >
              重测推理设备
            </GhostButton>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <GhostButton
              small
              disabled={busy !== null}
              onClick={() =>
                void runAction("game-dir", async () => {
                  const res = await openGameDir();
                  return res.message;
                })
              }
            >
              打开游戏目录
            </GhostButton>
            <GhostButton
              small
              disabled={busy !== null}
              onClick={() =>
                void runAction("sample-dir", async () => {
                  const res = await openSamplingDir();
                  return res.message;
                })
              }
            >
              打开采样目录
            </GhostButton>
          </div>
        </div>

        {msg ? (
          <>
            <div className="apple-divider" />
            <div
              role={msg.failed ? "alert" : "status"}
              className="px-4 py-2 text-xs break-words"
              style={{ color: msg.failed ? "var(--danger)" : "var(--text-secondary)" }}
            >
              {msg.text}
            </div>
          </>
        ) : null}
      </div>
    </Card>
  );
}
