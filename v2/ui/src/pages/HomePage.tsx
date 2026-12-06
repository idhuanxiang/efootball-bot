import { useCallback, useEffect, useMemo, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  applyUpdate,
  botStart,
  checkUpdate,
  friendlyInvokeError,
  getConfig,
  getDailyStats,
  getLogs,
  getReadiness,
  launchGame,
  listModules,
} from "../api";
import { useBotStatus } from "../botStatus";
import type {
  BotEvent,
  DailyStats,
  LogEntry,
  Readiness,
  UpdateInfo,
  UpdateProgress,
} from "../api";
import { useBotEvents } from "../events";
import type { BotModule } from "../api";
import {
  AccentButton,
  Card,
  GhostButton,
  Muted,
  PageContainer,
  SectionTitle,
  SkeletonLine,
} from "../components/ui";
import { MODE_OPTIONS, WeekChart, formatDur } from "../components/WeekChart";
import type { ModeId } from "../components/WeekChart";
import { formatLastAction } from "../actionLabels";
import { ModuleIcon } from "../components/ModuleIcon";

function finiteNum(v: unknown): number {
  return typeof v === "number" && Number.isFinite(v) ? v : 0;
}

/** F1 防御：后端 days 缺失/数值 NaN 时不让 WeekChart/今日卡片拿到 NaN。 */
function sanitizeStats(d: DailyStats): DailyStats {
  return {
    ...d,
    days: Array.isArray(d.days)
      ? d.days.map((day) => ({
          ...day,
          matches: Math.max(0, finiteNum(day.matches)),
          key_matches: Math.max(0, finiteNum(day.key_matches)),
          minutes: Math.max(0, finiteNum(day.minutes)),
        }))
      : [],
    week_total_matches: Math.max(0, finiteNum(d.week_total_matches)),
    week_total_minutes: Math.max(0, finiteNum(d.week_total_minutes)),
  };
}

/** 5s 统计轮询：数据不变时复用旧引用，不拖着首页 + 曲线重渲染。 */
function sameDailyStats(a: DailyStats | null, b: DailyStats): boolean {
  if (!a) return false;
  return (
    a.week_total_matches === b.week_total_matches &&
    a.week_total_minutes === b.week_total_minutes &&
    a.last_mode === b.last_mode &&
    a.days.length === b.days.length &&
    a.days.every(
      (d, i) =>
        d.date === b.days[i].date &&
        d.matches === b.days[i].matches &&
        d.key_matches === b.days[i].key_matches &&
        d.minutes === b.days[i].minutes,
    )
  );
}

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

/** B6 IsNotable 口径（前端过滤）：警告及以上，或提到完成/开始/停止/满级/关键。 */
function isNotable(e: LogEntry): boolean {
  if (levelRank(e.level) >= 3) return true;
  return /完成|开始|停止|满级|关键/.test(e.message);
}

/** B8：结构化事件同样口径 + 有 kind 的非日志事件一律算关键事件。 */
function isNotableEvent(e: BotEvent): boolean {
  if (e.kind !== undefined && e.kind !== "log") return true;
  return isNotable(e);
}

interface RecentEventRow {
  key: string;
  ts: string;
  level: string;
  message: string;
  kind?: string;
  module?: string;
  count: number;
}

/**
 * B8：最近事件去重 + 最多 8 行（C# HomeEvents.cs 同款口径）——
 * 同 kind + 同文案合并计数（×N），最新在前；error 级不单独置顶，
 * 用红色状态点区分（C# 去重口径如此，置顶是日志页 Warn 档的事）。
 */
function toRecentRows(list: BotEvent[]): RecentEventRow[] {
  const map = new Map<string, RecentEventRow>();
  for (const e of list) {
    if (!isNotableEvent(e)) continue;
    const k = `${e.kind ?? ""}|${e.message}`;
    const ex = map.get(k);
    if (ex) {
      ex.count += 1;
    } else {
      map.set(k, {
        key: k,
        ts: e.ts,
        level: e.level,
        message: e.message,
        kind: e.kind,
        module: e.module,
        count: 1,
      });
    }
  }
  return [...map.values()].slice(0, 8);
}

function levelDotColor(level: string): string {
  const r = levelRank(level);
  if (r >= 4) return "var(--danger)";
  if (r === 3) return "var(--warn)";
  return "var(--toggle)";
}

