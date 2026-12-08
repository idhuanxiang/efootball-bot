/**
 * 页内左栏（C# 1.2.6 的页面级列表，截图里那条「游戏模块 / 工具 / 关于」）。
 *
 * 关键点是与原版一致的三件事：
 * 1. 左栏**属于页面**，只列当前页签的项。挂机页只有 5 个游戏模块，工具页
 *    只有 7 个工具项 —— 不是把三组一起常驻在窗口最左侧（那会和顶栏页签重复）。
 * 2. 选中态是 accent 14% 淡底 + 38% 描边 + 左侧 3×18 竖条 + accent 文字，
 *    不是整块实色填充（v2 早期自己发明的写法，观感和原版差很远）。
 * 3. 尺寸：宽 184、项高 38（工具/关于 36）、圆角 9、卡片圆角 14。
 */
import type { ReactNode } from "react";

export type SideListItem = {
  id: string;
  name: string;
  icon?: ReactNode;
  /** 右侧小标记，例如「运行中」。 */
  badge?: string;
};

export function SideList({
  title,
  items,
  active,
  onSelect,
  width = 196,
  compact = false,
  responsive = false,
}: {
  title: string;
  items: SideListItem[];
  active: string | null;
  onSelect: (id: string) => void;
  width?: number;
  /** 工具/关于页的项略矮一点（36 对 38），原版如此。 */
  compact?: boolean;
  responsive?: boolean;
}) {
  const itemHeight = compact ? 36 : 38;
  const fontSize = compact ? 12.5 : 13;

  return (
    <aside
      className={responsive ? "bot-module-nav" : "w-full shrink-0 lg:h-full lg:w-[var(--sidelist-w)] lg:py-2 lg:pl-2 lg:pr-1"}
      style={{ "--sidelist-w": `${width}px` } as React.CSSProperties}
    >
      <div
        className={responsive ? "bot-module-list" : "h-auto overflow-y-auto lg:h-full"}
        style={{
          borderRadius: "var(--card-radius)",
          background: "var(--side-left)",
          border: "1px solid var(--border)",
          padding: "10px 8px",
        }}
      >
        <div className="bot-module-title"
          style={{
            marginBottom: 8,
            padding: "0 4px",
            fontSize: 10.5,
            fontWeight: 600,
            letterSpacing: "0.04em",
            color: "var(--text-muted)",
          }}
        >
          {title}
        </div>

        {items.map((it) => {
          const on = it.id === active;
          return (
            <button
              key={it.id}
              type="button"
              onClick={() => onSelect(it.id)}
              aria-label={it.name}
              title={it.name}
              aria-pressed={on}
              className="sidelist-item transition-colors duration-150"
              style={{
                position: "relative",
                display: "flex",
                alignItems: "center",
                gap: 10,
                height: itemHeight,
                width: "100%",
                paddingLeft: 12,
                paddingRight: 8,
                marginBottom: 1,
                borderRadius: 9,
                border: `1px solid ${
                  on
                    ? "var(--selection-edge)"
                    : "transparent"
                }`,
                background: on
                  ? "var(--selection)"
                  : "transparent",
                color: on ? "var(--text-primary)" : "var(--text-secondary)",
                fontSize,
                fontWeight: on ? 600 : 500,
                textAlign: "left",
                cursor: "pointer",
                outline: "none",
              }}
            >
              {on ? (
                <span
                  aria-hidden="true"
                  style={{
                    position: "absolute",
                    left: 2,
                    top: "50%",
                    transform: "translateY(-50%)",
                    width: 3,
                    height: 18,
                    borderRadius: 1.5,
                    background: "var(--accent)",
                  }}
                />
              ) : null}
              {it.icon ? (
                <span
                  className="flex shrink-0 items-center justify-center"
                  style={{
                    width: 18,
                    height: 18,
                    color: on ? "var(--text-primary)" : "var(--text-secondary)",
                  }}
                >
                  {it.icon}
                </span>
              ) : null}
              <span className="bot-module-label min-w-0 flex-1 truncate">{it.name}</span>
              {it.badge ? (
                <span
                  className="bot-module-badge shrink-0"
                  style={{
                    fontSize: 10.5,
                    color: on
                      ? "var(--accent)"
                      : "var(--text-muted)",
                  }}
                >
                  {it.badge}
                </span>
              ) : null}
            </button>
          );
        })}
      </div>
    </aside>
  );
}
