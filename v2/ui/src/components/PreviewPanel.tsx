import { memo, useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  friendlyInvokeError,
  previewDwmDetach,
  previewDwmSetVisible,
  previewDwmStatus,
  previewDwmSync,
  previewFrameIfNew,
  previewStart,
  previewStatus,
  previewStop,
} from "../api";
import type { PreviewFrameDto, PreviewStatusDto } from "../api";
import { openStandaloneWindow } from "../openWindow";
import { createGuardedPolling, createPollLane } from "../guardedPolling";
import {
  isMainDwmPreviewSuspended,
  subscribeMainDwmPreviewSuspend,
} from "../dwmPreviewControl";
import {
  AccentButton,
  Card,
  GhostButton,
  Muted,
  SectionTitle,
} from "./ui";

/**
 * 实时预览面板。
 *
 * 两条路，按 C# 1.2.6 的取舍：
 *
 * - **DWM 零拷贝缩略图（首选）**：`DwmRegisterThumbnail(本窗口 ← 游戏窗口)`，
 *   之后每帧由 DWM 在合成阶段直接搬运，不抓帧、不编码、不走 IPC，帧率等于
 *   显示器刷新率、CPU ≈ 0。后端 `dwm_preview.rs` 负责注册与摆位，前端只把
 *   预览框的物理像素矩形报过去（每 300ms 同步一次，位置没变就不发 IPC）。
 * - **帧流（兜底）**：DWM 不可用（找不到游戏窗口、DWM 拒绝注册、独占全屏、
 *   游戏窗口没有合成表面）时退回帧环 PNG 轮询。这条路的帧率上限就是轮询
 *   频率，观感明显比 DWM 卡，所以 DWM 一生效就停掉轮询，不白烧 IPC 与解码。
 *
 */
const POLL_FLOOR_MS = 500;
/** DWM 摆位同步周期：窗口拖动/右栏拖宽时跟手，又不至于每帧都发 IPC。 */
const DWM_SYNC_MS = 300;
const STATUS_POLL_MS = 1000;
const frameLane = createPollLane();
const dwmLane = createPollLane();
const standaloneLane = createPollLane();

