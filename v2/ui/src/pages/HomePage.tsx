import { useCallback, useEffect, useMemo, useState } from "react";
import {
  botStart,
  checkUpdate,
  friendlyInvokeError,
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
} from "../components/ui";
import { WeekChart, formatDur } from "../components/WeekChart";
import { formatLastAction } from "../actionLabels";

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
export default function HomePage({
  onGoBot,
  onGoUpdate,
}: {
  onGoBot: (moduleId?: string) => void;
  onGoUpdate: () => void;
}) {
  const [stats, setStats] = useState<DailyStats | null>(null);
  const [statsError, setStatsError] = useState<string | null>(null);
  // 状态来自共享 BotStatusProvider（全应用唯一的 1s 轮询），本页
  // 不再自己轮询 bot_status；“继续上次”的启动结果经 updateStatus
  // 并入共享态。
  const { status: bot, error: botError, updateStatus } = useBotStatus();
  const [ready, setReady] = useState<Readiness | null>(null);
  const [readyError, setReadyError] = useState<string | null>(null);
  const [readyBusy, setReadyBusy] = useState(false);
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const [modules, setModules] = useState<BotModule[]>([]);
  const [switchModule, setSwitchModule] = useState("");
  const [events, setEvents] = useState<LogEntry[]>([]);
  const [actionMsg, setActionMsg] = useState<string | null>(null);
  const [actionBusy, setActionBusy] = useState(false);
  // B8：事件流连上后用 bot-event（结构化），未连上时回退 get_logs 轮询。
  const { events: liveEvents, connected: eventsConnected } = useBotEvents();
  const recentRows = useMemo(
    () =>
      eventsConnected
        ? toRecentRows(liveEvents)
        : toRecentRows(events),
    [eventsConnected, liveEvents, events],
  );

  const loadStats = useCallback(async () => {
    try {
      const d = sanitizeStats(await getDailyStats());
      setStats((prev) => (sameDailyStats(prev, d) ? prev : d));
      setStatsError(null);
    } catch (err) {
      setStatsError(friendlyInvokeError(err));
    }
  }, []);

  const loadEvents = useCallback(async () => {
    try {
      const entries = await getLogs(50);
      const next = entries.filter(isNotable).slice(-8);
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
    if (eventsConnected) return;
    void loadEvents();
    const t = window.setInterval(loadEvents, 5000);
    return () => window.clearInterval(t);
  }, [loadEvents, eventsConnected]);

  // A8：新版本横幅只在检查到可用更新时出现；检查失败静默不展示。
  useEffect(() => {
    void checkUpdate()
      .then((r) => {
        if (r.available) setUpdate(r);
      })
      .catch(() => {
        /* 检查失败不展示横幅 */
      });
  }, []);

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
    if (!stats?.last_mode) return;
    setActionBusy(true);
    setActionMsg(null);
    try {
      const s = await botStart(stats.last_mode);
      updateStatus(s);
      setActionMsg(`已继续「${lastModeName}」`);
    } catch (err) {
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

  const botLabel = bot
    ? bot.paused
      ? "已暂停"
      : bot.running
        ? "运行中"
        : "就绪"
    : "就绪";
  const botSub = bot
    ? `挂机状态：${bot.paused ? "已暂停" : bot.running ? "运行中" : "待机中"}`
    : "挂机状态：待机中";

  const moduleRows: { id: string; name: string; desc: string }[] = [
    { id: "intl", name: "我的联赛", desc: "核对难度 → 开赛 → 满级自动换人" },
    { id: "intlweekly", name: "周活动", desc: "按活动地图推进，刷满自动换活动" },
  ];

  return (
    <PageContainer>
      {/* A8 新版本横幅（仅有可用更新时出现） */}
      {update ? (
        <Card>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <SectionTitle>发现新版本 {update.latest_version}</SectionTitle>
              <Muted>
                当前 {update.current_version} · 去更新页查看本次更新内容。
              </Muted>
            </div>
            <div className="flex gap-2">
              <AccentButton onClick={onGoUpdate}>查看更新</AccentButton>
              <GhostButton
                onClick={() =>
                  setActionMsg(
                    "更新安装待后续版本：自动下载 + 校验 + 安装 + 重启（apply_update）尚未落地，本波只做检查与更新日志浏览。",
                  )
                }
              >
                立即更新
              </GhostButton>
            </div>
          </div>
        </Card>
      ) : null}

      {/* 眉题 + 大标题 */}
      <div>
        <p className="flex items-center gap-2 text-sm font-medium">
          <span
            className="block h-2 w-2 rounded-full"
            style={{ background: "var(--text-primary)" }}
          />
          eFootball · PC · 国际服
        </p>
        <h1 className="mt-3 text-3xl font-bold leading-tight">
          把比赛跑完，剩下的交给它
        </h1>
        <p
          className="mt-2 text-sm leading-6"
          style={{ color: "var(--text-secondary)" }}
        >
          手柄模拟 + 后台挂机：我的联赛、周活动、AI 天梯、种马培训自动跑完，游戏窗口不用置顶。
        </p>
      </div>

      {/* 一行 4 张统计卡 */}
      <div className="grid grid-cols-2 gap-4 lg:grid-cols-4">
        <Card>
          <div className="text-2xl font-bold">{botLabel}</div>
          <div className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
            {botSub}
          </div>
        </Card>
        <Card>
          <div
            className="text-2xl font-bold"
            style={{ color: readyAllOk ? "var(--toggle)" : "var(--text-primary)" }}
          >
            {ready ? `${readyOk}/4` : "—/4"}
          </div>
          <div className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
            {ready
              ? `环境状态：${readyAllOk ? "全部就绪" : `就绪 ${readyOk}/4`}`
              : "环境状态：检测中…"}
          </div>
        </Card>
        <Card>
          <div className="text-2xl font-bold">{today ? today.matches : "—"}</div>
          <div className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
            今日完成场次
          </div>
        </Card>
        <Card>
          <div className="text-2xl font-bold">
            {today ? formatDur(today.minutes) : "—"}
          </div>
          <div className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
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
      {bot?.last_action ? (
        <p className="text-sm" style={{ color: "var(--text-secondary)" }}>
          最近动作：{formatLastAction(bot.last_action)}
        </p>
      ) : null}

      {/* 左右两列 */}
      <div className="grid items-start gap-4 lg:grid-cols-2">
        <div className="flex min-w-0 flex-col gap-4">
          {/* 快速开始 */}
          <Card>
            <SectionTitle>快速开始</SectionTitle>
            <Muted>
              {stats?.last_mode ? `上次：${lastModeName}` : "暂无记录，先选一个模块开始"}
            </Muted>
            <div className="mt-3 flex flex-wrap items-center gap-2">
              <AccentButton
                disabled={actionBusy || !stats?.last_mode}
                onClick={() => void onContinue()}
              >
                {actionBusy
                  ? "执行中…"
                  : stats?.last_mode
                    ? `▶ 开始：${lastModeName}`
                    : "▶ 开始"}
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
              className="mt-4 flex items-baseline justify-between gap-2 text-sm"
              style={{ color: "var(--text-secondary)" }}
            >
              <span className="font-medium" style={{ color: "var(--text-primary)" }}>
                近 7 天场次
              </span>
              <span>
                {stats
                  ? stats.week_total_matches === 0
                    ? "暂无记录"
                    : `共 ${stats.week_total_matches} 场 · ${formatDur(stats.week_total_minutes)}`
                  : "读取中…"}
              </span>
            </div>
            <div className="mt-2">
              {stats ? (
                <WeekChart
                  days={stats.days}
                  weekTotalMatches={stats.week_total_matches}
                  weekTotalMinutes={stats.week_total_minutes}
                  chrome={false}
                />
              ) : (
                <Muted>读取中…</Muted>
              )}
            </div>
          </Card>

          {/* 我的联赛 / 周活动入口 */}
          <Card>
            <div className="flex flex-col">
              {moduleRows.map((m) => (
                <button
                  key={m.id}
                  type="button"
                  onClick={() => onGoBot(m.id)}
                  className="flex items-center gap-3 border-b py-3 text-left outline-none last:border-b-0"
                  style={{ borderColor: "var(--border)" }}
                >
                  <span
                    className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg text-sm font-bold"
                    style={{
                      background: "var(--side-left)",
                      border: "1px solid var(--border)",
                    }}
                  >
                    {m.id === "intl" ? "冠" : "历"}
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
                  <span style={{ color: "var(--text-muted)" }}>›</span>
                </button>
              ))}
            </div>
          </Card>
        </div>

        <div className="flex min-w-0 flex-col gap-4">
          {/* 就绪检查 */}
          <Card>
            <SectionTitle>就绪检查</SectionTitle>
            {ready ? (
              <div className="mt-3 flex flex-wrap gap-3">
                {readyDots.map((d) => (
                  <span key={d.label} className="flex items-center gap-1.5 text-sm">
                    <span
                      className="block h-2 w-2 rounded-full"
                      style={{
                        background: d.ok ? "var(--toggle)" : "var(--danger)",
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
                border: `1px solid ${readyAllOk ? "var(--toggle)" : "var(--border)"}`,
                color: "var(--text-primary)",
              }}
            >
              {readyError ??
                (ready
                  ? readyAllOk
                    ? "环境就绪，可以开始挂机。"
                    : `就绪 ${readyOk}/4${ready.game_found ? "" : "：未找到游戏窗口"}。`
                  : "正在检测环境…")}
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
          <Card>
            <SectionTitle>最近事件</SectionTitle>
            {recentRows.length === 0 ? (
              <Muted>暂无事件</Muted>
            ) : (
              <div className="mt-3 flex flex-col gap-1.5">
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
      </div>
    </PageContainer>
  );
}
