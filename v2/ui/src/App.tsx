import { lazy, Suspense, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { MouseEvent as ReactMouseEvent } from "react";
import { AnimatePresence, motion } from "framer-motion";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { MotionProvider, useMotion } from "./motion";
import { ThemeProvider } from "./theme";
import { BotEventProvider } from "./events";
import { BotStatusProvider, useBotStatus } from "./botStatus";
import {
  EventToastBridge,
  ToastProvider,
  useToast,
} from "./components/toast";
import {
  applyUpdate,
  botCancelPowerAction,
  friendlyInvokeError,
  padBackendStatus,
  previewDwmSetVisible,
  startupUpdateCheck,
} from "./api";
import { ProxyUpdateDialog, type ProxyUpdatePrompt } from "./components/ProxyUpdateDialog";
import { ViiperSetupDialog } from "./components/ViiperSetupDialog";
import { VIIPER_SETUP_EVENT, type ViiperSetupPrompt } from "./viiperSetup";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { RunBar } from "./components/RunBar";
import { StatusBar } from "./components/StatusBar";
import { PreviewPanel } from "./components/PreviewPanel";
import { setMainDwmPreviewSuspended } from "./dwmPreviewControl";
import { SideList } from "./components/SideList";
import { ThemeDialog } from "./components/ThemeDialog";
import HomePage from "./pages/HomePage";
import BotPage from "./pages/BotPage";
import { flushSettingsAutosave } from "./pages/SettingsPage";
import { moduleAutosave } from "./moduleAutosave";
import LogsPage from "./pages/LogsPage";
import OverlayPage from "./pages/OverlayPage";
import AboutPage from "./pages/AboutPage";
import TutorialPage from "./pages/TutorialPage";
import LegalPage from "./pages/LegalPage";
import ToolsPage from "./pages/ToolsPage";
import type {
  NetworkTab,
  SettingsTab,
  ToolItem,
  UpdateTab,
} from "./pages/ToolsPage";

/**
 * M3 路由壳（原版 v1.2.0 版式）：顶部通栏——左 logo、中间居中胶囊页签
 * 首页 / 挂机 / 工具 / 关于、右窗口操作区；工具页内左栏（设置 / 开发者 /
 * 更新 / GitHub / 网络监测 / 日志历史 / 反馈），关于页内左栏（关于 /
 * 法律与隐私）。切页动效按 DESIGN.md：280ms 淡入 + 8px 上浮，页内卡片组
 * 40ms 级差交错，只动 Opacity 与 RenderTransform，缓动 CubicEase
 * EaseInOut。Framer Motion 的 MotionConfig（motion.tsx）全程尊重减弱
 * 动态门控，门控开时切页无动画（PageShell 直接渲染终态）。
 *
 * E 波新增：顶栏全局 RunBar（A4）+ 窗口救援按钮（A5）+ 主题弹窗（A6，
 * 选择主题与外观风格）+ 底部 StatusBar（A7）。
 * 第四波新增：B2 事件流 provider + B5 应用内 toast（含事件桥接）+
 * B7 独立日志/预览窗口分流。
 */

const SteamQueuePage = lazy(() => import("./pages/SteamQueuePage"));

type PageId = "home" | "bot" | "steam-queue" | "tools" | "about";

const TOP_TABS: { id: PageId; name: string }[] = [
  { id: "home", name: "首页" },
  { id: "bot", name: "挂机" },
  { id: "steam-queue", name: "换号" },
  { id: "tools", name: "工具" },
  { id: "about", name: "关于" },
];

/**
 * F9：最小自定义标题栏（decorations 由 C 组改为 false 后生效）。
 * 拖拽区 data-tauri-drag-region；胶囊页签与按钮在拖拽区之外，保证可点。
 * 样式跟随主题（--side-left / --border / --danger），不要白底。
 * 纯浏览器预览时不渲染（浏览器自有窗口 chrome）。
 * A5：救援按钮（找回被停靠移出屏幕的游戏窗口）；A6：主题按钮（打开主题弹窗）。
 */
function TitleBar({
  page,
  onGoPage,
  onOpenTheme,
}: {
  page: PageId;
  onGoPage: (page: PageId) => void;
  onOpenTheme: () => void;
}) {
  const [maximized, setMaximized] = useState(false);
  const { pushToast } = useToast();
  const { rescueBusy, rescueAllowed, rescueWindow, status: windowStatus } = useBotStatus();
  const { reduced } = useMotion();

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | null = null;
    try {
      const win = getCurrentWindow();
      void win.isMaximized().then((m) => {
        if (!cancelled) setMaximized(m);
      }).catch(() => {});
      void win
        .onResized(() => {
          void win.isMaximized().then((m) => {
            if (!cancelled) setMaximized(m);
          }).catch(() => {});
        })
        .then((fn) => {
          if (cancelled) fn();
          else unlisten = fn;
        })
        .catch(() => {});
    } catch {
      /* 非 Tauri 环境忽略 */
    }
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  const act = (fn: (w: ReturnType<typeof getCurrentWindow>) => Promise<void>) => {
    try {
      // 异步失败必须记下来：窗口 IPC 被 capability 拦住时会 reject，
      // 之前这里静默吞掉，就是“最小化/最大化/关闭点了没反应、也不报错”
      // 的根因（缺 core:window:allow-* 权限）。
      void fn(getCurrentWindow()).catch((err) => {
        console.error("窗口操作失败：", err);
      });
    } catch {
      /* 非 Tauri 环境下 getCurrentWindow 不可用（浏览器预览），静默忽略 */
    }
  };

  const toggleMaximize = () => {
    act(async (w) => {
      await w.toggleMaximize();
      setMaximized(await w.isMaximized());
    });
  };

  /**
   * 整条标题栏都能拖。
   *
   * 原来只有品牌区那一小块挂了 data-tauri-drag-region，而 Tauri 判定拖动是
   * 看 mousedown 的 target 有没有该属性——按下 logo 图片或标题文字时 target
   * 是子元素，属性不在身上，于是那 28px 图标和两行字都拖不动；标题栏其余
   * 大块空白（品牌区与胶囊之间、按钮组左侧）更是完全没绑。用户体感就是
   * “窗口不好拖”。
   *
   * 这里改为自己接管：整条 header 监听 mousedown，命中可交互元素就放行，
   * 其余位置直接 startDragging()，空白处一律可拖。拖动期间给根节点加
   * window-dragging，CSS 会临时取消整窗 backdrop-filter——移动窗口时模糊
   * 每帧重算，是拖动发涩、跟手差的主要来源。
   */
  const lastDownRef = useRef(0);
  const onBarMouseDown = (e: ReactMouseEvent<HTMLElement>) => {
    if (e.button !== 0) return;
    const t = e.target as HTMLElement | null;
    if (t && t.closest("button, a, input, select, textarea, [data-no-drag]")) return;
    const now = Date.now();
    if (now - lastDownRef.current < 320) {
      // 双击标题栏：最大化 / 还原（C 版 WPF 标题栏同行为）
      lastDownRef.current = 0;
      toggleMaximize();
      return;
    }
    lastDownRef.current = now;
    const root = document.documentElement;
    root.classList.add("window-dragging");
    window.dispatchEvent(new CustomEvent("dwm-window-drag", { detail: true }));
    void (async () => {
      try {
        void previewDwmSetVisible(false).catch(() => {});
        await getCurrentWindow().startDragging();
      } catch {
        /* 浏览器预览或窗口权限缺失时静默忽略 */
      } finally {
        root.classList.remove("window-dragging");
        window.dispatchEvent(new CustomEvent("dwm-window-drag", { detail: false }));
      }
    })();
  };

  // P2（复验 3）：救援结果不再写进顶栏流内——长文案曾把左侧撑宽、
    // 居中导航右推、logo 挤成“eF…”，且 4 秒后布局不自动复位。
    // 改走右下角 toast 浮层（fixed，不占布局），顶栏宽度恒定。
  const onRescue = async () => {
    try {
      const message = await rescueWindow();
      pushToast({
        title: message,
        level: "info",
      });
    } catch (err) {
      pushToast({
        title: "救援窗口失败",
        body: friendlyInvokeError(err),
        level: "error",
      });
    }
  };

  return (
    <header
      onMouseDown={onBarMouseDown}
      className="app-titlebar flex shrink-0 select-none items-center"
      style={{
        height: 52,
        paddingLeft: 14,
        background: "var(--side-left)",
        borderBottom: "1px solid var(--border)",
      }}
    >
      {/* 品牌区：与原版 TopBar 同款——28px 徽标 + 两行标题，右侧留 26px 再接胶囊 */}
      <div
        className="app-title-brand flex shrink-0 items-center"
      >
        <img
          src="/brandmark.png"
          alt=""
          width={28}
          height={28}
          className="h-7 w-7 shrink-0 rounded-lg"
        />
        <span className="app-title-label ml-[9px] min-w-0 leading-tight">
          <span className="block truncate text-[13px] font-semibold">
            eFootball 挂机助手
          </span>
          <span
            className="mt-[2px] block truncate text-[10.5px]"
            style={{ color: "var(--text-secondary)" }}
          >
            自动化控制台
          </span>
        </span>
      </div>

      {/* 顶部胶囊页签（原版：紧贴品牌区左对齐，不居中） */}
      <nav
        className="app-title-nav flex shrink-0 items-center gap-1 rounded-full"
        style={{
          padding: 3,
          background: "var(--side-left)",
          border: "1px solid var(--border)",
        }}
        data-no-drag
        aria-label="主导航"
      >
        {TOP_TABS.map((t) => {
          const active = t.id === page;
          return (
            <button
              key={t.id}
              type="button"
              onClick={() => onGoPage(t.id)}
              aria-current={active ? "page" : undefined}
              className={`app-title-tab relative h-9 cursor-pointer rounded-[18px] text-[13.5px] font-semibold outline-none transition-colors duration-150 active:scale-[0.98] ${
                active ? "" : "hover:bg-white/8"
              }`}
              style={{
                color: active ? "var(--text-primary)" : "var(--text-secondary)",
              }}
            >
              {active ? (
                reduced ? (
                  <span
                    aria-hidden="true"
                    className="nav-active-pill pointer-events-none absolute inset-0 rounded-[18px] shadow-sm"
                    style={{
                      background:
                        "var(--selection)",
                      border: "1px solid var(--selection-edge)",
                    }}
                  />
                ) : (
                  <motion.span
                    layoutId="top-tab-pill"
                    aria-hidden="true"
                    transition={{ type: "spring", stiffness: 420, damping: 34 }}
                    className="nav-active-pill pointer-events-none absolute inset-0 rounded-[18px] shadow-sm"
                    style={{
                      background:
                        "var(--selection)",
                      border: "1px solid var(--selection-edge)",
                    }}
                  />
                )
              ) : null}
              <span className="relative z-10">{t.name}</span>
              {active ? (
                reduced ? (
                  <span
                    aria-hidden="true"
                    className="pointer-events-none absolute bottom-1 left-1/2 z-10 h-[2.5px] w-[26px] -translate-x-1/2 rounded-full"
                    style={{ background: "var(--accent)" }}
                  />
                ) : (
                  <motion.span
                    layoutId="top-tab-indicator"
                    aria-hidden="true"
                    transition={{ type: "spring", stiffness: 420, damping: 34 }}
                    className="pointer-events-none absolute bottom-1 left-1/2 z-10 h-[2.5px] w-[26px] -translate-x-1/2 rounded-full"
                    style={{ background: "var(--accent)" }}
                  />
                )
              ) : null}
            </button>
          );
        })}
      </nav>

      <div className="flex min-w-0 flex-1 items-center justify-end" style={{ gap: 6 }}>
        {/* 原版顶栏内胶囊运行条 + 救窗 + 主题与系统按钮保持 12px 间距 */}
        <div className="mr-2 flex min-w-0 items-center gap-1.5" data-no-drag>
          <RunBar inline />
        <button
          type="button"
          className="titlebar-btn transition-colors hover:border-white/25"
          style={{
            width: 32,
            height: 32,
            padding: 0,
            borderRadius: 8,
            background: "var(--card)",
            border: "1px solid var(--border)",
            color: "var(--text-primary)",
          }}
          aria-label="窗口防卡死"
          title={windowStatus?.running ? "挂机中可关闭后台停靠查看窗口。手动操作前请暂停或停止挂机。"
            : "窗口防卡死：停止挂机后恢复并核验遗留窗口记录"}
          disabled={rescueBusy || !rescueAllowed}
          onClick={() => void onRescue()}
        >
          {rescueBusy ? (
            <svg
              className="h-[18px] w-[18px] motion-safe:animate-spin"
              viewBox="0 0 24 24"
              fill="none"
              aria-hidden="true"
            >
              <circle
                cx="12"
                cy="12"
                r="9"
                stroke="currentColor"
                strokeOpacity="0.25"
                strokeWidth="2"
              />
              <path
                d="M21 12a9 9 0 0 0-9-9"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
              />
            </svg>
          ) : (
            <svg
              width="18"
              height="18"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <path d="M4 9V5.5A1.5 1.5 0 0 1 5.5 4H9 M15 4h3.5A1.5 1.5 0 0 1 20 5.5V9 M20 15v3.5a1.5 1.5 0 0 1-1.5 1.5H15 M9 20H5.5A1.5 1.5 0 0 1 4 18.5V15 M9.5 12h5 M12 9.5v5" />
            </svg>
          )}
        </button>
        <button
          type="button"
          className="titlebar-btn transition-colors hover:border-white/25"
          style={{
            width: 32,
            height: 32,
            padding: 0,
            borderRadius: 8,
            background: "var(--card)",
            border: "1px solid var(--border)",
            color: "var(--text-primary)",
          }}
          aria-label="主题与外观"
          title="切换 6 套主题与外观风格（黑曜极夜 / 霜银流光 / 玄夜幻紫 / 翡翠绿茵 / 绯焰流火 / 天蓝晴空）"
          onClick={onOpenTheme}
        >
          <svg
            width="18"
            height="18"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="M12 3a9 9 0 1 0 0 18c.9 0 1.5-.8 1.3-1.6-.2-1 .6-1.9 1.6-1.9h1.5A3.6 3.6 0 0 0 21 13c0-5.2-4-8.8-9-8.8Z" />
            <circle cx="8" cy="11" r="1" fill="currentColor" stroke="none" />
            <circle cx="11.2" cy="7.6" r="1" fill="currentColor" stroke="none" />
            <circle cx="15.5" cy="9" r="1" fill="currentColor" stroke="none" />
          </svg>
        </button>
        </div>
        <button
          type="button"
          className="titlebar-btn transition-colors hover:border-white/25"
          aria-label="最小化"
          title="最小化"
          onClick={() => act((w) => w.minimize())}
        >
          <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
            <path d="M0 5h10" stroke="currentColor" strokeWidth="1" />
          </svg>
        </button>
        <button
          type="button"
          className="titlebar-btn transition-colors hover:border-white/25"
          aria-label={maximized ? "还原" : "最大化"}
          title={maximized ? "还原" : "最大化"}
          onClick={toggleMaximize}
        >
          {maximized ? (
            <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
              <rect x="0.5" y="2.5" width="7" height="7" stroke="currentColor" strokeWidth="1" />
              <path d="M2.5 0.5h7v7" stroke="currentColor" strokeWidth="1" />
            </svg>
          ) : (
            <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
              <rect x="0.5" y="0.5" width="9" height="9" stroke="currentColor" strokeWidth="1" />
            </svg>
          )}
        </button>
        <button
          type="button"
          className="titlebar-btn titlebar-btn-close"
          aria-label="关闭"
          title="关闭"
          onClick={() => act(async (w) => {
            const [modOk, settingsOk] = await Promise.all([
              moduleAutosave.flush(),
              flushSettingsAutosave(),
            ]);
            if ((modOk && settingsOk) || window.confirm("部分设置未能保存，仍要关闭吗？")) {
              await w.close();
            }
          })}
        >
          <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
            <path d="M0.5 0.5l9 9M9.5 0.5l-9 9" stroke="currentColor" strokeWidth="1" />
          </svg>
        </button>
      </div>
    </header>
  );
}

/**
 * 启动时自动检查更新（C# `AutoCheckUpdateOnStartupAsync` 同款）：
 * Shell 挂载时调一次 `startup_update_check`；检查失败静默（不打扰，
 * 后端已记 update.log）；发现可安装新版且「自动下载安装」开 →
 * toast 后立即调 `applyUpdate` 安装重启（本次启动即执行，不是
 * “下次启动生效”）；发现新版但开关关 → toast 提示，可点跳转到更新页。
 * 必须放在 ToastProvider 内才能用 toast；只跑一次（StrictMode 双挂载
 * 也由 doneRef 挡住）。
 */
function StartupUpdateWatcher({ onGoUpdate }: { onGoUpdate: () => void }) {
  const { pushToast } = useToast();
  const doneRef = useRef(false);
  useEffect(() => {
    if (doneRef.current) return;
    doneRef.current = true;
    void startupUpdateCheck()
      .then((r) => {
        if (!r.checked || !r.available) return;
        if (r.can_install && r.auto_download_install) {
          pushToast({
            title: `发现新版本 ${r.latest_version}，正在自动下载安装，应用即将重启…`,
            level: "info",
          });
          void applyUpdate().catch((err) => {
            pushToast({
              title: `自动安装失败：${friendlyInvokeError(err)}`,
              level: "error",
              actionLabel: "去更新页",
              onAction: onGoUpdate,
            });
          });
        } else {
          pushToast({
            title: `发现新版本 ${r.latest_version}`,
            body: r.can_install
              ? "可到「工具 > 更新」安装。"
              : "无法自动安装，可前往「工具 > 更新」查看手动更新方式。",
            level: "info",
            actionLabel: "去更新页",
            onAction: onGoUpdate,
          });
        }
      })
      .catch(() => {
        /* 启动检查失败不打扰用户（后端已记 update.log） */
      });
  }, [pushToast, onGoUpdate]);
  return null;
}

function PowerActionBanner({ isHome }: { isHome: boolean }) {
  const { status, updateStatus } = useBotStatus();
  const [cancellingPower, setCancellingPower] = useState(false);
  const [powerPeak, setPowerPeak] = useState<{ action: string; peak: number } | null>(null);
  const powerAction = status?.pending_power_action ?? null;
  const powerRem = status?.pending_power_remaining_secs ?? 0;
  useEffect(() => {
    if (!powerAction) {
      setPowerPeak(null);
      return;
    }
    setPowerPeak((prev) => {
      if (prev && prev.action === powerAction) {
        return powerRem <= prev.peak ? prev : { action: powerAction, peak: powerRem };
      }
      return { action: powerAction, peak: Math.max(1, powerRem) };
    });
  }, [powerAction, powerRem]);
  if (!powerAction) return null;
  const powerDenominator =
    powerPeak && powerPeak.action === powerAction ? powerPeak.peak : Math.max(1, powerRem);
  const powerPct = Math.min(100, Math.max(0, (powerRem / powerDenominator) * 100));
  return (
    <div
      className={`mb-3 overflow-hidden rounded-lg text-xs ${isHome ? "" : "mx-4 mt-3"}`}
      style={{
        background: "color-mix(in srgb, var(--warn) 12%, var(--surface-subtle))",
        border: "1px solid color-mix(in srgb, var(--warn) 38%, transparent)",
        color: "var(--text-primary)",
      }}
    >
      <div className="flex items-center justify-between gap-3 px-3.5 py-2">
        <span className="flex min-w-0 items-center gap-2">
          <span
            className="h-2 w-2 shrink-0 rounded-full"
            style={{ background: "var(--warn)" }}
            aria-hidden="true"
          />
          <span>
            挂机已达标，将在{" "}
            <b className="tabular-nums">{powerRem}</b>{" "}
            {powerAction === "shutdown" ? "秒后自动关机（非强制）" : "秒后进入睡眠"}
          </span>
        </span>
        <button
          type="button"
          disabled={cancellingPower}
          onClick={() => {
            setCancellingPower(true);
            void botCancelPowerAction()
              .then((next) => updateStatus(next))
              .catch((err) => console.warn("cancel power action failed:", err))
              .finally(() => setCancellingPower(false));
          }}
          className="shrink-0 rounded-md px-2.5 py-1 font-medium transition-opacity hover:opacity-90 disabled:opacity-50"
          style={{
            background: "color-mix(in srgb, var(--warn) 22%, transparent)",
            border: "1px solid color-mix(in srgb, var(--warn) 48%, transparent)",
            color: "var(--text-primary)",
          }}
        >
          {powerAction === "shutdown" ? "取消关机" : "取消睡眠"}
        </button>
      </div>
      <div
        className="h-[3px] w-full"
        style={{ background: "color-mix(in srgb, var(--warn) 16%, transparent)" }}
        aria-hidden="true"
      >
        <div
          className="h-full transition-[width] duration-700 ease-linear"
          style={{ width: `${powerPct}%`, background: "var(--warn)" }}
        />
      </div>
    </div>
  );
}

function Shell() {
  const [page, setPage] = useState<PageId>("home");
  const [botModule, setBotModule] = useState<string | null>(null);
  const [aboutTab, setAboutTab] = useState<"about" | "tutorial" | "legal">("about");
  const [focusSwapTutorial, setFocusSwapTutorial] = useState(false);
  const [toolItem, setToolItem] = useState<ToolItem>("settings");
  const [settingsTab, setSettingsTab] = useState<SettingsTab>("anti");
  const [networkTab, setNetworkTab] = useState<NetworkTab>("ping");
  const [updateTab, setUpdateTab] = useState<UpdateTab>("auto");
  const [themeOpen, setThemeOpen] = useState(false);
  const [proxyUpdatePrompt, setProxyUpdatePrompt] = useState<ProxyUpdatePrompt | null>(null);
  const [viiperPrompt, setViiperPrompt] = useState<ViiperSetupPrompt | null>(null);
  useEffect(() => {
    const onSetup = (event: Event) => setViiperPrompt((event as CustomEvent<ViiperSetupPrompt>).detail);
    window.addEventListener(VIIPER_SETUP_EVENT, onSetup);
    return () => window.removeEventListener(VIIPER_SETUP_EVENT, onSetup);
  }, []);
  const proxyCheckedRef = useRef(false);
  const { reduced } = useMotion();

  useEffect(() => {
    if (proxyCheckedRef.current) return;
    proxyCheckedRef.current = true;
    void padBackendStatus()
      .then((s) => {
        if (s.backend === "XInputProxy" && s.proxy_outdated) {
          setProxyUpdatePrompt({
            reason: s.proxy_outdated_reason ?? "游戏目录中的代理 DLL 版本较旧，建议更新。",
            gameRunning: s.game_running,
            gameDir: s.game_dir,
          });
        }
      })
      .catch(() => {});
  }, []);

  const goBot = useCallback((moduleId?: string) => {
    if (moduleId) setBotModule(moduleId);
    setPage("bot");
  }, []);
  const goTools = useCallback((
    item: ToolItem,
    opts?: {
      settingsTab?: SettingsTab;
      networkTab?: NetworkTab;
      updateTab?: UpdateTab;
    },
  ) => {
    setToolItem(item);
    if (opts?.settingsTab) setSettingsTab(opts.settingsTab);
    if (opts?.networkTab) setNetworkTab(opts.networkTab);
    if (opts?.updateTab) setUpdateTab(opts.updateTab);
    setPage("tools");
  }, []);

  const goUpdate = useCallback(() => goTools("update", { updateTab: "auto" }), [goTools]);
  const goLogs = useCallback(() => goTools("diagnostics"), [goTools]);
  const goSettings = useCallback(() => goTools("settings"), [goTools]);
  const goSwapTutorial = useCallback(() => {
    setFocusSwapTutorial(true);
    setAboutTab("tutorial");
    setPage("about");
  }, []);
  const goHome = useCallback(() => setPage("home"), []);
  const openTheme = useCallback(() => setThemeOpen(true), []);

  const suspendDwm =
    page !== "bot" ||
    themeOpen ||
    Boolean(viiperPrompt) ||
    Boolean(proxyUpdatePrompt);

  useLayoutEffect(() => {
    setMainDwmPreviewSuspended(suspendDwm);
    if (suspendDwm) {
      void previewDwmSetVisible(false).catch(() => {});
    }
  }, [suspendDwm]);

  useEffect(() => () => {
    setMainDwmPreviewSuspended(false);
  }, []);

  const onSelectPage = useCallback((next: PageId) => {
    if (next !== "bot") {
      // 点击切页的同一帧立即隐藏原生 DWM 缩略图，避免 150ms 退出动画期间仍浮在顶层。
      setMainDwmPreviewSuspended(true);
      void previewDwmSetVisible(false).catch(() => {});
    }
    setPage(next);
  }, []);

  return (
    <ToastProvider>
      <EventToastBridge onGoLogs={goLogs} />
      <StartupUpdateWatcher onGoUpdate={goUpdate} />
      <div className="app-shell flex h-full flex-col">
      {/*
        * 顶栏（含胶囊导航）始终渲染：旧侧栏导航在纯浏览器预览下也有，
        * 只在 Tauri 下渲染会让浏览器预览失去导航。窗口按钮在浏览器下
        * 静默无操作（act 内 try/catch），救援/主题按钮照常可用。
        */}
      <TitleBar
        page={page}
        onGoPage={onSelectPage}
        onOpenTheme={openTheme}
      />
      {/* A4：全局 RunBar 已按原版并入顶栏（见 TitleBar 右侧胶囊），此处不再占一整行 */}
      {/* 内容区：原版没有全局左轨道 —— 左栏属于各页面自己（挂机=游戏模块、
          工具=工具项、关于=关于项），首页占满整宽。这里只放页面容器。 */}
      <div className="flex min-h-0 flex-1">
        {/* overflow-x-hidden：content 区只纵向滚。`overflow-y-auto` 会把另一轴的
            visible 算成 auto，任何一处超宽都会长出整页横向滚动条（设置页长路径踩过）。 */}
        <main
          className={
            page === "home"
              ? "min-w-0 flex-1 overflow-x-hidden overflow-y-auto"
              : "flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden"
          }
        >
        <div
          className={page === "home" ? "" : "flex h-full min-h-0 flex-1 flex-col"}
          style={page === "home" ? { padding: "18px 20px" } : undefined}
        >
          <PowerActionBanner isHome={page === "home"} />
          <AnimatePresence mode="wait">
            <motion.div
              key={page}
              className={page === "home" ? "" : "h-full min-h-0 flex-1"}
              initial={reduced ? false : { opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={reduced ? undefined : { opacity: 0 }}
              transition={
                reduced
                  ? { duration: 0 }
                  : { duration: 0.15, ease: "easeOut" }
              }
            >
              {page === "home" && (
                <ErrorBoundary resetKey={page} onGoHome={goHome}>
                  <HomePage
                    onGoBot={goBot}
                    onGoUpdate={goUpdate}
                    onGoLogs={goLogs}
                    onGoSettings={goSettings}
                  />
                </ErrorBoundary>
              )}
              {page === "bot" && (
                <ErrorBoundary resetKey={page} onGoHome={goHome}>
                  <BotPage
                    initialModule={botModule}
                    onSelectedChange={setBotModule}
                    onSwapTutorial={goSwapTutorial}
                  />
                </ErrorBoundary>
              )}
              {page === "steam-queue" && (
                <ErrorBoundary resetKey={page} onGoHome={() => setPage("home")}>
                  <Suspense fallback={<div className="p-5 text-sm">正在打开换号…</div>}>
                    <SteamQueuePage onGoBot={goBot} />
                  </Suspense>
                </ErrorBoundary>
              )}
              {page === "tools" && (
                <ErrorBoundary resetKey={page} onGoHome={() => setPage("home")}>
                  <ToolsPage
                    item={toolItem}
                    onItemChange={setToolItem}
                    settingsTab={settingsTab}
                    onSettingsTabChange={setSettingsTab}
                    networkTab={networkTab}
                    onNetworkTabChange={setNetworkTab}
                    updateTab={updateTab}
                    onUpdateTabChange={setUpdateTab}
                    onGoUpdate={goUpdate}
                  />
                </ErrorBoundary>
              )}
              {page === "about" && (
                <ErrorBoundary resetKey={page} onGoHome={() => setPage("home")}>
                  <div className="about-shell flex h-full min-h-0 flex-col lg:flex-row">
                    <SideList
                      title="关于"
                      compact
                      active={aboutTab}
                      onSelect={(id) => { setFocusSwapTutorial(false); setAboutTab(id as "about" | "tutorial" | "legal"); }}
                      items={[
                        {
                          id: "about",
                          name: "关于",
                          icon: (
                            <svg
                              width="18"
                              height="18"
                              viewBox="0 0 24 24"
                              fill="none"
                              stroke="currentColor"
                              strokeWidth="1.8"
                              strokeLinecap="round"
                              strokeLinejoin="round"
                              aria-hidden="true"
                            >
                              <path d="M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0Z M12 11.2v5 M12 7.4v.4" />
                            </svg>
                          ),
                        },
                        {
                          id: "tutorial",
                          name: "使用教程",
                          icon: (
                            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                              strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                              <path d="M12 6c-3-2-6-2-9-1v14c3-1 6-1 9 1 3-2 6-2 9-1V5c-3-1-6-1-9 1Zm0 0v14" />
                            </svg>
                          ),
                        },
                        {
                          id: "legal",
                          name: "法律与隐私",
                          icon: (
                            <svg
                              width="18"
                              height="18"
                              viewBox="0 0 24 24"
                              fill="none"
                              stroke="currentColor"
                              strokeWidth="1.8"
                              strokeLinecap="round"
                              strokeLinejoin="round"
                              aria-hidden="true"
                            >
                              <path d="M12 3l7 3v5.2c0 4.3-2.9 7.4-7 8.8-4.1-1.4-7-4.5-7-8.8V6l7-3Z M9.3 12.1l1.9 1.9 3.6-3.7" />
                            </svg>
                          ),
                        },
                      ]}
                    />
                    <div className="h-full min-h-0 min-w-0 flex-1 overflow-y-auto px-5 py-[18px]">
                      {aboutTab === "about" ? <AboutPage onFeedback={() => goTools("feedback")} /> : aboutTab === "tutorial" ? <TutorialPage focusSwap={focusSwapTutorial} onViewLegal={() => { setFocusSwapTutorial(false); setAboutTab("legal"); }} /> : <LegalPage />}
                    </div>
                  </div>
                </ErrorBoundary>
              )}
            </motion.div>
          </AnimatePresence>
        </div>
        </main>
      </div>
      {/* A7：底部状态栏 */}
      <StatusBar onGoUpdate={goUpdate} onFeedback={() => goTools("feedback")} />
      {themeOpen ? <ThemeDialog onClose={() => setThemeOpen(false)} /> : null}
      {!themeOpen && !viiperPrompt && proxyUpdatePrompt ? (
        <ProxyUpdateDialog
          {...proxyUpdatePrompt}
          onClose={() => setProxyUpdatePrompt(null)}
        />
      ) : null}
      {viiperPrompt ? (
        <ViiperSetupDialog issue={viiperPrompt} onClose={() => setViiperPrompt(null)} />
      ) : null}
    </div>
    </ToastProvider>
  );
}

export default function App() {
  // 独立窗口按 label 分渲染（预览窗口/日志窗口）；取不到 label 时
  //（纯浏览器预览）一律渲染正常主界面。
  const [label] = useState(() => {
    try {
      return getCurrentWindow().label;
    } catch {
      return "main";
    }
  });
  return (
    <ErrorBoundary variant="app">
      <ThemeProvider>
        <MotionProvider>
          <BotEventProvider>
            {label === "overlay" ? (
              <OverlayPage />
            ) : label === "log-window" ? (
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
              <BotStatusProvider>
                <Shell />
              </BotStatusProvider>
            )}
          </BotEventProvider>
        </MotionProvider>
      </ThemeProvider>
    </ErrorBoundary>
  );
}
