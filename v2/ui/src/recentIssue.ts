export type IssueSource = "recent_issue" | "last_error" | "warning" | "status_error" | "none";

export interface RecentIssueInput {
  recent_issue?: { message?: string | null; level?: string | null } | null;
  last_error?: string | null;
  warnings?: string[] | null;
  statusError?: string | null;
  showRuntimeLog?: boolean;
}

export interface RecentIssueView {
  text: string;
  level: string | undefined;
  source: IssueSource;
  hasIssue: boolean;
  isLong: boolean;
  previewText: string;
  canJumpToLog: boolean;
  logsDisabledNote: string | null;
}

const COLLAPSE_LEN = 72;

export function recentIssueTitle(issue: RecentIssueView): string {
  if (!issue.hasIssue) return "运行检查";
  if (issue.source === "recent_issue" && issue.level === "warn"
    && issue.text === "停止挂机：技能卡数量不足，已停止本次培训") return "技能卡不足";
  return "最近异常";
}

/**
 * Resolve BotPage right-rail recent issue using the exact precedence:
 * `recent_issue > last_error > warnings[0] > statusError`.
 * Never fabricates recovery outcomes or timestamps, and stays independent
 * from live running/paused/stopped state.
 */
export function resolveRecentIssue(input: RecentIssueInput): RecentIssueView {
  const showRuntimeLog = input.showRuntimeLog ?? true;
  let text = "";
  let level: string | undefined;
  let source: IssueSource = "none";

  if (input.recent_issue?.message) {
    text = input.recent_issue.message;
    level = input.recent_issue.level ?? undefined;
    source = "recent_issue";
  } else if (input.last_error) {
    text = input.last_error;
    level = "error";
    source = "last_error";
  } else if (input.warnings?.[0]) {
    text = input.warnings[0];
    level = "warning";
    source = "warning";
  } else if (input.statusError) {
    text = input.statusError;
    level = "warning";
    source = "status_error";
  }

  const hasIssue = source !== "none" && text.length > 0;
  const isLong = hasIssue && (text.length > COLLAPSE_LEN || text.includes("\n"));
  const singleLine = text.replace(/\s+/g, " ").trim();
  const previewText = isLong ? `${singleLine.slice(0, COLLAPSE_LEN)}…` : (text || "暂无异常");

  return {
    text: text || "暂无异常",
    level,
    source,
    hasIssue,
    isLong,
    previewText,
    canJumpToLog: hasIssue && showRuntimeLog,
    logsDisabledNote:
      hasIssue && !showRuntimeLog
        ? "运行日志已在设置里关闭（设置 → 通知与日志 → 显示运行日志）。文件日志照常写入。"
        : null,
  };
}
