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
  BotStatus,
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

function statusText(s: BotStatus): string {
  if (s.paused) return "已暂停";
  if (s.running) return "运行中";
  return "已停止";
}

function statusColor(s: BotStatus): string {
  if (s.paused) return "var(--accent-glow)";
  if (s.running) return "var(--toggle)";
  return "var(--text-muted)";
}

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

/** C3：后端目前恒填 0 的字段按未知显示为 —，不要显示成真实 0。 */
function unknownNum(v: number | undefined): string {
  return typeof v === "number" && v > 0 ? String(v) : "—";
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

const SHORTCUT_IDS = ["intl", "intlweekly", "intlladder", "intlstudbuy"];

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

  const shortcuts = SHORTCUT_IDS.map((id) =>
    modules.find((m) => m.id === id),
  ).filter((m): m is BotModule => m !== undefined);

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

  return (
    <PageContainer>
      {/* A8 新版本横幅 */}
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

      {/* B4 就绪检查横幅 */}
      <Card>
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <SectionTitle>就绪检查</SectionTitle>
            <Muted>
              {readyError ??
                (ready
                  ? readyAllOk
                    ? "四项全部就绪，可以开始挂机。"
                    : `就绪 ${readyOk}/4${ready.game_found ? "" : "：未找到游戏窗口"}。`
                  : "正在检测环境…")}
            </Muted>
          </div>
          {ready && !ready.game_found ? (
            <AccentButton onClick={() => void onQuickLaunch()} disabled={actionBusy}>
              {actionBusy ? "启动中…" : "快速打开游戏"}
            </AccentButton>
          ) : null}
        </div>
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
            {ready.schedule_summary ? (
              <span
                className="text-sm"
                style={{ color: "var(--text-secondary)" }}
              >
                作息：{ready.schedule_summary}
              </span>
            ) : null}
          </div>
        ) : null}
        {ready?.note ? (
          <p className="mt-2 text-xs" style={{ color: "var(--text-muted)" }}>
            {ready.note}
          </p>
        ) : null}
      </Card>

      {/* 引擎状态小卡片（B1 环境计数 + C3 满级/组别/实力评分） */}
      <Card>
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <SectionTitle>引擎状态</SectionTitle>
            {botError ? <Muted>{botError}</Muted> : null}
          </div>
          {bot ? (
            <span
              className="flex items-center gap-2 rounded-full px-3 py-1.5 text-sm font-semibold"
              style={{
                background: "var(--side-left)",
                color: statusColor(bot),
                border: "1px solid var(--border)",
              }}
            >
              <span
                className="block h-2 w-2 rounded-full"
                style={{ background: statusColor(bot) }}
              />
              {statusText(bot)}
              {bot.active_scenario ? ` · ${bot.active_scenario}` : ""}
            </span>
          ) : (
            <span className="text-sm" style={{ color: "var(--text-muted)" }}>
              {botError ?? "读取中…"}
            </span>
          )}
        </div>
        {bot && (
          <div className="mt-4 grid grid-cols-3 gap-3 text-center">
            <div>
              <div className="text-xl font-bold">{bot.matches_done}</div>
              <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
                已完成场次
              </div>
            </div>
            <div>
              <div className="text-xl font-bold">{bot.key_matches}</div>
              <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
                关键场
              </div>
            </div>
            <div>
              <div className="text-xl font-bold">{bot.skipped_matches}</div>
              <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
                已跳过
              </div>
            </div>
            <div>
              <div className="text-xl font-bold">{unknownNum(bot.maxed_count)}</div>
              <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
                满级球员
              </div>
            </div>
            <div>
              <div className="text-xl font-bold">{unknownNum(bot.division)}</div>
              <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
                天梯组别
              </div>
            </div>
            <div>
              <div className="text-xl font-bold">{unknownNum(bot.rating)}</div>
              <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
                实力评分
              </div>
            </div>
          </div>
        )}
        {ready ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            环境就绪 {readyOk}/4
            {ready.note ? ` · ${ready.note}` : ""}
          </p>
        ) : null}
        {bot?.warnings && bot.warnings.length > 0 ? (
          <p className="mt-1 text-sm" style={{ color: "var(--warn)" }}>
            {bot.warnings.join("；")}
          </p>
        ) : null}
        {bot && bot.last_action && (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            最近动作：{formatLastAction(bot.last_action)}
          </p>
        )}
        {bot?.last_error && (
          <p className="mt-1 text-sm" style={{ color: "var(--danger)" }}>
            最近错误：{bot.last_error}
          </p>
        )}
      </Card>

      {/* B2 上次模块卡 */}
      <Card>
        <SectionTitle>上次模块</SectionTitle>
        <Muted>
          {stats?.last_mode
            ? `上次：${lastModeName}`
            : "暂无记录，先选一个模块开始"}
        </Muted>
        <div className="mt-3 flex flex-wrap items-center gap-2">
          <AccentButton
            disabled={actionBusy || !stats?.last_mode}
            onClick={() => void onContinue()}
          >
            {actionBusy ? "执行中…" : "继续上次配置"}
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
          <GhostButton onClick={() => onGoBot()}>赛前设置</GhostButton>
        </div>
        {actionMsg ? (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            {actionMsg}
          </p>
        ) : null}
      </Card>

      {/* 今日统计 */}
      <Card>
        <SectionTitle>今日</SectionTitle>
        {statsError && !stats ? (
          <Muted>{statsError}</Muted>
        ) : today ? (
          <div className="mt-4 grid grid-cols-3 gap-3 text-center">
            <div>
              <div className="text-xl font-bold">{today.matches}</div>
              <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
                场次
              </div>
            </div>
            <div>
              <div className="text-xl font-bold">{today.key_matches}</div>
              <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
                关键场
              </div>
            </div>
            <div>
              <div className="text-xl font-bold">{formatDur(today.minutes)}</div>
              <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
                运行时间
              </div>
            </div>
          </div>
        ) : (
          <Muted>今日暂无数据</Muted>
        )}
      </Card>

      {/* 挂机曲线（B1：周期切换 / 模式分段 / 缩放） */}
      <Card>
        <SectionTitle>挂机曲线</SectionTitle>
        {statsError && !stats ? (
          <Muted>{statsError}</Muted>
        ) : stats ? (
          <div className="mt-3">
            <WeekChart
              days={stats.days}
              weekTotalMatches={stats.week_total_matches}
              weekTotalMinutes={stats.week_total_minutes}
            />
          </div>
        ) : (
          <Muted>读取中…</Muted>
        )}
      </Card>

      {/* B5 模块快捷卡 */}
      {shortcuts.length > 0 ? (
        <Card>
          <SectionTitle>模块快捷入口</SectionTitle>
          <div className="mt-3 flex flex-col gap-2">
            {shortcuts.map((m) => (
              <button
                key={m.id}
                type="button"
                onClick={() => onGoBot(m.id)}
                className="rounded-xl p-3 text-left outline-none"
                style={{
                  background: "var(--side-left)",
                  border: "1px solid var(--border)",
                  color: "var(--text-primary)",
                }}
              >
                <span className="text-sm font-semibold">{m.display_name}</span>
                <span
                  className="mt-1 block text-xs"
                  style={{ color: "var(--text-secondary)" }}
                >
                  {m.summary}
                </span>
              </button>
            ))}
          </div>
        </Card>
      ) : null}

      {/* B6 最近事件 */}
      <Card>
        <SectionTitle>最近事件</SectionTitle>
        <Muted>
          {eventsConnected
            ? "结构化事件流（bot-event，去重后最多 8 行）"
            : "事件流未连接：暂用日志文本过滤（后端 bot-event 落地后自动切换）"}
        </Muted>
        {recentRows.length === 0 ? (
          <Muted>暂无关键事件</Muted>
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
                {e.kind ? (
                  <span
                    className="shrink-0 rounded-full px-2 py-0.5 text-xs"
                    style={{
                      background: "var(--side-left)",
                      border: "1px solid var(--border)",
                      color: "var(--text-secondary)",
                    }}
                  >
                    {e.kind}
                  </span>
                ) : null}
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
    </PageContainer>
  );
}
