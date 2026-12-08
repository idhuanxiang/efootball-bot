import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  botPause,
  botResume,
  botStart,
  botStop,
  botSwitchScenario,
  friendlyInvokeError,
  getConfig,
  getLogs,
  listModules,
  manualStopReport,
  previewStart,
  previewStatus,
  previewStop,
  changedConfigFields,
  patchConfig,
  setRightPanelWidth,
} from "../api";
import type { AppConfig, BotModule, BotStatus, LogEntry } from "../api";
import { useBotStatus } from "../botStatus";
import { useBotEvents } from "../events";
import {
  AccentButton,
  Card,
  Checkbox,
  Dropdown,
  GhostButton,
  Muted,
  SectionTitle,
  Toggle,
} from "../components/ui";
import { TextInputModal } from "../components/Modal";
import { formatLastAction } from "../actionLabels";
import { ModuleIcon } from "../components/ModuleIcon";
import { PreMatch } from "../components/PreMatch";
import { PreviewPanel } from "../components/PreviewPanel";
import { SideList } from "../components/SideList";
import {
  HotkeyChip,
  LadderRunSettings,
  MyLeagueRunSettings,
  MyLeagueSwapSection,
  StartConfirmDialog,
  StudBuySettings,
  StudTrainSettings,
  WeeklyRunSettings,
  hotkeySpecDisplay,
} from "../components/ModuleForms";

/**
 * 挂机页（原版 v1.2.0 三栏版式 1:1）：左栏游戏模块 / 中栏模块内容 /
 * 右栏全部·画面·统计·日志。模块清单来自后端 list_modules；后端未接入
 * 时显示约定清单（与 C# BotModuleCatalog.Registry 的 5 个场景一致），
 * 并明确标注未接入，启动等操作会如实报错——不编造运行状态。
 * 顶部赛前快捷设置（D1）+ 选中模块配置表单（D2–D5）+ 手动停止（D8）
 * + 开始前确认（D9）+ 热键徽标（D11，Ctrl+T 直接写在按钮上）。
 */
const FALLBACK_MODULES: BotModule[] = [
  {
    id: "intl",
    display_name: "我的联赛",
    summary: "我的联赛：道具核验/难度选择/开赛/满级换人巡检",
    handoff_eligible: true,
  },
  {
    id: "intlweekly",
    display_name: "周活动",
    summary: "周活动：活动列表/介绍页/挑战清单/阵容挑战/赛后活动地图",
    handoff_eligible: false,
  },
  {
    id: "intlladder",
    display_name: "AI天梯联赛",
    summary: "AI 天梯联赛：组别主页→比赛循环",
    handoff_eligible: true,
  },
  {
    id: "intlstudbuy",
    display_name: "种马购买",
    summary: "种马购买：合同页筛选/购买/到手确认",
    handoff_eligible: false,
  },
  {
    id: "intlstudtrain",
    display_name: "种马培训",
    summary: "种马培训：筛选 + 技巧训练",
    handoff_eligible: false,
  },
];

/** 运行时长 hh:mm:ss（与 RunBar 同款口径）。 */
function formatElapsedMs(ms: number): string {
  const sec = Math.max(0, Math.floor(ms / 1000));
  const h = String(Math.floor(sec / 3600)).padStart(2, "0");
  const m = String(Math.floor((sec % 3600) / 60)).padStart(2, "0");
  const ss = String(sec % 60).padStart(2, "0");
  return `${h}:${m}:${ss}`;
}

/** C3：后端目前恒填 0 的字段按未知显示为 —，不要显示成真实 0。 */
function unknownNum(v: number | undefined): string {
  return typeof v === "number" && v > 0 ? String(v) : "—";
}

const START_CONFIRMED_KEY = "efootball-bot.start-confirmed";
const RAIL_WIDTH_KEY = "efootball-bot.rail-width";

type LeftId = "prematch" | "intl" | "intlweekly" | "intlladder" | "stud";

const LEFT_ITEMS: { id: LeftId; name: string; icon: string }[] = [
  { id: "prematch", name: "赛前快捷设置", icon: "sliders" },
  { id: "intl", name: "我的联赛", icon: "trophy" },
  { id: "intlweekly", name: "周活动", icon: "calendar" },
  { id: "intlladder", name: "AI 天梯联赛", icon: "trend" },
  { id: "stud", name: "种马培训", icon: "user" },
];

const MODULE_META: Record<
  string,
  { title: string; desc: string; bullets: string[] }
> = {
  intl: {
    title: "我的联赛挂机",
    desc: "自动核对难度、按需购买加成道具，全程打完「我的联赛」并支持满级换人",
    bullets: [],
  },
  intlweekly: {
    title: "周活动挂机",
    desc: "自动刷完各类周活动，拿满主要奖励后无缝切换到下一活动或接力其他模块",
    bullets: [
      "开赛前自动核验活动设置，等级不一致会自动改选",
      "主要奖励拿满自动下一个，已完成的自动跳过",
      "达到设定场次自动停止；需要连接虚拟手柄",
    ],
  },
  intlladder: {
    title: "AI天梯联赛挂机",
    desc: "自动进行「eFootball™联赛·对阵 AI」循环冲分，达到目标组别自动停止",
    bullets: [
      "可设置到指定组别自动停止，也可按完成场次停止",
      "需要连接虚拟手柄，真实手柄占用时自动让步，停手后恢复",
    ],
  },
  intlstudbuy: {
    title: "种马球员培训（购买）",
    desc: "批量签下 0GP 种马（按价格升序取前两张，第 1 张留给门将）",
    bullets: [
      "购买：按价格升序取前两张，第 1 张留给门将",
      "培训：筛掉门将、未完成培育、评价不是最低的球员",
      "开始前请先回到游戏主菜单，全程自动模拟手柄操作",
    ],
  },
  intlstudtrain: {
    title: "种马球员培训（培训）",
    desc: "筛选待培训球员并自动消耗随机技巧训练道具",
    bullets: [
      "购买：按价格升序取前两张，第 1 张留给门将",
      "培训：筛掉门将、未完成培育、评价不是最低的球员",
      "开始前请先回到游戏主菜单，全程自动模拟手柄操作",
    ],
  },
};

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

/**
 * 右栏运行日志（对齐 C# 1.2.6 的 LogCard）。
 *
 * C 版的日志是 AppendLog 直接追加控件，v2 原来是 2s 轮询 get_logs(100)。
 * 后端每条 push_log 都会 emit `bot-event`，轮询等于把实时的东西做成延迟两秒
 * 的东西，长会话里还每次重传 100 条。这里改成：初次 get_logs 回填，之后吃
 * 事件流；事件流没连上（非 Tauri / listen 失败）才退回 2s 轮询。
 *
 * 显示照 C 版：`HH:mm:ss [级别] 文案`、Debug 不显示、缓冲 300 条、过滤三档
 * （全部 / 仅关键流程 / 仅报错提醒）、双击复制单行、上翻暂停跟随并给「回到最新」。
 */
type RailLogFilter = "All" | "Key" | "Warn";

