import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { motion } from "framer-motion";
import { useMotion } from "../motion";
import type { DayStatPoint } from "../api";

/**
 * 首页 7 天曲线 —— 按 v1.1.5.11 / v1.2.0 定稿的纯曲线形态（只要曲线，
 * 不要柱状图残留），移植自 src/EfootballBot/MainWindow.DailyStats.cs：
 * - Fritsch–Carlson 单调三次样条（ComputeMonotoneTangents 原样移植）
 * - 绘图区边距：顶部 14（留准星胶囊/峰值呼吸空间）、底部 24（星期轴）、左右 12
 * - 面积三段渐变 + 光晕 + 2px 主线；0 场历史天不画圆点，今日配柔光外环
 * - 星期轴标签（今天高亮）；汇总行固定为周总计
 * - 智能准星胶囊：吸附最近数据点，峰值顶边自动避让到点左/右侧（PositionWeekCrosshairCapsule）
 * - 开场描绘 1000ms + 面积淡入（35% 处起，300ms），与 DESIGN.md 的 CubicEase EaseInOut 同缓动；
 *   减弱动态开时直接显示终态；准星是交互不是动画，门控开时照常可用
 */

const PLOT_TOP = 14;
const PLOT_BOTTOM_PAD = 24;
const PLOT_PAD_X = 12;
const CHART_H = 190;

export function formatDur(totalMinutes: number): string {
  const m = Math.max(0, Math.floor(totalMinutes));
  return m < 60 ? `${m}分` : `${Math.floor(m / 60)}h${String(m % 60).padStart(2, "0")}m`;
}

const WEEKDAY_CN = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];

function weekdayCn(dateStr: string): string {
  const d = new Date(`${dateStr}T00:00:00`);
  if (Number.isNaN(d.getTime())) return "";
  return WEEKDAY_CN[d.getDay()] ?? "";
}

function mmdd(dateStr: string): string {
  return dateStr.length >= 10 ? dateStr.slice(5, 10) : dateStr;
}

interface Pt {
  x: number;
  y: number;
}

/** Fritsch–Carlson 单调三次样条切线斜率（C# ComputeMonotoneTangents 原样移植）。 */
function computeMonotoneTangents(pts: Pt[]): number[] {
  const n = pts.length;
  const m = new Array<number>(n).fill(0);
  if (n < 2) return m;
  const d: number[] = [];
  for (let i = 0; i < n - 1; i++)
    d.push((pts[i + 1].y - pts[i].y) / Math.max(1e-6, pts[i + 1].x - pts[i].x));
  m[0] = d[0];
  m[n - 1] = d[n - 2];
  for (let i = 1; i < n - 1; i++)
    m[i] = d[i - 1] * d[i] <= 0 ? 0 : (2 * d[i - 1] * d[i]) / (d[i - 1] + d[i]);
  for (let i = 0; i < n - 1; i++) {
    if (Math.abs(d[i]) < 1e-6) {
      m[i] = 0;
      m[i + 1] = 0;
      continue;
    }
    const a = m[i] / d[i];
    const b = m[i + 1] / d[i];
    const s = a * a + b * b;
    if (s > 9) {
      const tau = 3.0 / Math.sqrt(s);
      m[i] = tau * a * d[i];
      m[i + 1] = tau * b * d[i];
    }
  }
  return m;
}

/** 样条路径 d（控制点夹紧到绘图区，与 C# DrawWeekLine 一致）。 */
function buildSplinePath(pts: Pt[], plotTop: number, baselineY: number): string {
  const tangents = computeMonotoneTangents(pts);
  const clampY = (y: number) => Math.min(Math.max(y, plotTop), baselineY);
  let d = `M ${pts[0].x.toFixed(2)} ${pts[0].y.toFixed(2)}`;
  for (let i = 0; i < pts.length - 1; i++) {
    const dx = pts[i + 1].x - pts[i].x;
    const c1x = pts[i].x + dx / 3;
    const c1y = clampY(pts[i].y + (tangents[i] * dx) / 3);
    const c2x = pts[i + 1].x - dx / 3;
    const c2y = clampY(pts[i + 1].y - (tangents[i + 1] * dx) / 3);
    d += ` C ${c1x.toFixed(2)} ${c1y.toFixed(2)}, ${c2x.toFixed(2)} ${c2y.toFixed(2)}, ${pts[i + 1].x.toFixed(2)} ${pts[i + 1].y.toFixed(2)}`;
  }
  return d;
}

