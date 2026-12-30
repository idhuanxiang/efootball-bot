import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { CSSProperties, ReactNode } from "react";
import { motion } from "framer-motion";
import { useMotion } from "../motion";

/**
 * L 组统一排版规范（全页执行；对照 C# Views 版式：区块下间距 8/10/12、
 * 卡片内边距 14,12、导航宽 208px）：
 * - 页面：内容区 p-6（24px），满宽（与 C# 原版一致，不再限 max-w-3xl 居中）
 * - 卡片：p-5（20px），圆角 16px；卡片之间 gap-4（16px）
 * - 标题 → 正文：mt-3（12px）；标题 → 副标题 Muted：mt-1（4px）；
 *   副标题 → 内容：mt-3（12px）；标题 → 统计栅格：mt-4（16px）
 * - 段落堆叠：组内 mt-1（4px），组间 mt-3（12px）
 * - 统计栅格：grid-cols-3 gap-3（12px），数值 text-xl font-bold，标签 text-xs
 * - 键值行：flex justify-between gap-4，值右对齐 text-right
 * - 按钮行：flex flex-wrap gap-2（8px）；主/幽灵按钮 px-4 py-2；
 *   小芯片 px-3 py-1.5；行内输入框 px-2 py-1.5（高约 32px）
 * - 设置行：py-3（12px 上下）+ 底部分隔线，末行无分隔；
 *   行标题 text-sm font-medium，说明 text-xs mt-0.5
 * - 标题层级：卡片标题 text-base font-semibold（16px）；
 *   卡片内小组标题 text-sm font-semibold（14px）；
 *   行标题 text-sm font-medium
 * - 导航：顶部居中胶囊页签（首页/挂机/工具/关于，App.tsx TitleBar）；
 *   工具页内左栏宽 w-56（224px），内边距 p-4，按钮 px-3 py-2.5，组间距 mt-3
 * - 顶栏 / RunBar / 底栏：px-4 py-2；标题栏高 h-14（56px，含 logo + 胶囊页签）
 */

/** 共享卡片样式：按 Apple iOS 26 HIG，内容层保持沉稳实底，不在内容卡上叠加 backdrop-filter（避免玻璃叠玻璃）。 */
export function cardStyle(): CSSProperties {
  return {
    background: "var(--card-glass)",
    border: "1px solid var(--border)",
    borderRadius: "var(--card-radius)",
    boxShadow: "inset 0 1px 0 rgba(255, 255, 255, 0.06), var(--card-shadow)",
  };
}

/**
 * 页内卡片交错淡入（DESIGN.md：切页 280ms 淡入 + 8px 上浮，页内卡片组 40ms
 * 级差交错，只动 Opacity 与 RenderTransform，CubicEase EaseInOut）。
 * PageContainer（本文件）用 staggerChildren: 0.04 驱动直接子级 Card；
 * 减弱动态开时直接渲染终态，不播动画。
 */
export function PageContainer({
  children,
  maxWidth,
}: {
  children: ReactNode;
  /**
   * 内容列限宽（左对齐，右侧留白）：只用于原版就是窄列的页
   * （关于/法律 `MaxWidth="760"`，`AboutPage.xaml:14` / `LegalPage.xaml:14`）；
   * 不传则满宽，别处不动。
   */
  maxWidth?: number;
}) {
  const { reduced } = useMotion();
  if (reduced) {
    return (
      <div className="flex min-w-0 flex-col gap-3" style={{ maxWidth }}>
        {children}
      </div>
    );
  }
  return (
    <motion.div
      className="flex min-w-0 flex-col gap-3"
      style={{ maxWidth }}
      variants={{
        hidden: {},
        visible: { transition: { staggerChildren: 0.04 } },
      }}
      initial="hidden"
      animate="visible"
    >
      {children}
    </motion.div>
  );
}

export function Card({
  children,
  className = "",
  style,
}: {
  children: ReactNode;
  className?: string;
  style?: CSSProperties;
}) {
  const { reduced } = useMotion();
  if (reduced) {
    return (
      <section
        style={{ ...cardStyle(), ...style }}
        className={`card min-w-0 px-4 py-[15px] ${className}`}
      >
        {children}
      </section>
    );
  }
  return (
    <motion.section
      style={{ ...cardStyle(), ...style }}
      className={`card min-w-0 px-4 py-[15px] ${className}`}
      variants={{
        hidden: { opacity: 0, y: 8 },
        visible: {
          opacity: 1,
          y: 0,
          transition: { duration: 0.28, ease: "easeInOut" },
        },
      }}
    >
      {children}
    </motion.section>
  );
}

