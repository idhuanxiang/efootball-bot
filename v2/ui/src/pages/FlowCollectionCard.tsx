import { useEffect, useState } from "react";
import {
  cancelFlowCollection, flowCollectionStatus, friendlyInvokeError, openPath,
  startFlowCollection, type FlowCollectionStatus,
} from "../api";
import { AccentButton, Card, GhostButton, SectionTitle } from "../components/ui";

const labels: Record<string, string> = {
  pending: "未运行",
  running: "采集中",
  covered: "已覆盖",
  partial: "部分覆盖",
  not_verified: "未验证",
  failed: "失败",
  timeout: "超时",
  skipped: "已跳过",
  cancelled: "已取消",
};

export default function FlowCollectionCard() {
  const [state, setState] = useState<FlowCollectionStatus>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [pollEpoch, setPollEpoch] = useState(0);
  useEffect(() => {
    let alive = true;
    let next: ReturnType<typeof setTimeout> | undefined;
    const refresh = async () => {
      try {
        const updated = await flowCollectionStatus();
        if (!alive) return;
        setState(updated);
        if (updated.running) {
          next = setTimeout(refresh, 1000);
        }
      } catch (e) {
        if (alive) setError(friendlyInvokeError(e));
      }
    };
    void refresh();
    return () => {
      alive = false;
      if (next !== undefined) clearTimeout(next);
    };
  }, [pollEpoch]);

  const start = async () => {
    setBusy(true);
    setError("");
    try {
      const updated = await startFlowCollection();
      setState(updated);
      setPollEpoch((n) => n + 1);
    } catch (e) {
      setError(friendlyInvokeError(e));
    } finally {
      setBusy(false);
    }
  };
  const failure = (e: unknown) => setError(friendlyInvokeError(e));
  const output = state?.output_dir;
  const totalTraining = state?.steps.reduce((acc, row) => acc + row.training_samples, 0) ?? 0;
  const totalReview = state?.steps.reduce((acc, row) => acc + row.review_samples, 0) ?? 0;
  const totalDropped = state?.steps.reduce((acc, row) => acc + row.dropped, 0) ?? 0;
  const completedSteps = state?.steps.filter(
    (row) => row.result !== "pending" && row.result !== "running",
  ).length ?? 0;

  const running = Boolean(state?.running);
  return (
    <Card>
      <SectionTitle>全流程采集与评估</SectionTitle>
      <div className="apple-group mt-2.5">
        <div className="apple-row">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[13.5px] font-medium">自动跑测各模式并生成覆盖报告</span>
              <span
                className="inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-xs font-medium"
                style={{
                  color: running ? "var(--success)" : "var(--text-muted)",
                  border: "1px solid var(--border)",
                  background: "var(--side-left)",
                }}
              >
                <span
                  aria-hidden="true"
                  className="h-1.5 w-1.5 rounded-full"
                  style={{ background: running ? "var(--success)" : "var(--text-muted)" }}
                />
                {running ? "采集中" : output ? "有报告" : "未运行"}
              </span>
            </div>
            <div className="mt-0.5 text-xs leading-5" style={{ color: "var(--text-muted)" }}>
              请先停止挂机且勿操作手柄。工坊仅走导航不消费；参赛模式各跑 1 场，可能影响进度。
            </div>
          </div>
          <div className="flex shrink-0 flex-wrap items-center gap-2">
            {running ? (
              <GhostButton
                small
                danger
                onClick={() => void cancelFlowCollection().then(setState).catch(failure)}
              >
                停止采集
              </GhostButton>
            ) : (
              <AccentButton size="sm" disabled={busy} onClick={() => void start()}>
                {busy ? "启动中…" : "开始全流程采集"}
              </AccentButton>
            )}
            {output ? (
              <GhostButton small onClick={() => void openPath(output, false).catch(failure)}>
                打开报告和样本
              </GhostButton>
            ) : null}
          </div>
        </div>

        {error || state?.message ? (
          <>
            <div className="apple-divider" />
            <div
              aria-live="polite"
              className="px-4 py-2.5 text-xs break-words"
              style={{ color: error ? "var(--danger)" : "var(--text-secondary)" }}
            >
              {error || state?.message}
            </div>
          </>
        ) : null}

        {output && state ? (
          <>
            <div className="apple-divider" />
            <div className="px-4 py-2.5">
              <div className="mb-2 text-xs tabular-nums" style={{ color: "var(--text-muted)" }}>
                进度 {completedSteps}/{state.steps.length} · 训练样本 {totalTraining} · 复核样本 {totalReview}
                {totalDropped > 0 ? ` · 丢弃 ${totalDropped}` : ""}
              </div>
              <ul className="space-y-1 text-xs" aria-label="采集覆盖结果">
                {state.steps.map((row) => (
                  <li key={row.id} className="flex flex-wrap items-center justify-between gap-2">
                    <span style={{ color: "var(--text-primary)" }}>
                      {row.name}
                      {row.detail ? <span className="ml-2" style={{ color: "var(--text-muted)" }}>{row.detail}</span> : null}
                    </span>
                    <span className="tabular-nums" style={{ color: "var(--text-secondary)" }}>
                      {labels[row.result] ?? row.result} · 训练 {row.training_samples} · 复核 {row.review_samples}
                      {row.dropped > 0 ? ` · 丢弃 ${row.dropped}` : ""}
                    </span>
                  </li>
                ))}
              </ul>
            </div>
          </>
        ) : null}
      </div>
    </Card>
  );
}
