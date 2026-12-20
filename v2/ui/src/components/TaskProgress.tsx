import type { BotStatus } from "../api";
import { formatLastAction } from "../actionLabels";
import { taskPresentation } from "../eta";

export function TaskProgress({ status }: { status: BotStatus }) {
  const task = status.task_status;
  if (!status.running || !task || !task.started_ms || status.stop_pending) return null;
  const view = taskPresentation(task, status.paused);
  const phase = status.paused ? "已暂停" : status.session_phase === "restarting" ? "正在重启游戏"
    : status.session_phase === "waiting_for_game" ? "等待游戏启动" : view.review;
  const color = phase ? "var(--warn)" : "var(--accent)";
  const training = status.active_scenario?.startsWith("intlstud");
  const actionText = status.last_action ? formatLastAction(status.last_action) : "";
  return (
    <section className="min-w-0 space-y-2 text-sm" aria-label="当前任务进度">
      <div className="flex flex-wrap items-center gap-2">
        <span className="shrink-0 font-medium">{status.current_screen || "等待识别"}</span>
        {actionText && (
          <span
            className="min-w-0 flex-1 truncate text-xs"
            style={{ color: "var(--text-secondary)" }}
            title={`最近动作：${actionText}`}
          >
            {actionText}
          </span>
        )}
        {!training && <span className="ml-auto shrink-0 tabular-nums">{view.counts}</span>}
      </div>
      {!training && view.percent !== null && (
        <div role="progressbar" aria-label="目标场次" aria-valuenow={Math.round(view.percent)}
          className="h-1.5 overflow-hidden rounded-full" style={{ background: "var(--border)" }}>
          <div className="h-full rounded-full" style={{ width: `${view.percent}%`, background: color }} />
        </div>
      )}
      <div role="status" className="break-words text-xs leading-5" style={{ color: phase ? color : "var(--text-secondary)" }}>
        {[phase, view.key, !training && !phase && view.eta].filter(Boolean).join(" · ")}
      </div>
    </section>
  );
}