/** 卡片标题：Apple HIG 简洁排版（默认不加多余装饰竖条，传入 bar={true} 仍兼容）。 */
export function SectionTitle({
  children,
  bar = false,
}: {
  children: ReactNode;
  bar?: boolean;
}) {
  return (
    <h2 className="flex items-center gap-2 text-[15px] font-semibold tracking-tight">
      {bar ? (
        <span
          aria-hidden="true"
          className="block h-3 w-[3px] shrink-0 rounded-full"
          style={{ background: "var(--accent)" }}
        />
      ) : null}
      {children}
    </h2>
  );
}

export function Muted({ children }: { children: ReactNode }) {
  return (
    <p className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
      {children}
    </p>
  );
}

export function Kbd({ children }: { children: ReactNode }) {
  return <kbd className="kbd-chip">{children}</kbd>;
}

/** 平滑数字滚动（360ms easeOutCubic），尊重减弱动态设置。 */
export function NumberTicker({ value }: { value: number }) {
  const { reduced } = useMotion();
  const [display, setDisplay] = useState(value);
  useEffect(() => {
    if (reduced || !Number.isFinite(value)) {
      setDisplay(value);
      return;
    }
    const from = display;
    if (from === value) return;
    let raf = 0;
    const duration = 360;
    const start = performance.now();
    const step = (now: number) => {
      const t = Math.min(1, (now - start) / duration);
      const eased = 1 - Math.pow(1 - t, 3);
      setDisplay(Math.round(from + (value - from) * eased));
      if (t < 1) raf = window.requestAnimationFrame(step);
    };
    raf = window.requestAnimationFrame(step);
    return () => window.cancelAnimationFrame(raf);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [value, reduced]);
  return <>{display}</>;
}

/** 高亮始终使用本组内的坐标，避免滚动或切页时从旧的屏幕位置飞入。 */
export function SegmentedControl<T extends string | number>({
  value,
  options,
  onChange,
  ariaLabel,
  layoutId,
  fullWidth = false,
  equalWidth = false,
  size = "sm",
}: {
  value: T;
  options: readonly { value: T; label: string; badge?: string }[];
  onChange: (next: T) => void;
  ariaLabel: string;
  layoutId: string;
  fullWidth?: boolean;
  equalWidth?: boolean;
  size?: "sm" | "md";
}) {
  const { reduced } = useMotion();
  const track = useRef<HTMLDivElement>(null);
  const [thumb, setThumb] = useState<{ x: number; width: number } | null>(null);
  const selected = options.findIndex((opt) => opt.value === value);
  useLayoutEffect(() => {
    const root = track.current;
    const buttons = root?.querySelectorAll<HTMLButtonElement>("button");
    const active = buttons?.[selected];
    if (!root || !buttons || !active) {
      setThumb(null);
      return;
    }
    const measure = () => {
      const x = active.offsetLeft;
      const width = active.offsetWidth;
      setThumb((prev) => prev?.x === x && prev.width === width ? prev : { x, width });
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(root);
    buttons.forEach((button) => observer.observe(button));
    return () => observer.disconnect();
  }, [selected, options.length, size, fullWidth, equalWidth]);
  const hClass = size === "md" ? "h-8 px-3.5 text-[13px]" : "h-7 px-3 text-xs";
  return (
    <div
      ref={track}
      data-segment={layoutId}
      className={`apple-seg-track gap-0.5 ${equalWidth ? "grid auto-cols-fr grid-flow-col" : ""} ${fullWidth ? "flex w-full" : ""}`}
      role="radiogroup"
      aria-label={ariaLabel}
    >
      {thumb && (
        <motion.span
          aria-hidden="true"
          initial={false}
          animate={thumb}
          transition={reduced ? { duration: 0 } : { duration: 0.2, ease: "easeOut" }}
          className="apple-seg-thumb"
        />
      )}
      {options.map((opt) => {
        const active = value === opt.value;
        return (
          <button
            key={String(opt.value)}
            type="button"
            role="radio"
            aria-checked={active}
            onClick={() => onChange(opt.value)}
            className={`relative inline-flex cursor-pointer items-center justify-center gap-1.5 rounded-full font-medium whitespace-nowrap transition-transform duration-150 outline-none active:scale-[0.96] ${hClass} ${
              fullWidth ? "flex-1" : ""
            }`}
            style={{
              color: active ? "var(--text-primary)" : "var(--text-secondary)",
            }}
          >
            <span className="relative z-10">{opt.label}</span>
            {opt.badge ? (
              <span
                className="relative z-10 rounded-full px-1.5 py-0.5 text-[10px] leading-none font-medium"
                style={{
                  color: active ? "var(--accent)" : "var(--text-muted)",
                  background: active
                    ? "color-mix(in srgb, var(--accent) 14%, transparent)"
                    : "transparent",
                }}
              >
                {opt.badge}
              </span>
            ) : null}
          </button>
        );
      })}
    </div>
  );
}

/** Apple Inset Grouped List 容器：外部静默标题/摘要 + 圆角内嵌分组 + 外部底部脚注。 */
export function InsetGroup({
  title,
  meta,
  footer,
  footerTone = "muted",
  disabled = false,
  children,
}: {
  title?: string;
  meta?: ReactNode;
  footer?: ReactNode;
  footerTone?: "muted" | "warn";
  disabled?: boolean;
  children: ReactNode;
}) {
  return (
    <div className="min-w-0">
      {title || meta ? (
        <div className="apple-group-header">
          <span>{title ?? ""}</span>
          {meta ? <span className="tabular-nums">{meta}</span> : null}
        </div>
      ) : null}
      <div
        className={`apple-group transition-opacity duration-200 ${disabled ? "pointer-events-none select-none opacity-45" : ""}`}
        aria-disabled={disabled || undefined}
        inert={disabled || undefined}
      >
        {children}
      </div>
      {footer ? (
        <div
          className={`apple-group-footer transition-opacity duration-200 ${disabled ? "opacity-55" : ""}`}
          style={footerTone === "warn" ? { color: "var(--warn)" } : undefined}
        >
          {footer}
        </div>
      ) : null}
    </div>
  );
}

export function AccentButton({
  children,
  onClick,
  disabled,
  title,
  size = "md",
  className = "",
}: {
  children: ReactNode;
  onClick: () => void;
  disabled?: boolean;
  title?: string;
  size?: "sm" | "md";
  className?: string;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      title={title}
      className={`btn-accent inline-flex cursor-pointer items-center justify-center gap-1.5 rounded-xl font-medium transition-all duration-150 active:scale-[0.96] disabled:cursor-default disabled:opacity-50 ${
        size === "sm" ? "h-8 px-3 text-xs" : "h-9 px-4 text-sm"
      } ${className}`}
      style={{ background: "var(--accent)", color: "var(--on-accent)" }}
    >
      {children}
    </button>
  );
}

export function GhostButton({
  children,
  onClick,
  disabled,
  title,
  small,
  size,
  danger,
  className = "",
}: {
  children: ReactNode;
  onClick: () => void;
  disabled?: boolean;
  title?: string;
  /** M2：标题行右侧小按钮（高 32px，对齐工具栏）。 */
  small?: boolean;
  size?: "sm" | "md";
  /** M2：红色危险描边（如“删除选中”）。 */
  danger?: boolean;
  className?: string;
}) {
  const effectiveSize = size ?? (small ? "sm" : "md");
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      title={title}
      className={`btn-ghost inline-flex cursor-pointer items-center justify-center gap-1.5 rounded-xl font-medium transition-all duration-150 active:scale-[0.96] disabled:cursor-default disabled:opacity-50 ${
        effectiveSize === "sm" ? "h-8 px-3 text-xs" : "h-9 px-4 text-sm"
      } ${className}`}
      style={{
        background: "var(--side-left)",
        color: danger ? "var(--danger)" : "var(--text-primary)",
        border: danger
          ? "1px solid var(--danger)"
          : "1px solid var(--border)",
      }}
    >
      {children}
    </button>
  );
}

/** 开关（checkbox 外观统一为主题色 pill）。 */
export function Toggle({
  checked,
  onChange,
  label,
  disabled = false,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
  /** 置灰：用于「有开关位但功能没接线」的项（如结束后最小化到托盘）。 */
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => {
        if (!disabled) onChange(!checked);
      }}
      className="relative h-6 w-11 shrink-0 rounded-full transition-colors duration-200 hover:brightness-110"
      style={{
        background: checked ? "var(--toggle)" : "var(--side-left)",
        border: "1px solid var(--border)",
        boxShadow: "inset 0 1px 2px rgba(0, 0, 0, 0.22)",
        opacity: disabled ? 0.45 : 1,
        cursor: disabled ? "not-allowed" : "pointer",
      }}
    >
      <span
        className="absolute top-1/2 h-4 w-4 -translate-y-1/2 rounded-full shadow-sm transition-all duration-200"
        style={{
          left: checked ? "calc(100% - 1.25rem)" : "0.25rem",
          // K7：拇指颜色按主题走——霜银主题用深色拇指（原版 `toggleThumbOn
          // #FF111113`），其余主题白色。
          background: checked ? "var(--toggle-thumb)" : "#fff",
        }}
      />
    </button>
  );
}

