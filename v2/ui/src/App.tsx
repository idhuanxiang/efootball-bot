import { useState } from "react";
import { AnimatePresence, motion } from "framer-motion";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { MotionProvider, useMotion } from "./motion";
import { ThemeProvider } from "./theme";
import { BotEventProvider } from "./events";
import { EventToastBridge, ToastProvider } from "./components/toast";
import { friendlyInvokeError, isTauri, rescueGameWindow } from "./api";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { RunBar } from "./components/RunBar";
import { StatusBar } from "./components/StatusBar";
import { PreviewPanel } from "./components/PreviewPanel";
import HomePage from "./pages/HomePage";
import BotPage from "./pages/BotPage";
import SettingsPage from "./pages/SettingsPage";
import LogsPage from "./pages/LogsPage";
import NetworkPage from "./pages/NetworkPage";
import AboutPage from "./pages/AboutPage";
import OverlayPage from "./pages/OverlayPage";
import UpdatePage from "./pages/UpdatePage";
import LogViewerPage from "./pages/LogViewerPage";
import FeedbackPage from "./pages/FeedbackPage";
import LegalPage from "./pages/LegalPage";
import GitHubPage from "./pages/GitHubPage";

/**
 * M3 路由壳：左侧导航 + 多页（首页 / 挂机 / 设置 / 日志 / 网络 / 诊断·关于
 * / 更新 / 日志查看器 / 反馈 / 法律）。切页动效按 DESIGN.md：280ms 淡入 +
 * 8px 上浮，页内卡片组 40ms 级差交错，只动 Opacity 与 RenderTransform，
 * 缓动 CubicEase EaseInOut。Framer Motion 的 MotionConfig（motion.tsx）
 * 全程尊重减弱动态门控，门控开时切页无动画（PageShell 直接渲染终态）。
 *
 * E 波新增：顶栏全局 RunBar（A4）+ 窗口救援按钮（A5）+ 主题快捷入口（A6，
 * 进设置页外观分组）+ 底部 StatusBar（A7）；左栏工具组（A2）与关于组（A3）。
 * 第四波新增：GitHub 页（更新检查/发布说明入口）+ B2 事件流 provider
 * + B5 应用内 toast（含事件桥接）+ B7 独立日志/预览窗口分流。
 */

type PageId =
  | "home"
  | "bot"
  | "settings"
  | "logs"
  | "network"
  | "about"
  | "update"
  | "logviewer"
  | "feedback"
  | "legal"
  | "github";

const NAV_MAIN: { id: PageId; name: string }[] = [
  { id: "home", name: "首页" },
  { id: "bot", name: "挂机" },
  { id: "settings", name: "设置" },
  { id: "logs", name: "日志" },
  { id: "network", name: "网络" },
];

const NAV_TOOLS: { id: PageId; name: string }[] = [
  { id: "update", name: "更新" },
  { id: "github", name: "GitHub" },
  { id: "logviewer", name: "日志查看器" },
  { id: "feedback", name: "反馈" },
];

const NAV_ABOUT: { id: PageId; name: string }[] = [
  { id: "about", name: "关于" },
  { id: "legal", name: "法律与隐私" },
];

/**
 * F9：最小自定义标题栏（decorations 由 C 组改为 false 后生效）。
 * 拖拽区 data-tauri-drag-region；三个按钮在拖拽区之外，保证可点。
 * 样式跟随主题（--side-left / --border / --danger），不要白底。
 * 纯浏览器预览时不渲染（浏览器自有窗口 chrome）。
 * A5：救援按钮（找回被停靠移出屏幕的游戏窗口）；A6：主题按钮（进设置页外观分组）。
 */
