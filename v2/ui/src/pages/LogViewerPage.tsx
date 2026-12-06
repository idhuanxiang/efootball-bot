import { lineColor, lineRank } from "../logLevel";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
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

function dirOf(path: string): string {
  const i = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  return i > 0 ? path.slice(0, i) : path;
}

function fmtSize(size: number): string {
  if (size >= 1024 * 1024) return `${(size / 1024 / 1024).toFixed(1)} MB`;
  if (size >= 1024) return `${(size / 1024).toFixed(1)} KB`;
  return `${size} B`;
}

/**
 * 日志行虚拟化（500 行上限）：只渲染可视窗口 ± OVERSCAN 行，滚动不卡。
 *
 * 实现：上下两个 spacer div 撑总高度，中间是正常文档流的行（不用绝对定位，
 * 换行行高不会重叠）；行高用 ref 回调实测（默认估计 24px = 13px 字 + leading-6
 * 单行高），量到真实值后重算窗口。行数少时全量渲染，无额外开销。
 */
const EST_ROW_H = 24;
const OVERSCAN = 8;

function VirtualLogList({ lines }: { lines: string[] }) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const heightsRef = useRef<Map<number, number>>(new Map());
  const [heightsVersion, setHeightsVersion] = useState(0);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportH, setViewportH] = useState(0);

  // 换文件/过滤条件变了：行内容全换，旧实测高度作废，回到顶部。
  useEffect(() => {
    heightsRef.current.clear();
    setHeightsVersion((v) => v + 1);
    setScrollTop(0);
    containerRef.current?.scrollTo(0, 0);
  }, [lines]);

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const update = () => setViewportH(el.clientHeight);
    update();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const { offsets, totalH } = useMemo(() => {
    const offsets = new Array<number>(lines.length + 1);
    let acc = 0;
    for (let i = 0; i < lines.length; i++) {
      offsets[i] = acc;
      acc += heightsRef.current.get(i) ?? EST_ROW_H;
    }
    offsets[lines.length] = acc;
    return { offsets, totalH: acc };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [lines, heightsVersion]);

  const measureRef = useCallback(
    (index: number) => (el: HTMLDivElement | null) => {
      if (!el) return;
      const h = el.getBoundingClientRect().height;
      if (heightsRef.current.get(index) !== h) {
        heightsRef.current.set(index, h);
        setHeightsVersion((v) => v + 1);
      }
    },
    [],
  );

  // 二分找可视窗口 [start, end)，再向两端各扩 OVERSCAN 行做缓冲。
  const start = useMemo(() => {
    let lo = 0;
    let hi = lines.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (offsets[mid + 1] <= scrollTop) lo = mid + 1;
      else hi = mid;
    }
    return Math.max(0, lo - OVERSCAN);
  }, [offsets, scrollTop, lines.length]);
  const end = useMemo(() => {
    const bottom = scrollTop + (viewportH || 600);
    let lo = 0;
    let hi = lines.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (offsets[mid] < bottom) lo = mid + 1;
      else hi = mid;
    }
    return Math.min(lines.length, lo + OVERSCAN);
  }, [offsets, scrollTop, viewportH, lines.length]);

  return (
    <div
      ref={containerRef}
      onScroll={(e) => {
        const el = e.currentTarget;
        setScrollTop(el.scrollTop);
        setViewportH(el.clientHeight);
      }}
      className="mt-4 max-h-[52vh] overflow-y-auto rounded-xl p-3 font-mono text-[13px] leading-6"
      style={{
        background: "var(--side-left)",
        border: "1px solid var(--border)",
      }}
    >
      <div style={{ height: offsets[start] }} aria-hidden="true" />
      {lines.slice(start, end).map((line, k) => {
        const i = start + k;
        return (
          <div
            key={i}
            ref={measureRef(i)}
            className="whitespace-pre-wrap break-words"
            style={{ color: lineColor(line) }}
          >
            {line}
          </div>
        );
      })}
      <div
        style={{ height: totalH - offsets[end] }}
        aria-hidden="true"
      />
    </div>
  );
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
        {linesError ? (
          <p
            className="mt-4 rounded-xl p-3 font-mono text-[13px] leading-6"
            style={{
              background: "var(--side-left)",
              border: "1px solid var(--border)",
              color: "var(--danger)",
            }}
          >
            {linesError}
          </p>
        ) : loadingLines ? (
          <p
            className="mt-4 rounded-xl p-3 font-mono text-[13px] leading-6"
            style={{
              background: "var(--side-left)",
              border: "1px solid var(--border)",
              color: "var(--text-muted)",
            }}
          >
            读取中…
          </p>
        ) : visibleLines.length === 0 ? (
          <p
            className="mt-4 rounded-xl p-3 font-mono text-[13px] leading-6"
            style={{
              background: "var(--side-left)",
              border: "1px solid var(--border)",
              color: "var(--text-muted)",
            }}
          >
            {selected ? "没有匹配的行" : "暂无内容"}
          </p>
        ) : (
          <VirtualLogList lines={visibleLines} />
        )}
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