/** 带提示的数值输入（毫秒/场次等整数）。
 *
 * F3：输入时只存原始文本、不 clamp，逐位输入 130/100/220 不会被
 * 每敲一键就截断；失焦（或回车）时才按 min/max clamp 并回写。
 * 空串 / "-" / 尾随小数点等中间态只改本地文本，不回写父级。
 */
export function NumberField({
  value,
  onChange,
  min,
  max,
  suffix,
  ariaLabel,
}: {
  value: number;
  onChange: (next: number) => void;
  min?: number;
  max?: number;
  suffix?: string;
  ariaLabel: string;
}) {
  const [text, setText] = useState(String(value));

  // 外部值变化（加载/保存/重置）时同步回显；输入中父级回写的值与
  // 本地文本一致时不干扰正在输入的中间态。
  useEffect(() => {
    setText((prev) => {
      const n = Number(prev);
      return prev !== "" && Number.isFinite(n) && Math.round(n) === value
        ? prev
        : String(value);
    });
  }, [value]);

  const commit = (raw: string) => {
    const n = Number(raw);
    if (raw.trim() === "" || !Number.isFinite(n)) {
      setText(String(value));
      return;
    }
    const lo = min ?? -Infinity;
    const hi = max ?? Infinity;
    const clamped = Math.min(hi, Math.max(lo, Math.round(n)));
    onChange(clamped);
    setText(String(clamped));
  };

  return (
    <span className="inline-flex items-center gap-1">
      <input
        type="number"
        value={text}
        min={min}
        max={max}
        aria-label={ariaLabel}
        onChange={(e) => {
          const raw = e.target.value;
          setText(raw);
          // 中间态（空串、"-"、尾随小数点）不回写；有效数字即时回写但不 clamp。
          if (raw.trim() === "" || raw === "-" || raw.endsWith(".")) return;
          const n = Number(raw);
          if (Number.isFinite(n)) onChange(Math.round(n));
        }}
        onBlur={(e) => commit(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") commit((e.target as HTMLInputElement).value);
        }}
        className="w-20 rounded-lg px-2 py-1.5 text-sm outline-none"
        style={{
          background: "var(--side-left)",
          color: "var(--text-primary)",
          border: "1px solid var(--border)",
        }}
      />
      {suffix ? (
        <span className="text-sm" style={{ color: "var(--text-muted)" }}>
          {suffix}
        </span>
      ) : null}
    </span>
  );
}

