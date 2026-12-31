import type { CSSProperties, PointerEvent, ReactNode } from "react";
import { motion } from "framer-motion";
import type { AppConfig, BotStatus } from "../../api";
import { Card } from "../../components/ui";
import { scheduleText } from "../../eta";
import { recentIssueTitle, resolveRecentIssue } from "../../recentIssue";
import { studFlowLabel, taskSummary } from "../../steamQueuePlan";
import { BotRailLog } from "./BotRailLog";
import type { RailStat } from "../../botRailStats";
import { BotStatsGrid } from "./BotStatsGrid";
import type { LeftId } from "./helpers";

export type RailTabId = "overview" | "preview" | "stats" | "log";

export interface BotRightRailProps {
  railCollapsed: boolean;
  onExpandRail: () => void;
  onCollapseRail: () => void;
  railWidth: number;
  onRailDragStart: (e: PointerEvent<HTMLDivElement>) => void;
  railTabs: { id: RailTabId; name: string }[];
  railTab: RailTabId;
  onRailTabChange: (tab: RailTabId) => void;
  reduced: boolean;
  topPreview: boolean;
  previewBlock: ReactNode;
  statsBlock: ReactNode;
  statCells: readonly RailStat[];
  status: BotStatus | null;
  statusError: string | null;
  config: AppConfig | null;
  running: boolean;
  paused: boolean;
  recovery: boolean;
  selected: LeftId;
  meta: { title: string; desc: string } | null | undefined;
  inferredStud: "intlstud" | "intlstudbuy" | "intlstudtrain" | null;
  studGoalText: string;
  issueExpanded: boolean;
  onToggleIssueExpanded: () => void;
}

