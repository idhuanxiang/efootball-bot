import { useEffect, useState } from "react";
import {
  cancelFlowCollection, flowCollectionStatus, friendlyInvokeError, openPath,
  startFlowCollection, type FlowCollectionStatus,
} from "../api";
import { AccentButton, Card, GhostButton, Muted, SectionTitle } from "../components/ui";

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

  return (
    <Card>
      <div className="flex min-w-0 flex-col gap-3 p-4">
        <SectionTitle>全流程采集与评估</SectionTitle>
        <Muted>从游戏主菜单开始，自动跑主要模式，保存原始分辨率无损 PNG、同帧标注和运行记录，再汇总覆盖情况。请先停止挂机；运行期间不要操作游戏手柄。</Muted>
        <Muted>参赛模式每项最多一场，可能影响该模式的游戏进度或 AI排位组别。技巧工坊只走导航和筛选，不购买、不用卡；不换阵容、不自动训练模型。</Muted>
        <div className="flex flex-wrap items-center gap-2">
          <AccentButton disabled={busy || state?.running} onClick={() => void start()}>
            全流程采集与评估
          </AccentButton>
          <GhostButton disabled={!state?.running} onClick={() => void cancelFlowCollection().then(setState).catch(failure)}>
            停止采集
          </GhostButton>
          {output && <GhostButton onClick={() => void openPath(output, false).catch(failure)}>打开报告和样本</GhostButton>}
        </div>
        <div aria-live="polite" className="text-sm break-words">{error || state?.message}</div>
        {output && (
          <div className="text-xs text-mut">
            进度 {completedSteps}/{state.steps.length} · 训练样本 {totalTraining} · 复核样本 {totalReview}
            {totalDropped > 0 ? ` · 丢弃 ${totalDropped}` : ""}
          </div>
        )}
        {output && <ul className="space-y-1 text-sm" aria-label="采集覆盖结果">
          {state.steps.map((row) => (
            <li key={row.id}>
              {row.name}：{labels[row.result] ?? row.result} · 训练 {row.training_samples} · 复核 {row.review_samples}
              {row.dropped > 0 ? ` · 丢弃 ${row.dropped}` : ""}
              {row.detail && <span className="ml-2 text-mut">{row.detail}</span>}
            </li>
          ))}
        </ul>}
      </div>
    </Card>
  );
}