/** 统一样式的复选框（F14）：主题色方框 + 勾选态用 --accent/--on-accent，
 * 替代三处原生 <input type="checkbox">（Logs / Network / Settings）。 */
export function Checkbox({
  checked,
  onChange,
  label,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
}) {
  return (
    <button
      type="button"
      role="checkbox"
      aria-checked={checked}
      aria-label={label}
      onClick={() => onChange(!checked)}
      className="flex h-5 w-5 shrink-0 items-center justify-center rounded-md outline-none"
      style={{
        background: checked ? "var(--accent)" : "var(--side-left)",
        border: "1px solid var(--border)",
        color: "var(--on-accent)",
      }}
    >
      {checked ? (
        <span aria-hidden="true" className="text-xs font-bold leading-none">
          ✓
        </span>
      ) : null}
    </button>
  );
}

/** 一行设置：左标题+说明，右控件。badge 为原版「建议保持/建议开启」类
 * 小徽标，warn 为原版黄色警告行（如“全屏模式无法移出”）。
 *
 * `stack` 用于宽表单条目（Webhook、局域网监控这类一屏塞五六行控件的）：
 * 说明整行铺开、控件另起一行左对齐，对齐 C# 版「整块卡片竖排」的形态。
 * 左右两列版本对这类内容必然打架——右列 max-content 一超标，左列就被压成竖排单字。 */
