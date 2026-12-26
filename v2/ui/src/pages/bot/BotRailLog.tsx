import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { LogEntry } from "../../api";
import { useBotEvents } from "../../events";
import { useRuntimeLogHistory } from "../../runtimeLogHistory";
import {
  RUNTIME_LOG_HISTORY_LIMIT,
  formatQuietRuntimeLog,
  formatStandardRuntimeLog,
  detailedRuntimeLogMarker,
  passesQuietRuntimeLog,
  isSuccessLevel,
  levelRank,
  passesStandardRuntimeLog,
  splitLogTag,
  visionTimingLog,
} from "../../runtimeLogFilter";
import { createUnreadLogTracker } from "../../unreadLogs";
import { Checkbox, GhostButton } from "../../components/ui";
import { hms, levelColor, logBodyColor, RAIL_FILTERS, type CollapsedLogRow, type RailLogFilter } from "./helpers";

export const BotRailLog = memo(function BotRailLog({ tall }: { tall?: boolean }) {
  const { connected, events } = useBotEvents();
  const polled = useRuntimeLogHistory(connected, 2000);
  const [filter, setFilter] = useState<RailLogFilter>("Normal");
  const [query, setQuery] = useState("");
  const [moduleTag, setModuleTag] = useState("");
  const [onlyAbnormal, setOnlyAbnormal] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const [detail, setDetail] = useState<CollapsedLogRow | null>(null);
  const clearedMsRef = useRef(0);
  const [clearedAt, setClearedAt] = useState(0);
  // 回到最新：用户往上翻后不再自动跟随，新日志到时记未读数并浮出按钮。
  const listRef = useRef<HTMLDivElement | null>(null);
  const atBottomRef = useRef(true);
  const [unreadTracker] = useState(createUnreadLogTracker);
  const [atBottom, setAtBottom] = useState(true);
  const [unread, setUnread] = useState(0);

  // 事件流 + 回填合并去重（事件最新在前，回填也是最新在前）。
  const merged = useMemo(() => {
    if (events.length === 0) return polled;
    const seen = new Set<string>();
    const out: LogEntry[] = [];
    for (const e of events) {
      const k = `${e.ts}|${e.level}|${e.message}`;
      if (seen.has(k)) continue;
      seen.add(k);
      out.push(e as LogEntry);
    }
    for (const e of polled) {
      const k = `${e.ts}|${e.level}|${e.message}`;
      if (seen.has(k)) continue;
      seen.add(k);
      out.push(e);
    }
    out.sort((a, b) => b.ts.localeCompare(a.ts));
    return out.slice(0, RUNTIME_LOG_HISTORY_LIMIT);
  }, [events, polled]);

  const tags = useMemo(() => {
    const names = new Set<string>();
    for (const row of merged) {
      if (clearedAt && Date.parse(row.ts) <= clearedAt) continue;
      const tag = splitLogTag(row.message).tag;
      if (tag) names.add(tag);
    }
    if (moduleTag) names.add(moduleTag);
    return [...names].sort();
  }, [merged, clearedAt, moduleTag]);

  // Show nearby raw events even when the filter hides routine input and page changes.
  const context = useMemo(() => {
    if (!detail) return [];
    const index = merged.findIndex(e => e.ts === detail.ts && e.level === detail.level && e.message === detail.raw);
    if (index < 0) return [];
    return merged.slice(Math.max(0, index - 2), index + 3).reverse()
      .filter(e => !clearedAt || Date.parse(e.ts) > clearedAt)
      .map(e => (e === merged[index] ? "▶ " : "") + hms(e.ts) + " " + formatStandardRuntimeLog(e));
  }, [detail, merged, clearedAt]);

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    return merged.filter((e) => {
      if (clearedMsRef.current > 0) {
        const t = Date.parse(e.ts);
        if (Number.isFinite(t) && t <= clearedMsRef.current) return false;
      }
      if (moduleTag && splitLogTag(e.message).tag !== moduleTag) return false;
      if (onlyAbnormal && levelRank(e.level) < 3) return false;
      if (filter === "Normal") {
        if (!passesStandardRuntimeLog(e)) return false;
      } else if (filter === "Quiet") {
        if (!passesQuietRuntimeLog(e)) return false;
      }
      if (q) {
        const displayed = filter === "Normal" ? formatStandardRuntimeLog(e)
          : filter === "Quiet" ? formatQuietRuntimeLog(e) : e.message;
        if (!`${e.ts} ${e.level} ${e.message} ${displayed}`.toLowerCase().includes(q)) return false;
      }
      return true;
    });
  }, [merged, filter, query, onlyAbnormal, moduleTag, clearedAt]);

  // 顺序：merged 是「最新在前」（事件流与 get_logs 都是倒序），而界面是从上往下
  // 追加、自动跟随底部——所以这里翻回「旧→新」，否则滚到底看到的是最早一条。
  const ordered = useMemo(() => [...visible].reverse(), [visible]);
  // 对齐 C# MainWindow.Logs.cs：15 秒内连续同级别同文案自动折叠计数（×N）。
  const collapsed = useMemo<CollapsedLogRow[]>(() => {
    const out: CollapsedLogRow[] = [];
    let prevTimeMs = NaN;
    for (const e of ordered) {
      const message = filter === "Normal" ? formatStandardRuntimeLog(e)
          : filter === "Quiet" ? formatQuietRuntimeLog(e) : e.message;
      const { tag, body } = splitLogTag(message);
      const tMs = Date.parse(e.ts);
      const last = out[out.length - 1];
      if (
        last &&
        last.level.toLowerCase() === e.level.toLowerCase() &&
        last.tag === tag &&
        last.body === body && last.raw === e.message &&
        Number.isFinite(tMs) &&
        Number.isFinite(prevTimeMs) &&
        tMs - prevTimeMs >= 0 &&
        tMs - prevTimeMs <= 15_000
      ) {
        last.ts = e.ts;
        last.count += 1;
        prevTimeMs = tMs;
      } else {
        out.push({ ts: e.ts, level: e.level, tag, body, raw: e.message, count: 1 });
        prevTimeMs = tMs;
      }
    }
    return out;
  }, [ordered, filter]);
  // 渲染窗口：先画最近 400 条，上翻到顶再加 400，避免一次塞进上千个节点。
  const [shown, setShown] = useState(400);
  // Keep a bounded snapshot while reading. The live ring may rotate underneath it.
  const [pausedRows, setPausedRows] = useState<CollapsedLogRow[] | null>(null);
  const displayRows = pausedRows ?? collapsed;
  const rows = useMemo(
    () => displayRows.slice(-shown),
    [displayRows, shown],
  );

  const [scrollTop, setScrollTop] = useState(0);
  const [viewportH, setViewportH] = useState(320);

  useEffect(() => {
    const el = listRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    setViewportH(el.clientHeight || 320);
    const ro = new ResizeObserver(() => {
      setViewportH(el.clientHeight || 320);
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const scrollToLatest = useCallback(() => {
    const el = listRef.current;
    if (!el) return;
    el.scrollTo({ top: el.scrollHeight });
    setScrollTop(el.scrollTop);
    setPausedRows(null);
    atBottomRef.current = true;
    setAtBottom(true);
    unreadTracker.markRead();
    setUnread(0);
  }, [unreadTracker]);

  useEffect(() => {
    setDetail(null);
    setShown(400);
    scrollToLatest();
  }, [filter, query, onlyAbnormal, moduleTag, scrollToLatest]);

  const onScroll = useCallback(() => {
    const el = listRef.current;
    if (!el) return;
    setScrollTop(el.scrollTop);
    if (el.scrollHeight - el.scrollTop - el.clientHeight >= 24) {
      if (atBottomRef.current) setPausedRows(collapsed);
      atBottomRef.current = false;
      setAtBottom(false);
    }
    if (el.scrollTop < 40 && displayRows.length > shown && !atBottomRef.current) {
      const before = el.scrollHeight - el.scrollTop;
      setShown((n) => n + 400);
      requestAnimationFrame(() => {
        const now = listRef.current;
        if (now) now.scrollTop = now.scrollHeight - before;
      });
      return;
    }
    const bottom = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
    atBottomRef.current = bottom;
    setAtBottom(bottom);
    if (bottom) {
      setPausedRows(null);
      unreadTracker.markRead();
      setUnread(0);
    }
  }, [collapsed, displayRows.length, shown, unreadTracker]);

  // 虚拟滚动窗口（> 120 条时只渲染可视区域 ±16 行，防止长挂机 DOM 膨胀）
  const VIRTUAL_THRESHOLD = 120;
  const ESTIMATED_ROW_PX = 27;
  const OVERSCAN = 16;
  const virtualized = rows.length > VIRTUAL_THRESHOLD;
  const startIdx = virtualized
    ? Math.max(0, Math.min(rows.length, Math.floor(scrollTop / ESTIMATED_ROW_PX)) - OVERSCAN)
    : 0;
  const endIdx = virtualized
    ? Math.min(
        rows.length,
        Math.ceil((scrollTop + viewportH) / ESTIMATED_ROW_PX) + OVERSCAN,
      )
    : rows.length;
  const visibleRows = virtualized ? rows.slice(startIdx, endIdx) : rows;
  const topPad = virtualized ? startIdx * ESTIMATED_ROW_PX : 0;
  const bottomPad = virtualized ? (rows.length - endIdx) * ESTIMATED_ROW_PX : 0;

  // 新日志到时：在底部就跟随滚动；已上翻则只记未读数。
  useEffect(() => {
    if (atBottomRef.current) {
      listRef.current?.scrollTo({ top: listRef.current.scrollHeight });
    }
    setUnread(unreadTracker.update(merged, visible, atBottomRef.current));
  }, [merged, visible, unreadTracker, viewportH, pausedRows]);

  const copyText = (text: string, ok: string) => {
    if (!text) {
      setMsg("暂无可见日志可复制");
      return;
    }
    void navigator.clipboard
      .writeText(text)
      .then(() => setMsg(ok))
      .catch(() => setMsg("复制失败：未授予剪贴板权限"));
    window.setTimeout(() => setMsg(null), 3000);
  };

  const onCopy = () =>
    copyText(
      ordered.map((e) => `${hms(e.ts)} [${e.level}] ${e.message}`).join("\n"),
      `已复制 ${visible.length} 行可见日志`,
    );

  const onClear = () => {
    const now = Date.now();
    clearedMsRef.current = now;
    setDetail(null);
    setPausedRows(null);
    setClearedAt(now);
    atBottomRef.current = true;
    setAtBottom(true);
    unreadTracker.markRead();
    setUnread(0);
    setMsg("已清空界面缓冲（文件未动）");
    window.setTimeout(() => setMsg(null), 3000);
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 flex-wrap items-center gap-1.5">
        <span className="flex shrink-0 items-center gap-1.5 whitespace-nowrap text-sm font-semibold">
          <span
            aria-hidden="true"
            className="block h-3 w-[3px] shrink-0 rounded-full"
            style={{ background: "var(--accent)" }}
          />
          运行日志
        </span>
        <span className="ml-auto flex flex-wrap items-center gap-1">
          <span
            role="group"
            aria-label="日志显示档位"
            className="surface-field inline-flex h-[24px] items-center rounded-lg p-0.5 text-[11px]"
          >
            {RAIL_FILTERS.map((f) => {
              const active = filter === f.id;
              return (
                <button
                  key={f.id}
                  type="button"
                  title={f.hint}
                  aria-pressed={active}
                  onClick={() => setFilter(f.id)}
                  className="rounded-md px-1.5 py-0.5 leading-none transition-colors"
                  style={{
                    background: active ? "var(--accent)" : "transparent",
                    color: active ? "var(--on-accent)" : "var(--text-secondary)",
                    fontWeight: active ? 600 : 400,
                  }}
                >
                  {f.name}
                </button>
              );
            })}
          </span>
          <GhostButton small onClick={onCopy}>复制</GhostButton>
          <GhostButton small onClick={onClear}>清空</GhostButton>
        </span>
      </div>
      <div className="mt-1.5 flex shrink-0 items-center gap-2">
        <select aria-label="日志模块" value={moduleTag} onChange={e => setModuleTag(e.target.value)}
          className="surface-field h-[26px] max-w-[28%] rounded-lg px-1 text-xs">
          <option value="">全部模块</option>
          {tags.map(tag => <option key={tag} value={tag}>{tag}</option>)}
        </select>
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") setQuery("");
          }}
          placeholder="搜索日志" title="搜索日志 · 单击记录查看详情"
          aria-label="筛选日志"
          className="surface-field h-[26px] min-w-0 flex-1 rounded-lg px-2.5 text-xs outline-none"
        />
        <label className="flex shrink-0 cursor-pointer items-center gap-1.5 whitespace-nowrap text-xs">
          <Checkbox
            label="只看异常"
            checked={onlyAbnormal}
            onChange={setOnlyAbnormal}
          />
          只看异常
        </label>
      </div>
      <div className="relative mt-2 min-h-0 flex-1">
        <div
          ref={listRef}
          onScroll={onScroll}
          className={`surface-subtle h-full overflow-y-auto overflow-x-hidden rounded-lg px-1 py-1 text-[12px] ${tall ? "min-h-[200px]" : "min-h-0"}`}
        >
          {rows.length === 0 ? (
            <p className="text-mut px-3 py-6 text-center leading-5" style={{ fontFamily: "inherit" }}>
              {query || onlyAbnormal || moduleTag ? "没有符合筛选条件的记录" : "开始挂机后，这里会显示运行进度"}
              <br />
              上翻可暂停跟随，右下角按钮回到最新
            </p>
          ) : (
            <>
              {topPad > 0 ? <div style={{ height: topPad }} aria-hidden="true" /> : null}
              {visibleRows.map((e, offset) => {
                const i = startIdx + offset;
                const r = levelRank(e.level);
                const showBar = r >= 3 || isSuccessLevel(e.level);
                const barColor = isSuccessLevel(e.level)
                  ? "var(--success)"
                  : levelColor(e.level);
                const copyLine = hms(e.ts) + " " + e.raw;
                return (
                  <div
                    key={`${e.ts}|${e.level}|${e.tag}|${e.body}#${i}`}
                    className="flex h-[27px] min-w-0 cursor-pointer items-center gap-1.5 rounded px-1.5 hover:bg-white/[0.05]"
                    title="单击查看详情，双击复制原文"
                    role="button"
                    tabIndex={0}
                    onClick={() => setDetail(e)}
                    onKeyDown={(event) => {
                      if (event.key === "Enter" || event.key === " ") {
                        event.preventDefault();
                        setDetail(e);
                      } else if (event.key === "Escape") setDetail(null);
                    }}
                    onDoubleClick={() => copyText(copyLine, "已复制该行日志")}
                  >
                    {showBar ? (
                      <span className="font-bold" style={{ color: barColor }}>
                        ▎{" "}
                      </span>
                    ) : null}
                    <span className="text-mut shrink-0 tabular-nums">
                      {hms(e.ts)}
                    </span>{" "}
                    {e.tag ? (
                      <>
                        <span className="text-sec max-w-[30%] shrink-0 truncate">
                          {e.tag}
                        </span>{" "}
                      </>
                    ) : null}
                    <span className="min-w-0 truncate" style={{ color: logBodyColor(e.level, e.tag, e.body) }}>
                      {filter === "Debug" ? `${detailedRuntimeLogMarker(e.tag, e.body)}${e.body}` : e.body}
                    </span>
                    {e.count > 1 ? (
                      <span className="text-mut shrink-0 tabular-nums">×{e.count}</span>
                    ) : null}
                  </div>
                );
              })}
              {bottomPad > 0 ? <div style={{ height: bottomPad }} aria-hidden="true" /> : null}
            </>
          )}
        </div>
        {!atBottom ? (
          <button
            type="button"
            onClick={scrollToLatest}
            className="absolute bottom-2 right-2 rounded-full px-2.5 py-1 text-[11px] font-medium"
            style={{
              background: "var(--accent)",
              color: "var(--on-accent)",
              border: "1px solid var(--border)",
            }}
          >
            ↓ 回到最新{unread > 0 ? `（${unread} 条）` : ""}
          </button>
        ) : null}
      </div>
      {detail && (
        <section className="surface-subtle mt-2 flex max-h-[42%] min-h-0 shrink-0 flex-col rounded-lg px-3 py-2"
          aria-label="日志详情" onKeyDown={event => { if (event.key === "Escape") setDetail(null); }}>
          <div className="flex shrink-0 items-center gap-2 text-xs">
            <span className="text-mut tabular-nums">{hms(detail.ts)}</span>
            <span style={{ color: levelColor(detail.level) }}>{detail.level}</span>
            {detail.count > 1 && <span>×{detail.count}</span>}
            <button type="button" className="ml-auto" onClick={() => copyText(detail.ts + " " + detail.raw, "已复制原文")}>复制原文</button>
            <button type="button" onClick={() => setDetail(null)}>关闭</button>
          </div>
          <div key={detail.ts + detail.raw} className="mt-1 min-h-0 overflow-y-auto whitespace-pre-wrap text-xs leading-5 tabular-nums [overflow-wrap:anywhere]">
            {visionTimingLog(detail.raw)?.detail ?? detail.raw}
            {context.length > 1 && <details className="mt-2">
              <summary className="cursor-pointer text-mut">查看前后记录（含被筛选的日志）</summary>
              {context.join("\n")}
            </details>}
          </div>
        </section>
      )}
      {msg ? (
        <p className="mt-2 text-[11px]" style={{ color: "var(--text-secondary)" }}>
          {msg}
        </p>
      ) : null}
    </div>
  );
});
