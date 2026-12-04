import { useCallback, useEffect, useMemo, useState } from "react";
import {
  deleteLogFile,
  friendlyInvokeError,
  listLogFiles,
  openPath,
  readLogFile,
} from "../api";
import type { LogFileEntry } from "../api";
import {
  AccentButton,
  Card,
  GhostButton,
  Muted,
  PageContainer,
  SectionTitle,
} from "../components/ui";
import { Modal } from "../components/Modal";

/**
 * I3 日志历史查看器：文件列表（倒序）/ 刷新 / 打开文件夹 /
 * 删除选中（当前写入文件不可删，后端会 Err）/ 关键词过滤 /
 * 历史过滤三档 / 行级着色。
 */
type HistoryFilter = "All" | "Key" | "Warn";

const FILTERS: { id: HistoryFilter; name: string }[] = [
  { id: "All", name: "全部" },
  { id: "Key", name: "关键" },
  { id: "Warn", name: "警告" },
];

function lineRank(line: string): number {
  const l = line.toLowerCase();
  if (l.includes("error") || l.includes("fatal")) return 4;
  if (l.includes("warn")) return 3;
  if (l.includes("debug") || l.includes("trace")) return 1;
  return 2;
}

function lineColor(line: string): string {
  const r = lineRank(line);
  if (r >= 4) return "var(--danger)";
  if (r === 3) return "var(--warn)";
  if (r <= 1) return "var(--text-muted)";
  return "var(--text-primary)";
}

function dirOf(path: string): string {
  const i = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  return i > 0 ? path.slice(0, i) : path;
}

function fmtSize(size: number): string {
  if (size >= 1024 * 1024) return `${(size / 1024 / 1024).toFixed(1)} MB`;
  if (size >= 1024) return `${(size / 1024).toFixed(1)} KB`;
  return `${size} B`;
}

/** 后端给的是带纳秒的 RFC3339（2026-12-04T19:13:15.296682400+08:00），
 * 界面只显示到秒：2026-12-04 19:13:15；解析失败时原样显示。 */