export function SettingRow({
  title,
  desc,
  badge,
  warn,
  stack = false,
  children,
}: {
  title: string;
  /** 行说明：字符串或富文本（如高亮词、bullet 列表）。 */
  desc?: ReactNode;
  badge?: string;
  warn?: string;
  /** true = 标题/说明在上、控件在下（宽表单条目）。 */
  stack?: boolean;
  children: ReactNode;
}) {
  const head = (
    <>
      <div className="flex flex-wrap items-center gap-2 text-sm font-medium">
        <span>{title}</span>
        {badge ? (
          <span
            className="rounded-full px-2 py-0.5 text-xs font-medium"
            style={{
              background: "var(--side-left)",
              border: "1px solid var(--border)",
              color: "var(--text-secondary)",
            }}
          >
            {badge}
          </span>
        ) : null}
      </div>
      {desc ? (
        <div
          className={`mt-0.5 break-words text-xs leading-5 ${stack ? "max-w-[56rem]" : "max-w-[680px]"}`}
          style={{ color: "var(--text-secondary)" }}
        >
          {desc}
        </div>
      ) : null}
      {warn ? (
        <div className="mt-0.5 break-words text-xs leading-5" style={{ color: "var(--warn)" }}>
          {warn}
        </div>
      ) : null}
    </>
  );

  if (stack) {
    return (
      <div className="border-b py-3 last:border-b-0" style={{ borderColor: "var(--border)" }}>
        {head}
        <div className="mt-2 flex min-w-0 max-w-full flex-wrap items-center gap-2">
          {children}
        </div>
      </div>
    );
  }

  // items-start：右列出现多行状态框时，垂直居中会让控件"飘"在标题下方
  // 看起来错位（单行 Toggle 与标题差 2px，肉眼不可见）。
  // 外层 flex-wrap：左列被压到 12rem 以下时右列整块换行，不会把标题挤成竖排。
  return (
    <div className="flex flex-wrap items-start justify-between gap-x-4 gap-y-2 border-b py-3 last:border-b-0"
      style={{ borderColor: "var(--border)" }}
    >
      {/* 左列吃剩余空间（flex-1），但留 12rem 下限：右列 max-content 很长时
          旧版 min-w-0 会把左列压到 0（标题溢出、说明逐字竖排）。 */}
      <div className="min-w-[12rem] max-w-full flex-1">
        {head}
      </div>
      {/* 右列可收缩（min-w-0）+ 换行（flex-wrap）+ 不超出行宽（max-w-full）：
          长路径/长状态在框内折行，而不是把卡片顶宽、出现横向滚动条。 */}
      <div className="flex min-w-0 max-w-full flex-wrap items-center justify-end gap-2">
        {children}
      </div>
    </div>
  );
}

/** 轻量加载骨架条，避免纯文字“读取中…”造成高度跳动。 */
export function SkeletonLine({
  width = "100%",
  height = 14,
  className = "",
}: {
  width?: number | string;
  height?: number;
  className?: string;
}) {
  return (
    <span
      aria-hidden="true"
      className={`skeleton-bar block ${className}`}
      style={{ width, height }}
    />
  );
}

export { Dropdown } from "./Dropdown";

/** 统一行内状态提示条（各页保存/校验/警告反馈共用）。 */
export function InlineNotice({
  level = "info",
  children,
  className = "",
}: {
  level?: "info" | "success" | "warn" | "error";
  children: ReactNode;
  className?: string;
}) {
  const color =
    level === "error"
      ? "var(--danger)"
      : level === "warn"
        ? "var(--warn)"
        : level === "success"
          ? "var(--success)"
          : "var(--accent)";
  return (
    <div
      role={level === "error" ? "alert" : "status"}
      className={`flex items-center gap-2 rounded-lg px-3 py-2 text-xs ${className}`}
      style={{
        background: `color-mix(in srgb, ${color} 10%, var(--surface-subtle))`,
        border: `1px solid color-mix(in srgb, ${color} 34%, transparent)`,
        color: "var(--text-primary)",
      }}
    >
      <span
        className="h-2 w-2 shrink-0 rounded-full"
        style={{ background: color }}
        aria-hidden="true"
      />
      <div className="min-w-0 flex-1">{children}</div>
    </div>
  );
}
