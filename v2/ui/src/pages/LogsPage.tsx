import { useCallback, useEffect, useRef, useState } from "react";
import { friendlyInvokeError, getLogs, isTauri } from "../api";
import type { LogEntry } from "../api";
import { Card, Muted, PageContainer, SectionTitle } from "../components/ui";

/**
 * 日志页：get_logs 轮询（2s），级别过滤 All / Key / Warn（与 C# RuntimeLogFilter
 * 同款三档：Key = 非 Debug，Warn = 警告及以上），自动滚动到底，
 * 未在 Tauri 内运行时给友好提示，不白屏。
 */
type LogFilter = "All" | "Key" | "Warn";

const FILTERS: { id: LogFilter; name: string }[] = [
  { id: "All", name: "全部" },
  { id: "Key", name: "关键" },
  { id: "Warn", name: "警告" },
];

function levelRank(level: string): number {
  switch (level.toLowerCase()) {
    case "trace": return 0;
    case "debug": return 1;
    case "info": return 2;
    case "warn": case "warning": return 3;
    case "error": case "fatal": return 4;
    default: return 2;
  }
}

function levelColor(level: string): string {
  const r = levelRank(level);
  if (r >= 4) return "#f87171";
  if (r === 3) return "#fbbf24";
  if (r <= 1) return "var(--text-muted)";
  return "var(--text-primary)";
}

export default function LogsPage() {
  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState<LogFilter>("All");
  const [autoScroll, setAutoScroll] = useState(true);
  const listRef = useRef<HTMLDivElement>(null);

  const load = useCallback(async () => {
    try {
      const entries = await getLogs(200);
      setLogs(entries);
      setError(null);
    } catch (err) {
      setError(friendlyInvokeError(err));
    }
  }, []);

  useEffect(() => {
    void load();
    const t = window.setInterval(load, 2000);
    return () => window.clearInterval(t);
  }, [load]);

  useEffect(() => {
    if (autoScroll && listRef.current) {
      listRef.current.scrollTop = listRef.current.scrollHeight;
    }
  }, [logs, autoScroll]);

  const visible = logs.filter((e) => {
    if (filter === "All") return true;
    if (filter === "Key") return levelRank(e.level) >= 2;
    return levelRank(e.level) >= 3;
  });

  return (
    <PageContainer>
      <Card>
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <SectionTitle>运行日志</SectionTitle>
            <Muted>
              {error ??
                (isTauri()
                  ? "get_logs 每 2 秒轮询，最多 200 条"
                  : "未在 Tauri 内运行")}
            </Muted>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {FILTERS.map((f) => {
              const active = f.id === filter;
              return (
                <button
                  key={f.id}
                  type="button"
                  onClick={() => setFilter(f.id)}
                  aria-pressed={active}
                  className="rounded-lg px-3 py-1.5 text-sm font-medium"
                  style={{
                    background: active ? "var(--accent)" : "var(--side-left)",
                    color: active
                      ? "var(--on-accent)"
                      : "var(--text-primary)",
                    border: "1px solid var(--border)",
                  }}
                >
                  {f.name}
                </button>
              );
            })}
            <label className="flex cursor-pointer items-center gap-1.5 text-sm">
              <input
                type="checkbox"
                checked={autoScroll}
                onChange={(e) => setAutoScroll(e.target.checked)}
              />
              自动滚动到底
            </label>
          </div>
        </div>

        <div
          ref={listRef}
          className="mt-4 max-h-[52vh] overflow-y-auto rounded-xl p-3 font-mono text-[13px] leading-6"
          style={{
            background: "var(--side-left)",
            border: "1px solid var(--border)",
          }}
        >
          {visible.length === 0 ? (
            <p style={{ color: "var(--text-muted)" }}>
              {error ?? "暂无日志"}
            </p>
          ) : (
            visible.map((e, i) => (
              <div key={`${e.ts}-${i}`} className="whitespace-pre-wrap break-words">
                <span style={{ color: "var(--text-muted)" }}>{e.ts}</span>{" "}
                <span style={{ color: levelColor(e.level) }}>
                  [{e.level}]
                </span>{" "}
                <span>{e.message}</span>
              </div>
            ))
          )}
        </div>
      </Card>
    </PageContainer>
  );
}