function fmtTime(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

export default function LogViewerPage() {
  const [files, setFiles] = useState<LogFileEntry[]>([]);
  const [filesError, setFilesError] = useState<string | null>(null);
  const [loadingFiles, setLoadingFiles] = useState(false);
  const [selected, setSelected] = useState<LogFileEntry | null>(null);
  const [lines, setLines] = useState<string[]>([]);
  const [linesError, setLinesError] = useState<string | null>(null);
  const [loadingLines, setLoadingLines] = useState(false);
  const [query, setQuery] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState("");
  const [filter, setFilter] = useState<HistoryFilter>("All");
  const [actionMsg, setActionMsg] = useState<string | null>(null);
  const [actionBusy, setActionBusy] = useState(false);
  const [pendingDelete, setPendingDelete] = useState<LogFileEntry | null>(null);

  const loadFiles = useCallback(async () => {
    setLoadingFiles(true);
    try {
      const list = await listLogFiles();
      const sorted = [...list].sort((a, b) =>
        b.created_at.localeCompare(a.created_at),
      );
      setFiles(sorted);
      setFilesError(null);
      setSelected((prev) => {
        if (prev && sorted.some((f) => f.path === prev.path)) return prev;
        return sorted[0] ?? null;
      });
    } catch (err) {
      setFilesError(friendlyInvokeError(err));
    } finally {
      setLoadingFiles(false);
    }
  }, []);

  const loadLines = useCallback(async (f: LogFileEntry) => {
    setLoadingLines(true);
    setLinesError(null);
    try {
      setLines(await readLogFile(f.path, 500));
    } catch (err) {
      setLines([]);
      setLinesError(friendlyInvokeError(err));
    } finally {
      setLoadingLines(false);
    }
  }, []);

  useEffect(() => {
    void loadFiles();
  }, [loadFiles]);

  useEffect(() => {
    if (selected) void loadLines(selected);
  }, [selected, loadLines]);

  // 关键词过滤 150ms 防抖（与设置搜索同款口径）。
  useEffect(() => {
    const t = window.setTimeout(() => setDebouncedQuery(query.trim()), 150);
    return () => window.clearTimeout(t);
  }, [query]);

  const visibleLines = useMemo(() => {
    const q = debouncedQuery.toLowerCase();
    return lines.filter((line) => {
      if (filter === "Key" && lineRank(line) < 2) return false;
      if (filter === "Warn" && lineRank(line) < 3) return false;
      if (q && !line.toLowerCase().includes(q)) return false;
      return true;
    });
  }, [lines, filter, debouncedQuery]);

  const onOpenFolder = async () => {
    if (!selected) {
      setActionMsg("暂无日志文件，无法定位日志文件夹");
      return;
    }
    setActionBusy(true);
    setActionMsg(null);
    try {
      const r = await openPath(dirOf(selected.path), false);
      setActionMsg(r.message || "已打开日志文件夹");
    } catch (err) {
      setActionMsg(friendlyInvokeError(err));
    } finally {
      setActionBusy(false);
    }
  };

  const confirmDelete = async () => {
    const f = pendingDelete;
    if (!f) return;
    setPendingDelete(null);
    setActionBusy(true);
    setActionMsg(null);
    try {
      const r = await deleteLogFile(f.path);
      setActionMsg(r.message || `已删除 ${f.name}`);
      if (selected?.path === f.path) setSelected(null);
      await loadFiles();
    } catch (err) {
      setActionMsg(friendlyInvokeError(err));
    } finally {
      setActionBusy(false);
    }
  };

  return (
    <PageContainer>
      <Card>
        <SectionTitle>日志查看器</SectionTitle>
        <Muted>
          历史日志文件（按创建时间倒序）；当前正在写入的日志文件不可删。
        </Muted>
        <div className="mt-4 flex flex-wrap items-center gap-2">
          <AccentButton onClick={() => void loadFiles()} disabled={loadingFiles}>
            {loadingFiles ? "刷新中…" : "刷新"}
          </AccentButton>
          <GhostButton onClick={() => void onOpenFolder()} disabled={actionBusy || !selected}>
            打开文件夹
          </GhostButton>
          <GhostButton
            onClick={() => selected && setPendingDelete(selected)}
            disabled={actionBusy || !selected}
          >
            删除选中
          </GhostButton>
        </div>
        {actionMsg ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            {actionMsg}
          </p>
        ) : null}
        {filesError ? (
          <p className="mt-3 text-sm" style={{ color: "var(--danger)" }}>
            {filesError}
          </p>
        ) : files.length === 0 ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            {loadingFiles ? "读取中…" : "暂无日志文件"}
          </p>
        ) : (
          <div className="mt-3 flex flex-col gap-2">
            {files.map((f) => {
              const active = selected?.path === f.path;
              return (
                <button
                  key={f.path}
                  type="button"
                  onClick={() => setSelected(f)}
                  aria-pressed={active}
                  className="rounded-xl px-3 py-2.5 text-left text-sm outline-none"
                  style={{
                    background: active ? "var(--accent)" : "var(--side-left)",
                    color: active
                      ? "var(--on-accent)"
                      : "var(--text-primary)",
                    border: "1px solid var(--border)",
                  }}
                >
                  <span className="flex flex-wrap justify-between gap-2">
                    <span className="font-medium">{f.name}</span>
                    <span
                      className="text-xs"
                      style={{
                        color: active
                          ? "var(--on-accent)"
                          : "var(--text-secondary)",
                      }}
                    >
                      {fmtSize(f.size)} · {fmtTime(f.created_at)}
                    </span>
                  </span>
                </button>
              );
            })}
          </div>
        )}
      </Card>

      <Card>
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <SectionTitle>文件内容</SectionTitle>
            <Muted>
              {selected
                ? `${selected.name}（最多 500 行）`
                : "请先在上方选择一个日志文件"}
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
          </div>
        </div>
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") setQuery("");
          }}
          placeholder="关键词过滤（Esc 清空）"
          aria-label="关键词过滤"
          className="mt-3 w-full rounded-lg px-3 py-2 text-sm outline-none"
          style={{
            background: "var(--side-left)",
            color: "var(--text-primary)",
            border: "1px solid var(--border)",
          }}
        />
        <div
          className="mt-4 max-h-[52vh] overflow-y-auto rounded-xl p-3 font-mono text-[13px] leading-6"
          style={{
            background: "var(--side-left)",
            border: "1px solid var(--border)",
          }}
        >
          {linesError ? (
            <p style={{ color: "var(--danger)" }}>{linesError}</p>
          ) : loadingLines ? (
            <p style={{ color: "var(--text-muted)" }}>读取中…</p>
          ) : visibleLines.length === 0 ? (
            <p style={{ color: "var(--text-muted)" }}>
              {selected ? "没有匹配的行" : "暂无内容"}
            </p>
          ) : (
            visibleLines.map((line, i) => (
              <div
                key={i}
                className="whitespace-pre-wrap break-words"
                style={{ color: lineColor(line) }}
              >
                {line}
              </div>
            ))
          )}
        </div>
      </Card>

      {pendingDelete ? (
        <Modal
          title="删除日志文件"
          confirmLabel="删除"
          onConfirm={() => void confirmDelete()}
          onClose={() => setPendingDelete(null)}
        >
          确定删除「{pendingDelete.name}」吗？当前正在写入的日志文件不可删（后端会拒绝）。
        </Modal>
      ) : null}
    </PageContainer>
  );
}
