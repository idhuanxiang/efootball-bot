import { useState } from "react";
import { AnimatePresence, motion } from "framer-motion";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { MotionProvider, useMotion } from "./motion";
import { ThemeProvider } from "./theme";
import HomePage from "./pages/HomePage";
import BotPage from "./pages/BotPage";
import SettingsPage from "./pages/SettingsPage";
import LogsPage from "./pages/LogsPage";
import NetworkPage from "./pages/NetworkPage";
import AboutPage from "./pages/AboutPage";
import OverlayPage from "./pages/OverlayPage";

/**
 * M3 路由壳：左侧导航 + 6 页（首页 / 挂机 / 设置 / 日志 / 网络 / 诊断·关于）。
 * 切页动效按 DESIGN.md：280ms 淡入 + 8px 上浮，页内卡片组 40ms 级差交错，
 * 只动 Opacity 与 RenderTransform，缓动 CubicEase EaseInOut。
 * Framer Motion 的 MotionConfig（motion.tsx）全程尊重减弱动态门控，
 * 门控开时切页无动画（PageShell 直接渲染终态）。
 */

type PageId = "home" | "bot" | "settings" | "logs" | "network" | "about";

const NAV: { id: PageId; name: string }[] = [
  { id: "home", name: "首页" },
  { id: "bot", name: "挂机" },
  { id: "settings", name: "设置" },
  { id: "logs", name: "日志" },
  { id: "network", name: "网络" },
  { id: "about", name: "诊断·关于" },
];

function Shell() {
  const [page, setPage] = useState<PageId>("home");
  const { reduced } = useMotion();

  return (
    <div className="flex h-full">
      {/* 左侧导航 */}
      <nav
        className="flex w-52 shrink-0 flex-col gap-1 overflow-y-auto p-4"
        style={{ background: "var(--side-left)" }}
        aria-label="主导航"
      >
        <div className="mb-3 px-2 pt-1">
          <div className="text-base font-bold">eFootball Bot</div>
          <div
            className="mt-0.5 text-xs"
            style={{ color: "var(--text-secondary)" }}
          >
            v2.0.0 · 国际服
          </div>
        </div>
        {NAV.map((item) => {
          const active = item.id === page;
          return (
            <button
              key={item.id}
              type="button"
              onClick={() => setPage(item.id)}
              aria-current={active ? "page" : undefined}
              className="rounded-xl px-3 py-2.5 text-left text-sm font-medium outline-none"
              style={{
                background: active ? "var(--accent)" : "transparent",
                color: active
                  ? "var(--on-accent)"
                  : "var(--text-primary)",
              }}
            >
              {item.name}
            </button>
          );
        })}
        <div
          className="mt-auto px-2 pt-4 text-xs"
          style={{ color: "var(--text-muted)" }}
        >
          M3 前端 · Tauri 2 + React 19
        </div>
      </nav>

      {/* 内容区：切页淡入 + 8px 上浮 */}
      <main className="min-w-0 flex-1 overflow-y-auto">
        <div className="mx-auto max-w-3xl p-6">
          <AnimatePresence mode="wait">
            <motion.div
              key={page}
              initial={reduced ? false : { opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={reduced ? undefined : { opacity: 0 }}
              transition={
                reduced
                  ? { duration: 0 }
                  : { duration: 0.28, ease: "easeInOut" }
              }
            >
              {page === "home" && <HomePage />}
              {page === "bot" && <BotPage />}
              {page === "settings" && <SettingsPage />}
              {page === "logs" && <LogsPage />}
              {page === "network" && <NetworkPage />}
              {page === "about" && <AboutPage />}
            </motion.div>
          </AnimatePresence>
        </div>
      </main>
    </div>
  );
}

export default function App() {
  // 覆盖层窗口（label "net-overlay"）只渲染 OverlayPage。
  // 同步取 label（getCurrentWindow().label 是同步属性），不拖慢主窗口首屏；
  // 取不到 label 时（纯浏览器预览）一律渲染正常主界面。
  const [isOverlay] = useState(() => {
    try {
      return getCurrentWindow().label === "net-overlay";
    } catch {
      return false;
    }
  });
  if (isOverlay) return <OverlayPage />;

  return (
    <ThemeProvider>
      <MotionProvider>
        <Shell />
      </MotionProvider>
    </ThemeProvider>
  );
}