export const PreviewPanel = memo(function PreviewPanel({
  intervalMs,
  standalone = false,
  bare = false,
  captureEpoch,
}: {
  /** 设置里的 PreviewIntervalMs（默认 50ms）；帧流轮询下限 500ms。 */
  intervalMs?: number;
  /** 重启/暂停挂机会话时屏蔽上个状态的捕获结果。 */
  captureEpoch?: string;
  /** 独立预览窗口内渲染时隐藏“独立窗口”按钮。 */
  standalone?: boolean;
  /**
   * bare：挂机页右栏内嵌时只渲染画面框本身（不套 Card、不带标题与按钮），
   * 外层卡片与“开启预览”开关由右栏自己管。
   */
  bare?: boolean;
}) {
  const effectiveInterval = Math.max(
    POLL_FLOOR_MS,
    Math.min(10000, intervalMs ?? 1000),
  );
  const [frame, setFrame] = useState<PreviewFrameDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [paused, setPaused] = useState(false);
  const [windowMsg, setWindowMsg] = useState<string | null>(null);
  // 独立预览状态（分态文案的依据）；只在字段变化时才 setState。
  const [status, setStatus] = useState<PreviewStatusDto | null>(null);
  const statusRef = useRef<PreviewStatusDto | null>(null);
  const [autoStartError, setAutoStartError] = useState<string | null>(null);
  const lastAtRef = useRef<string | null>(null);
  const [frameReader] = useState(() => createGuardedPolling(frameLane));

  const [dwmState, setDwmState] = useState<"probing" | "on" | "fail">("probing");
  const [dwmMsg, setDwmMsg] = useState<string | null>(null);
  const [sourceAspect, setSourceAspect] = useState<number>(16 / 9);
  const boxRef = useRef<HTMLDivElement | null>(null);

  const useDwm = dwmState === "on";
  const frameFallback = dwmState === "fail";
  const statusReadAt = useRef<number | null>(null);

  useEffect(() => {
    frameReader.invalidate();
    lastAtRef.current = null;
    statusRef.current = null;
    statusReadAt.current = null;
    setStatus(null);
    setFrame(null);
    setError(null);
    setDwmState((prev) => (prev === "fail" ? "probing" : prev));
  }, [captureEpoch, frameReader]);

  // ---- 帧流：DWM 生效时不轮询（省 IPC 与 base64 解码）；DWM 失败/未启用时照旧 ----
  const fetchFrame = useCallback((refresh = false) => frameReader.run(async (isCurrent) => {
    if (document.hidden) return;
    let statusError: string | null = null;
    const now = performance.now();
    if (refresh || statusReadAt.current === null || now - statusReadAt.current >= STATUS_POLL_MS) {
      statusReadAt.current = now;
      try {
        const next = await previewStatus();
        if (!isCurrent()) return;
        if (!next.has_frame) {
          lastAtRef.current = null;
          setFrame(null);
        }
        const prev = statusRef.current;
        if (
          !prev ||
          prev.running !== next.running ||
          prev.error !== next.error ||
          prev.has_frame !== next.has_frame ||
          prev.black !== next.black ||
          prev.stale !== next.stale
        ) {
          statusRef.current = next;
          setStatus(next);
        }
      } catch (err) {
        // 状态读失败不挡取帧，保留上次画面。
        statusError = friendlyInvokeError(err);
      }
    }
    if (!isCurrent()) return;
    try {
      const next = await previewFrameIfNew(lastAtRef.current);
      if (!isCurrent()) return;
      if (next) {
        lastAtRef.current = next.at;
        setFrame(next);
      }
      setError(next ? null : statusError);
    } catch (err) {
      if (isCurrent()) setError(friendlyInvokeError(err));
    }
  }, refresh), [frameReader]);

  useEffect(() => {
    if (!frameFallback || paused) return;
    const dispose = frameReader.connect();
    void fetchFrame(true);
    let timer: number | undefined;
    const stopTimer = () => {
      if (timer !== undefined) window.clearInterval(timer);
      timer = undefined;
    };
    const startTimer = () => {
      if (!document.hidden && timer === undefined) {
        timer = window.setInterval(() => void fetchFrame(), effectiveInterval);
      }
    };
    startTimer();
    const onVisible = () => {
      if (document.hidden) {
        stopTimer();
        frameReader.invalidate();
      } else {
        void fetchFrame(true);
        startTimer();
      }
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      dispose();
      stopTimer();
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [fetchFrame, frameReader, effectiveInterval, frameFallback, paused, captureEpoch]);

  // ---- DWM 摆位同步：事件驱动（拖动/调宽/滚动/缩放）+ 帧合流 + 每秒健康自检 ----
  useEffect(() => {
    if (frameFallback) return;
    let cancelled = false;
    let raf = 0;
    let lastKey = "";
    let hiddenByClip = false;
    let dragging = false;
    let suspended = !standalone && isMainDwmPreviewSuspended();
    let syncing = false;
    let pendingSync = false;

    const findScrollClip = (el: HTMLElement): DOMRect | null => {
      let cur = el.parentElement;
      while (cur && cur !== document.body) {
        const st = getComputedStyle(cur);
        if (/(auto|scroll|hidden|clip)/.test(st.overflowY) || /(auto|scroll|hidden|clip)/.test(st.overflowX)) {
          return cur.getBoundingClientRect();
        }
        cur = cur.parentElement;
      }
      return null;
    };

    const hideTemp = (immediate = false) => {
      if (hiddenByClip && !immediate) return;
      hiddenByClip = true;
      lastKey = "";
      if (immediate) {
        // 先直发隐藏，不等 dwmLane 前序请求结束，避免切页动画首帧仍残影。
        void previewDwmSetVisible(false).catch(() => {});
      }
      void dwmLane(async () => {
        if (!cancelled && (suspended || hiddenByClip)) await previewDwmSetVisible(false);
      }).catch(() => {});
    };

    const syncNow = async () => {
      if (cancelled || dragging || suspended) return;
      if (syncing) {
        pendingSync = true;
        return;
      }
      syncing = true;
      try {
        const el = boxRef.current;
        if (!el) return;
        const r = el.getBoundingClientRect();
        if (r.width < 16 || r.height < 16) {
          hideTemp();
          return;
        }
        // 越界 / 滚动裁剪保护：被滚动容器裁掉或滑出视口时隐藏缩略图，防止浮在顶栏/底栏上乱飘
        const clip = findScrollClip(el);
        const visLeft = Math.max(0, r.left, clip ? clip.left : 0);
        const visTop = Math.max(0, r.top, clip ? clip.top : 0);
        const visRight = Math.min(window.innerWidth, r.right, clip ? clip.right : window.innerWidth);
        const visBottom = Math.min(window.innerHeight, r.bottom, clip ? clip.bottom : window.innerHeight);
        if (
          visRight - visLeft < 16 ||
          visBottom - visTop < 16 ||
          (clip && (r.top < clip.top - 4 || r.bottom > clip.bottom + 4))
        ) {
          hideTemp();
          return;
        }
        const dpr = window.devicePixelRatio || 1;
        const inset = 0;
        const x = Math.round(r.left * dpr) + inset;
        const y = Math.round(r.top * dpr) + inset;
        const w = Math.round(r.width * dpr) - inset * 2;
        const h = Math.round(r.height * dpr) - inset * 2;
        const key = `${x},${y},${w},${h}`;
        if (key === lastKey && !hiddenByClip) return;
        lastKey = key;
        hiddenByClip = false;
        await dwmLane(async () => {
          if (cancelled || dragging || suspended || hiddenByClip || key !== lastKey) return;
          try {
            const info = await previewDwmSync(x, y, w, h);
            if (!cancelled && !dragging && !suspended && !hiddenByClip && key === lastKey) {
              if (info.source_width > 0 && info.source_height > 0) {
                const ratio = Math.min(4, Math.max(0.5, info.source_width / info.source_height));
                setSourceAspect((prev) => (Math.abs(ratio - prev) > 0.01 ? ratio : prev));
              }
              frameReader.invalidate();
              setDwmState("on");
              setDwmMsg(info.message);
            }
          } catch (err) {
            if (!cancelled && !dragging && !suspended && !hiddenByClip && key === lastKey) {
              setDwmState("fail");
              setDwmMsg(friendlyInvokeError(err));
            }
          }
        });
      } finally {
        syncing = false;
        if (pendingSync && !cancelled && !dragging && !suspended) {
          pendingSync = false;
          scheduleSync();
        }
      }
    };

    const scheduleSync = () => {
      if (cancelled || dragging || suspended) return;
      if (raf) cancelAnimationFrame(raf);
      raf = requestAnimationFrame(() => {
        raf = 0;
        void syncNow();
      });
    };

    const onDragEvent = (ev: Event) => {
      const next = Boolean((ev as CustomEvent<boolean>).detail);
      dragging = next;
      if (next) {
        if (raf) {
          cancelAnimationFrame(raf);
          raf = 0;
        }
        hideTemp();
      } else {
        scheduleSync();
      }
    };

    const unsubscribeSuspend = standalone
      ? () => {}
      : subscribeMainDwmPreviewSuspend((next) => {
          suspended = next;
          if (next) {
            if (raf) {
              cancelAnimationFrame(raf);
              raf = 0;
            }
            hideTemp(true);
          } else {
            hiddenByClip = false;
            scheduleSync();
          }
        });

    window.addEventListener("dwm-window-drag", onDragEvent);
    window.addEventListener("resize", scheduleSync);
    window.addEventListener("scroll", scheduleSync, true);

    const ro = new ResizeObserver(scheduleSync);
    if (boxRef.current) ro.observe(boxRef.current);
    ro.observe(document.body);

    let unlistenResize: (() => void) | null = null;
    let unlistenMoved: (() => void) | null = null;
    let unlistenScale: (() => void) | null = null;
    try {
      const win = getCurrentWindow();
      void win.onResized(scheduleSync).then((fn) => {
        if (cancelled) fn();
        else unlistenResize = fn;
      }).catch(() => {});
      void win.onMoved(scheduleSync).then((fn) => {
        if (cancelled) fn();
        else unlistenMoved = fn;
      }).catch(() => {});
      void win.onScaleChanged(scheduleSync).then((fn) => {
        if (cancelled) fn();
        else unlistenScale = fn;
      }).catch(() => {});
    } catch {
      /* 非 Tauri 浏览器预览忽略 */
    }

    // 兜底：300ms 轻同步（捕获纯 CSS 布局变化）+ 1s 源表面健康自检
    let lastHealth = 0;
    let checkingHealth = false;
    const timer = window.setInterval(() => {
      if (cancelled || dragging || suspended) return;
      scheduleSync();
      const now = Date.now();
      if (checkingHealth || hiddenByClip || now - lastHealth < 1000) return;
      checkingHealth = true;
      lastHealth = now;
      const key = lastKey;
      void dwmLane(async () => {
        if (cancelled || dragging || suspended || hiddenByClip || !key || key !== lastKey) return;
        const ok = await previewDwmStatus();
        if (!cancelled && !dragging && !suspended && !hiddenByClip && key === lastKey && !ok) {
          setDwmState("fail");
          setDwmMsg("游戏画面暂时无合成表面（最小化 / 独占全屏 / 停靠到屏幕外）");
        }
      }).catch(() => {
        /* 自检失败不切模式，下一拍再试 */
      }).finally(() => {
        checkingHealth = false;
      });
    }, DWM_SYNC_MS);

    if (suspended) {
      hideTemp(true);
    } else {
      scheduleSync();
    }
    return () => {
      cancelled = true;
      if (raf) cancelAnimationFrame(raf);
      window.clearInterval(timer);
      unsubscribeSuspend();
      window.removeEventListener("dwm-window-drag", onDragEvent);
      window.removeEventListener("resize", scheduleSync);
      window.removeEventListener("scroll", scheduleSync, true);
      ro.disconnect();
      unlistenResize?.();
      unlistenMoved?.();
      unlistenScale?.();
      // 先直发隐藏再排队注销，避免退出动画或前序 sync 导致缩略图残留。
      void previewDwmSetVisible(false).catch(() => {});
      void dwmLane(() => previewDwmDetach()).catch(() => {});
    };
    // dwmState 变化不重跑：失败由 catch 里的 return 终止，成功由 lastKey 保持。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [frameFallback, frameReader]);

  // standalone 窗口：打开即自动开独立预览（否则窗口里永远是“未开启”）；
  // 本窗口启动的预览随窗口关闭而停（挂机页开关已开的则不动）。
  useEffect(() => {
    if (!standalone) return;
    let owned = false;
    let cancelled = false;
    void standaloneLane(async () => {
      if (cancelled) return;
      try {
        const s = await previewStatus();
        if (cancelled) return;
        if (!s.running) {
          await previewStart();
          owned = true;
        }
      } catch (err) {
        if (!cancelled) setAutoStartError(friendlyInvokeError(err));
      }
    });
    return () => {
      cancelled = true;
      void standaloneLane(async () => {
        if (owned) await previewStop();
      }).catch(() => {});
    };
  }, [standalone]);

  const emptyText = !frame
    ? status?.error
      ? `预览捕获失败：${status.error}`
      : error
        ? error
        : !status
        ? "暂无预览帧（挂机未启动或尚未收到第一帧）"
        : !status.running
          ? standalone
            ? autoStartError
              ? `独立预览开启失败：${autoStartError}`
              : "正在开启预览…"
            : "预览未开启：点「开启预览」，或开始挂机后自动取帧"
          : "正在取帧，请稍候（已定位到游戏窗口，等待第一帧）"
    : null;
  const emptyDanger = Boolean(status?.error) || Boolean(autoStartError) || Boolean(error);
  const staleNote = !useDwm && !paused && frame
    ? status?.stale
      ? "预览帧已陈旧（超过 10 秒无新帧，捕获可能已断开）。"
      : error
        ? `预览暂未刷新，保留最后一帧（${error}）。`
        : null
    : null;

  const onOpenWindow = async () => {
    setWindowMsg(null);
    try {
      await openStandaloneWindow("preview-window", "预览", 720, 480);
    } catch (err) {
      setWindowMsg(err instanceof Error ? err.message : "打开独立窗口失败");
    }
  };

  // 正常显示 DWM；合成不可用时由帧流自动接替。
  const screen = (
    <div
      ref={boxRef}
      className="relative mx-auto flex w-full items-center justify-center overflow-hidden rounded-xl"
      style={{
        // 按游戏窗口真实宽高比自适应铺满，避免固定 176px 高度导致两侧留黑边。
        aspectRatio: String(sourceAspect),
        maxHeight: bare ? 240 : undefined,
        maxWidth: bare ? Math.round(240 * sourceAspect) : undefined,
        background: dwmState === "on" ? "transparent" : "var(--side-left)",
        border: dwmState === "on" ? "none" : "1px solid var(--border)",
      }}
    >
      {dwmState === "on" ? !bare && (
        <span
          className="absolute bottom-1 left-2 text-[10px]"
          style={{ color: "var(--text-muted)", opacity: 0.45 }}
        >
          DWM 零拷贝
        </span>
      ) : frame ? (
        <img
          src={`data:image/png;base64,${frame.png_base64}`}
          alt={`游戏预览帧 ${frame.at}`}
          decoding="async"
          className="block h-full w-full object-contain"
        />
      ) : (
        <p
          className="p-6 text-center text-sm"
          style={{ color: emptyDanger ? "var(--danger)" : "var(--text-muted)" }}
        >
          {emptyText}
        </p>
      )}
    </div>
  );

  // 来源说明仅保留在完整预览，右栏缩略预览不占一行。
  const sourceLine = (
    <div className="mt-1 flex flex-nowrap items-center justify-between gap-2 text-[11px]" style={{ color: "var(--text-muted)" }}>
      <span className="min-w-0 truncate">
        {dwmState === "on" ? (
          <span style={{ color: "var(--text-secondary)" }}>
            DWM 零拷贝
          </span>
        ) : dwmState === "fail" ? (
          <span style={{ color: "var(--warn)" }} title={dwmMsg ?? undefined}>
            帧流 {effectiveInterval}ms（DWM 不可用）
          </span>
        ) : (
          <span>正在连接 DWM…</span>
        )}
        {frame && dwmState !== "on" ? (
          <span> · {frame.width}×{frame.height}</span>
        ) : null}
      </span>
    </div>
  );

  if (bare) {
    return (
      <div>
        {screen}
        {dwmState !== "on" && frame?.black ? (
          <p className="mt-1 text-xs" style={{ color: "var(--warn)" }}>
            当前帧为黑帧（游戏最小化 / 停靠移出屏幕 / 画面未出都可能出黑帧）。
          </p>
        ) : null}
        {staleNote ? (
          <p className="mt-1 text-xs" style={{ color: "var(--warn)" }}>
            {staleNote}
          </p>
        ) : null}
      </div>
    );
  }

  return (
    <Card>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <SectionTitle>实时预览</SectionTitle>
          <Muted>
            {dwmState === "on"
              ? "DWM 零拷贝缩略图（与任务栏悬停预览同一机制）"
              : "帧环最新 1 帧（节流轮询，非 DWM 零拷贝）"}
          </Muted>
        </div>
        <div className="flex flex-wrap gap-2">
          <GhostButton onClick={() => {
            frameReader.invalidate();
            setPaused((v) => !v);
          }}>
            {paused ? "继续轮询" : "暂停轮询"}
          </GhostButton>
          {!standalone ? (
            <GhostButton onClick={() => void onOpenWindow()}>
              独立窗口
            </GhostButton>
          ) : null}
        </div>
      </div>

      <div className="mt-3">{screen}</div>
      {sourceLine}
      {dwmState !== "on" && frame?.black ? (
        <p className="mt-2 text-sm" style={{ color: "var(--warn)" }}>
          当前帧为黑帧（游戏最小化 / 停靠移出屏幕 / 画面未出都可能出黑帧）。
        </p>
      ) : null}
      {staleNote ? (
        <p className="mt-2 text-sm" style={{ color: "var(--warn)" }}>
          {staleNote}
        </p>
      ) : null}
      {windowMsg ? (
        <p className="mt-2 text-sm" style={{ color: "var(--danger)" }}>
          {windowMsg}
        </p>
      ) : null}
      <p className="mt-2 text-xs" style={{ color: "var(--text-muted)" }}>
        独占全屏下实时画面与悬浮窗都会被游戏盖住（与 C# 同样受限），切无边框窗口化可缓解。
      </p>
      {!standalone && dwmState !== "on" ? (
        <div className="mt-2">
          <AccentButton onClick={() => void fetchFrame(true)} disabled={paused}>
            立即取一帧
          </AccentButton>
        </div>
      ) : null}
    </Card>
  );
});
