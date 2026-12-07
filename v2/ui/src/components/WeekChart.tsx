import { memo, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { motion } from "framer-motion";
import { useMotion } from "../motion";
import type { DayStatPoint } from "../api";

/**
 * 首页曲线 —— 按 v1.1.5.11 / v1.2.0 定稿的纯曲线形态（只要曲线，
 * 不要柱状图残留），移植自 src/EfootballBot/MainWindow.DailyStats.cs：
 * - Fritsch–Carlson 单调三次样条（ComputeMonotoneTangents 原样移植）
 * - 绘图区边距：顶部 14（留准星胶囊/峰值呼吸空间）、底部 24（星期轴）、左右 12
 * - 面积三段渐变 + 光晕 + 2px 主线；0 场历史天不画圆点，今日配柔光外环
 * - 星期轴标签（今天高亮）；智能准星胶囊：吸附最近数据点，峰值顶边自动避让
 * - 开场描绘 1000ms + 面积淡入（35% 处起，300ms），与 DESIGN.md 的 CubicEase EaseInOut 同缓动；
 *   减弱动态开时直接显示终态；准星是交互不是动画，门控开时照常可用
 *
 * B1（第四波）：滚轮缩放 / 拖动平移 / 双击重置 + 周期切换（3 天 / 7 天）
 *   + 按模式分段（下拉）。后端 get_daily_stats 已接 days/mode 参数
 *  （DailyStatsStore 按模式分桶）：调用方（首页）按当前选择取数后把
 *   已过滤的日序列传进来；chrome 工具条的切换经 onSelectionChange
 *   回调给调用方取数，组件内不再自己按模式切数据。
 * B3（第四波）：入场 walking dot 与主线共用同一条 cubic-bezier
 *   [0.65,0,0.35,1]（此前圆点用 smoothstep 近似，与主线错位）；
 *   逐帧更新改 ref 直写 DOM（此前每帧 setState 重渲染整图）；
 *   收尾当帧即隐藏圆点与气泡（此前等 onAnimationComplete 才消失，
 *   留一帧残影）。
 */

const PLOT_TOP = 14;
const PLOT_BOTTOM_PAD = 24;
const PLOT_PAD_X = 12;
const CHART_H = 110; // 原版 WeekLineGrid Height=110
/** B1：缩放窗口最小跨度（天数索引），小于 1 天无法定位。 */
const MIN_SPAN = 1;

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

/**
 * B3：与 CSS / Framer Motion 同款 cubic-bezier 求值（与主线
 * `ease: [0.65, 0, 0.35, 1]` 逐帧同一缓动，不再用 smoothstep 近似）。
 * 标准实现：牛顿迭代求 x 对应的 t，再算 y；牛顿不收敛时二分兜底。
 */
function cubicBezierEasing(x1: number, y1: number, x2: number, y2: number) {
  const cx = 3 * x1;
  const bx = 3 * (x2 - x1) - cx;
  const ax = 1 - cx - bx;
  const cy = 3 * y1;
  const by = 3 * (y2 - y1) - cy;
  const ay = 1 - cy - by;
  const sampleX = (t: number) => ((ax * t + bx) * t + cx) * t;
  const sampleY = (t: number) => ((ay * t + by) * t + cy) * t;
  const sampleDX = (t: number) => (3 * ax * t + 2 * bx) * t + cx;
  return (x: number): number => {
    if (x <= 0) return 0;
    if (x >= 1) return 1;
    let t = x;
    for (let i = 0; i < 8; i++) {
      const err = sampleX(t) - x;
      if (Math.abs(err) < 1e-6) return sampleY(t);
      const d = sampleDX(t);
      if (Math.abs(d) < 1e-6) break;
      t -= err / d;
    }
    let lo = 0;
    let hi = 1;
    t = x;
    while (lo < hi) {
      const err = sampleX(t) - x;
      if (Math.abs(err) < 1e-6) return sampleY(t);
      if (err > 0) hi = t;
      else lo = t;
      t = (lo + hi) / 2;
      if (hi - lo < 1e-6) break;
    }
    return sampleY(t);
  };
}

const EASE_INTRO = cubicBezierEasing(0.65, 0, 0.35, 1);

export type Period = 3 | 7 | 30;
export type ModeId =
  | "all"
  | "intl"
  | "intlweekly"
  | "intlladder"
  | "intlstudbuy"
  | "intlstudtrain";

export const MODE_OPTIONS: { id: ModeId; label: string }[] = [
  { id: "all", label: "全部模式" },
  { id: "intl", label: "我的联赛" },
  { id: "intlweekly", label: "周活动" },
  { id: "intlladder", label: "AI天梯" },
  { id: "intlstudbuy", label: "种马购买" },
  { id: "intlstudtrain", label: "种马培训" },
];

export const WeekChart = memo(function WeekChart({
  days,
  weekTotalMatches,
  weekTotalMinutes,
  /**
   * B1：受控的周期 / 模式（首页传入，与取数参数一致；不传时用组件内
   * 部状态，chrome 工具条自行切换）。`days` 是调用方按当前选择取回
   * 的已过滤日序列——组件不再按模式切数据。
   */
  period: periodProp,
  mode: modeProp,
  /** chrome 工具条切换时通知调用方取数（不传时只改内部状态）。 */
  onSelectionChange,
  /**
   * chrome=false：首页原版形态——只要曲线 + 星期轴，不画周期/模式/缩放
   * 工具条与底部汇总行（汇总由首页自己画在曲线上方）。
   */
  chrome = true,
}: {
  days: DayStatPoint[];
  weekTotalMatches: number;
  weekTotalMinutes: number;
  period?: Period;
  mode?: ModeId;
  onSelectionChange?: (period: Period, mode: ModeId) => void;
  chrome?: boolean;
}) {
  const { reduced } = useMotion();
  const chartId = `week-${useId().replace(/[^a-zA-Z0-9_-]/g, "")}`;
  const fillId = `${chartId}-fill`;
  const lineId = `${chartId}-line`;
  const containerRef = useRef<HTMLDivElement>(null);
  const capsuleRef = useRef<HTMLDivElement>(null);
  const linePathRef = useRef<SVGPathElement>(null);
  // B3：入场圆点与气泡全部经 ref 直写 DOM，不走 React state。
  const introDotRef = useRef<SVGGElement>(null);
  const introHaloRef = useRef<SVGCircleElement>(null);
  const introCoreRef = useRef<SVGCircleElement>(null);
  const introBubbleRef = useRef<HTMLDivElement>(null);
  const introBubbleTextRef = useRef<HTMLSpanElement>(null);
  const introBubbleWRef = useRef(150);
  const [width, setWidth] = useState(0);
  const [hoverIndex, setHoverIndex] = useState<number | null>(null);
  const [capsuleW, setCapsuleW] = useState(0);
  // 开场只播一次（窗口缩放重画不重播，与 C# 一致）。
  const [introDone, setIntroDone] = useState(false);
  // B1：周期 / 模式 / 缩放窗口（[start, end] 为天数索引浮点；null = 全量）。
  // 受控时以 props 为准（首页取数参数），内部状态只作 chrome 工具条的回退。
  const [periodInner, setPeriodInner] = useState<Period>(7);
  const [modeInner, setModeInner] = useState<ModeId>("all");
  const period = periodProp ?? periodInner;
  const mode = modeProp ?? modeInner;
  const selectPeriod = (p: Period) => {
    setPeriodInner(p);
    onSelectionChange?.(p, mode);
  };
  const selectMode = (m: ModeId) => {
    setModeInner(m);
    onSelectionChange?.(period, m);
  };
  const [view, setView] = useState<{ start: number; end: number } | null>(null);
  const dragRef = useRef<{
    x: number;
    start: number;
    span: number;
    moved: boolean;
  } | null>(null);

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setWidth(el.clientWidth));
    ro.observe(el);
    setWidth(el.clientWidth);
    return () => ro.disconnect();
  }, []);

  const baselineY = CHART_H - PLOT_BOTTOM_PAD;
  // F1 防御：matches 非有限数（NaN/undefined）先归零，否则 max 会是 NaN，
  // y 坐标全 NaN，整条 SVG 消失。
  const safeDaysAll = useMemo(
    () =>
      days.map((d) => ({
        ...d,
        matches:
          typeof d.matches === "number" && Number.isFinite(d.matches)
            ? Math.max(0, d.matches)
            : 0,
      })),
    [days],
  );

  /**
   * B1 数据口径：`days` 是调用方按当前周期/模式取回的已过滤日序列
   * （首页调 get_daily_stats(days, mode)），组件只负责画；周期 3 天
   * 时截后 3 天（chrome 工具条的 3 天档），其余周期直接画全量。
   * 模式分桶只在跑 v2 期间累积——旧文件/跑 v1 后 Modes 为空，某模式
   * 选后全零是真实无数据，不是取数失败，不编造。
   */
  const safeDays = useMemo(
    () => (period === 3 ? safeDaysAll.slice(-3) : safeDaysAll),
    [period, safeDaysAll],
  );
  const max = Math.max(1, ...safeDays.map((d) => d.matches));
  // 全零不抬高数据：在零刻度画一条清楚的虚线，不伪造趋势。
  const allZero = safeDays.length > 0 && safeDays.every((d) => d.matches === 0);
  const animateIntro = !reduced && !introDone && !allZero;

  const count = safeDays.length;
  const viewStart = view?.start ?? 0;
  const viewEnd = view?.end ?? Math.max(0, count - 1);
  const zoomed = view !== null && viewEnd - viewStart < count - 1 - 1e-6;

  // 周期 / 模式 / 天数变化时缩放窗口失效，回到全量。
  useEffect(() => {
    setView(null);
    setHoverIndex(null);
  }, [period, mode, count]);

  const pts: Pt[] = useMemo(() => {
    if (width <= 0 || safeDays.length === 0) return [];
    const spanW = Math.max(1, width - PLOT_PAD_X * 2);
    const span = Math.max(1e-6, viewEnd - viewStart);
    return safeDays.map((d, i) => ({
      x: PLOT_PAD_X + ((i - viewStart) * spanW) / span,
      y:
        baselineY -
        ((baselineY - PLOT_TOP) * (d.matches / max)),
    }));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [width, safeDays, max, baselineY, viewStart, viewEnd]);

  const lineD = useMemo(
    () => (pts.length >= 2 ? buildSplinePath(pts, PLOT_TOP, baselineY) : ""),
    [pts, baselineY],
  );
  const fillD = useMemo(() => {
    if (pts.length < 2) return "";
    return `${lineD} L ${pts[pts.length - 1].x.toFixed(2)} ${baselineY.toFixed(2)} L ${pts[0].x.toFixed(2)} ${baselineY.toFixed(2)} Z`;
  }, [lineD, pts, baselineY]);

  // B1：滚轮缩放（以光标为中心）+ 拖动平移。滚轮用原生监听
  // { passive: false } 才能 preventDefault，避免缩放时页面跟着滚动。
  useEffect(() => {
    const el = containerRef.current;
    if (!el || count < 2) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const rect = el.getBoundingClientRect();
      const frac = Math.min(
        1,
        Math.max(0, (e.clientX - rect.left) / Math.max(1, rect.width)),
      );
      const factor = e.deltaY < 0 ? 0.8 : 1.25;
      setView((v) => {
        const s = v?.start ?? 0;
        const en = v?.end ?? count - 1;
        const span = Math.min(
          count - 1,
          Math.max(MIN_SPAN, (en - s) * factor),
        );
        const center = s + frac * (en - s);
        const ns = Math.min(
          Math.max(0, center - frac * span),
          Math.max(0, count - 1 - span),
        );
        // 已到全量且还要缩小：回到全量视图。
        if (span >= count - 1 - 1e-6 && factor > 1) return null;
        return { start: ns, end: ns + span };
      });
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [count]);

  const resetView = () => setView(null);

  const onPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    dragRef.current = {
      x: e.clientX,
      start: viewStart,
      span: viewEnd - viewStart,
      moved: false,
    };
    containerRef.current?.setPointerCapture(e.pointerId);
  };

  const onPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (!drag || !containerRef.current) return;
    const rect = containerRef.current.getBoundingClientRect();
    const dxIndex =
      ((e.clientX - drag.x) / Math.max(1, rect.width)) * (count - 1);
    if (Math.abs(e.clientX - drag.x) > 2) drag.moved = true;
    if (!drag.moved) return;
    const maxStart = Math.max(0, count - 1 - drag.span);
    const ns = Math.min(Math.max(0, drag.start - dxIndex), maxStart);
    setView({ start: ns, end: ns + drag.span });
  };

  const onPointerUp = () => {
    dragRef.current = null;
  };

  /**
   * B3 入场 walking dot：与主线 1000ms 描绘同速、同一条 cubic-bezier
   * [0.65,0,0.35,1] 求 eased 进度，用 SVG 路径实测长度取点。
   * 逐帧只写 DOM（圆点 cx/cy、气泡 left/top/textContent），不经过
   * React state；p>=1 当帧即隐藏圆点与气泡并置 introDone，不留残影。
   */
  useEffect(() => {
    if (!animateIntro || pts.length < 2) return;
    const path = linePathRef.current;
    if (!path) return;
    let raf = 0;
    let start = -1;
    let lastDay = -1;
    const total = path.getTotalLength();
    const hideIntro = () => {
      if (introDotRef.current)
        introDotRef.current.style.display = "none";
      if (introBubbleRef.current)
        introBubbleRef.current.style.display = "none";
    };
    const tick = (t: number) => {
      if (start < 0) start = t;
      const p = Math.min(1, (t - start) / 1000);
      const eased = EASE_INTRO(p);
      const pt = path.getPointAtLength(eased * total);
      let best = 0;
      let bestD = Number.MAX_VALUE;
      for (let i = 0; i < pts.length; i++) {
        const d = Math.abs(pts[i].x - pt.x);
        if (d < bestD) {
          bestD = d;
          best = i;
        }
      }
      if (introDotRef.current)
        introDotRef.current.style.display = "";
      introHaloRef.current?.setAttribute("cx", String(pt.x));
      introHaloRef.current?.setAttribute("cy", String(pt.y));
      introCoreRef.current?.setAttribute("cx", String(pt.x));
      introCoreRef.current?.setAttribute("cy", String(pt.y));
      const day = safeDays[best];
      if (day && introBubbleRef.current && introBubbleTextRef.current) {
        // 先显示再量宽：display:none 时 offsetWidth 恒为 0。
        introBubbleRef.current.style.display = "flex";
        if (best !== lastDay) {
          lastDay = best;
          introBubbleTextRef.current.textContent = `${mmdd(day.date)} ${weekdayCn(day.date)} · ${day.matches} 场 · ${formatDur(day.minutes)}`;
          introBubbleWRef.current =
            introBubbleRef.current.offsetWidth || 150;
        }
        const w = introBubbleWRef.current;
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
        introBubbleRef.current.style.left = `${left}px`;
        introBubbleRef.current.style.top = `${top}px`;
      }
      if (p < 1) {
        raf = requestAnimationFrame(tick);
      } else {
        // 收尾当帧即隐藏，不等 onAnimationComplete，不留一帧残影。
        hideIntro();
        setIntroDone(true);
      }
    };
    raf = requestAnimationFrame(tick);
    return () => {
      cancelAnimationFrame(raf);
      hideIntro();
    };
  }, [animateIntro, lineD, pts, safeDays, width]);

  // 胶囊量宽后按 C# PositionWeekCrosshairCapsule 定位。
  useLayoutEffect(() => {
    if (hoverIndex !== null && capsuleRef.current) {
      setCapsuleW(capsuleRef.current.offsetWidth);
    }
  }, [hoverIndex, width, safeDays]);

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
    const day = safeDays[hoverIndex];
    return {
      pt,
      left,
      top,
      text: `${mmdd(day.date)} ${weekdayCn(day.date)} · ${day.matches} 场 · ${formatDur(day.minutes)}`,
    };
  }, [hoverIndex, pts, capsuleW, width, safeDays]);

  const pickFromClientX = (clientX: number): number | null => {
    if (pts.length === 0 || !containerRef.current) return null;
    const rect = containerRef.current.getBoundingClientRect();
    const x = clientX - rect.left;
    const spanW = Math.max(1, rect.width - PLOT_PAD_X * 2);
    const fracIndex =
      viewStart + ((x - PLOT_PAD_X) / spanW) * (viewEnd - viewStart);
    return Math.min(
      pts.length - 1,
      Math.max(0, Math.round(fracIndex)),
    );
  };

  // 准星跟随：mousemove 高频触发，setHoverIndex 每帧最多一次
  //（否则每移一像素就全图重渲染一次，还附带量一次胶囊宽）。
  const hoverRafRef = useRef(0);
  const hoverXRef = useRef(0);

  useEffect(
    () => () => {
      if (hoverRafRef.current) cancelAnimationFrame(hoverRafRef.current);
    },
    [],
  );

  const onMove = (e: React.MouseEvent<HTMLDivElement>) => {
    hoverXRef.current = e.clientX;
    if (hoverRafRef.current) return;
    hoverRafRef.current = requestAnimationFrame(() => {
      hoverRafRef.current = 0;
      const idx = pickFromClientX(hoverXRef.current);
      if (idx !== null) setHoverIndex(idx);
    });
  };

  const onTouchMove = (e: React.TouchEvent<HTMLDivElement>) => {
    const t = e.touches[0];
    if (!t) return;
    const idx = pickFromClientX(t.clientX);
    if (idx !== null) setHoverIndex(idx);
  };

  const onKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      e.preventDefault();
      setHoverIndex((prev) => {
        const cur = prev ?? pts.length - 1;
        const next =
          e.key === "ArrowLeft"
            ? Math.max(0, cur - 1)
            : Math.min(pts.length - 1, cur + 1);
        return next;
      });
    } else if (e.key === "+" || e.key === "=") {
      e.preventDefault();
      setView((v) => {
        const s = v?.start ?? 0;
        const en = v?.end ?? count - 1;
        const span = Math.max(MIN_SPAN, (en - s) * 0.8);
        const center = (s + en) / 2;
        const ns = Math.min(
          Math.max(0, center - span / 2),
          Math.max(0, count - 1 - span),
        );
        return { start: ns, end: ns + span };
      });
    } else if (e.key === "-") {
      e.preventDefault();
      setView((v) => {
        const s = v?.start ?? 0;
        const en = v?.end ?? count - 1;
        const span = Math.min(count - 1, (en - s) * 1.25);
        if (span >= count - 1 - 1e-6) return null;
        const center = (s + en) / 2;
        const ns = Math.min(
          Math.max(0, center - span / 2),
          Math.max(0, count - 1 - span),
        );
        return { start: ns, end: ns + span };
      });
    } else if (e.key === "0") {
      e.preventDefault();
      resetView();
    }
  };

  // 汇总行：7 天全量时用后端周总计（与此前一致）；3 天 / 30 天 / 分模式
  // 时按当前展示的天数现算，不拿周总计冒充。
  const shownMatches = safeDays.reduce((a, d) => a + d.matches, 0);
  const shownMinutes = safeDays.reduce((a, d) => a + d.minutes, 0);
  const summary =
    period === 7 && mode === "all"
      ? weekTotalMatches === 0
        ? "暂无记录"
        : `共 ${weekTotalMatches} 场 · ${formatDur(weekTotalMinutes)}`
      : shownMatches === 0
        ? "暂无记录"
        : `共 ${shownMatches} 场 · ${formatDur(shownMinutes)}`;

  const periodLabel = period === 3 ? "近 3 天" : period === 30 ? "近 30 天" : "近 7 天";

  return (
    <div>
      {/* B1 工具条：周期切换 / 模式分段 / 缩放（首页精简形态下隐藏） */}
      {chrome ? (
      <div className="mb-2 flex flex-wrap items-center gap-2 text-sm">
        <div
          className="flex overflow-hidden rounded-lg"
          style={{ border: "1px solid var(--border)" }}
          role="group"
          aria-label="周期切换"
        >
          {([3, 7, 30] as Period[]).map((p) => {
            const active = period === p;
            return (
              <button
                key={p}
                type="button"
                onClick={() => selectPeriod(p)}
                aria-pressed={active}
                className="px-2.5 py-1 outline-none"
                style={{
                  background: active ? "var(--accent)" : "transparent",
                  color: active
                    ? "var(--on-accent)"
                    : "var(--text-primary)",
                }}
              >
                {p}天
              </button>
            );
          })}
        </div>
        <select
          value={mode}
          aria-label="按模式分段"
          onChange={(e) => selectMode(e.target.value as ModeId)}
          className="rounded-lg px-2 py-1 text-sm outline-none"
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
        <span className="ml-auto flex items-center gap-1">
          <button
            type="button"
            onClick={() =>
              setView((v) => {
                const s = v?.start ?? 0;
                const en = v?.end ?? count - 1;
                const span = Math.max(MIN_SPAN, (en - s) * 0.8);
                const center = (s + en) / 2;
                const ns = Math.min(
                  Math.max(0, center - span / 2),
                  Math.max(0, count - 1 - span),
                );
                return { start: ns, end: ns + span };
              })
            }
            aria-label="放大"
            title="放大（滚轮上滑也可）"
            className="rounded-lg px-2 py-1 outline-none"
            style={{
              background: "var(--side-left)",
              border: "1px solid var(--border)",
            }}
          >
            ＋
          </button>
          <button
            type="button"
            onClick={() => {
              setView((v) => {
                const s = v?.start ?? 0;
                const en = v?.end ?? count - 1;
                const span = Math.min(count - 1, (en - s) * 1.25);
                if (span >= count - 1 - 1e-6) return null;
                const center = (s + en) / 2;
                const ns = Math.min(
                  Math.max(0, center - span / 2),
                  Math.max(0, count - 1 - span),
                );
                return { start: ns, end: ns + span };
              });
            }}
            aria-label="缩小"
            title="缩小（滚轮下滑也可）"
            className="rounded-lg px-2 py-1 outline-none"
            style={{
              background: "var(--side-left)",
              border: "1px solid var(--border)",
            }}
          >
            －
          </button>
          <button
            type="button"
            onClick={resetView}
            disabled={!zoomed}
            aria-label="重置缩放"
            title="重置缩放（双击图表也可）"
            className="rounded-lg px-2 py-1 outline-none disabled:opacity-50"
            style={{
              background: "var(--side-left)",
              border: "1px solid var(--border)",
            }}
          >
            重置
          </button>
        </span>
      </div>
      ) : null}

      <div
        ref={containerRef}
        className="relative w-full"
        style={{ height: CHART_H, touchAction: "pan-y", cursor: zoomed ? "grab" : "default" }}
        onMouseMove={onMove}
        onMouseLeave={() => setHoverIndex(null)}
        onTouchMove={onTouchMove}
        onTouchEnd={() => setHoverIndex(null)}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={onPointerUp}
        onDoubleClick={resetView}
        tabIndex={0}
        role="img"
        aria-label={`${periodLabel}挂机曲线：左右键移动准星，加减号缩放，0 重置，滚轮缩放，拖动平移`}
        onKeyDown={onKeyDown}
      >
        {width > 0 && pts.length >= 2 && (
          <svg
            width={width}
            height={CHART_H}
            role="img"
            aria-label={`${periodLabel}挂机曲线`}
            style={{ overflow: "hidden", display: "block" }}
          >
            <defs>
              {/* 用绘图区坐标而不是路径的包围盒，常数序列的水平线也有渐变。 */}
              <linearGradient id={fillId} gradientUnits="userSpaceOnUse" x1={0} y1={PLOT_TOP} x2={0} y2={baselineY}>
                <stop offset="0%" style={{ stopColor: "var(--accent)", stopOpacity: 0.23 }} />
                <stop offset="58%" style={{ stopColor: "var(--accent)", stopOpacity: 0.065 }} />
                <stop offset="100%" style={{ stopColor: "var(--accent)", stopOpacity: 0 }} />
              </linearGradient>
              <linearGradient id={lineId} gradientUnits="userSpaceOnUse" x1={PLOT_PAD_X} y1={0} x2={Math.max(PLOT_PAD_X + 1, width - PLOT_PAD_X)} y2={0}>
                <stop offset="0%" style={{ stopColor: "var(--accent)", stopOpacity: 0.86 }} />
                <stop offset="72%" style={{ stopColor: "var(--accent)" }} />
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
            {!allZero && (
            <line
              x1={pts[0].x}
              x2={pts[pts.length - 1].x}
              y1={Math.round(baselineY) + 0.5}
              y2={Math.round(baselineY) + 0.5}
              stroke="var(--border)"
              strokeWidth={1}
              opacity={0.75}
            />
            )}

            {/* 面积填充（开场 35% 处起淡入 300ms）；全零时不画填充 */}
            {!allZero && (
            <motion.path
              d={fillD}
              fill={`url(#${fillId})`}
              initial={{ opacity: animateIntro ? 0 : 1 }}
              animate={{ opacity: 1 }}
              transition={
                animateIntro
                  ? { delay: 0.35, duration: 0.3, ease: "easeInOut" }
                  : { duration: 0 }
              }
            />
            )}
            {/* 全零序列保留真正虚线；普通序列才做主线开场动画。 */}
            {allZero ? (
              <path d={lineD} fill="none" stroke="var(--text-muted)"
                strokeWidth={1.5} strokeDasharray="4 5" strokeLinecap="round" opacity={0.64} />
            ) : (
            <>
            <motion.path
              d={lineD}
              fill="none"
              stroke="var(--accent)"
              strokeWidth={5}
              strokeLinecap="round"
              strokeLinejoin="round"
              opacity={0.10}
              initial={{ pathLength: animateIntro ? 0 : 1 }}
              animate={{ pathLength: 1 }}
              transition={
                animateIntro
                  ? { duration: 1, ease: [0.65, 0, 0.35, 1] }
                  : { duration: 0 }
              }
            />
            <motion.path
              ref={linePathRef}
              d={lineD}
              fill="none"
              stroke={`url(#${lineId})`}
              strokeWidth={2.5}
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
            </>
            )}

            {/* 数据点：历史点压低存在感，今日保留细描边。 */}
            {pts.map((pt, i) => {
              const hot = i === safeDays.length - 1;
              const empty = safeDays[i].matches === 0;
              if (!hot && empty) return null;
              const frac = safeDays.length > 1 ? i / (safeDays.length - 1) : 0;
              return (
                <g key={i}>
                  {hot && !allZero && (
                    <motion.circle
                      cx={pt.x}
                      cy={pt.y}
                      r={7}
                      style={{ fill: "none", stroke: "var(--accent)", strokeWidth: 1, opacity: 0.38, transformBox: "fill-box", transformOrigin: "center" }}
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
                    r={hot ? 3.8 : 2.5}
                    style={{
                      fill: allZero ? "var(--surface-elevated)" : hot ? "var(--accent-glow)" : "var(--accent)",
                      stroke: allZero ? "var(--text-muted)" : hot ? "var(--text-primary)" : "var(--bg)",
                      strokeWidth: hot ? 1.2 : 1,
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

            {/* 星期轴标签（今天高亮；缩放后只画视野内的） */}
            {pts.map((pt, i) => {
              if (pt.x < -4 || pt.x > width + 4) return null;
              const isToday = i === safeDays.length - 1;
              const text = isToday ? "今天" : weekdayCn(safeDays[i].date);
              return (
                <text
                  key={i}
                  x={pt.x}
                  y={baselineY + 18}
                  textAnchor="middle"
                  fontSize={10}
                  fontWeight={isToday ? 600 : 400}
                  fill="var(--text-muted)"
                  opacity={isToday ? 0.95 : 0.85}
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

            {/* B3 入场 walking dot：位置经 ref 直写，不走 React state */}
            {animateIntro && (
              <g ref={introDotRef} style={{ display: "none" }}>
                <circle
                  ref={introHaloRef}
                  cx={0}
                  cy={0}
                  r={8}
                  style={{ fill: "var(--accent)", opacity: 0.19 }}
                />
                <circle
                  ref={introCoreRef}
                  cx={0}
                  cy={0}
                  r={4.5}
                  fill="#fff"
                  stroke="var(--accent-glow)"
                  strokeWidth={1.8}
                />
              </g>
            )}
          </svg>
        )}

        {/* B3 入场数值气泡：跟随 walking dot，内容与位置经 ref 直写 */}
        {animateIntro && (
          <div
            ref={introBubbleRef}
            className="pointer-events-none absolute z-10 h-[22px] items-center whitespace-nowrap rounded-full px-2.5 text-[11px] font-semibold"
            style={{
              display: "none",
              background: "rgba(18,18,26,0.95)",
              border: "1px solid rgba(255,255,255,0.22)",
              color: "#fff",
              fontVariantNumeric: "tabular-nums",
            }}
          >
            <span ref={introBubbleTextRef} />
          </div>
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

      {/* 汇总行：按当前周期/模式现算（首页精简形态下隐藏） */}
      {chrome ? (
        <div
          className="mt-2 text-center text-sm"
          style={{ color: "var(--text-muted)" }}
        >
          {periodLabel} · {summary}
        </div>
      ) : null}
    </div>
  );
});
