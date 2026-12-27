import type { QueueTaskSummary } from "../api/steamQueue";

function formatDuration(secs: number): string {
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${m}分${String(s).padStart(2, "0")}秒`;
}

function outcomeLabel(outcome: QueueTaskSummary["outcome"]): { text: string; color: string } {
  switch (outcome) {
    case "completed":
      return { text: "已完成", color: "var(--accent)" };
    case "skipped":
      return { text: "已跳过", color: "var(--warn)" };
    case "failed":
      return { text: "失败", color: "var(--danger)" };
    default:
      return { text: "已停止", color: "var(--text-muted)" };
  }
}

export function QueueSummaryList({
  summaries,
  multiAccount = false,
  title = "队列执行明细",
}: {
  summaries?: QueueTaskSummary[];
  multiAccount?: boolean;
  title?: string;
}) {
  if (!summaries || summaries.length === 0) return null;
  return (
    <div className="mt-3 rounded-xl p-3 text-xs" style={{ background: "var(--side-left)" }}>
      <div className="mb-2 font-semibold" style={{ color: "var(--text-primary)" }}>
        {title}
      </div>
      <ul className="space-y-1.5">
        {summaries.map((item, idx) => {
          const badge = outcomeLabel(item.outcome);
          const metrics: string[] = [formatDuration(item.duration_secs)];
          if (item.matches_done > 0 || item.key_matches > 0) {
            metrics.push(
              item.key_matches > 0
                ? `${item.matches_done}场(关键${item.key_matches})`
                : `${item.matches_done}场`,
            );
          }
          if (item.maxed_count > 0) metrics.push(`满级${item.maxed_count}`);
          if (item.retries > 0) metrics.push(`重试${item.retries}次`);
          const label =
            multiAccount && item.account_label
              ? `[${item.account_label}] ${item.task_name}`
              : item.task_name;
          return (
            <li
              key={`${item.account_id}-${item.task_id}-${idx}`}
              className="flex flex-wrap items-center justify-between gap-2"
            >
              <span className="font-medium" style={{ color: "var(--text-primary)" }}>
                {label}
              </span>
              <span className="flex flex-wrap items-center gap-2 tabular-nums" style={{ color: "var(--text-secondary)" }}>
                <span>{metrics.join(" · ")}</span>
                <span className="font-medium" style={{ color: badge.color }}>
                  {badge.text}
                </span>
                {item.note ? (
                  <span style={{ color: "var(--text-muted)" }}>{item.note}</span>
                ) : null}
              </span>
            </li>
          );
        })}
      </ul>
    </div>
  );
}