export function WeekChart({
  days,
  weekTotalMatches,
  weekTotalMinutes,
}: {
  days: DayStatPoint[];
  weekTotalMatches: number;
  weekTotalMinutes: number;
}) {
  const { reduced } = useMotion();
  const containerRef = useRef<HTMLDivElement>(null);
  const capsuleRef = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  const [hoverIndex, setHoverIndex] = useState<number | null>(null);
  const [capsuleW, setCapsuleW] = useState(0);
  // 开场只播一次（窗口缩放重画不重播，与 C# 一致）。
  const [introDone, setIntroDone] = useState(false);
  const animateIntro = !reduced && !introDone;

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setWidth(el.clientWidth));
    ro.observe(el);
    setWidth(el.clientWidth);
    return () => ro.disconnect();
  }, []);

  const baselineY = CHART_H - PLOT_BOTTOM_PAD;
  const max = Math.max(1, ...days.map((d) => d.matches));

  const pts: Pt[] = useMemo(() => {
    if (width <= 0 || days.length === 0) return [];
    const spanW = Math.max(1, width - PLOT_PAD_X * 2);
    const denom = Math.max(1, days.length - 1);
    return days.map((d, i) => ({
      x: PLOT_PAD_X + (i * spanW) / denom,
      y:
        baselineY -
        ((baselineY - PLOT_TOP) * d.matches) / max,
    }));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [width, days, max, baselineY]);

  const lineD = useMemo(
    () => (pts.length >= 2 ? buildSplinePath(pts, PLOT_TOP, baselineY) : ""),
    [pts, baselineY],
  );
  const fillD = useMemo(() => {
    if (pts.length < 2) return "";
    return `${lineD} L ${pts[pts.length - 1].x.toFixed(2)} ${baselineY.toFixed(2)} L ${pts[0].x.toFixed(2)} ${baselineY.toFixed(2)} Z`;
  }, [lineD, pts, baselineY]);

  // 胶囊量宽后按 C# PositionWeekCrosshairCapsule 定位。
  useLayoutEffect(() => {
    if (hoverIndex !== null && capsuleRef.current) {
      setCapsuleW(capsuleRef.current.offsetWidth);
    }
  }, [hoverIndex, width, days]);

  const crosshair = useMemo(() => {
    if (hoverIndex === null || pts.length === 0 || hoverIndex >= pts.length)
      return null;
    const pt = pts[hoverIndex];
    const w = capsuleW || 140;
    let left: number;
    let top: number;
    if (pt.y >= 32) {
      left = Math.min(Math.max(pt.x - w / 2, 0), Math.max(0, width - w));
      top = pt.y - 30;
    } else {
      top = Math.max(0, pt.y - 11);
      left =
        pt.x - w - 12 >= 0
          ? pt.x - w - 12
          : Math.min(Math.max(0, width - w), pt.x + 12);
    }
    const day = days[hoverIndex];
    return {
      pt,
      left,
      top,
      text: `${mmdd(day.date)} ${weekdayCn(day.date)} · ${day.matches} 场 · ${formatDur(day.minutes)}`,
    };
  }, [hoverIndex, pts, capsuleW, width, days]);

  const onMove = (e: React.MouseEvent<HTMLDivElement>) => {
    if (pts.length === 0 || !containerRef.current) return;
    const rect = containerRef.current.getBoundingClientRect();
    const x = e.clientX - rect.left;
    let best = 0;
    let bestD = Number.MAX_VALUE;
    for (let i = 0; i < pts.length; i++) {
      const d = Math.abs(pts[i].x - x);
      if (d < bestD) {
        bestD = d;
        best = i;
      }
    }
    setHoverIndex(best);
  };

  const summary =
    weekTotalMatches === 0
      ? "暂无记录"
      : `共 ${weekTotalMatches} 场 · ${formatDur(weekTotalMinutes)}`;

  return (
    <div>
      <div
        ref={containerRef}
        className="relative w-full"
        style={{ height: CHART_H }}
        onMouseMove={onMove}
        onMouseLeave={() => setHoverIndex(null)}
      >
        {width > 0 && pts.length >= 2 && (
          <svg
            width={width}
            height={CHART_H}
            role="img"
            aria-label="近 7 天挂机曲线"
          >
            <defs>
              <linearGradient id="week-fill" x1="0" y1="0" x2="0" y2="1">
                <stop offset="0%" style={{ stopColor: "var(--accent)", stopOpacity: 0.18 }} />
                <stop offset="55%" style={{ stopColor: "var(--accent)", stopOpacity: 0.055 }} />
                <stop offset="100%" style={{ stopColor: "var(--accent)", stopOpacity: 0 }} />
              </linearGradient>
              <linearGradient id="week-line" x1="0" y1="0" x2="1" y2="0">
                <stop offset="0%" style={{ stopColor: "var(--accent)", stopOpacity: 0.72 }} />
                <stop offset="100%" style={{ stopColor: "var(--accent-glow)" }} />
              </linearGradient>
            </defs>

            {/* 50% 虚线参考线与底部基线 */}
            <line
              x1={pts[0].x}
              x2={pts[pts.length - 1].x}
              y1={Math.round((PLOT_TOP + baselineY) / 2) + 0.5}
              y2={Math.round((PLOT_TOP + baselineY) / 2) + 0.5}
              stroke="var(--border)"
              strokeWidth={1}
              strokeDasharray="3 4"
              opacity={0.45}
            />
            <line
              x1={pts[0].x}
              x2={pts[pts.length - 1].x}
              y1={Math.round(baselineY) + 0.5}
              y2={Math.round(baselineY) + 0.5}
              stroke="var(--border)"
              strokeWidth={1}
              opacity={0.75}
            />

            {/* 面积填充（开场 35% 处起淡入 300ms） */}
            <motion.path
              d={fillD}
              fill="url(#week-fill)"
              initial={{ opacity: animateIntro ? 0 : 1 }}
              animate={{ opacity: 1 }}
              transition={
                animateIntro
                  ? { delay: 0.35, duration: 0.3, ease: "easeInOut" }
                  : { duration: 0 }
              }
            />
            {/* 光晕 + 主线：描绘展开 1000ms */}
            <motion.path
              d={lineD}
              fill="none"
              stroke="var(--accent)"
              strokeWidth={4.5}
              strokeLinecap="round"
              strokeLinejoin="round"
              opacity={0.14}
              initial={{ pathLength: animateIntro ? 0 : 1 }}
              animate={{ pathLength: 1 }}
              transition={
                animateIntro
                  ? { duration: 1, ease: [0.65, 0, 0.35, 1] }
                  : { duration: 0 }
              }
            />
            <motion.path
              d={lineD}
              fill="none"
              stroke="url(#week-line)"
              strokeWidth={2}
              strokeLinecap="round"
              strokeLinejoin="round"
              initial={{ pathLength: animateIntro ? 0 : 1 }}
              animate={{ pathLength: 1 }}
              transition={
                animateIntro
                  ? { duration: 1, ease: [0.65, 0, 0.35, 1] }
                  : { duration: 0 }
              }
              onAnimationComplete={() => setIntroDone(true)}
            />

            {/* 数据点：0 场历史天不画，今日配柔光外环 */}
            {pts.map((pt, i) => {
              const hot = i === days.length - 1;
              const empty = days[i].matches === 0;
              if (!hot && empty) return null;
              const frac = days.length > 1 ? i / (days.length - 1) : 0;
              return (
                <g key={i}>
                  {hot && (
                    <motion.circle
                      cx={pt.x}
                      cy={pt.y}
                      r={7.5}
                      style={{ fill: "var(--accent)", opacity: 0.15, transformBox: "fill-box", transformOrigin: "center" }}
                      initial={{ scale: animateIntro ? 0 : 1 }}
                      animate={{ scale: 1 }}
                      transition={
                        animateIntro
                          ? { delay: frac, duration: 0.2, ease: "easeInOut" }
                          : { duration: 0 }
                      }
                    />
                  )}
                  <motion.circle
                    cx={pt.x}
                    cy={pt.y}
                    r={hot ? 3.5 : 2.6}
                    style={{
                      fill: hot
                        ? empty
                          ? "var(--accent)"
                          : "var(--accent-glow)"
                        : "var(--accent)",
                      stroke: hot ? "rgba(255,255,255,0.9)" : "rgba(16,16,20,0.69)",
                      strokeWidth: hot ? 1.5 : 1,
                      transformBox: "fill-box",
                      transformOrigin: "center",
                    }}
                    initial={{ scale: animateIntro ? 0 : 1 }}
                    animate={{ scale: 1 }}
                    transition={
                      animateIntro
                        ? { delay: frac, duration: 0.2, ease: "easeInOut" }
                        : { duration: 0 }
                    }
                  />
                </g>
              );
            })}

            {/* 星期轴标签（今天高亮） */}
            {pts.map((pt, i) => {
              const isToday = i === days.length - 1;
              const text = isToday ? "今天" : weekdayCn(days[i].date);
              return (
                <text
                  key={i}
                  x={pt.x}
                  y={baselineY + 18}
                  textAnchor="middle"
                  fontSize={10}
                  fontWeight={isToday ? 600 : 400}
                  fill="var(--text-muted)"
                  opacity={isToday ? 0.9 : 0.6}
                >
                  {text}
                </text>
              );
            })}

            {/* 准星：垂直虚线 + 发光圆点（开场进行中不出现） */}
            {crosshair && !animateIntro && (
              <g>
                <line
                  x1={crosshair.pt.x}
                  x2={crosshair.pt.x}
                  y1={PLOT_TOP}
                  y2={baselineY}
                  stroke="var(--accent-glow)"
                  strokeWidth={1}
                  strokeDasharray="3 3"
                  opacity={0.55}
                />
                <circle
                  cx={crosshair.pt.x}
                  cy={crosshair.pt.y}
                  r={8}
                  style={{ fill: "var(--accent)", opacity: 0.19 }}
                />
                <circle
                  cx={crosshair.pt.x}
                  cy={crosshair.pt.y}
                  r={4.5}
                  fill="#fff"
                  stroke="var(--accent-glow)"
                  strokeWidth={1.8}
                />
              </g>
            )}
          </svg>
        )}

        {/* 准星胶囊：深色底 + 白字，等宽数字感（开场进行中不出现） */}
        {crosshair && !animateIntro && (
          <div
            ref={capsuleRef}
            className="pointer-events-none absolute z-10 flex h-[22px] items-center whitespace-nowrap rounded-full px-2.5 text-[11px] font-semibold"
            style={{
              left: crosshair.left,
              top: crosshair.top,
              background: "rgba(18,18,26,0.95)",
              border: "1px solid rgba(255,255,255,0.22)",
              color: "#fff",
              fontVariantNumeric: "tabular-nums",
            }}
          >
            {crosshair.text}
          </div>
        )}
      </div>

      {/* 汇总行固定为周总计 */}
      <div
        className="mt-2 text-center text-sm"
        style={{ color: "var(--text-muted)" }}
      >
        {summary}
      </div>
    </div>
  );
}
