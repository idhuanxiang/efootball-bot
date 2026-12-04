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
        <div className="flex flex-wrap items-center justify-between gap-2">
          <SectionTitle>日志历史</SectionTitle>
          <span className="flex flex-wrap items-center gap-2">
            <GhostButton small onClick={() => void loadFiles()} disabled={loadingFiles}>
              {loadingFiles ? "刷新中…" : "刷新"}
            </GhostButton>
            <GhostButton small onClick={() => void onOpenFolder()} disabled={actionBusy || !selected}>
              打开文件夹
            </GhostButton>
            <GhostButton
              small
              danger
              onClick={() => selected && setPendingDelete(selected)}
              disabled={actionBusy || !selected}
            >
              删除选中
            </GhostButton>
          </span>
        </div>
        <Muted>
          选一个日志文件，直接看内容（YAML / UTF-8，记事本可直接打开）；当前正在写入的日志文件不可删。
        </Muted>
        {actionMsg ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            {actionMsg}
          </p>
        ) : null}
        {filesError ? (
          <p className="mt-3 text-sm" style={{ color: "var(--danger)" }}>
            {filesError}
          </p>
        ) : null}
        <div className="mt-3 flex flex-wrap items-center gap-2">
          <select
            value={selected?.path ?? ""}
            aria-label="选择日志文件"
            disabled={files.length === 0}
            onChange={(e) => {
              const f = files.find((x) => x.path === e.target.value) ?? null;
              setSelected(f);
            }}
            className="min-w-0 flex-1 rounded-lg px-2 py-2 text-sm outline-none disabled:opacity-50"
            style={{
              background: "var(--side-left)",
              color: "var(--text-primary)",
              border: "1px solid var(--border)",
            }}
          >
            {files.length === 0 ? (
              <option value="">
                {loadingFiles ? "读取中…" : "暂无日志文件"}
              </option>
            ) : (
              files.map((f) => (
                <option key={f.path} value={f.path}>
                  {f.name} ({fmtSize(f.size)})
                </option>
              ))
            )}
          </select>
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") setQuery("");
            }}
            placeholder="关键词过滤（Esc 清空）"
            aria-label="关键词过滤"
            className="w-56 rounded-lg px-3 py-2 text-sm outline-none"
            style={{
              background: "var(--side-left)",
              color: "var(--text-primary)",
              border: "1px solid var(--border)",
            }}
          />
          <select
            value={filter}
            aria-label="日志级别过滤"
            onChange={(e) => setFilter(e.target.value as HistoryFilter)}
            className="rounded-lg px-2 py-2 text-sm outline-none"
            style={{
              background: "var(--side-left)",
              color: "var(--text-primary)",
              border: "1px solid var(--border)",
            }}
          >
            {FILTERS.map((f) => (
              <option key={f.id} value={f.id}>
                {f.name}
              </option>
            ))}
          </select>
        </div>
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
        <p
          className="mt-3 break-all text-xs"
          style={{ color: "var(--text-muted)" }}
        >
          {selected
            ? `${selected.path} | ${visibleLines.length}/${lines.length} 条日志`
            : "暂无日志文件"}
        </p>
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
