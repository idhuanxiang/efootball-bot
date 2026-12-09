import { MOTION_MODES, useMotion } from "../motion";
import { THEMES, useTheme } from "../theme";
import type { ThemeId } from "../theme";
import { Muted } from "./ui";

/** M0 主题选择器（原样迁移自 App.tsx，供设置页复用）。
 * 行内标题用 h3 text-sm：卡片标题已是 h2 text-base，行标题低一级。 */
export function ThemePicker() {
  const { theme, setTheme } = useTheme();
  const current = THEMES.find((t) => t.id === theme) ?? THEMES[0];
  return (
    <div>
      <h3 className="text-sm font-semibold">主题</h3>
      <Muted>
        当前：{current.name} · {current.en}
      </Muted>
      <div className="mt-3 flex flex-wrap gap-3">
        {THEMES.map((t) => {
          const active = t.id === theme;
          return (
            <button
              key={t.id}
              type="button"
              onClick={() => setTheme(t.id as ThemeId)}
              aria-pressed={active}
              title={`${t.name} ${t.en}`}
              className="flex flex-col items-center gap-1.5 rounded-xl p-2 outline-none"
              style={{
                border: active
                  ? "2px solid var(--accent)"
                  : "2px solid transparent",
                background: "var(--side-left)",
              }}
            >
              <span
                className="block h-9 w-9 rounded-full"
                style={{
                  background: t.swatch,
                  boxShadow: active
                    ? "0 0 0 3px var(--bg), 0 0 12px var(--accent-glow)"
                    : undefined,
                }}
              />
              <span className="text-xs" style={{ color: "var(--text-primary)" }}>
                {t.name}
              </span>
            </button>
          );
        })}
      </div>
    </div>
  );
}

/** M0 减弱动态三态门控（原样迁移自 App.tsx，供设置页复用）。
 * 行内标题用 h3 text-sm：卡片标题已是 h2 text-base，行标题低一级。 */
export function MotionGate() {
  const { mode, reduced, setMode } = useMotion();
  return (
    <div>
      <h3 className="text-sm font-semibold">页面动效</h3>
      <Muted>
        当前状态：
        {reduced ? "已减弱（动画静止）" : "完整动态（动画播放中）"}
      </Muted>
      <div className="mt-3 flex flex-wrap gap-2">
        {MOTION_MODES.map((m) => {
          const active = m.id === mode;
          return (
            <button
              key={m.id}
              type="button"
              onClick={() => setMode(m.id)}
              aria-pressed={active}
              title={m.desc}
              className="rounded-lg px-4 py-2 text-sm font-medium"
              style={{
                background: active ? "var(--accent)" : "var(--side-left)",
                color: active ? "var(--on-accent)" : "var(--text-primary)",
                border: "1px solid var(--border)",
              }}
            >
              {m.name}
            </button>
          );
        })}
      </div>
    </div>
  );
}
