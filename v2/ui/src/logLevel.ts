/**
 * 日志级别与配色：**唯一真源**。
 *
 * 之前 `LogsPage`（内存实时日志）与 `LogViewerPage`（文件日志）各写一份
 * 「级别 → 颜色」，两份阈值还不完全一样（一个认 trace/debug/info/warn/error，
 * 一个从行文本里抠 `[warn]`）。同一行日志在两个页面显示成不同颜色，
 * 用户会以为数据不一致。这里统一：级别序号 + 颜色 + 从文本行识别级别。
 */

/** 级别序号：trace 0 / debug 1 / info 2 / warn 3 / error 4（越大越严重）。 */
export function levelRank(level: string): number {
  switch (level.trim().toLowerCase()) {
    case "trace":
      return 0;
    case "debug":
      return 1;
    case "info":
      return 2;
    case "warn":
    case "warning":
      return 3;
    case "error":
    case "fatal":
      return 4;
    default:
      return 2;
  }
}

/** 级别 → 文字颜色（与主题变量一致：error 红、warn 黄、debug 灰）。 */
export function levelColor(level: string): string {
  const r = levelRank(level);
  if (r >= 4) return "var(--danger)";
  if (r === 3) return "var(--warn)";
  if (r <= 1) return "var(--text-muted)";
  return "var(--text-primary)";
}

/**
 * 文件日志是纯文本行（不是结构化 DTO），从行里识别级别：
 * 认 `[warn]` / `[ERROR]` / ` 级别: warn` 这几种写法，识别不出按 info。
 */
export function lineRank(line: string): number {
  const m = /\[(trace|debug|info|warn|warning|error|fatal)\]|level:\s*(trace|debug|info|warn|warning|error|fatal)/i.exec(
    line,
  );
  if (!m) return 2;
  return levelRank(m[1] ?? m[2] ?? "info");
}

/** 文本行 → 颜色（文件日志用）。 */
export function lineColor(line: string): string {
  const r = lineRank(line);
  if (r >= 4) return "var(--danger)";
  if (r === 3) return "var(--warn)";
  if (r <= 1) return "var(--text-muted)";
  return "var(--text-primary)";
}

/** 三档过滤（全部 / 关键 / 警告）的最小级别，两个页面共用同一口径。 */
export const FILTER_MIN_RANK: Record<string, number> = {
  All: 0,
  Key: 2,
  Warn: 3,
};
