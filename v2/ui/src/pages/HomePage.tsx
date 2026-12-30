import { useQueueProgress } from "../useQueueProgress";
import { resumeLabel } from "../steamQueuePlan";
import { recoveryText } from "../eta";
import { TaskProgress } from "../components/TaskProgress";
import { Dropdown } from "../components/Dropdown";
import QueueGoalDialog, { queueGoalIssue, type QueueGoalIssue } from "../components/QueueGoalDialog";
import { useCallback, useEffect, useMemo, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  applyUpdate,
  botStart,
  checkUpdate,
  friendlyInvokeError,
  getSteamQueueConfig,
  getDailyStats,
  launchGame,
  listSwitchableModules,
} from "../api";
import { useBotStatus } from "../botStatus";
import { refreshReadiness, useReadiness } from "../readiness";
import { buildReadinessDots, buildReadinessView } from "../readinessView";
import type {
  DailyStats,
  UpdateInfo,
  UpdateProgress,
} from "../api";
import { useBotEvents } from "../events";
import { useRuntimeLogHistory } from "../runtimeLogHistory";
import { createSerialPolling } from "../serialPolling";
import {
  formatRecentTime,
  levelRank,
  recentRuntimeRows,
} from "../runtimeLogFilter";
import { taskOrderLabel } from "../steamQueuePlan";
import type { BotModule } from "../api";
import {
  AccentButton,
  Card,
  GhostButton,
  InlineNotice,
  Muted,
  PageContainer,
  SectionTitle,
  SkeletonLine,
} from "../components/ui";
import { MODE_OPTIONS, WeekChart, formatDur } from "../components/WeekChart";
import type { ModeId } from "../components/WeekChart";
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

function levelDotColor(level: string): string {
  const r = levelRank(level);
  if (r >= 4) return "var(--danger)";
  if (r === 3) return "var(--warn)";
  return "var(--success)";
}

type StopNoticeLevel = "error" | "warn" | "success" | "info";

function classifyStopLevel(lastErr: string | null, stopReason: string | null): StopNoticeLevel {
  if (lastErr) return "error";
  if (!stopReason) return "info";
  if (/保护|超时|失败|异常|中断|黑屏|未确认|冻结|卡住|断网|维护|无法/.test(stopReason)) {
    return "warn";
  }
  if (/达标|完成|目标/.test(stopReason)) return "success";
  return "info";
}

function summarizeNoticeText(text: string): { summary: string; hasMore: boolean } {
  const trimmed = text.trim();
  const splitIdx = [
    trimmed.indexOf("\n"),
    trimmed.indexOf("观测："),
    trimmed.indexOf("原因未确认"),
    trimmed.indexOf("。"),
  ]
    .filter((i) => i > 0)
    .sort((a, b) => a - b)[0];
  const head = splitIdx ? trimmed.slice(0, splitIdx).replace(/[；;，,。\s]+$/, "").trim() : trimmed;
  if (head.length > 0 && head.length < trimmed.length) {
    return { summary: head, hasMore: true };
  }
  if (trimmed.length > 48) {
    return { summary: trimmed, hasMore: true };
  }
  return { summary: trimmed, hasMore: false };
}

