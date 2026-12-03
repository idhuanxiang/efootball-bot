import type { CSSProperties, ReactNode } from "react";
import { motion } from "framer-motion";
import { useMotion } from "../motion";

/** 共享卡片样式：背景用 --card-glass（半透明，Mica 可透出），见 index.css。 */
export function cardStyle(): CSSProperties {
  return {
    background: "var(--card-glass)",
    border: "1px solid var(--border)",
    borderRadius: 16,
    backdropFilter: "blur(14px) saturate(1.25)",
    WebkitBackdropFilter: "blur(14px) saturate(1.25)",
  };
}

/**
 * 页内卡片交错淡入（DESIGN.md：切页 280ms 淡入 + 8px 上浮，页内卡片组 40ms
 * 级差交错，只动 Opacity 与 RenderTransform，CubicEase EaseInOut）。
 * PageContainer（本文件）用 staggerChildren: 0.04 驱动直接子级 Card；
 * 减弱动态开时直接渲染终态，不播动画。
 */
export function PageContainer({ children }: { children: ReactNode }) {
  const { reduced } = useMotion();
  if (reduced) {
    return <div className="flex flex-col gap-4">{children}</div>;
  }
  return (
    <motion.div
      className="flex flex-col gap-4"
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
      <section style={{ ...cardStyle(), ...style }} className={`p-5 ${className}`}>
        {children}
      </section>
    );
  }
  return (
    <motion.section
      style={{ ...cardStyle(), ...style }}
      className={`p-5 ${className}`}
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

export function SectionTitle({ children }: { children: ReactNode }) {
  return <h2 className="text-base font-semibold">{children}</h2>;
}

export function Muted({ children }: { children: ReactNode }) {
  return (
    <p className="mt-1 text-sm" style={{ color: "var(--text-secondary)" }}>
      {children}
    </p>
  );
}

export function AccentButton({
  children,
  onClick,
  disabled,
  title,
}: {
  children: ReactNode;
  onClick: () => void;
  disabled?: boolean;
  title?: string;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      title={title}
      className="rounded-lg px-4 py-2 text-sm font-medium disabled:opacity-50"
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
}: {
  children: ReactNode;
  onClick: () => void;
  disabled?: boolean;
  title?: string;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      title={title}
      className="rounded-lg px-4 py-2 text-sm font-medium disabled:opacity-50"
      style={{
        background: "var(--side-left)",
        color: "var(--text-primary)",
        border: "1px solid var(--border)",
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
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      onClick={() => onChange(!checked)}
      className="relative h-6 w-11 shrink-0 rounded-full transition-colors"
      style={{
        background: checked ? "var(--toggle)" : "var(--side-left)",
        border: "1px solid var(--border)",
      }}
    >
      <span
        className="absolute top-1/2 h-4 w-4 -translate-y-1/2 rounded-full transition-all"
        style={{
          left: checked ? "calc(100% - 1.25rem)" : "0.25rem",
          background: "#fff",
        }}
      />
    </button>
  );
}

/** 带提示的数值输入（毫秒/场次等整数）。 */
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
  return (
    <span className="inline-flex items-center gap-1">
      <input
        type="number"
        value={value}
        min={min}
        max={max}
        aria-label={ariaLabel}
        onChange={(e) => {
          const n = Number(e.target.value);
          if (Number.isFinite(n)) onChange(Math.round(n));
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

/** 一行设置：左标题+说明，右控件。 */
export function SettingRow({
  title,
  desc,
  children,
}: {
  title: string;
  desc?: string;
  children: ReactNode;
}) {
  return (
    <div className="flex items-center justify-between gap-4 border-b py-3 last:border-b-0"
      style={{ borderColor: "var(--border)" }}
    >
      <div className="min-w-0">
        <div className="text-sm font-medium">{title}</div>
        {desc ? (
          <div className="mt-0.5 text-xs" style={{ color: "var(--text-secondary)" }}>
            {desc}
          </div>
        ) : null}
      </div>
      <div className="flex shrink-0 items-center gap-2">{children}</div>
    </div>
  );
}
