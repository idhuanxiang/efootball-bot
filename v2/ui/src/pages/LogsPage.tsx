import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { friendlyInvokeError, getLogs, isTauri } from "../api";
import type { BotEvent, LogEntry } from "../api";
import { useBotEvents } from "../events";
import { openStandaloneWindow } from "../openWindow";
import {
  Card,
  GhostButton,
  Muted,
  PageContainer,
  SectionTitle,
} from "../components/ui";

/**
 * 日志页：get_logs 轮询（2s），级别过滤 All / Key / Warn（与 C# RuntimeLogFilter
 * 同款三档：Key = 非 Debug，Warn = 警告及以上）。
 * C4：关键词筛选（150ms 防抖）+ 复制（双击单行复制 / 复制可见日志按钮）
 * + 清空（仅清界面缓冲，不动文件）+ 上翻暂停跟随 + 回到最新（未读计数）。
 * “只看异常”与 Warn 档重叠，保留 Warn 档（已定取舍）。
 * 未在 Tauri 内运行时给友好提示，不白屏。
 *
 * B2：后端 bot-event 连上后，事件实时前置合并进列表（与轮询回来的
 * 500 条内存环按 ts+level+message 去重）；未连上时纯轮询，行为不变。
 * B7：右上角“独立窗口”在新窗口打开本页（log-window）。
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
  if (r >= 4) return "var(--danger)";
  if (r === 3) return "var(--warn)";
  if (r <= 1) return "var(--text-muted)";
  return "var(--text-primary)";
}

function entryKey(e: LogEntry): string {
  return `${e.ts}|${e.level}|${e.message}`;
}

/**
 * 单行日志（memo）：2s 轮询全量取回 200 条时，只有新增/变化的行才
 * 重渲染；key 用内容 + 同内容出现次数（不用下标——新行在前会让
 * 全部下标移位、memo 全失效）。
 */
const LogRow = memo(function LogRow({
  e,
  onCopyLine,
}: {
  e: BotEvent;
  onCopyLine: (text: string) => void;
}) {
  return (
    <div
      className="whitespace-pre-wrap break-words"
      title="双击复制该行"
      onDoubleClick={() =>
        onCopyLine(`${e.ts} [${e.level}] ${e.message}`)
      }
    >
      <span style={{ color: "var(--text-muted)" }}>{e.ts}</span>{" "}
      <span style={{ color: levelColor(e.level) }}>[{e.level}]</span>{" "}
      {e.kind ? (
        <span style={{ color: "var(--text-muted)" }}>[{e.kind}]</span>
      ) : null}{" "}
      {e.module ? (
        <span style={{ color: "var(--text-muted)" }}>[{e.module}]</span>
      ) : null}{" "}
      <span>{e.message}</span>
    </div>
  );
});

