import { useCallback, useEffect, useState } from "react";
import { motion } from "framer-motion";
import { MOTION_MODES, useMotion } from "../motion";
import { THEMES, useTheme } from "../theme";
import type { ThemeId } from "../theme";
import { ping, friendlyInvokeError } from "../api";
import { Card, Muted, SectionTitle, AccentButton } from "./ui";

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
      <h3 className="text-sm font-semibold">减弱动态</h3>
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
      {/* 演示元素：Framer Motion 循环浮动卡片 + CSS 呼吸圆点 */}
      <div className="mt-4 flex items-center gap-6">
        <motion.div
          animate={reduced ? { y: 0 } : { y: [0, -12, 0] }}
          transition={
            reduced
              ? { duration: 0 }
              : { duration: 1.8, repeat: Infinity, ease: "easeInOut" }
          }
          className="flex h-20 w-36 items-center justify-center rounded-xl text-sm font-medium"
          style={{
            background:
              "linear-gradient(135deg, var(--brand-from), var(--brand-to))",
            border: "1px solid var(--border)",
          }}
        >
          浮动演示卡片
        </motion.div>
        <span className="flex items-center gap-2 text-sm">
          <span
            className="demo-pulse-dot block h-3 w-3 rounded-full"
            style={{ background: "var(--toggle)" }}
          />
          <span style={{ color: "var(--text-secondary)" }}>
            CSS 呼吸圆点（门控开时静止）
          </span>
        </span>
      </div>
    </div>
  );
}

/** M0 IPC ping 卡片（原样迁移自 App.tsx，供关于页复用）。 */
export function PingCard() {
  const [result, setResult] = useState("尚未 ping");
  const [latencyMs, setLatencyMs] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);

  const doPing = useCallback(async () => {
    setBusy(true);
    const started = performance.now();
    try {
      const res = await ping();
      setLatencyMs(performance.now() - started);
      setResult(res);
    } catch (err) {
      // 纯浏览器打开时 invoke 不可用：友好提示，不白屏。
      setLatencyMs(null);
      setResult(friendlyInvokeError(err));
    } finally {
      setBusy(false);
    }
  }, []);

  useEffect(() => {
    void doPing();
  }, [doPing]);

  return (
    <Card>
      <SectionTitle>前后端 IPC</SectionTitle>
      <Muted>
        调用 Rust 端 <code>ping</code> 命令，挂载时自动 ping 一次。
      </Muted>
      <div className="mt-4 flex flex-wrap items-center gap-3">
        <AccentButton onClick={() => void doPing()} disabled={busy}>
          {busy ? "Ping 中…" : "Ping"}
        </AccentButton>
        <span className="text-sm">
          结果：<code>{result}</code>
        </span>
        {latencyMs !== null && (
          <span className="text-sm" style={{ color: "var(--text-secondary)" }}>
            往返 {latencyMs.toFixed(1)} ms
          </span>
        )}
      </div>
    </Card>
  );
}