function stopNoticeColor(level: StopNoticeLevel): string {
  switch (level) {
    case "error": return "var(--danger)";
    case "warn": return "var(--warn)";
    case "success": return "var(--success)";
    default: return "var(--text-secondary)";
  }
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
// One real stats IPC slot even across route unmount/remount.
const pollHomeStats = createSerialPolling<DailyStats>();

export default function HomePage({
  onGoBot,
  onGoUpdate,
  onGoLogs,
  onGoSettings,
}: {
  onGoBot: (moduleId?: string) => void;
  onGoUpdate: () => void;
  onGoLogs?: () => void;
  onGoSettings?: () => void;
}) {
  // B1：区间/模式与数据一起存储，切换后不拿上一组数据绘制新曲线。
  const [statsDays, setStatsDays] = useState<7 | 30>(7);
  const [statsMode, setStatsMode] = useState<ModeId>("all");
  const [statsRetry, setStatsRetry] = useState(0);
  const [dismissedNoticeKey, setDismissedNoticeKey] = useState<string | null>(null);
  const [noticeExpanded, setNoticeExpanded] = useState(false);
  const queryKey = `${statsDays}:${statsMode}`;
  const [statsResult, setStatsResult] = useState<{
    key: string;
    data: DailyStats | null;
    error: string | null;
  } | null>(null);
  const stats = statsResult?.key === queryKey ? statsResult.data : null;
  const statsError = statsResult?.key === queryKey ? statsResult.error : null;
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
    rescueBusy,
    isRescueBusy,
  } = useBotStatus();
  const { ready: snapshot, error: readyError, refreshing: readyBusy } = useReadiness();
  // The polling store retains the previous snapshot on a failed probe.
  const ready = readyError ? null : snapshot;
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const [modules, setModules] = useState<BotModule[]>([]);
  const [switchModule, setSwitchModule] = useState("");
  const [actionMsg, setActionMsg] = useState<string | null>(null);
  const [planState, setPlanState] = useState<"loading" | "ready" | "error">("loading");
  const [planRetry, setPlanRetry] = useState(0);
  const [rotationEnabled, setRotationEnabled] = useState(false);
  const [taskPlan, setTaskPlan] = useState<string[] | null>(null);
  const [queueIssue, setQueueIssue] = useState<QueueGoalIssue | null>(null);
  const [actionBusy, setActionBusy] = useState(false);
  const [applying, setApplying] = useState(false);
  const [applyProgress, setApplyProgress] = useState<UpdateProgress | null>(
    null,
  );
  // B8：事件流连上后用 bot-event（结构化），未连上时回退 get_logs 轮询。
  const { events: liveEvents, connected: eventsConnected } = useBotEvents();
  const events = useRuntimeLogHistory(eventsConnected, 5000);
  const recentRows = useMemo(() => recentRuntimeRows([...liveEvents, ...events]), [liveEvents, events]);

  useEffect(() => pollHomeStats({
    request: async () => sanitizeStats(await getDailyStats(statsDays, statsMode)),
    accept: (data) => setStatsResult((prev) =>
      prev?.key === queryKey && prev.error === null && sameDailyStats(prev.data, data)
        ? prev
        : { key: queryKey, data, error: null },
    ),
    failed: (err) => setStatsResult((prev) => ({
      key: queryKey,
      data: prev?.key === queryKey ? prev.data : null,
      error: friendlyInvokeError(err),
    })),
    delay: 5000,
  }), [queryKey, statsDays, statsMode, statsRetry]);

  useEffect(() => {
    void listSwitchableModules()
      .then(setModules)
      .catch(() => {
        /* 快捷卡失败时只留“继续上次”，不阻塞首页 */
      });
  }, []);

  // A8：新版本横幅只在检查到可用更新时出现；遵守 Update.CheckOnStartup。
  useEffect(() => {
    let alive = true;
    if (cachedHomeUpdate?.available) setUpdate(cachedHomeUpdate);
    const timeout = setTimeout(() => {
      if (alive) setPlanState("error");
    }, 8000);
    void getSteamQueueConfig()
      .then((cfg) => {
        if (!alive) return;
        clearTimeout(timeout);
        setPlanState("ready");
        setRotationEnabled(!!cfg.SteamRotationEnabled);
        setTaskPlan(cfg.TaskQueueEnabled ? cfg.SteamRotationTasks ?? [] : null);
        if (homeUpdateChecked) return;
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
        clearTimeout(timeout);
        if (alive) setPlanState(prev => prev === "ready" ? prev : "error");
      });
    return () => {
      clearTimeout(timeout);
      alive = false;
    };
  }, [planRetry]);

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

  const readyDots = ready ? buildReadinessDots(ready) : [];
  const readyOk = readyDots.filter((d) => d.ok).length;
  const readyAllOk = ready !== null && readyOk === 4;

  const lastModeName =
    (stats?.last_mode?.startsWith("intlstud") ? "技巧工坊" : undefined) ??
    modules.find((m) => m.id === stats?.last_mode)?.display_name ??
    stats?.last_mode ??
    "";


  const { checkpoint, pending, failed, retry } = useQueueProgress(
    planState === "ready" && !!(taskPlan || rotationEnabled) && !bot?.running && !bot?.steam_rotation_active,
    stats?.last_mode || "intl",
    JSON.stringify([taskPlan, rotationEnabled]),
  );
  const hasQueueProgress = !!checkpoint?.resume_count;
  const checking = planState !== "ready" || pending;
  const resume = bot?.resume_offer;
  const onContinue = async (restore = false, resumeQueue = false) => {
    if (actionBusy || checking || isRescueBusy()) return;
    setActionBusy(true);
    setActionMsg(null);
    const target = restore && resume ? resume.scenario : stats?.last_mode || "intl";
    if (target.startsWith("intlstud")) {
      onGoBot(target);
      setActionBusy(false);
      return;
    }
    const targetName =
      modules.find((m) => m.id === target)?.display_name ?? "我的联赛";
    try {
      markTransition("starting");
      const s = await botStart(target, restore, resumeQueue);
      updateStatus(s);
      setActionMsg(s.steam_rotation_active ? (rotationEnabled ? "已启动自动换号" : "当前账号已开始执行任务队列") : `已继续「${targetName}」`);
    } catch (err) {
      clearTransition();
      const reason = friendlyInvokeError(err);
      const goal = queueGoalIssue(reason);
      if (goal) setQueueIssue(goal);
      else setActionMsg(reason);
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
      await refreshReadiness("after-change");
    } catch (err) {
      setActionMsg(friendlyInvokeError(err));
    } finally {
      setActionBusy(false);
    }
  };

  const onRecheck = () => refreshReadiness("refresh");

  // 任务状态与环境就绪分开显示，避免把轮询失败当作待机。
  // 暂停·启动中·停止中琥珀，运行中绿，其余默认色；副标题带当前模式名。
  const recovering = bot?.running && !bot.paused && !bot.stop_pending && recoveryText(bot.task_status);
  const botLabel =
    transition === "starting"
      ? "启动中…"
      : transition === "stopping"
        ? "停止中…"
        : botError ? "状态未知"
        : !bot ? "读取中…"
        : bot.pause_pending === true
          ? "暂停中…"
          : bot?.pause_pending === false
            ? "恢复中…"
            : bot?.paused
              ? "已暂停"
              : bot?.running
                ? recovering ? "恢复中" : "运行中"
                : "待机";
  const botColor =
    transition || botError || recovering || bot?.paused || typeof bot?.pause_pending === "boolean"
      ? "var(--warn)"
      : bot?.running
        ? "var(--success)"
        : "var(--text-primary)";
  const activeModeName =
    modules.find((m) => m.id === bot?.active_scenario)?.display_name ??
    bot?.active_scenario ??
    "";
  const botVisible = Boolean(bot?.running || bot?.paused || transition);
  const botSub = botError && !transition ? "挂机状态 · 获取失败"
    : !bot && !transition ? "挂机状态 · 正在连接"
    : botVisible
    ? `挂机状态 · ${activeModeName || "—"}`
    : "挂机状态 · 暂无运行任务";

  const readyView = buildReadinessView(ready, readyError, readyBusy);
  const envHard = readyView.envHard;

  // 合并最近错误与停止原因，避免相同信息在首页重复堆砌成多段裸文字。
  const stopReason = !bot?.running ? bot?.stop_reason?.trim() || null : null;
  const lastErr = bot?.last_error?.trim() || null;
  const showSeparateStopReason = Boolean(stopReason && stopReason !== lastErr);
  const noticeKey = lastErr || stopReason ? `${lastErr ?? ""}||${stopReason ?? ""}` : null;
  const showNotice = Boolean(noticeKey && dismissedNoticeKey !== noticeKey);
  const noticeLevel = classifyStopLevel(lastErr, stopReason);
  const noticeAccent = stopNoticeColor(noticeLevel);
  const primaryNoticeText = lastErr ?? stopReason ?? "";
  const { summary: noticeSummary, hasMore: noticeTextHasMore } = summarizeNoticeText(primaryNoticeText);
  const hasNoticeDetails = noticeTextHasMore || Boolean(showSeparateStopReason && lastErr);
  const fullNoticeText = lastErr
    ? showSeparateStopReason && stopReason
      ? `${lastErr}\n停止原因：${stopReason}`
      : lastErr
    : stopReason ?? "";

  const moduleRows: { id: string; name: string; desc: string; icon: string }[] = [
    { id: "intl", name: "我的联赛", desc: "核对难度 → 开赛 → 满级自动换人", icon: "trophy" },
    { id: "intlweekly", name: "每周活动", desc: "按活动地图推进，刷满自动换活动", icon: "calendar" },
    { id: "intlladder", name: "AI排位", desc: "组别循环冲级，可设达到组别停止", icon: "trend" },
    { id: "stud", name: "技巧工坊", desc: "批量买入 0GP 胚子或筛人练技巧", icon: "user" },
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

      <header className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
        <h1 className="text-2xl font-semibold leading-8">挂机概览</h1>
        <p className="text-sm" style={{ color: "var(--text-secondary)" }}>
          eFootball · PC 国际服
        </p>
      </header>

      {/* 一行 4 张统计卡：同一行 grid 等高（items-stretch）；数值固定行高、
          副标题单行截断——副标题再长也不撑高单张（原版 DashLabel 同款截断）。 */}
      <div className="mt-2 grid grid-cols-2 items-stretch gap-3 lg:grid-cols-4">
        <Card className="min-w-0 !px-4 !py-[14px]">
          <div
            className="flex items-center gap-2 truncate text-[27px] font-semibold leading-8 tracking-tight tabular-nums"
            style={{ color: botColor }}
          >
            {!botError && !recovering && bot?.running && !bot?.paused && typeof bot?.pause_pending !== "boolean" && !transition ? (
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
          <div className="flex h-8 items-center truncate text-[27px] font-semibold leading-8 tracking-tight tabular-nums">
            {stats ? stats.week_total_matches : !statsError ? <SkeletonLine width={48} height={24} /> : "—"}
          </div>
          <div
            className="mt-1 truncate text-xs leading-5"
            style={{ color: "var(--text-muted)" }}
            title={stats ? `近 ${statsDays} 天累计 ${formatDur(stats.week_total_minutes)}` : undefined}
          >
            {stats
              ? `近 ${statsDays} 天场次 · ${formatDur(stats.week_total_minutes)}`
              : `近 ${statsDays} 天场次`}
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
        <InlineNotice level="error">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="min-w-0 break-words">统计加载失败：{statsError}</span>
            <GhostButton small onClick={() => setStatsRetry((n) => n + 1)}>重试</GhostButton>
          </div>
        </InlineNotice>
      ) : null}
      {botError ? (
        <InlineNotice level="error">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="min-w-0 break-words">状态读取失败：{botError}</span>
            {onGoLogs ? <GhostButton small onClick={onGoLogs}>查看日志</GhostButton> : null}
          </div>
        </InlineNotice>
      ) : null}
      {bot?.warnings && bot.warnings.length > 0 ? (
        <InlineNotice level="warn">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="min-w-0 break-words">{bot.warnings.join("；")}</span>
            {onGoSettings ? <GhostButton small onClick={onGoSettings}>前往设置</GhostButton> : null}
          </div>
        </InlineNotice>
      ) : null}
      {showNotice ? (
        <div
          role={noticeLevel === "error" ? "alert" : "status"}
          className="rounded-xl px-3.5 py-2.5 text-xs"
          style={{
            border: `1px solid color-mix(in srgb, ${noticeAccent} 38%, var(--border))`,
            borderLeft: `3px solid ${noticeAccent}`,
            background: `color-mix(in srgb, ${noticeAccent} 10%, var(--card-glass))`,
          }}
        >
          <div className="flex items-center justify-between gap-3">
            <div className="flex min-w-0 flex-1 items-center gap-2">
              <span
                className="h-2 w-2 shrink-0 rounded-full"
                style={{ background: noticeAccent }}
                aria-hidden="true"
              />
              <span className="shrink-0 font-medium" style={{ color: "var(--text-primary)" }}>
                {lastErr ? "最近错误：" : "上次停止："}
              </span>
              <span
                className="min-w-0 truncate"
                style={{ color: "var(--text-secondary)" }}
                title={fullNoticeText}
              >
                {noticeSummary}
              </span>
            </div>
            <div className="flex shrink-0 items-center gap-1.5">
              {hasNoticeDetails ? (
                <button
                  type="button"
                  aria-expanded={noticeExpanded}
                  onClick={() => setNoticeExpanded((prev) => !prev)}
                  className="rounded-md px-2 py-1 text-xs font-medium transition-colors hover:bg-white/10"
                  style={{ color: "var(--text-secondary)" }}
                >
                  {noticeExpanded ? "收起 ▴" : "详情 ▾"}
                </button>
              ) : null}
              {onGoLogs ? <GhostButton small onClick={onGoLogs}>查看日志</GhostButton> : null}
              {lastErr && onGoSettings ? <GhostButton small onClick={onGoSettings}>前往设置</GhostButton> : null}
              <button
                type="button"
                aria-label="关闭提示"
                onClick={() => {
                  setDismissedNoticeKey(noticeKey);
                  setNoticeExpanded(false);
                }}
                className="flex h-6 w-6 items-center justify-center rounded-md text-sm leading-none transition-colors hover:bg-white/10"
                style={{ color: "var(--text-muted)" }}
              >
                ×
              </button>
            </div>
          </div>
          {noticeExpanded ? (
            <div
              className="mt-2 whitespace-pre-wrap break-words border-t pt-2 leading-5"
              style={{
                borderColor: `color-mix(in srgb, ${noticeAccent} 24%, var(--border))`,
                color: "var(--text-secondary)",
              }}
            >
              {fullNoticeText}
            </div>
          ) : null}
        </div>
      ) : null}

      {queueIssue && <QueueGoalDialog issue={queueIssue} onClose={() => setQueueIssue(null)}
        onGo={(target) => { setQueueIssue(null); onGoBot(target); }} />}

      {/* 2×2 统一网格：4 张卡直接做 grid 子项，同行等高、底边对齐
          （原版 MainWindow.xaml 同款：行高共享，左右上下严丝合缝齐平；
          最近事件卡 max-height 与模块卡绑定，超出的事件行内滚动）。 */}
      <div className="grid items-stretch gap-3 lg:grid-cols-2">
          {/* 快速开始 */}
          <Card className="min-w-0 lg:col-start-1 lg:row-start-1">
            {bot?.running && !botError ? (
              <div className="space-y-3">
                <SectionTitle bar={false}>{activeModeName || "当前任务"}</SectionTitle>
                <TaskProgress status={bot} />
                <GhostButton onClick={() => onGoBot(bot.active_scenario ?? undefined)}>查看挂机详情</GhostButton>
              </div>
            ) : (
              <>
                <SectionTitle bar={false}>快速开始</SectionTitle>
                {planState === "error" ? (
                  <GhostButton small onClick={() => { setPlanState("loading"); setPlanRetry(n => n + 1); }}>
                    未能读取任务设置，点击重试
                  </GhostButton>
                ) : checking ? <Muted>正在核对任务和进度…</Muted> : failed ? (
                  <div className="my-2 flex flex-wrap items-center gap-2" role="status">
                    <Muted>未能读取队列进度。重新开始可能清除原断点。</Muted>
                    <GhostButton small onClick={retry}>重新检查</GhostButton>
                  </div>
                ) : null}
                {hasQueueProgress && !botVisible && (
                  <div className="my-2 flex flex-wrap items-center gap-2">
                    {checkpoint?.resume_preview && <GhostButton disabled={actionBusy || rescueBusy} onClick={() => void onContinue(false, true)}>继续队列</GhostButton>}
                    <Muted>{resumeLabel(checkpoint)}{failed ? "" : "。重新开始会清除断点。"}</Muted>
                  </div>
                )}
                {resume && !checking && !botVisible && !rotationEnabled && !taskPlan && (
                  <div className="my-2 flex flex-wrap items-center gap-2">
                    <Muted>
                      上次异常中断 · {modules.find((m) => m.id === resume.scenario)?.display_name ?? resume.scenario}
                      {" "}已完成 {resume.completed}{resume.limits[0] > 0 ? "/" + resume.limits[0] : ""} 场
                      {resume.limits[1] > 0 && ("，关键场 " + resume.key + "/" + resume.limits[1])}
                    </Muted>
                    <GhostButton disabled={actionBusy || rescueBusy} onClick={() => void onContinue(true)}>
                      继续剩余场次
                    </GhostButton>
                    <Muted>仅恢复场次计数；直接开始新任务将清除断点。</Muted>
                  </div>
                )}
                <Muted>
                  {taskPlan ? `${rotationEnabled ? "每个账号" : "当前账号"} · ${taskOrderLabel(taskPlan) || "尚未选择任务"}`
                    : stats?.last_mode ? `上次：${lastModeName}`
                    : "暂无记录，默认从我的联赛开始"}
                </Muted>
                <div className="mt-3 flex flex-wrap items-center gap-2">
                  <AccentButton
                    disabled={actionBusy || rescueBusy || checking}
                    onClick={() => void onContinue()}
                  >
                    <span className="inline-flex items-center gap-1.5">
                      {!actionBusy && !(hasQueueProgress || failed) ? (
                        <svg width="11" height="11" viewBox="0 0 12 12" aria-hidden="true">
                          <path
                            d="M2.8,1.8 L10.2,6 L2.8,10.2 Z"
                            fill="currentColor"
                            stroke="currentColor"
                            strokeWidth="1"
                            strokeLinejoin="round"
                          />
                        </svg>
                      ) : null}
                      {actionBusy
                        ? "执行中…"
                        : hasQueueProgress || failed ? "重新开始队列"
                        : rotationEnabled ? "开始自动换号"
                        : taskPlan ? "开始任务队列"
                        : stats?.last_mode
                          ? `开始：${lastModeName}`
                          : "开始：我的联赛"}
                    </span>
                  </AccentButton>
                  <Dropdown
                    value={switchModule}
                    ariaLabel="切换模块"
                    onChange={(id) => {
                      setSwitchModule(id);
                      if (id) onGoBot(id === "stud" ? "stud" : id);
                    }}
                    className="rounded-lg px-2 py-2 text-sm"
                    options={[
                      { value: "", label: "切换模块…" },
                      ...modules
                        .filter((m) => m.id !== "intlstudbuy" && m.id !== "intlstud")
                        .map((m) => ({
                          value: m.id === "intlstudtrain" ? "stud" : m.id,
                          label: m.id === "intlstudtrain" ? "技巧工坊" : m.display_name,
                        })),
                    ]}
                  />
                  <GhostButton onClick={() => onGoBot(taskPlan ? "task-queue" : "prematch")}>{taskPlan ? "任务顺序" : "赛前设置"}</GhostButton>
                </div>
              </>
            )}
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
                <Dropdown
                  value={statsMode}
                  ariaLabel="按模式分段"
                  onChange={setStatsMode}
                  className="rounded-lg px-2 py-0.5 text-xs"
                  options={MODE_OPTIONS.map((o) => ({ value: o.id, label: o.label }))}
                />
              </div>
            </div>
            <div className="mt-2">
              {stats && stats.days.length === 0 ? (
                <Muted>该时段暂无比赛记录，完成比赛后会在这里显示趋势。</Muted>
              ) : stats ? (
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

          {/* 模块入口：我的联赛 / 周活动 / AI排位 / 种马培训 */}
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
                    <ModuleIcon icon={m.icon} size={18} />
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
                  <span key={d.key} title={d.title} className="flex items-center gap-1.5 text-sm">
                    <span
                      className="block h-2 w-2 rounded-full"
                      style={{ background: d.color }}
                    />
                    {d.label}{!d.ok && <span className="text-xs" style={{ color: d.textColor }}>{d.missingText}</span>}
                  </span>
                ))}
              </div>
            ) : (
              <Muted>
                {readyView.kind === "detecting"
                  ? "正在检测环境…"
                  : readyView.kind === "error"
                    ? "状态未知（获取失败）"
                    : "状态未知"}
              </Muted>
            )}
            <div
              role="status"
              className="mt-3 break-words rounded-xl px-3 py-2.5 text-sm"
              style={{
                background: readyAllOk
                  ? "color-mix(in srgb, var(--success) 14%, transparent)"
                  : "var(--side-left)",
                // 原版横幅边框：全部就绪绿、硬故障（捕获/OCR）红、其余琥珀。
                border: `1px solid ${readyAllOk ? "var(--success)" : envHard ? "var(--danger)" : "var(--warn)"}`,
                color: "var(--text-primary)",
              }}
            >
              {readyView.suggestion
                ? `${readyView.headline} · ${readyView.suggestion}`
                : readyView.headline}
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
                {recentRows.map((e) => {
                  const stamp = formatRecentTime(e.ts);
                  const [date, time] = stamp.includes(" ") ? stamp.split(" ") : ["", stamp];
                  return (
                  <div
                    key={e.key}
                    className="flex items-start gap-2 text-sm"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    <span
                      className="mt-1.5 block h-2 w-2 shrink-0 rounded-full"
                      style={{ background: levelDotColor(e.level) }}
                    />
                    <time dateTime={e.ts} title={e.ts} className="w-[4.25rem] shrink-0 pt-0.5 whitespace-nowrap text-xs tabular-nums"
                      style={{ color: "var(--text-muted)" }}>
                      <span className="block">{time}</span>
                      {date && <span className="block text-[10px]">{date}</span>}
                    </time>
                    <div className="min-w-0 flex-1 [overflow-wrap:anywhere]">
                      {e.tag && <span className="mr-1 font-medium" style={{ color: "var(--text-primary)" }}>{e.tag}</span>}
                      {e.message}
                      {e.count > 1 && <span className="ml-1 whitespace-nowrap text-xs" style={{ color: "var(--text-muted)" }}>×{e.count}</span>}
                    </div>
                  </div>
                  );
                })}
              </div>
            )}
          </Card>
      </div>
    </PageContainer>
  );
}