export default function LogsPage() {
  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState<LogFilter>("All");
  const [query, setQuery] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState("");
  const [copyMsg, setCopyMsg] = useState<string | null>(null);
  // 跟随：默认跟随到底；用户上翻即暂停跟随并累计未读，点“回到最新”恢复。
  const [follow, setFollow] = useState(true);
  const [unread, setUnread] = useState(0);
  const listRef = useRef<HTMLDivElement>(null);
  const lastSeenCountRef = useRef(0);
  // B2：事件流（连上后）与轮询合并；B7：独立窗口按钮状态。
  const { events: liveEvents, connected: eventsConnected } = useBotEvents();
  const [windowMsg, setWindowMsg] = useState<string | null>(null);

  /**
   * B2 合并：事件流在前、轮询在后，按 ts+level+message 去重；
   * 事件体自带 module/kind 等结构化字段时，行尾以 [module] 形式展示。
   */
  const mergedLogs: BotEvent[] = useMemo(() => {
    if (!eventsConnected && liveEvents.length === 0) return logs;
    const seen = new Set<string>();
    const out: BotEvent[] = [];
    for (const e of [...liveEvents, ...logs]) {
      const k = `${e.ts}|${e.level}|${e.message}`;
      if (seen.has(k)) continue;
      seen.add(k);
      out.push(e);
    }
    return out.slice(0, 200);
  }, [logs, liveEvents, eventsConnected]);
  const fpRef = useRef<string | null>(null);
  // 清空仅清界面缓冲：记下清空瞬间已有的行 key，之后轮询回来的同一批
  // 仍隐藏，新到的行正常显示；文件本身不动。
  const clearedKeysRef = useRef<Set<string>>(new Set());

  const load = useCallback(async () => {
    try {
      const entries = await getLogs(200);
      // 2s 轮询全量取回：内容不变（无新日志）时不换引用，200 行
      // 列表 + 合并 + 过滤整条链都不重算、不重渲染。
      const fp = entries.map(entryKey).join("\n");
      if (fpRef.current === fp) return;
      fpRef.current = fp;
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

  // 关键词筛选 150ms 防抖（与设置搜索同款口径）。
  useEffect(() => {
    const t = window.setTimeout(() => setDebouncedQuery(query.trim()), 150);
    return () => window.clearTimeout(t);
  }, [query]);

  const visible = useMemo(() => {
    const q = debouncedQuery.toLowerCase();
    // 同内容行可能重复出现（同一秒同一文案）：key 补一个出现次数，
    // 保证 key 稳定且唯一；新行插在前面时旧行 key 不变，memo 才生效。
    const seenCount = new Map<string, number>();
    return mergedLogs
      .map((e) => {
        const base = entryKey(e);
        const n = (seenCount.get(base) ?? 0) + 1;
        seenCount.set(base, n);
        return { e, key: n > 1 ? `${base}#${n}` : base };
      })
      .filter(({ e, key }) => {
        // 清空记的是内容 key；重复行 key 带 #n 后缀，也按内容 key 判。
        if (
          clearedKeysRef.current.has(key) ||
          clearedKeysRef.current.has(entryKey(e))
        )
          return false;
        if (filter === "Key" && levelRank(e.level) < 2) return false;
        if (filter === "Warn" && levelRank(e.level) < 3) return false;
        if (
          q &&
          !`${e.ts} ${e.level} ${e.message}`.toLowerCase().includes(q)
        )
          return false;
        return true;
      });
  }, [mergedLogs, filter, debouncedQuery]);

  // 跟随到底；暂停跟随时累计未读（以可见行数增长计）。
  useEffect(() => {
    if (follow) {
      if (listRef.current) {
        listRef.current.scrollTop = listRef.current.scrollHeight;
      }
      lastSeenCountRef.current = visible.length;
      setUnread(0);
    } else {
      setUnread(Math.max(0, visible.length - lastSeenCountRef.current));
    }
  }, [visible, follow]);

  const onScroll = () => {
    const el = listRef.current;
    if (!el) return;
    const nearBottom =
      el.scrollHeight - el.scrollTop - el.clientHeight < 40;
    if (nearBottom) {
      setFollow(true);
    } else if (follow) {
      lastSeenCountRef.current = visible.length;
      setFollow(false);
    }
  };

  const goLatest = () => {
    setFollow(true);
  };

  const onClear = () => {
    clearedKeysRef.current = new Set(
      mergedLogs.map((e) => entryKey(e)),
    );
    setCopyMsg("已清空界面缓冲（文件未动）");
    // 触发一次重算：清空集合本身不是 state，靠 logs 下次轮询刷新；
    // 立即用一次空跑让 visible 当场变空。
    setLogs((prev) => [...prev]);
  };

  const onOpenWindow = async () => {
    setWindowMsg(null);
    try {
      await openStandaloneWindow("log-window", "日志", 760, 560);
    } catch (err) {
      setWindowMsg(
        err instanceof Error ? err.message : "打开独立窗口失败",
      );
    }
  };

  const copyText = useCallback(async (text: string, okMsg: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopyMsg(okMsg);
    } catch {
      setCopyMsg("复制失败：浏览器未授予剪贴板权限");
    }
  }, []);

  // 单行双击复制（稳定引用，LogRow memo 才不失效）。
  const onCopyLine = useCallback(
    (text: string) => void copyText(text, "已复制该行"),
    [copyText],
  );

  const onCopyVisible = () => {
    const text = visible
      .map(({ e }) => `${e.ts} [${e.level}] ${e.message}`)
      .join("\n");
    if (!text) {
      setCopyMsg("暂无可见日志可复制");
      return;
    }
    void copyText(text, `已复制 ${visible.length} 行可见日志`);
  };

  return (
    <PageContainer>
      <Card>
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <SectionTitle>运行日志</SectionTitle>
            <Muted>
              {error ??
                (isTauri()
                  ? "实时更新，最多保留 200 条"
                  : "请在应用内打开查看日志")}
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
                  className="rounded-lg px-3 py-2 text-sm font-medium"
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
            <GhostButton onClick={onCopyVisible}>复制可见日志</GhostButton>
            <GhostButton onClick={onClear}>清空</GhostButton>
            <GhostButton onClick={() => void onOpenWindow()}>
              独立窗口
            </GhostButton>
          </div>
        </div>
        {windowMsg ? (
          <p className="mt-2 text-sm" style={{ color: "var(--danger)" }}>
            {windowMsg}
          </p>
        ) : null}

        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") setQuery("");
          }}
          placeholder="关键词筛选（Esc 清空）"
          aria-label="关键词筛选"
          className="mt-3 w-full rounded-lg px-3 py-2 text-sm outline-none"
          style={{
            background: "var(--side-left)",
            color: "var(--text-primary)",
            border: "1px solid var(--border)",
          }}
        />

        <div
          ref={listRef}
          onScroll={onScroll}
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
            visible.map(({ e, key }) => (
              <LogRow key={key} e={e} onCopyLine={onCopyLine} />
            ))
          )}
        </div>
        <div className="mt-3 flex flex-wrap items-center gap-3">
          {!follow ? (
            <GhostButton onClick={goLatest}>
              回到最新{unread > 0 ? `（${unread} 条未读）` : ""}
            </GhostButton>
          ) : (
            <span className="text-sm" style={{ color: "var(--text-muted)" }}>
              跟随最新
            </span>
          )}
          {copyMsg ? (
            <span className="text-sm" style={{ color: "var(--text-secondary)" }}>
              {copyMsg}
            </span>
          ) : null}
        </div>
      </Card>
    </PageContainer>
  );
}
