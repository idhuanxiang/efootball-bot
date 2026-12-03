import { useCallback, useEffect, useState } from "react";
import {
  botStatus,
  friendlyInvokeError,
  getDailyStats,
} from "../api";
import type { BotStatus, DailyStats } from "../api";
import { Card, Muted, PageContainer, SectionTitle } from "../components/ui";
import { WeekChart, formatDur } from "../components/WeekChart";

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

export default function HomePage() {
  const [stats, setStats] = useState<DailyStats | null>(null);
  const [statsError, setStatsError] = useState<string | null>(null);
  const [bot, setBot] = useState<BotStatus | null>(null);
  const [botError, setBotError] = useState<string | null>(null);

  const loadStats = useCallback(async () => {
    try {
      const d = await getDailyStats();
      setStats(d);
      setStatsError(null);
    } catch (err) {
      setStatsError(friendlyInvokeError(err));
    }
  }, []);

  const loadBot = useCallback(async () => {
    try {
      const s = await botStatus();
      setBot(s);
      setBotError(null);
    } catch (err) {
      setBotError(friendlyInvokeError(err));
    }
  }, []);

  useEffect(() => {
    void loadStats();
    const t = window.setInterval(loadStats, 5000);
    return () => window.clearInterval(t);
  }, [loadStats]);

  useEffect(() => {
    void loadBot();
    const t = window.setInterval(loadBot, 1000);
    return () => window.clearInterval(t);
  }, [loadBot]);

  const today =
    stats && stats.days.length > 0 ? stats.days[stats.days.length - 1] : null;

  return (
    <PageContainer>
      {/* 引擎状态小卡片 */}
      <Card>
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <SectionTitle>引擎状态</SectionTitle>
            <Muted>
              {botError ?? "bot_status 每秒轮询"}
            </Muted>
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
          </div>
        )}
        {bot?.last_action && (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            最近动作：{bot.last_action}
          </p>
        )}
        {bot?.last_error && (
          <p className="mt-1 text-sm" style={{ color: "#f87171" }}>
            最近错误：{bot.last_error}
          </p>
        )}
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
        {stats && (
          <p className="mt-3 text-sm" style={{ color: "var(--text-secondary)" }}>
            上次：
            {stats.last_mode
              ? stats.last_mode
              : "暂无记录，先选一个模块开始"}
          </p>
        )}
      </Card>

      {/* 近 7 天曲线 */}
      <Card>
        <SectionTitle>近 7 天</SectionTitle>
        {statsError && !stats ? (
          <Muted>{statsError}</Muted>
        ) : stats ? (
          <div className="mt-2">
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
    </PageContainer>
  );
}