function TitleBar({
  onGoSettings,
}: {
  onGoSettings: (section: string) => void;
}) {
  const [maximized, setMaximized] = useState(false);
  const [rescueMsg, setRescueMsg] = useState<string | null>(null);
  const [rescueBusy, setRescueBusy] = useState(false);

  const act = (fn: (w: ReturnType<typeof getCurrentWindow>) => Promise<void>) => {
    try {
      void fn(getCurrentWindow()).catch(() => {
        /* 窗口操作失败时静默忽略 */
      });
    } catch {
      /* 非 Tauri 环境下 getCurrentWindow 不可用 */
    }
  };

  const toggleMaximize = () => {
    act(async (w) => {
      await w.toggleMaximize();
      setMaximized(await w.isMaximized());
    });
  };

  const onRescue = async () => {
    setRescueBusy(true);
    setRescueMsg(null);
    try {
      const r = await rescueGameWindow();
      setRescueMsg(r.message || "已找回游戏窗口");
    } catch (err) {
      setRescueMsg(friendlyInvokeError(err));
    } finally {
      setRescueBusy(false);
      window.setTimeout(() => setRescueMsg(null), 4000);
    }
  };

  return (
    <header
      className="flex h-9 shrink-0 select-none items-stretch"
      style={{
        background: "var(--side-left)",
        borderBottom: "1px solid var(--border)",
      }}
    >
      <div
        data-tauri-drag-region
        className="flex min-w-0 flex-1 items-center gap-2 px-3"
      >
        <span
          className="truncate text-xs font-semibold"
          style={{ color: "var(--text-secondary)" }}
        >
          eFootball Bot
        </span>
        {rescueMsg ? (
          <span
            className="truncate text-xs"
            style={{ color: "var(--text-secondary)" }}
          >
            {rescueMsg}
          </span>
        ) : null}
      </div>
      <div className="flex shrink-0 items-stretch">
        <button
          type="button"
          className="titlebar-btn"
          style={{ width: "auto", padding: "0 10px" }}
          aria-label="找回游戏窗口"
          title="找回被停靠移出屏幕的游戏窗口"
          disabled={rescueBusy}
          onClick={() => void onRescue()}
        >
          {rescueBusy ? "救援中…" : "救援窗口"}
        </button>
        <button
          type="button"
          className="titlebar-btn"
          style={{ width: "auto", padding: "0 10px" }}
          aria-label="主题设置"
          title="主题设置（进入设置页外观分组）"
          onClick={() => onGoSettings("外观")}
        >
          主题
        </button>
        <button
          type="button"
          className="titlebar-btn"
          aria-label="最小化"
          title="最小化"
          onClick={() => act((w) => w.minimize())}
        >
          —
        </button>
        <button
          type="button"
          className="titlebar-btn"
          aria-label={maximized ? "还原" : "最大化"}
          title={maximized ? "还原" : "最大化"}
          onClick={toggleMaximize}
        >
          {maximized ? "▣" : "▢"}
        </button>
        <button
          type="button"
          className="titlebar-btn titlebar-btn-close"
          aria-label="关闭"
          title="关闭"
          onClick={() => act((w) => w.close())}
        >
          ✕
        </button>
      </div>
    </header>
  );
}