export function BotRightRail({
  railCollapsed,
  onExpandRail,
  onCollapseRail,
  railWidth,
  onRailDragStart,
  railTabs,
  railTab,
  onRailTabChange,
  reduced,
  topPreview,
  previewBlock,
  statsBlock,
  statCells,
  status,
  statusError,
  config,
  running,
  paused,
  recovery,
  selected,
  meta,
  inferredStud,
  studGoalText,
  issueExpanded,
  onToggleIssueExpanded,
}: BotRightRailProps) {
  return (
    <aside
      className="bot-rail"
      aria-label="运行概览与日志"
      style={{ "--rail-w": `${railCollapsed ? 52 : railWidth}px` } as CSSProperties}
    >
      {railCollapsed ? (
        <Card className="flex h-full flex-col items-center p-2">
          <button
            type="button"
            onClick={onExpandRail}
            aria-label="展开右栏"
            title="展开右栏"
            className="rounded-lg px-2 py-2 text-sm outline-none transition-colors hover:bg-white/10"
            style={{ color: "var(--text-secondary)" }}
          >
            ‹
          </button>
        </Card>
      ) : (
        <Card className="flex h-full min-h-0 flex-col p-[14px]">
          <div
            className="rail-splitter absolute -left-1 top-0 h-full w-2 cursor-ew-resize"
            onPointerDown={onRailDragStart}
            title="拖动调整右栏宽度"
          />
          <div className="flex shrink-0 items-center justify-between gap-2">
            <div className="flex flex-wrap gap-1" role="tablist" aria-label="右栏页签">
              {railTabs.map((t) => {
                const active = railTab === t.id;
                return (
                  <button
                    key={t.id}
                    type="button"
                    role="tab"
                    aria-selected={active}
                    onClick={() => onRailTabChange(t.id)}
                    className="bot-tab relative px-3 py-1 text-[13px]"
                    style={{
                      color: active ? "var(--text-primary)" : "var(--text-secondary)",
                      fontWeight: active ? 600 : 500,
                    }}
                  >
                    {active ? (
                      reduced ? (
                        <span
                          aria-hidden="true"
                          className="pointer-events-none absolute inset-0 rounded-[inherit]"
                          style={{ background: "var(--selection)" }}
                        />
                      ) : (
                        <motion.span
                          layoutId="bot-rail-pill"
                          aria-hidden="true"
                          transition={{ type: "spring", stiffness: 420, damping: 34 }}
                          className="pointer-events-none absolute inset-0 rounded-[inherit]"
                          style={{ background: "var(--selection)" }}
                        />
                      )
                    ) : null}
                    <span className="relative z-10">{t.name}</span>
                  </button>
                );
              })}
            </div>
            <button
              type="button"
              onClick={onCollapseRail}
              aria-label="收起右栏"
              title="收起右栏"
              className="shrink-0 rounded-lg px-2 py-1.5 text-sm outline-none transition-colors hover:bg-white/10"
              style={{ color: "var(--text-secondary)" }}
            >
              ›
            </button>
          </div>
          <div className={`bot-rail-body ${railTab === "log" ? "bot-rail-log" : ""}`}>
            {!topPreview && (railTab === "overview" || railTab === "preview") && previewBlock}
            {railTab === "overview" && <BotStatsGrid cells={statCells} />}
            {railTab === "overview" && (
              <>
                {status?.stud_progress && (running ? status.active_scenario?.startsWith("intlstud") : selected === "stud") && (
                  <section className="bot-issue" aria-label="技巧工坊进度">
                    <h3 className="text-sm font-semibold">{running ? "技巧工坊进度" : "上次工坊记录"}</h3>
                    <p className="mt-1 text-sm tabular-nums">
                      {status.stud_progress.target > 0 && `已签约 ${status.stud_progress.bought}/${status.stud_progress.target} 人`}
                      {status.stud_progress.training && `${status.stud_progress.target ? " · " : ""}已训练 ${status.stud_progress.trained} 人`}
                    </p>
                    {running && (
                      <p className="mt-1 text-sm" role="status">
                        {status.stud_progress.expected} · {status.stud_progress.status}
                      </p>
                    )}
                    {status.stud_progress.skills && (
                      <p className="mt-1 text-sm break-words">{status.stud_progress.skills}</p>
                    )}
                  </section>
                )}
                {running && status?.task_status?.pre_match && (
                  <section className="bot-issue" aria-label="赛前检查">
                    <h3 className="text-sm font-semibold">赛前检查</h3>
                    <p className="mt-1 text-sm" role="status">{status.task_status.pre_match}</p>
                  </section>
                )}
                <section className="bot-issue">
                  {(() => {
                    const recentIssue = resolveRecentIssue({
                      recent_issue: status?.recent_issue,
                      last_error: status?.last_error,
                      warnings: status?.warnings,
                      statusError,
                      showRuntimeLog: config?.ShowRuntimeLog ?? true,
                    });
                    const expanded = issueExpanded && recentIssue.isLong;
                    return (
                      <>
                        <div className="flex items-center justify-between gap-2">
                          <h3 className="text-sm font-semibold">{recentIssueTitle(recentIssue)}</h3>
                          <span className="flex items-center gap-2">
                            {recentIssue.isLong && (
                              <button
                                type="button"
                                aria-expanded={expanded}
                                onClick={onToggleIssueExpanded}
                                className="rounded px-1.5 py-0.5 text-xs outline-none transition-colors hover:bg-white/10 focus-visible:ring-1"
                                style={{ color: "var(--accent)" }}
                              >
                                {expanded ? "收起" : "展开"}
                              </button>
                            )}
                            {recentIssue.canJumpToLog && (
                              <button
                                type="button"
                                onClick={() => onRailTabChange("log")}
                                className="rounded px-1.5 py-0.5 text-xs outline-none transition-colors hover:bg-white/10 focus-visible:ring-1"
                                style={{ color: "var(--accent)" }}
                              >
                                查看日志
                              </button>
                            )}
                          </span>
                        </div>
                        <p
                          className="mt-1 break-words text-sm"
                          data-issue={recentIssue.level}
                          title={recentIssue.hasIssue ? recentIssue.text : undefined}
                        >
                          {!recentIssue.hasIssue && recovery
                            ? "恢复中，等待新画面验证"
                            : expanded
                              ? recentIssue.text
                              : recentIssue.previewText}
                        </p>
                        {recentIssue.logsDisabledNote && (
                          <p className="mt-1 text-xs" style={{ color: "var(--text-muted)" }}>
                            {recentIssue.logsDisabledNote}
                          </p>
                        )}
                      </>
                    );
                  })()}
                </section>
                {!running && !status?.steam_rotation_active && config && selected !== "prematch" && selected !== "task-queue" && (
                  <section className="bot-issue" aria-label="本次执行摘要">
                    <h3 className="text-sm font-semibold">本次执行摘要</h3>
                    {(() => {
                      const coreKey = selected === "stud" ? "stud" : selected;
                      const summaryText = selected === "stud"
                        ? studGoalText
                        : taskSummary(config, coreKey, inferredStud ?? "intlstudtrain");
                      const gk = config.StudTraining?.BuyGoalkeeperCount ?? 0;
                      const outfield = config.StudTraining?.BuyOutfieldCount ?? 1;
                      return (
                        <div className="mt-1.5 space-y-1 text-xs" style={{ color: "var(--text-secondary)" }}>
                          <div className="flex items-center justify-between gap-2">
                            <span style={{ color: "var(--text-muted)" }}>当前任务</span>
                            <span className="font-medium" style={{ color: "var(--text-primary)" }}>
                              {selected === "stud"
                                ? (inferredStud ? `技巧工坊 · ${studFlowLabel(inferredStud)}` : "技巧工坊（未启用）")
                                : (meta?.title ?? selected)}
                            </span>
                          </div>
                          <div className="flex items-center justify-between gap-2">
                            <span style={{ color: "var(--text-muted)" }}>结束目标</span>
                            <span className="text-right font-medium tabular-nums" style={{ color: summaryText ? "var(--text-primary)" : "var(--warn)" }}>
                              {selected === "stud" && !inferredStud ? "请先开启至少一项" : summaryText || "未设置目标"}
                            </span>
                          </div>
                          {selected === "stud" && (inferredStud === "intlstudbuy" || inferredStud === "intlstud") ? (
                            <div className="flex items-center justify-between gap-2">
                              <span style={{ color: "var(--text-muted)" }}>买入明细</span>
                              <span className="tabular-nums">门将 {gk} · 非门将 {outfield}</span>
                            </div>
                          ) : null}
                        </div>
                      );
                    })()}
                  </section>
                )}
              </>
            )}
            {railTab === "stats" ? (
              <div className="shrink-0">
                {statsBlock}
                {running && !paused && status?.task_status?.pressure_sources && (
                  <p className="mt-2 text-sm">{scheduleText(status.task_status.pressure_sources)}</p>
                )}
                {status?.task_status?.inference_peak_ms?.some((ms) => ms > 0) && (
                  <p className="mt-2 text-sm" style={{ color: "var(--text-muted)" }}>
                    本任务推理峰值 · {status.task_status.inference_peak_ms.map((ms, i) =>
                      (i === 0 ? "YOLO " : "OCR ") + (ms ? ms + " ms" : "暂无采样")).join(" · ")}
                  </p>
                )}
              </div>
            ) : null}
            {railTab === "log" ? (
              <div className="flex min-h-0 flex-1 flex-col">
                {(config?.ShowRuntimeLog ?? true) ? (
                  <BotRailLog tall={railTab === "log"} />
                ) : (
                  <p className="text-xs" style={{ color: "var(--text-muted)" }}>
                    运行日志已在设置里关闭（设置 → 通知与日志 → 显示运行日志）。文件日志照常写入。
                  </p>
                )}
              </div>
            ) : null}
          </div>
        </Card>
      )}
    </aside>
  );
}