/**
 * 首页（原版 v1.2.0 版式 1:1）：眉题 + 大标题 + 一行 4 张统计卡 +
 * 左列（快速开始 + 曲线 / 我的联赛·周活动入口）+ 右列（就绪检查 /
 * 最近事件）。数据全部接现有数据源（共享 bot_status / 每日统计 /
 * 就绪检查 / 事件流），不写死；满宽布局，不限窄列。
 */
// A8：新版本横幅只在「启动时自动检查更新」开启且检查到可用更新时出现；
// 模块级缓存避免每次切回首页都重复发网络请求。
let homeUpdateChecked = false;
let cachedHomeUpdate: UpdateInfo | null = null;

export default function HomePage({
  onGoBot,
  onGoUpdate,
}: {
  onGoBot: (moduleId?: string) => void;
  onGoUpdate: () => void;
}) {
  const [stats, setStats] = useState<DailyStats | null>(null);
  const [statsError, setStatsError] = useState<string | null>(null);
  // B1：曲线区间与模式筛选（默认 7 天全模式，与旧行为一致；切换后
  // loadStats 按新参数取数，5s 轮询也跟着新参数走）。
  const [statsDays, setStatsDays] = useState<7 | 30>(7);
  const [statsMode, setStatsMode] = useState<ModeId>("all");
  // 状态来自共享 BotStatusProvider（全应用唯一的 1s 轮询），本页
  // 不再自己轮询 bot_status；“继续上次”的启动结果经 updateStatus
  // 并入共享态。
  const {
    status: bot,
    error: botError,
    updateStatus,
    transition,
    markTransition,
    clearTransition,
  } = useBotStatus();
  const [ready, setReady] = useState<Readiness | null>(null);
  const [readyError, setReadyError] = useState<string | null>(null);
  const [readyBusy, setReadyBusy] = useState(false);
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const [modules, setModules] = useState<BotModule[]>([]);
  const [switchModule, setSwitchModule] = useState("");
  const [events, setEvents] = useState<LogEntry[]>([]);
  const [actionMsg, setActionMsg] = useState<string | null>(null);
  const [actionBusy, setActionBusy] = useState(false);
  const [applying, setApplying] = useState(false);
  const [applyProgress, setApplyProgress] = useState<UpdateProgress | null>(
    null,
  );
  // B8：事件流连上后用 bot-event（结构化），未连上时回退 get_logs 轮询。
  const { events: liveEvents, connected: eventsConnected } = useBotEvents();
  const recentRows = useMemo(() => {
    const seen = new Set<string>();
    const merged = [...liveEvents, ...events].filter((event) => {
      const key = JSON.stringify([event.ts, event.level, event.message]);
      if (seen.has(key)) return false;
      seen.add(key);
      return true;
    });
    merged.sort((a, b) => b.ts.localeCompare(a.ts));
    return toRecentRows(merged);
  }, [liveEvents, events]);

  const loadStats = useCallback(async () => {
    try {
      const d = sanitizeStats(await getDailyStats(statsDays, statsMode));
      setStats((prev) => (sameDailyStats(prev, d) ? prev : d));
      setStatsError(null);
    } catch (err) {
      setStatsError(friendlyInvokeError(err));
    }
  }, [statsDays, statsMode]);

  const loadEvents = useCallback(async () => {
    try {
      const entries = await getLogs(50);
      const next = entries.filter(isNotable);
      // 回退轮询：内容不变时不换引用，最近事件区不重渲染。
      setEvents((prev) =>
        prev.length === next.length &&
        prev.every(
          (e, i) =>
            e.ts === next[i].ts &&
            e.level === next[i].level &&
            e.message === next[i].message,
        )
          ? prev
          : next,
      );
    } catch {
      /* 最近事件读不到时静默留空，不刷屏 */
    }
  }, []);

  const loadReady = useCallback(async () => {
    try {
      setReady(await getReadiness());
      setReadyError(null);
    } catch (err) {
      setReadyError(friendlyInvokeError(err));
    }
  }, []);

  useEffect(() => {
    void loadStats();
    const t = window.setInterval(loadStats, 5000);
    return () => window.clearInterval(t);
  }, [loadStats]);

  useEffect(() => {
    void loadReady();
    void listModules()
      .then(setModules)
      .catch(() => {
        /* 快捷卡失败时只留“继续上次”，不阻塞首页 */
      });
  }, [loadReady]);

  // B8：事件流未连上时才轮询 get_logs 做回退；连上后停轮询，走 bot-event。
  useEffect(() => {
    void loadEvents();
    if (eventsConnected) return;
    const t = window.setInterval(loadEvents, 5000);
    return () => window.clearInterval(t);
  }, [loadEvents, eventsConnected]);

  // A8：新版本横幅只在检查到可用更新时出现；遵守 Update.CheckOnStartup。
  useEffect(() => {
    if (homeUpdateChecked) {
      if (cachedHomeUpdate?.available) setUpdate(cachedHomeUpdate);
      return;
    }
    let alive = true;
    void getConfig()
      .then((cfg) => {
        if (cfg.Update?.CheckOnStartup === false) {
          homeUpdateChecked = true;
          return;
        }
        return checkUpdate().then((r) => {
          homeUpdateChecked = true;
          cachedHomeUpdate = r;
          if (alive && r.available) setUpdate(r);
        });
      })
      .catch(() => {
        /* 检查失败不展示横幅 */
      });
    return () => {
      alive = false;
    };
  }, []);

  // B1：监听更新进度事件（首页横幅的“立即更新”同款）。
  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | null = null;
    void listen<UpdateProgress>("update-progress", (ev) => {
      if (!cancelled) setApplyProgress(ev.payload);
    })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      })
      .catch(() => {
        /* 非 Tauri 环境下 listen 不可用，无进度事件也照常用 */
      });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  // B1：首页横幅“立即更新”——下载→SHA256 校验→安装→重启；成功时进程
  // 退出并拉起新实例，await 不会 resolve；失败时原因进 actionMsg。
  const onApplyUpdate = useCallback(async () => {
    if (!update?.available) return;
    setApplying(true);
    setActionMsg(null);
    setApplyProgress(null);
    try {
      await applyUpdate();
      setActionMsg("更新已开始安装，应用即将重启。");
    } catch (err) {
      setActionMsg(friendlyInvokeError(err));
    } finally {
      setApplying(false);
    }
  }, [update]);

  const today =
    stats && stats.days.length > 0 ? stats.days[stats.days.length - 1] : null;

  const readyDots = ready
    ? [
        { label: "手柄驱动", ok: ready.pad_ok },
        { label: "后台捕获", ok: ready.capture_ok },
        { label: "OCR", ok: ready.ocr_ok },
        { label: "游戏窗口", ok: ready.game_found },
      ]
    : [];
  const readyOk = readyDots.filter((d) => d.ok).length;
  const readyAllOk = ready !== null && readyOk === 4;

  const lastModeName =
    modules.find((m) => m.id === stats?.last_mode)?.display_name ??
    stats?.last_mode ??
    "";

  const onContinue = async () => {
    if (actionBusy) return;
    setActionBusy(true);
    setActionMsg(null);
    const target = stats?.last_mode || "intl";
    const targetName =
      modules.find((m) => m.id === target)?.display_name ?? "我的联赛";
    try {
      markTransition("starting");
      const s = await botStart(target);
      updateStatus(s);
      setActionMsg(`已继续「${targetName}」`);
    } catch (err) {
      clearTransition();
      setActionMsg(friendlyInvokeError(err));
    } finally {
      setActionBusy(false);
    }
  };

  const onQuickLaunch = async () => {
    setActionBusy(true);
    setActionMsg(null);
    try {
      const r = await launchGame();
      setActionMsg(r.message || "已启动游戏");
      await loadReady();
    } catch (err) {
      setActionMsg(friendlyInvokeError(err));
    } finally {
      setActionBusy(false);
    }
  };

  const onRecheck = async () => {
    setReadyBusy(true);
    try {
      await loadReady();
    } finally {
      setReadyBusy(false);
    }
  };

  // 原版 RunStateViewModel.StateText：停止中…/启动中…/已暂停/运行中/就绪；
  // 暂停·启动中·停止中琥珀，运行中绿，其余默认色；副标题带当前模式名。
  const botLabel =
    transition === "starting"
      ? "启动中…"
      : transition === "stopping"
        ? "停止中…"
        : bot?.paused
          ? "已暂停"
          : bot?.running
            ? "运行中"
            : "就绪";
  const botColor =
    transition || bot?.paused
      ? "var(--warn)"
      : bot?.running
        ? "var(--toggle)"
        : "var(--text-primary)";
  const activeModeName =
    modules.find((m) => m.id === bot?.active_scenario)?.display_name ??
    bot?.active_scenario ??
    "";
  const botVisible = Boolean(bot?.running || bot?.paused || transition);
  const botSub = botVisible
    ? `挂机状态 · ${activeModeName || "—"}`
    : "挂机状态 · 待机中";

  // 原版卡 2：全部就绪绿；捕获/OCR 缺失（硬故障）红；其余缺失琥珀；
  // 副标题按优先级点名第一项缺失：捕获不可用 > OCR 不可用 > 缺手柄驱动 > 未找到游戏。
  const envHard = ready ? !ready.capture_ok || !ready.ocr_ok : false;
  const envColor = !ready
    ? "var(--text-primary)"
    : readyAllOk
      ? "var(--toggle)"
      : envHard
        ? "var(--danger)"
        : "var(--warn)";
  const envSub = !ready
    ? "环境状态 · 检测中…"
    : readyAllOk
      ? "环境状态 · 全部就绪"
      : !ready.capture_ok
        ? "环境状态 · 捕获不可用"
        : !ready.ocr_ok
          ? "环境状态 · OCR 不可用"
          : !ready.pad_ok
            ? "环境状态 · 缺手柄驱动"
            : "环境状态 · 未找到游戏";
  // 就绪横幅文案（原版 HomeViewModel.Readiness() 口径）：缺项逐条列出。
  const readyProblems = ready
    ? [
        !ready.capture_ok ? "后台捕获不可用" : "",
        !ready.ocr_ok ? "OCR 不可用" : "",
        !ready.pad_ok ? "缺手柄驱动" : "",
        !ready.game_found ? "未找到 eFootball 窗口，请先启动游戏" : "",
      ].filter(Boolean)
    : [];
  const readyMessage = !ready
    ? "正在检测环境…"
    : readyAllOk
      ? "环境就绪，可以开始挂机。"
      : readyProblems.join(" · ");

  const moduleRows: { id: string; name: string; desc: string; icon: string }[] = [
    { id: "intl", name: "我的联赛", desc: "核对难度 → 开赛 → 满级自动换人", icon: "trophy" },
    { id: "intlweekly", name: "周活动", desc: "按活动地图推进，刷满自动换活动", icon: "calendar" },
    { id: "intlladder", name: "AI 天梯联赛", desc: "组别循环冲级，可设达到组别停止", icon: "trend" },
    { id: "stud", name: "种马培训", desc: "批量买入 0GP 种马或筛人练技巧", icon: "user" },
  ];

  return (
    <PageContainer>
      {/* A8 新版本横幅（仅有可用更新时出现） */}
      {update ? (
        <Card
          style={{
            borderColor: "color-mix(in srgb, var(--accent) 45%, var(--border))",
            background: "color-mix(in srgb, var(--accent) 10%, var(--card-glass))",
          }}
        >
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <SectionTitle>发现新版本 {update.latest_version}</SectionTitle>
              <Muted>
                当前 {update.current_version} · 去更新页查看本次更新内容。
              </Muted>
            </div>
            <div className="flex gap-2">
              <AccentButton onClick={onGoUpdate}>查看更新</AccentButton>
              <GhostButton onClick={() => void onApplyUpdate()} disabled={applying}>
                {applying ? "更新中…" : "立即更新"}
              </GhostButton>
            </div>
          </div>
          {applyProgress ? (
            <p className="mt-2 text-sm" style={{ color: "var(--text-secondary)" }}>
              {applyProgress.phase}
              {applyProgress.total
                ? ` ${(applyProgress.downloaded / 1024 / 1024).toFixed(1)} / ${(applyProgress.total / 1024 / 1024).toFixed(1)} MB`
                : applyProgress.downloaded > 0
                  ? ` ${(applyProgress.downloaded / 1024 / 1024).toFixed(1)} MB`
                  : ""}
            </p>
          ) : null}
        </Card>
      ) : null}

      {/* 眉题 + 大标题 */}
      <div>
        <p
          className="flex items-center gap-2 text-[12.5px] font-semibold"
          style={{ color: "var(--text-secondary)" }}
        >
          <span
            className="block h-[7px] w-[7px] rounded-full"
            style={{ background: "var(--accent-glow)" }}
          />
          eFootball · PC · 国际服
        </p>
        <h1 className="mt-2 text-[27px] font-semibold leading-[34px]">
          把比赛跑完，剩下的交给它
        </h1>
        <p
          className="mt-2 max-w-[640px] text-[13px] leading-[21px]"
          style={{ color: "var(--text-muted)" }}
        >
          手柄模拟 + 后台挂机：我的联赛、周活动、AI 天梯、种马培训自动跑完，游戏窗口不用置顶。
        </p>
      </div>

      {/* 一行 4 张统计卡：同一行 grid 等高（items-stretch）；数值固定行高、
          副标题单行截断——副标题再长也不撑高单张（原版 DashLabel 同款截断）。 */}
      <div className="mt-2 grid grid-cols-2 items-stretch gap-3 lg:grid-cols-4">
        <Card className="min-w-0 !px-4 !py-[14px]">
          <div
            className="flex items-center gap-2 truncate text-[27px] font-semibold leading-8 tracking-tight tabular-nums"
            style={{ color: botColor }}
          >
            {bot?.running && !bot?.paused && !transition ? (
              <span
                className="status-pulse block h-2.5 w-2.5 shrink-0 rounded-full"
                style={{ background: botColor }}
                aria-hidden="true"
              />
            ) : null}
            <span className="truncate">{botLabel}</span>
          </div>
          <div
            className="mt-1 truncate text-xs leading-5"
            style={{ color: "var(--text-muted)" }}
            title={botSub}
          >
            {botSub}
          </div>
        </Card>
        <Card className="min-w-0 !px-4 !py-[14px]">
          <div
            className="truncate text-[27px] font-semibold leading-8 tracking-tight tabular-nums"
            style={{ color: envColor }}
          >
            {ready ? `${readyOk}/4` : "—/4"}
          </div>
          <div
            className="mt-1 truncate text-xs leading-5"
            style={{ color: "var(--text-muted)" }}
            title={envSub}
          >
            {envSub}
          </div>
        </Card>
        <Card className="min-w-0 !px-4 !py-[14px]">
          <div className="flex h-8 items-center truncate text-[27px] font-semibold leading-8 tracking-tight tabular-nums">
            {today ? today.matches : !stats && !statsError ? <SkeletonLine width={48} height={24} /> : "—"}
          </div>
          <div
            className="mt-1 truncate text-xs leading-5"
            style={{ color: "var(--text-muted)" }}
          >
            今日完成场次
          </div>
        </Card>
        <Card className="min-w-0 !px-4 !py-[14px]">
          <div className="flex h-8 items-center truncate text-[27px] font-semibold leading-8 tracking-tight tabular-nums">
            {today ? formatDur(today.minutes) : !stats && !statsError ? <SkeletonLine width={64} height={24} /> : "—"}
          </div>
          <div
            className="mt-1 truncate text-xs leading-5"
            style={{ color: "var(--text-muted)" }}
          >
            运行时间
          </div>
        </Card>
      </div>
      {statsError && !stats ? (
        <p className="text-sm" style={{ color: "var(--danger)" }}>{statsError}</p>
      ) : null}
      {botError ? (
        <p className="text-sm" style={{ color: "var(--danger)" }}>{botError}</p>
      ) : null}
      {bot?.warnings && bot.warnings.length > 0 ? (
        <p className="text-sm" style={{ color: "var(--warn)" }}>
          {bot.warnings.join("；")}
        </p>
      ) : null}
      {bot?.last_error ? (
        <p className="text-sm" style={{ color: "var(--danger)" }}>
          最近错误：{bot.last_error}
        </p>
      ) : null}
      {!bot?.running && bot?.stop_reason ? (
        <p className="whitespace-pre-wrap text-sm" style={{ color: "var(--text-secondary)" }}>
          停止原因：{bot.stop_reason}
        </p>
      ) : null}
      {bot?.last_action ? (
        <p className="text-sm" style={{ color: "var(--text-secondary)" }}>
          最近动作：{formatLastAction(bot.last_action)}
        </p>
      ) : null}

      {/* 2×2 统一网格：4 张卡直接做 grid 子项，同行等高、底边对齐
          （原版 MainWindow.xaml 同款：行高共享，左右上下严丝合缝齐平；
          最近事件卡 max-height 与模块卡绑定，超出的事件行内滚动）。 */}
      <div className="grid items-stretch gap-3 lg:grid-cols-2">
          {/* 快速开始 */}
          <Card className="min-w-0 lg:col-start-1 lg:row-start-1">
            <SectionTitle bar={false}>快速开始</SectionTitle>
            <Muted>
              {stats?.last_mode
                ? `上次：${lastModeName}`
                : "暂无记录，默认从我的联赛开始"}
            </Muted>
            <div className="mt-3 flex flex-wrap items-center gap-2">
              <AccentButton
                disabled={actionBusy}
                onClick={() => void onContinue()}
              >
                {actionBusy
                  ? "执行中…"
                  : stats?.last_mode
                    ? `▶ 开始：${lastModeName}`
                    : "▶ 开始：我的联赛"}
              </AccentButton>
              <select
                value={switchModule}
                aria-label="切换模块"
                onChange={(e) => {
                  const id = e.target.value;
                  setSwitchModule(id);
                  if (id) onGoBot(id);
                }}
                className="rounded-lg px-2 py-2 text-sm outline-none"
                style={{
                  background: "var(--side-left)",
                  color: "var(--text-primary)",
                  border: "1px solid var(--border)",
                }}
              >
                <option value="">切换模块…</option>
                {modules.map((m) => (
                  <option key={m.id} value={m.id}>
                    {m.display_name}
                  </option>
                ))}
              </select>
              <GhostButton onClick={() => onGoBot("prematch")}>赛前设置</GhostButton>
            </div>
            {actionMsg ? (
              <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
                {actionMsg}
              </p>
            ) : null}
            <div
              className="mt-4 flex flex-wrap items-center justify-between gap-2 text-sm"
              style={{ color: "var(--text-secondary)" }}
            >
              <div className="flex items-baseline gap-2">
                <span className="font-medium" style={{ color: "var(--text-primary)" }}>
                  近 {statsDays} 天场次
                </span>
                <span className="text-xs tabular-nums" style={{ color: "var(--text-muted)" }}>
                  {stats
                    ? stats.week_total_matches === 0
                      ? "暂无记录"
                      : `共 ${stats.week_total_matches} 场 · ${formatDur(stats.week_total_minutes)}`
                    : statsError
                      ? "统计加载失败"
                      : "读取中…"}
                </span>
              </div>
              <div className="flex items-center gap-1.5 text-xs">
                <div
                  className="flex overflow-hidden rounded-lg"
                  style={{ border: "1px solid var(--border)" }}
                  role="group"
                  aria-label="曲线区间切换"
                >
                  {([7, 30] as const).map((d) => {
                    const active = statsDays === d;
                    return (
                      <button
                        key={d}
                        type="button"
                        onClick={() => setStatsDays(d)}
                        aria-pressed={active}
                        className="px-2 py-0.5 outline-none"
                        style={{
                          background: active ? "var(--accent)" : "transparent",
                          color: active
                            ? "var(--on-accent)"
                            : "var(--text-secondary)",
                        }}
                      >
                        {d}天
                      </button>
                    );
                  })}
                </div>
                <select
                  value={statsMode}
                  aria-label="按模式分段"
                  onChange={(e) => setStatsMode(e.target.value as ModeId)}
                  className="rounded-lg px-2 py-0.5 text-xs outline-none"
                  style={{
                    background: "var(--side-left)",
                    color: "var(--text-primary)",
                    border: "1px solid var(--border)",
                  }}
                >
                  {MODE_OPTIONS.map((o) => (
                    <option key={o.id} value={o.id}>
                      {o.label}
                    </option>
                  ))}
                </select>
              </div>
            </div>
            <div className="mt-2">
              {stats ? (
                <WeekChart
                  days={stats.days}
                  weekTotalMatches={stats.week_total_matches}
                  weekTotalMinutes={stats.week_total_minutes}
                  period={statsDays}
                  mode={statsMode}
                  chrome={false}
                />
              ) : (
                <Muted>读取中…</Muted>
              )}
            </div>
          </Card>

          {/* 模块入口：我的联赛 / 周活动 / AI 天梯联赛 / 种马培训 */}
          <Card className="min-w-0 !px-[14px] !py-3 lg:col-start-1 lg:row-start-2">
            <div className="flex flex-col gap-1.5">
              {moduleRows.map((m) => (
                <button
                  key={m.id}
                  type="button"
                  onClick={() => onGoBot(m.id)}
                  className="flex items-center gap-3 rounded-[9px] border border-transparent px-3 py-2.5 text-left outline-none transition-all hover:translate-x-[2px] hover:border-[var(--border)] hover:bg-[var(--card)]"
                >
                  <span
                    className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg"
                    style={{
                      background: "var(--card)",
                      border: "1px solid var(--border)",
                      color: "var(--accent-glow)",
                    }}
                  >
                    <ModuleIcon icon={m.icon} size={16} />
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="block text-sm font-semibold">{m.name}</span>
                    <span
                      className="mt-0.5 block text-xs"
                      style={{ color: "var(--text-secondary)" }}
                    >
                      {m.desc}
                    </span>
                  </span>
                  <svg
                    width="12"
                    height="12"
                    viewBox="0 0 12 12"
                    fill="none"
                    stroke="var(--text-muted)"
                    strokeWidth="1.6"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    aria-hidden="true"
                  >
                    <path d="M4.5 2.5 L8.5 6 L4.5 9.5" />
                  </svg>
                </button>
              ))}
            </div>
          </Card>

          {/* 就绪检查 */}
          <Card className="min-w-0 lg:col-start-2 lg:row-start-1">
            <SectionTitle bar={false}>就绪检查</SectionTitle>
            {ready ? (
              <div className="mt-3 flex flex-wrap gap-3">
                {readyDots.map((d) => (
                  <span key={d.label} className="flex items-center gap-1.5 text-sm">
                    <span
                      className="block h-2 w-2 rounded-full"
                      style={{
                        // 原版 RefreshHomeReadiness：游戏未找到灰点，其余缺失红点。
                        background: d.ok
                          ? "var(--toggle)"
                          : d.label === "游戏窗口"
                            ? "var(--text-muted)"
                            : "var(--danger)",
                      }}
                    />
                    {d.label}
                  </span>
                ))}
              </div>
            ) : (
              <Muted>正在检测环境…</Muted>
            )}
            <div
              className="mt-3 rounded-xl px-3 py-2.5 text-sm"
              style={{
                background: readyAllOk
                  ? "color-mix(in srgb, var(--toggle) 14%, transparent)"
                  : "var(--side-left)",
                // 原版横幅边框：全部就绪绿、硬故障（捕获/OCR）红、其余琥珀。
                border: `1px solid ${readyAllOk ? "var(--toggle)" : envHard ? "var(--danger)" : "var(--warn)"}`,
                color: "var(--text-primary)",
              }}
            >
              {readyError ?? readyMessage}
            </div>
            {ready?.note ? (
              <p className="mt-2 text-xs" style={{ color: "var(--text-muted)" }}>
                {ready.note}
              </p>
            ) : null}
            <div className="mt-3 flex flex-wrap gap-2">
              <GhostButton onClick={() => void onRecheck()} disabled={readyBusy}>
                {readyBusy ? "检测中…" : "重新检测"}
              </GhostButton>
              {ready && !ready.game_found ? (
                <AccentButton
                  onClick={() => void onQuickLaunch()}
                  disabled={actionBusy}
                >
                  {actionBusy ? "启动中…" : "快速打开游戏"}
                </AccentButton>
              ) : null}
            </div>
          </Card>

          {/* 最近事件 */}
          <Card className="min-w-0 lg:col-start-2 lg:row-start-2">
            <SectionTitle bar={false}>最近事件</SectionTitle>
            {recentRows.length === 0 ? (
              <Muted>暂无事件</Muted>
            ) : (
              <div className="mt-3 flex max-h-[208px] flex-col gap-1.5 overflow-y-auto pr-1">
                {recentRows.map((e) => (
                  <div
                    key={e.key}
                    className="flex items-start gap-2 text-sm"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    <span
                      className="mt-1.5 block h-2 w-2 shrink-0 rounded-full"
                      style={{ background: levelDotColor(e.level) }}
                    />
                    <span
                      className="shrink-0"
                      style={{ color: "var(--text-muted)" }}
                    >
                      {e.ts}
                    </span>
                    <span className="min-w-0 break-words">
                      {e.module ? `[${e.module}] ` : ""}
                      {e.message}
                      {e.count > 1 ? ` ×${e.count}` : ""}
                    </span>
                  </div>
                ))}
              </div>
            )}
          </Card>
      </div>
    </PageContainer>
  );
}