const RAIL_FILTERS: { id: RailLogFilter; name: string; hint: string }[] = [
  { id: "All", name: "全部", hint: "全部日志" },
  { id: "Key", name: "关键", hint: "仅关键流程（成功 / 提醒 / 报错）" },
  { id: "Warn", name: "报错", hint: "仅报错与提醒" },
];

/** RFC3339 → HH:mm:ss（C 版日志行就是 `[HH:mm:ss]` 前缀，不显示日期）。 */
function hms(ts: string): string {
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return ts;
  const p = (n: number) => String(n).padStart(2, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

function isLowLevel(level: string): boolean {
  const lv = level.toLowerCase();
  return lv === "debug" || lv === "trace";
}

function isSuccessLevel(level: string): boolean {
  const lv = level.toLowerCase();
  return lv === "success" || lv === "ok";
}

const MILESTONE_LOG_RE = /界面：|比赛结束|球员满级|\[启动\]|\[停止\]|挂机已停止|已启动|已停止/;
const LOG_TAG_RE = /^(\[[^\]]+\])\s*(.*)$/s;

function splitLogTag(msg: string): { tag: string; body: string } {
  const m = LOG_TAG_RE.exec(msg);
  if (!m) return { tag: "", body: msg };
  return { tag: m[1], body: m[2] };
}

function isRoutineLogBody(body: string): boolean {
  return body.startsWith("手柄 ") || body.startsWith("等待 ") || body.startsWith("动作：");
}

function isTechnicalLogTag(tag: string): boolean {
  return (
    tag === "[性能]" ||
    tag === "[sidecar 耗时]" ||
    tag === "[sidecar]" ||
    tag === "[OCR原文]" ||
    tag === "[v2-vision]"
  );
}

function logBodyColor(level: string, tag: string, body: string): string {
  const r = levelRank(level);
  if (r >= 4) return "var(--danger)";
  if (r === 3) return "var(--warn)";
  if (isSuccessLevel(level)) return "var(--toggle)";
  return isRoutineLogBody(body) || isTechnicalLogTag(tag)
    ? "var(--text-muted)"
    : "var(--text-primary)";
}

interface CollapsedLogRow {
  ts: string;
  level: string;
  tag: string;
  body: string;
  count: number;
}

const BotStatsGrid = memo(function BotStatsGrid({
  cells,
}: {
  cells: { label: string; value: string }[];
}) {
  return (
    <div className="grid grid-cols-2 gap-1.5">
      {cells.map((c) => (
        <div
          key={c.label}
          className="surface-stat flex h-9 min-w-0 items-center justify-between gap-2 rounded-lg px-2.5"
        >
          <span className="text-mut min-w-0 truncate text-[11.5px]">
            {c.label}
          </span>
          <span className="shrink-0 text-[14px] font-semibold tabular-nums">
            {c.value}
          </span>
        </div>
      ))}
    </div>
  );
});

function BotRailLog({ tall }: { tall?: boolean }) {
  const { connected, events } = useBotEvents();
  const [polled, setPolled] = useState<LogEntry[]>([]);
  const [filter, setFilter] = useState<RailLogFilter>("All");
  const [query, setQuery] = useState("");
  const [onlyAbnormal, setOnlyAbnormal] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const fpRef = useRef<string | null>(null);
  const clearedMsRef = useRef(0);
  const [clearedAt, setClearedAt] = useState(0);
  // 回到最新：用户往上翻后不再自动跟随，新日志到时记未读数并浮出按钮。
  const listRef = useRef<HTMLDivElement | null>(null);
  const atBottomRef = useRef(true);
  const prevVisibleRef = useRef(0);
  const [atBottom, setAtBottom] = useState(true);
  const [unread, setUnread] = useState(0);

  const load = useCallback(async () => {
    try {
      // 回填 1200 条：后端环形缓冲 2000，滚动上翻时按需加渲染窗口
      //（原来取 300 条，翻到顶就没了，看着像“日志不完整”）。
      const entries = await getLogs(1200);
      const fp = entries
        .map((e) => `${e.ts}|${e.level}|${e.message}`)
        .join("\n");
      if (fpRef.current === fp) return;
      fpRef.current = fp;
      setPolled(entries);
    } catch {
      /* 右栏日志读不到时静默留空，不刷屏 */
    }
  }, []);

  // 事件流连上就不再轮询：只有连不上（纯浏览器预览 / listen 失败）才退回 2s 轮询。
  useEffect(() => {
    void load();
    if (connected) return;
    const t = window.setInterval(load, 2000);
    return () => window.clearInterval(t);
  }, [load, connected]);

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
    return out.slice(0, 1200);
  }, [events, polled]);

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    return merged.filter((e) => {
      // C 版：Debug 只在文件日志里，界面默认不显示。
      if (isLowLevel(e.level)) return false;
      if (clearedMsRef.current > 0) {
        const t = Date.parse(e.ts);
        if (Number.isFinite(t) && t <= clearedMsRef.current) return false;
      }
      if (onlyAbnormal && levelRank(e.level) < 3) return false;
      if (
        filter === "Key" &&
        !(
          levelRank(e.level) >= 3 ||
          isSuccessLevel(e.level) ||
          MILESTONE_LOG_RE.test(e.message)
        )
      )
        return false;
      if (filter === "Warn" && levelRank(e.level) < 3) return false;
      if (q && !`${e.ts} ${e.level} ${e.message}`.toLowerCase().includes(q))
        return false;
      return true;
    });
  }, [merged, filter, query, onlyAbnormal, clearedAt]);

  // 顺序：merged 是「最新在前」（事件流与 get_logs 都是倒序），而界面是从上往下
  // 追加、自动跟随底部——所以这里翻回「旧→新」，否则滚到底看到的是最早一条。
  const ordered = useMemo(() => [...visible].reverse(), [visible]);
  // 对齐 C# MainWindow.Logs.cs：15 秒内连续同级别同文案自动折叠计数（×N）。
  const collapsed = useMemo<CollapsedLogRow[]>(() => {
    const out: CollapsedLogRow[] = [];
    let prevTimeMs = NaN;
    for (const e of ordered) {
      const { tag, body } = splitLogTag(e.message);
      const tMs = Date.parse(e.ts);
      const last = out[out.length - 1];
      if (
        last &&
        last.level.toLowerCase() === e.level.toLowerCase() &&
        last.tag === tag &&
        last.body === body &&
        Number.isFinite(tMs) &&
        Number.isFinite(prevTimeMs) &&
        tMs - prevTimeMs >= 0 &&
        tMs - prevTimeMs <= 15_000
      ) {
        last.ts = e.ts;
        last.count += 1;
        prevTimeMs = tMs;
      } else {
        out.push({ ts: e.ts, level: e.level, tag, body, count: 1 });
        prevTimeMs = tMs;
      }
    }
    return out;
  }, [ordered]);
  // 渲染窗口：先画最近 400 条，上翻到顶再加 400，避免一次塞进上千个节点。
  const [shown, setShown] = useState(400);
  const rows = useMemo(
    () => collapsed.slice(Math.max(0, collapsed.length - shown)),
    [collapsed, shown],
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
    setScrollTop(el.scrollHeight);
    atBottomRef.current = true;
    setAtBottom(true);
    setUnread(0);
  }, []);

  const onScroll = useCallback(() => {
    const el = listRef.current;
    if (!el) return;
    setScrollTop(el.scrollTop);
    if (el.scrollTop < 40 && ordered.length > shown) {
      const before = el.scrollHeight;
      setShown((n) => n + 400);
      requestAnimationFrame(() => {
        const now = listRef.current;
        if (now) now.scrollTop = now.scrollHeight - before + 40;
      });
      return;
    }
    const bottom = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
    atBottomRef.current = bottom;
    setAtBottom(bottom);
    if (bottom) setUnread(0);
  }, [ordered.length, shown]);

  // 虚拟滚动窗口（> 120 条时只渲染可视区域 ±16 行，防止长挂机 DOM 膨胀）
  const VIRTUAL_THRESHOLD = 120;
  const ESTIMATED_ROW_PX = 27;
  const OVERSCAN = 16;
  const virtualized = rows.length > VIRTUAL_THRESHOLD;
  const startIdx = virtualized
    ? Math.max(0, Math.floor(scrollTop / ESTIMATED_ROW_PX) - OVERSCAN)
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
      setUnread(0);
      listRef.current?.scrollTo({ top: listRef.current.scrollHeight });
    } else {
      setUnread((u) => u + Math.max(0, visible.length - prevVisibleRef.current));
    }
    prevVisibleRef.current = visible.length;
  }, [visible.length]);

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
      visible.map((e) => `${hms(e.ts)} [${e.level}] ${e.message}`).join("\n"),
      `已复制 ${visible.length} 行可见日志`,
    );

  const onClear = () => {
    const now = Date.now();
    clearedMsRef.current = now;
    setClearedAt(now);
    atBottomRef.current = true;
    setAtBottom(true);
    setUnread(0);
    setMsg("已清空界面缓冲（文件未动）");
    window.setTimeout(() => setMsg(null), 3000);
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 flex-nowrap items-center gap-1.5">
        <span className="flex shrink-0 items-center gap-1.5 whitespace-nowrap text-sm font-semibold">
          <span
            aria-hidden="true"
            className="block h-3 w-[3px] shrink-0 rounded-full"
            style={{ background: "var(--accent)" }}
          />
          运行日志
        </span>
        <span className="ml-auto flex shrink-0 items-center gap-1">
          <Dropdown
            value={filter}
            options={RAIL_FILTERS.map((f) => ({
              value: f.id,
              label: f.name,
              hint: f.hint,
            }))}
            onChange={setFilter}
            ariaLabel="日志级别过滤"
            width={78}
          />
          <GhostButton small onClick={onCopy}>复制</GhostButton>
          <GhostButton small onClick={onClear}>清空</GhostButton>
        </span>
      </div>
      <div className="mt-1.5 flex shrink-0 items-center gap-2">
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") setQuery("");
          }}
          placeholder="筛选日志…"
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
          className={`surface-subtle h-full overflow-y-auto overflow-x-hidden rounded-lg px-1 py-1 font-mono text-[11.5px] ${tall ? "min-h-[200px]" : "min-h-0"}`}
        >
          {rows.length === 0 ? (
            <p className="text-mut px-3 py-6 text-center leading-5" style={{ fontFamily: "inherit" }}>
              开始挂机后，这里会显示识屏与操作记录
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
                  ? "var(--toggle)"
                  : levelColor(e.level);
                const copyLine = `${hms(e.ts)} ${e.tag ? `${e.tag} ` : ""}${e.body}${e.count > 1 ? ` ×${e.count}` : ""}`;
                return (
                  <div
                    key={`${e.ts}|${e.level}|${e.tag}|${e.body}#${i}`}
                    className="cursor-default whitespace-pre-wrap rounded px-1.5 py-[4px] leading-[19px] [overflow-wrap:anywhere] transition-colors hover:bg-white/[0.05]"
                    title={
                      e.count > 1
                        ? `同提示在 15 秒内出现了 ${e.count} 次，已折叠；双击复制这一行`
                        : "双击复制这一行"
                    }
                    onDoubleClick={() => copyText(copyLine, "已复制该行日志")}
                  >
                    {showBar ? (
                      <span className="font-bold" style={{ color: barColor }}>
                        ▎{" "}
                      </span>
                    ) : null}
                    <span className="text-mut tabular-nums">
                      {hms(e.ts)}
                    </span>{" "}
                    {e.tag ? (
                      <>
                        <span className="text-sec font-semibold">
                          {e.tag}
                        </span>{" "}
                      </>
                    ) : null}
                    <span style={{ color: logBodyColor(e.level, e.tag, e.body) }}>
                      {e.body}
                    </span>
                    {e.count > 1 ? (
                      <span className="text-mut"> ×{e.count}</span>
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
      {msg ? (
        <p className="mt-2 text-[11px]" style={{ color: "var(--text-secondary)" }}>
          {msg}
        </p>
      ) : null}
    </div>
  );
}

async function saveModuleConfig(draft: AppConfig, baseline: string | null) {
  if (baseline === null) throw new Error("模块设置尚未读取");
  const changes = changedConfigFields(JSON.parse(baseline), draft);
  if (Object.keys(changes).length > 0) await patchConfig(changes);
}

export default function BotPage({
  initialModule,
  onSelectedChange,
}: {
  initialModule?: string | null;
  /** 外壳已渲染全局左导航轨道时置 true，页内不再重复一份模块列表。 */
  /** 上报当前选中的模块，供全局左栏高亮（页内切模块时也要同步）。 */
  onSelectedChange?: (id: string) => void;
}) {
  const [modules, setModules] = useState<BotModule[]>([]);
  // 模块清单来源/加载态只用于内部判定，左栏按原版不再显示加载提示。
  const [, setModulesFromBackend] = useState(false);
  const [, setModulesLoading] = useState(true);
  const [selected, setSelected] = useState<LeftId>("intl");
  // 种马页内购买/培训两页签（原版同一模块内的两个子页）。
  const [studTab, setStudTab] = useState<"buy" | "train">("buy");
  // 右栏页签：全部 = 画面 + 日志；统计接现有 bot_status，不造数据。
  const [railTab, setRailTab] = useState<"all" | "preview" | "stats" | "log">("all");
  const [previewOn, setPreviewOn] = useState(false);
  const [previewMsg, setPreviewMsg] = useState<string | null>(null);
  // 状态来自共享 BotStatusProvider（全应用唯一的 1s 轮询），本页
  // 不再自己轮询 bot_status；动作返回的状态经 updateStatus 并入共享态。
  const {
    status,
    error: statusError,
    updateStatus,
    markTransition,
    clearTransition,
  } = useBotStatus();

  // 独立预览：开关拨动即调后端 preview_start / preview_stop（不只是
  // 本地 state——旧版开关只改本地态，点“开启预览”实际什么都没做）。
  // 会话在跑时 preview_start 只回提示、不另开线程（后端已处理）。
  const previewOnRef = useRef(previewOn);
  previewOnRef.current = previewOn;
  const runningRef = useRef(false);
  runningRef.current = Boolean(status?.running);

  useEffect(() => {
    let cancelled = false;
    void previewStatus()
      .then((s) => {
        if (!cancelled && s.running) setPreviewOn(true);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      if (previewOnRef.current && !runningRef.current) {
        void previewStop().catch(() => {});
      }
    };
  }, []);

  const togglePreview = useCallback(async () => {
    const next = !previewOn;
    setPreviewOn(next);
    if (next) {
      try {
        setPreviewMsg(await previewStart());
      } catch (err) {
        setPreviewMsg(friendlyInvokeError(err));
        setPreviewOn(false);
      }
    } else {
      try {
        await previewStop();
        setPreviewMsg(null);
      } catch (err) {
        setPreviewMsg(friendlyInvokeError(err));
      }
    }
  }, [previewOn]);

  // 独立预览：会话结束（running true→false）时开关还开着，重新拉起
  // 独立预览线程——`start` 成功时后端已先停掉它，会话一停画面就断，
  // 必须接回来；会话在跑期间帧环由 worker 喂，不用管。
  const prevRunningForPreviewRef = useRef<boolean | undefined>(undefined);
  useEffect(() => {
    const was = prevRunningForPreviewRef.current;
    prevRunningForPreviewRef.current = status?.running;
    if (was === true && status?.running === false && previewOn) {
      void (async () => {
        try {
          setPreviewMsg(await previewStart());
        } catch (err) {
          setPreviewMsg(friendlyInvokeError(err));
        }
      })();
    }
  }, [status?.running, previewOn]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [switching, setSwitching] = useState(false);

  // 模块配置草稿（D2–D5，直写 set_config 对应段；保存才回写后端）。
  const [config, setConfigDraft] = useState<AppConfig | null>(null);
  const [configError, setConfigError] = useState<string | null>(null);
  const [configMsg, setConfigMsg] = useState<string | null>(null);
  const [configSaving, setConfigSaving] = useState(false);
  /** 最近一次落盘成功的配置快照（T1 dirty 判断口径：草稿 ≠ 快照即有未保存改动）。 */
  const savedRef = useRef<string | null>(null);

  // D9：首次确认状态放前端本地（localStorage），不污染配置。
  const [firstTime, setFirstTime] = useState(() => {
    try {
      return localStorage.getItem(START_CONFIRMED_KEY) !== "1";
    } catch {
      return true;
    }
  });
  const [showConfirm, setShowConfirm] = useState(false);
  const [showManualStop, setShowManualStop] = useState(false);
  const [manualStopMsg, setManualStopMsg] = useState<string | null>(null);

  // F2：1s 轮询不再每秒覆盖用户选择。只有在后端 active_scenario
  // 真的变化（或 running 状态变化）时才同步；且用户刚点过 5s 内
  // 一律不覆盖，给“切换场景”按钮留出操作窗口。
  const lastUserPickRef = useRef(0);
  const prevScenarioRef = useRef<string | null | undefined>(undefined);
  const prevRunningRef = useRef<boolean | undefined>(undefined);

  const pickModule = useCallback(
    (id: LeftId) => {
      lastUserPickRef.current = Date.now();
      setSelected(id);
      onSelectedChange?.(id);
    },
    [onSelectedChange],
  );

  // 首页快捷卡 / 上次模块切换跳过来时选中对应模块；"prematch" 为赛前设置。
  useEffect(() => {
    if (!initialModule) return;
    if (initialModule === "prematch") pickModule("prematch");
    else if (initialModule === "intlstudbuy") {
      setStudTab("buy");
      pickModule("stud");
    } else if (initialModule === "intlstudtrain") {
      setStudTab("train");
      pickModule("stud");
    } else if (
      initialModule === "intl" ||
      initialModule === "intlweekly" ||
      initialModule === "intlladder"
    ) {
      pickModule(initialModule);
    }
  }, [initialModule, pickModule]);

  const loadModules = useCallback(async () => {
    try {
      const list = await listModules();
      setModules(list);
      setModulesFromBackend(true);
    } catch {
      setModules(FALLBACK_MODULES);
      setModulesFromBackend(false);
    } finally {
      setModulesLoading(false);
    }
  }, []);

  // F2：共享状态变化时才同步用户选择。种马的两个启动入口映射回同一左栏项。
  useEffect(() => {
    if (!status) return;
    const scenarioChanged = status.active_scenario !== prevScenarioRef.current;
    const runningChanged = status.running !== prevRunningRef.current;
    prevScenarioRef.current = status.active_scenario;
    prevRunningRef.current = status.running;
    const pickedRecently = Date.now() - lastUserPickRef.current < 5000;
    if (
      status.active_scenario &&
      !pickedRecently &&
      (scenarioChanged || runningChanged)
    ) {
      if (status.active_scenario === "intlstudbuy") {
        setStudTab("buy");
        setSelected("stud");
      } else if (status.active_scenario === "intlstudtrain") {
        setStudTab("train");
        setSelected("stud");
      } else if (
        status.active_scenario === "intl" ||
        status.active_scenario === "intlweekly" ||
        status.active_scenario === "intlladder"
      ) {
        setSelected(status.active_scenario);
      }
    }
  }, [status]);

  const loadConfig = useCallback(async () => {
    try {
      const cfg = await getConfig();
      setConfigDraft(cfg);
      savedRef.current = JSON.stringify(cfg);
      setConfigError(null);
    } catch (err) {
      setConfigError(friendlyInvokeError(err));
    }
  }, []);

  useEffect(() => {
    void loadModules();
    void loadConfig();
  }, [loadModules, loadConfig]);

  const patch = useCallback((fn: (d: AppConfig) => void) => {
    setConfigDraft((prev) => {
      if (!prev) return prev;
      const next = structuredClone(prev);
      fn(next);
      return next;
    });
  }, []);

  const saveConfig = useCallback(async () => {
    if (!config) return;
    setConfigSaving(true);
    setConfigMsg(null);
    try {
      await saveModuleConfig(config, savedRef.current);
      savedRef.current = JSON.stringify(config);
      setConfigMsg("模块设置已保存");
    } catch (err) {
      setConfigMsg(`保存失败：${friendlyInvokeError(err)}`);
    } finally {
      setConfigSaving(false);
    }
  }, [config]);

  /**
   * N3：拨动即保存的开关（如“挂机时静音游戏”）用的立即落盘——原版
   * `ChkMuteGame_Toggled` 拨动即写配置，不等“保存模块设置”。
   * 成功时同步已保存快照（T1 的 dirty 判断口径）；失败时从磁盘重读，
   * 草稿不与落盘值脱节。
   */
  const saveConfigNow = useCallback(
    async (next: AppConfig): Promise<boolean> => {
      setConfigSaving(true);
      setConfigMsg(null);
      try {
        await saveModuleConfig(next, savedRef.current);
        savedRef.current = JSON.stringify(next);
        setConfigMsg("模块设置已保存");
        return true;
      } catch (err) {
        setConfigMsg(`保存失败：${friendlyInvokeError(err)}`);
        void loadConfig();
        return false;
      } finally {
        setConfigSaving(false);
      }
    },
    [loadConfig],
  );

  const run = async (
    key: string,
    fn: () => Promise<BotStatus>,
    label: string,
  ) => {
    setBusy(key);
    setError(null);
    try {
      const s = await fn();
      updateStatus(s);
    } catch (err) {
      clearTransition();
      setError(`${label}失败：${friendlyInvokeError(err)}`);
    } finally {
      setBusy(null);
    }
  };

  /** 左栏选中项对应的实际启动场景 id（种马按页签分购买/培训两个入口）。 */
  const effectiveModuleId =
    selected === "prematch"
      ? null
      : selected === "stud"
        ? studTab === "buy"
          ? "intlstudbuy"
          : "intlstudtrain"
        : selected;
  const selectedModule =
    modules.find((m) => m.id === effectiveModuleId) ??
    FALLBACK_MODULES.find((m) => m.id === effectiveModuleId) ??
    null;
  const meta = effectiveModuleId ? MODULE_META[effectiveModuleId] : null;

  // D9：首次启动先弹确认（5 秒倒计时），确认后记“首次已读”，之后直接启动。
  // T1：开始前草稿 dirty（草稿 ≠ 最近一次落盘快照），先自动 set_config
  // 再 bot_start——否则后台读的是落盘旧配置，刚拨的开关（如“只打关键比赛”）
  // 会被静默丢掉；保存失败则不启动（saveConfigNow 已显示错误并重读磁盘）。
  const doStart = async () => {
    if (!selectedModule || busy !== null) return;
    setBusy("start");
    setError(null);
    if (
      config &&
      savedRef.current !== null &&
      JSON.stringify(config) !== savedRef.current
    ) {
      const ok = await saveConfigNow(config);
      if (!ok) {
        setBusy(null);
        return;
      }
      setConfigMsg("设置有未保存的改动，已自动保存，开始挂机");
    }
    markTransition("starting");
    void run("start", () => botStart(selectedModule.id), "启动");
  };

  const requestStart = () => {
    if (!selectedModule) return;
    if (firstTime) setShowConfirm(true);
    else void doStart();
  };

  const confirmStart = () => {
    setShowConfirm(false);
    setFirstTime(false);
    try {
      localStorage.setItem(START_CONFIRMED_KEY, "1");
    } catch {
      /* 本地记忆写失败不影响本次启动 */
    }
    void doStart();
  };

  // 与 T1 同款：切场景前草稿 dirty，先自动 set_config 再切——
  // 否则后台用的还是旧配置；保存失败则不切换。
  const onSwitch = async () => {
    if (!selectedModule) return;
    if (
      config &&
      savedRef.current !== null &&
      JSON.stringify(config) !== savedRef.current
    ) {
      const ok = await saveConfigNow(config);
      if (!ok) return;
      setConfigMsg("设置有未保存的改动，已自动保存");
    }
    setSwitching(true);
    setError(null);
    try {
      const s = await botSwitchScenario(selectedModule.id);
      updateStatus(s);
    } catch (err) {
      setError(`切换场景失败：${friendlyInvokeError(err)}`);
    } finally {
      setSwitching(false);
    }
  };

  // D8：发现问题手动停止——先由后端停止并生成反馈包，再补说明。
  const onManualStop = async (note: string) => {
    setShowManualStop(false);
    setBusy("manual-stop");
    setManualStopMsg(null);
    try {
      const r = await manualStopReport(note);
      setManualStopMsg(
        r.shot_path
          ? `已停止并生成反馈包：${r.zip_path}（截图：${r.shot_path}）`
          : `已停止并生成反馈包：${r.zip_path}（无可用画面帧，未附截图）`,
      );
    } catch (err) {
      setManualStopMsg(friendlyInvokeError(err));
    } finally {
      setBusy(null);
    }
  };

  const running = status?.running === true;
  const paused = status?.paused === true;
  // 运行时长本地 1s 滴答（started_at_ms 不变时共享态不触发重渲染，时长会冻住）。
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!status?.running) return;
    const t = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(t);
  }, [status?.running]);
  // 右栏宽（拖动调宽，落本地记忆 + 写回配置）与折叠态。
  // 本地记忆负责“立刻可用”（不用等配置读完），配置里的
  // `Appearance.RightPanelWidth` 才是跨机器/清缓存后仍生效的那份。
  const [railWidth, setRailWidth] = useState(() => {
    try {
      const v = Number(localStorage.getItem(RAIL_WIDTH_KEY));
      return Number.isFinite(v) && v >= 280 && v <= 520 ? v : 360;
    } catch {
      return 360;
    }
  });
  const railWidthRef = useRef(railWidth);
  const [railCollapsed, setRailCollapsed] = useState(false);
  // 配置到手且本地没有记忆时，用配置里的宽度（换机器/清缓存后还原）。
  useEffect(() => {
    if (!config) return;
    let hasLocal = false;
    try {
      hasLocal = localStorage.getItem(RAIL_WIDTH_KEY) !== null;
    } catch {
      /* 读不到 localStorage 就当没有记忆 */
    }
    if (hasLocal) return;
    const v = Number(config.Appearance?.RightPanelWidth ?? 0);
    if (Number.isFinite(v) && v >= 280 && v <= 520) {
      railWidthRef.current = v;
      setRailWidth(v);
    }
  }, [config]);
  // 拖动结束：先落本地，再回写配置（失败只影响跨机器记忆，不影响本次宽度）。
  const persistRailWidth = useCallback(async (w: number) => {
    try {
      localStorage.setItem(RAIL_WIDTH_KEY, String(w));
    } catch {
      /* 本地写失败不影响本次宽度 */
    }
    try {
      // 只写这一个字段：整份 set_config 会把设置页正在编辑的其他字段
      // 一起回写，和这里形成「谁最后保存谁赢」的覆盖竞态。
      await setRightPanelWidth(w);
    } catch {
      /* 配置回写失败不打扰用户：下次拖动会再试 */
    }
  }, []);
  const onRailDragStart = useCallback(
    (e: React.PointerEvent) => {
      e.preventDefault();
      const startX = e.clientX;
      const startW = railWidthRef.current;
      const onMove = (ev: PointerEvent) => {
        const w = Math.min(520, Math.max(280, startW + (startX - ev.clientX)));
        railWidthRef.current = w;
        setRailWidth(w);
      };
      const onUp = () => {
        document.removeEventListener("pointermove", onMove);
        document.removeEventListener("pointerup", onUp);
        void persistRailWidth(railWidthRef.current);
      };
      document.addEventListener("pointermove", onMove);
      document.addEventListener("pointerup", onUp);
    },
    [persistRailWidth],
  );
  const hotkeySpec = config?.Hotkey
    ? hotkeySpecDisplay(
        config.Hotkey.VirtualKey ?? 0x54,
        config.Hotkey.Modifiers ?? 2,
        config.Hotkey.IsMouse ?? false,
      )
    : "Ctrl+T";

  const railTabs: { id: typeof railTab; name: string }[] = [
    { id: "all", name: "全部" },
    { id: "preview", name: "画面" },
    { id: "stats", name: "统计" },
    { id: "log", name: "日志" },
  ];

  const previewBlock = (
    <div className="shrink-0">
      <div className="flex flex-nowrap items-center justify-between gap-2">
        <span className="flex items-center gap-1.5 whitespace-nowrap text-sm font-semibold">
          <span
            aria-hidden="true"
            className="block h-3 w-[3px] shrink-0 rounded-full"
            style={{ background: "var(--accent)" }}
          />
          实时画面
        </span>
        <GhostButton small onClick={() => void togglePreview()}>
          {previewOn ? "关闭预览" : "开启预览"}
        </GhostButton>
      </div>
      {previewMsg && previewMsg.includes("失败") ? (
        <p className="mt-1 text-xs" style={{ color: "var(--danger)" }}>
          {previewMsg}
        </p>
      ) : null}
      <div className="mt-1.5">
        {previewOn ? (
          <PreviewPanel bare intervalMs={config?.PreviewIntervalMs} />
        ) : (
          <div
            className="flex h-[176px] w-full flex-col items-center justify-center gap-2 rounded-xl"
            style={{
              background: "#000",
              border: "1px solid var(--border)",
            }}
          >
            <svg
              width="34"
              height="34"
              viewBox="0 0 24 24"
              fill="none"
              stroke="var(--text-muted)"
              strokeWidth="1.5"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <rect x="2" y="4" width="20" height="13" rx="2" />
              <line x1="8" y1="21" x2="16" y2="21" />
              <line x1="12" y1="17" x2="12" y2="21" />
              <line x1="3" y1="3" x2="21" y2="21" />
            </svg>
            <span className="text-sm" style={{ color: "var(--text-secondary)" }}>
              预览未开启
            </span>
            <span className="text-xs" style={{ color: "var(--text-muted)" }}>
              当前画面：—
            </span>
          </div>
        )}
      </div>
    </div>
  );

  // H6：统计按当前模块分档（原版右栏统计 2×2）：
  // 联赛/种马 = 完成场次/关键比赛/球员满级/运行时长；
  // 周活动 = 完成场次/运行时长；
  // 天梯 = 完成场次/运行时长/当前组别/实力评分（组别/评分读不到时整格隐藏）。
  // 未开始过（未运行且 0 场）整块不显示；“已跳过”不常驻。
  const statsBlock = (() => {
    if (!status) return <Muted>{error ?? statusError ?? "读取中…"}</Muted>;
    const started =
      status.running || status.paused || status.matches_done > 0;
    if (!started) return <Muted>{statusError ?? "尚未开始挂机，统计会在开始后出现。"}</Muted>;
    const elapsedText =
      status.running && status.started_at_ms
        ? formatElapsedMs(now - status.started_at_ms)
        : "—";
    const cells: { label: string; value: string }[] = [
      { label: "完成场次", value: String(status.matches_done) },
    ];
    if (selected === "intl" || selected === "stud") {
      cells.push({ label: "关键比赛", value: String(status.key_matches) });
      cells.push({ label: "球员满级", value: unknownNum(status.maxed_count) });
    }
    cells.push({ label: "运行时长", value: elapsedText });
    if (selected === "intlladder") {
      if (status.division && status.division > 0)
        cells.push({ label: "当前组别", value: String(status.division) });
      if (status.rating && status.rating > 0)
        cells.push({ label: "实力评分", value: String(status.rating) });
    }
    return (
      <div>
        {/* 2×2 统计格：对齐 C# RightStatsBox（紧凑单行，独立 memo 隔离高频刷新） */}
        <BotStatsGrid cells={cells} />
        {railTab === "stats" ? (
          <>
            <p className="mt-2.5 text-xs" style={{ color: "var(--text-secondary)" }}>
              状态：
              {status.paused ? "已暂停" : status.running ? "运行中" : "已停止"}
              {status.active_scenario ? ` · 当前场景 ${status.active_scenario}` : ""}
            </p>
            {status.last_action && (
              <p className="mt-1 text-xs" style={{ color: "var(--text-secondary)" }}>
                最近动作：{formatLastAction(status.last_action)}
              </p>
            )}
            <div className="mt-2.5 flex flex-wrap gap-2">
              <HotkeyChip config={config} />
            </div>
          </>
        ) : null}
        {statusError && (
          <p className="mt-1.5 text-xs" style={{ color: "var(--warn)" }} role="status">{statusError}</p>
        )}
        {status.last_error && (
          <p className="mt-1.5 text-xs" style={{ color: "var(--danger)" }}>
            最近错误：{status.last_error}
          </p>
        )}
        {!status.running && status.stop_reason ? (
          <p className="mt-1.5 whitespace-pre-wrap text-xs" style={{ color: "var(--text-secondary)" }}>
            停止原因：{status.stop_reason}
          </p>
        ) : null}
        {status.warnings && status.warnings.length > 0 ? (
          <p className="mt-1.5 text-xs" style={{ color: "var(--warn)" }}>
            {status.warnings.join("；")}
          </p>
        ) : null}
        {status.running && status.hotkey_available === false && (
          <p className="mt-1.5 text-xs" style={{ color: "var(--warn)" }}>
            全局热键不可用（Ctrl+T），请用界面按钮控制
          </p>
        )}
      </div>
    );
  })();

  return (
    <>
    <div className="flex h-full min-h-0 flex-col lg:flex-row">
        {/* 左栏：游戏模块（196px 全高停靠，只列本页 5 项；选中为淡底+左竖条） */}
        <SideList
          title="游戏模块"
          active={selected}
          onSelect={(id) => pickModule(id as LeftId)}
          items={LEFT_ITEMS.map((item) => {
            const itemRunning =
              running &&
              status?.active_scenario &&
              (item.id === "stud"
                ? status.active_scenario === "intlstudbuy" ||
                  status.active_scenario === "intlstudtrain"
                : status.active_scenario === item.id);
            return {
              id: item.id,
              name: item.name,
              icon: <ModuleIcon icon={item.icon} size={18} />,
              badge: itemRunning ? "运行中" : undefined,
            };
          })}
        />
        {/* 中栏：模块内容（独立纵向滚动） */}
        <div className="flex h-full min-h-0 min-w-0 flex-1 flex-col gap-3 overflow-y-auto px-5 py-[18px]">
          {selected === "prematch" ? (
            <Card>
              <SectionTitle>赛前快捷设置</SectionTitle>
              <Muted>
                挂机前快速启动游戏或打开官方 Settings 工具，调好 720p 窗口化与键位
              </Muted>
              <div className="mt-3">
                <PreMatch />
              </div>
            </Card>
          ) : meta && selectedModule ? (
            <>
              <Card>
                <h2 className="text-lg font-bold">{meta.title}</h2>
                <p
                  className="mt-1 text-sm"
                  style={{ color: "var(--text-secondary)" }}
                >
                  {meta.desc}
                </p>
                <div className="mt-4 flex flex-wrap items-center gap-2">
                  {!running ? (
                    <AccentButton
                      disabled={busy !== null || !selectedModule}
                      onClick={requestStart}
                    >
                      {busy === "start" ? "启动中…" : "开始"}
                    </AccentButton>
                  ) : (
                    <AccentButton
                      disabled={busy !== null}
                      onClick={() => {
                        markTransition("stopping");
                        void run("stop", botStop, "停止");
                      }}
                    >
                      {busy === "stop" ? "停止中…" : "停止"}
                    </AccentButton>
                  )}
                  {paused ? (
                    <GhostButton
                      disabled={busy !== null}
                      onClick={() => void run("resume", botResume, "继续")}
                    >
                      {busy === "resume" ? "恢复中…" : `继续（${hotkeySpec}）`}
                    </GhostButton>
                  ) : (
                    <GhostButton
                      disabled={busy !== null || !running}
                      onClick={() => void run("pause", botPause, "暂停")}
                    >
                      {busy === "pause" ? "暂停中…" : `暂停（${hotkeySpec}）`}
                    </GhostButton>
                  )}
                  <button
                    type="button"
                    onClick={() => setShowManualStop(true)}
                    disabled={busy !== null || !running}
                    className="rounded-lg px-4 py-2 text-sm font-medium transition-colors hover:bg-red-500/15 disabled:opacity-50"
                    style={{
                      background: "transparent",
                      color: "var(--danger)",
                      border: "1px solid var(--danger)",
                    }}
                  >
                    {busy === "manual-stop" ? "处理中…" : "发现问题手动停止"}
                  </button>
                  <span className="flex items-center gap-2 text-sm">
                    <Toggle
                      label="挂机时静音游戏"
                      checked={config?.Audio?.MuteGame ?? true}
                      onChange={(v) => {
                        // N3：拨动即写配置 + 立即生效（原版 ChkMuteGame_Toggled），
                        // 不等“保存模块设置”；落盘日志行由后端 save_config 记。
                        if (!config) return;
                        const next = structuredClone(config);
                        next.Audio = { ...(next.Audio ?? {}), MuteGame: v };
                        patch((c) => {
                          c.Audio = { ...(c.Audio ?? {}), MuteGame: v };
                        });
                        void saveConfigNow(next);
                      }}
                    />
                    挂机时静音游戏
                  </span>
                  <span
                    className="rounded-[6px] px-[9px] py-1 text-[11px] font-medium"
                    style={{
                      background: "var(--side-left)",
                      color: "var(--text-secondary)",
                      border: "1px solid var(--border)",
                    }}
                  >
                    暂停/终止热键 {hotkeySpec}
                  </span>
                </div>
                {running &&
                  selectedModule &&
                  status?.active_scenario !== selectedModule.id && (
                    <div className="mt-3">
                      <GhostButton
                        disabled={busy !== null || switching}
                        onClick={() => void onSwitch()}
                        title={`切换到「${selectedModule.display_name}」`}
                      >
                        {switching
                          ? "切换中…"
                          : `切换到「${selectedModule.display_name}」`}
                      </GhostButton>
                    </div>
                  )}
                {error && (
                  <p className="mt-3 text-sm" style={{ color: "var(--danger)" }}>
                    {error}
                  </p>
                )}
                {manualStopMsg ? (
                  <p
                    className="mt-2 break-all text-sm"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    {manualStopMsg}
                  </p>
                ) : null}
                {meta.bullets.length > 0 ? (
                  <div
                    className="mt-4 flex flex-col gap-1 border-t pt-3 text-sm"
                    style={{
                      borderColor: "var(--border)",
                      color: "var(--text-secondary)",
                    }}
                  >
                    {meta.bullets.map((b) => (
                      <span key={b}>· {b}</span>
                    ))}
                  </div>
                ) : null}
              </Card>

              {selected === "stud" ? (
                <div
                  className="flex gap-1.5"
                  role="tablist"
                  aria-label="种马页签"
                >
                  {(["buy", "train"] as const).map((t) => {
                    const active = studTab === t;
                    return (
                      <button
                        key={t}
                        type="button"
                        role="tab"
                        aria-selected={active}
                        onClick={() => {
                          lastUserPickRef.current = Date.now();
                          setStudTab(t);
                        }}
                        className="relative rounded-[9px] px-4 py-1.5 text-[13px] font-medium outline-none transition-colors"
                        style={{
                          background: active
                            ? "color-mix(in srgb, var(--card) 140%, rgba(255,255,255,0.12))"
                            : "transparent",
                          border: active
                            ? "1px solid rgba(255,255,255,0.28)"
                            : "1px solid var(--border)",
                          color: active
                            ? "var(--text-primary)"
                            : "var(--text-secondary)",
                          fontWeight: active ? 600 : 500,
                        }}
                      >
                        {t === "buy" ? "购买" : "培训"}
                        {active ? (
                          <span
                            aria-hidden="true"
                            className="absolute bottom-0.5 left-1/2 h-[2px] w-5 -translate-x-1/2 rounded-full"
                            style={{ background: "var(--accent)" }}
                          />
                        ) : null}
                      </button>
                    );
                  })}
                </div>
              ) : null}

              <Card>
                <SectionTitle>
                  {selected === "stud"
                    ? studTab === "buy"
                      ? "买入设置"
                      : "培训设置"
                    : "运行设置"}
                </SectionTitle>
                {configError ? (
                  <p className="mt-3 text-sm" style={{ color: "var(--danger)" }}>
                    配置读取失败：{configError}
                  </p>
                ) : config ? (
                  <div className="mt-1">
                    {selected === "intl" ? (
                      <MyLeagueRunSettings draft={config} patch={patch} />
                    ) : selected === "intlweekly" ? (
                      <WeeklyRunSettings
                        draft={config}
                        patch={patch}
                        modules={modules}
                      />
                    ) : selected === "intlladder" ? (
                      <LadderRunSettings draft={config} patch={patch} />
                    ) : selected === "stud" && studTab === "buy" ? (
                      <StudBuySettings draft={config} patch={patch} />
                    ) : selected === "stud" ? (
                      <StudTrainSettings draft={config} patch={patch} />
                    ) : null}
                    {selected === "intlweekly" ? (
                      <div
                        className="mt-3 flex flex-col gap-1 text-sm"
                        style={{ color: "var(--text-secondary)" }}
                      >
                        <span>· 开赛前自动核对活动设置：等级不一致会自动改选；强制开 / 强制关由程序弹性控制，无需手动设置</span>
                        <span>· 达到设定场次（本次挂机累计）自动停止并还原窗口；0 = 刷到主要奖励全部完成或手动停止</span>
                      </div>
                    ) : null}
                    {selected === "intlladder" ? (
                      <div
                        className="mt-3 flex flex-col gap-1 text-sm"
                        style={{ color: "var(--text-secondary)" }}
                      >
                        <span>· 组别 10 最低、1 最高：达到设定组别（含更高）自动停止；不启用则一直打到完成场次或手动停止</span>
                        <span>· 达到实力评分（组别主页读到，含更高）自动停止；0 = 不启用；仅组别 1~3 有评分</span>
                        <span>· 达到设定场次（本次挂机累计）自动停止并还原窗口；0 = 一直挂机，自定义请输入正整数</span>
                      </div>
                    ) : null}
                    {selected === "stud" && studTab === "train" ? (
                      <div
                        className="mt-3 flex flex-col gap-1 text-sm"
                        style={{ color: "var(--text-secondary)" }}
                      >
                        <span>· 最佳位置：除 GK 外 12 类全选（开启培训门将时跳过这一步）</span>
                        <span>· 培育 = 未完成培育；球员评价 = 最后一档（一颗星，OCR 读不出时走固定 ↓×4）</span>
                        <span>· 筛选完成后逐名进入技巧训练：随机道具 → 执行训练课 → 记录技巧名，结束输出消耗与收获汇总</span>
                      </div>
                    ) : null}
                    {selected === "stud" && studTab === "buy" ? (
                      <div
                        className="mt-3 flex flex-col gap-1 text-sm"
                        style={{ color: "var(--text-secondary)" }}
                      >
                        <span>两类可分别设置、可同时购买（0 = 不买）。每买 1 个都会重新归顶并按「价格升序」选人；门将取第 1 张，非门将取第 2 张。</span>
                        <span>· 购买预算按 0GP 设计：付款弹窗会自动上移焦点再确认，不会碰到取消</span>
                        <span>· 列表没有可买球员时会停在普通球员页并写日志，请及时手动停止</span>
                      </div>
                    ) : null}
                  </div>
                ) : (
                  <Muted>正在读取配置…</Muted>
                )}
              </Card>

              {selected === "intl" ? (
                <Card>
                  <div className="flex items-center gap-2">
                    <SectionTitle>满级换人</SectionTitle>
                    <span
                      className="rounded-full px-2 py-0.5 text-xs font-medium"
                      style={{
                        background: "var(--danger)",
                        color: "#fff",
                      }}
                    >
                      有风险
                    </span>
                  </div>
                  {configError ? (
                    <p className="mt-3 text-sm" style={{ color: "var(--danger)" }}>
                      配置读取失败：{configError}
                    </p>
                  ) : config ? (
                    <div className="mt-1">
                      <MyLeagueSwapSection draft={config} patch={patch} />
                    </div>
                  ) : (
                    <Muted>正在读取配置…</Muted>
                  )}
                </Card>
              ) : null}

              <div className="flex flex-wrap items-center gap-3">
                <AccentButton
                  onClick={() => void saveConfig()}
                  disabled={configSaving || !config}
                >
                  {configSaving ? "保存中…" : "保存模块设置"}
                </AccentButton>
                {configMsg ? (
                  <span
                    className="text-sm"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    {configMsg}
                  </span>
                ) : null}
              </div>
            </>
          ) : (
            <Card>
              <Muted>正在加载模块…</Muted>
            </Card>
          )}
        </div>

        {/* 右栏：全部 / 画面 / 统计 / 日志——左侧边缘拖动调宽（320~540px，
            落本地记忆），全高停靠。 */}
        <aside
          className="relative w-full shrink-0 lg:h-full lg:w-[var(--rail-w)] lg:py-2 lg:pl-1 lg:pr-2"
          style={
            {
              "--rail-w": `${railCollapsed ? 52 : railWidth}px`,
            } as React.CSSProperties
          }
        >
          {railCollapsed ? (
            <Card className="flex h-full flex-col items-center p-2">
              <button
                type="button"
                onClick={() => setRailCollapsed(false)}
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
              className="rail-splitter absolute -left-1 top-0 hidden h-full w-2 cursor-ew-resize lg:block"
              onPointerDown={onRailDragStart}
              title="拖动调整右栏宽度"
            />
            <div className="flex shrink-0 items-center justify-between gap-2">
            <div
              className="flex flex-wrap gap-1"
              role="tablist"
              aria-label="右栏页签"
            >
              {railTabs.map((t) => {
                const active = railTab === t.id;
                return (
                  <button
                    key={t.id}
                    type="button"
                    role="tab"
                    aria-selected={active}
                    onClick={() => setRailTab(t.id)}
                    className="rounded-[7px] px-3 py-1 text-[13px] outline-none transition-colors"
                    style={{
                      background: active
                        ? "color-mix(in srgb, var(--card) 140%, rgba(255,255,255,0.12))"
                        : "transparent",
                      border: active
                        ? "1px solid rgba(255,255,255,0.28)"
                        : "1px solid transparent",
                      color: active
                        ? "var(--text-primary)"
                        : "var(--text-secondary)",
                      fontWeight: active ? 600 : 500,
                    }}
                  >
                    {t.name}
                  </button>
                );
              })}
            </div>
            <button
              type="button"
              onClick={() => setRailCollapsed(true)}
              aria-label="收起右栏"
              title="收起右栏"
              className="shrink-0 rounded-lg px-2 py-1.5 text-sm outline-none transition-colors hover:bg-white/10"
              style={{ color: "var(--text-secondary)" }}
            >
              ›
            </button>
            </div>
            <div className="mt-2.5 flex min-h-0 flex-1 flex-col gap-2.5 overflow-hidden">
              {(railTab === "all" || railTab === "preview") && previewBlock}
              {railTab === "all" || railTab === "stats" ? (
                <div className="shrink-0">
                  {statsBlock}
                </div>
              ) : null}
              {railTab === "all" || railTab === "log" ? (
                <div className="flex min-h-0 flex-1 flex-col">
                  {/* 设置 → 挂机与日志 → 显示运行日志（C 版同名开关）。 */}
                  {(config?.ShowRuntimeLog ?? true) ? (
                    <BotRailLog tall={railTab === "log"} />
                  ) : (
                    <p className="text-xs" style={{ color: "var(--text-muted)" }}>
                      运行日志已在设置里关闭（设置 → 挂机与日志 → 显示运行日志）。文件日志照常写入。
                    </p>
                  )}
                </div>
              ) : null}
            </div>
          </Card>
          )}
        </aside>
      </div>

      {showConfirm && selectedModule ? (
        <StartConfirmDialog
          firstTime={firstTime}
          onConfirm={confirmStart}
          onClose={() => setShowConfirm(false)}
        />
      ) : null}
      {showManualStop ? (
        <TextInputModal
          title="发现问题，手动停止"
          intro="将立即停止挂机并生成反馈包（日志 + 环境信息）。可补充一句当时看到的现象，方便定位。"
          placeholder="例如：画面卡在选队界面不动…"
          confirmLabel="停止并生成反馈包"
          onConfirm={(note) => void onManualStop(note)}
          onClose={() => setShowManualStop(false)}
        />
      ) : null}
    </>
  );
}