function Shell() {
  const [page, setPage] = useState<PageId>("home");
  const [botModule, setBotModule] = useState<string | null>(null);
  const [settingsSection, setSettingsSection] = useState<string | null>(null);
  const { reduced } = useMotion();

  const goBot = (moduleId?: string) => {
    if (moduleId) setBotModule(moduleId);
    setPage("bot");
  };
  const goSettings = (section?: string) => {
    if (section) setSettingsSection(section);
    setPage("settings");
  };
  const goUpdate = () => setPage("update");

  const navButton = (item: { id: PageId; name: string }, keyPrefix: string) => {
    const active = item.id === page;
    return (
      <button
        key={`${keyPrefix}-${item.id}`}
        type="button"
        onClick={() => setPage(item.id)}
        aria-current={active ? "page" : undefined}
        className="rounded-xl px-3 py-2.5 text-left text-sm font-medium outline-none"
        style={{
          background: active ? "var(--accent)" : "transparent",
          color: active ? "var(--on-accent)" : "var(--text-primary)",
        }}
      >
        {item.name}
      </button>
    );
  };

  return (
    <ToastProvider>
      <EventToastBridge onGoLogs={() => setPage("logs")} />
      <div className="flex h-full flex-col">
      {isTauri() ? <TitleBar onGoSettings={goSettings} /> : null}
      {/* A4：全局 RunBar（运行中才出现，任何页面可见可控） */}
      <RunBar />
      <div className="flex min-h-0 flex-1">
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
        {NAV_MAIN.map((item) => navButton(item, "main"))}
        <div
          className="mt-3 px-2 text-xs font-semibold"
          style={{ color: "var(--text-muted)" }}
        >
          工具
        </div>
        {NAV_TOOLS.map((item) => navButton(item, "tools"))}
        <button
          type="button"
          onClick={() => goSettings("开发者")}
          className="rounded-xl px-3 py-2.5 text-left text-sm font-medium outline-none"
          style={{ color: "var(--text-primary)" }}
        >
          开发者
        </button>
        <div
          className="mt-3 px-2 text-xs font-semibold"
          style={{ color: "var(--text-muted)" }}
        >
          关于
        </div>
        {NAV_ABOUT.map((item) => navButton(item, "about"))}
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
              {page === "home" && (
                <ErrorBoundary resetKey={page} onGoHome={() => setPage("home")}>
                  <HomePage onGoBot={goBot} onGoUpdate={goUpdate} />
                </ErrorBoundary>
              )}
              {page === "bot" && (
                <ErrorBoundary resetKey={page} onGoHome={() => setPage("home")}>
                  <BotPage initialModule={botModule} />
                </ErrorBoundary>
              )}
              {page === "settings" && (
                <ErrorBoundary resetKey={page} onGoHome={() => setPage("home")}>
                  <SettingsPage focusSection={settingsSection} />
                </ErrorBoundary>
              )}
              {page === "logs" && (
                <ErrorBoundary resetKey={page} onGoHome={() => setPage("home")}>
                  <LogsPage />
                </ErrorBoundary>
              )}
              {page === "network" && (
                <ErrorBoundary resetKey={page} onGoHome={() => setPage("home")}>
                  <NetworkPage />
                </ErrorBoundary>
              )}
              {page === "about" && (
                <ErrorBoundary resetKey={page} onGoHome={() => setPage("home")}>
                  <AboutPage />
                </ErrorBoundary>
              )}
              {page === "update" && (
                <ErrorBoundary resetKey={page} onGoHome={() => setPage("home")}>
                  <UpdatePage />
                </ErrorBoundary>
              )}
              {page === "logviewer" && (
                <ErrorBoundary resetKey={page} onGoHome={() => setPage("home")}>
                  <LogViewerPage />
                </ErrorBoundary>
              )}
              {page === "feedback" && (
                <ErrorBoundary resetKey={page} onGoHome={() => setPage("home")}>
                  <FeedbackPage />
                </ErrorBoundary>
              )}
              {page === "legal" && (
                <ErrorBoundary resetKey={page} onGoHome={() => setPage("home")}>
                  <LegalPage />
                </ErrorBoundary>
              )}
              {page === "github" && (
                <ErrorBoundary resetKey={page} onGoHome={() => setPage("home")}>
                  <GitHubPage onGoUpdate={goUpdate} />
                </ErrorBoundary>
              )}
            </motion.div>
          </AnimatePresence>
        </div>
      </main>
      </div>
      {/* A7：底部状态栏 */}
      <StatusBar onGoSettings={goSettings} onGoUpdate={goUpdate} />
    </div>
    </ToastProvider>
  );
}

export default function App() {
  // 覆盖层窗口（label "net-overlay"）只渲染 OverlayPage。
  // 同步取 label（getCurrentWindow().label 是同步属性），不拖慢主窗口首屏；
  // 取不到 label 时（纯浏览器预览）一律渲染正常主界面。
  const [label] = useState(() => {
    try {
      return getCurrentWindow().label;
    } catch {
      return "main";
    }
  });
  const [isOverlay] = useState(() => label === "net-overlay");
  if (isOverlay) return <OverlayPage />;

  return (
    <ErrorBoundary variant="app">
      <ThemeProvider>
        <MotionProvider>
          <BotEventProvider>
            {label === "log-window" ? (
              <ToastProvider>
                <div className="h-full overflow-y-auto p-4">
                  <LogsPage />
                </div>
              </ToastProvider>
            ) : label === "preview-window" ? (
              <ToastProvider>
                <div className="h-full overflow-y-auto p-4">
                  <PreviewPanel standalone />
                </div>
              </ToastProvider>
            ) : (
              <Shell />
            )}
          </BotEventProvider>
        </MotionProvider>
      </ThemeProvider>
    </ErrorBoundary>
  );
}
