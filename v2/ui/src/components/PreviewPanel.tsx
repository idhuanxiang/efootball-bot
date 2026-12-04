import { memo, useCallback, useEffect, useRef, useState } from "react";
import {
  friendlyInvokeError,
  previewFrame,
} from "../api";
import type { PreviewFrameDto } from "../api";
import { enqueueFrame } from "../annotationQueue";
import { openStandaloneWindow } from "../openWindow";
import {
  AccentButton,
  Card,
  GhostButton,
  Muted,
  SectionTitle,
} from "./ui";

/**
 * 实时预览面板（C1/G30 的前端）：接后端 `preview_frame`（帧环最新 1 帧）。
 *
 * 诚实边界（写进界面，不假装）：
 * - C# 的 DWM 预览是 GPU 零拷贝、刷新率帧率、CPU ≈ 0；WebView 里没有
 *   等价物，v2 只能做节流帧流：前端按间隔轮询取帧（下限 500ms，
 *   设置里的 PreviewIntervalMs 低于 500ms 时按 500ms 取，不骗帧率）。
 * - 无帧时命令返回 Err，面板如实显示“暂无预览帧”，不返回旧帧/空白图。
 * - 独占全屏下预览与悬浮窗都会被游戏盖住，C# 与 v2 同样受限；
 *   缓解办法是切无边框窗口化（网络页“全屏兼容”按钮）。
 */
const POLL_FLOOR_MS = 500;

export const PreviewPanel = memo(function PreviewPanel({
  intervalMs,
  standalone = false,
  bare = false,
}: {
  /** 设置里的 PreviewIntervalMs（默认 50ms）；前端轮询下限 500ms。 */
  intervalMs?: number;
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
  const [grabMsg, setGrabMsg] = useState<string | null>(null);
  const [windowMsg, setWindowMsg] = useState<string | null>(null);
  const [fetchedAt, setFetchedAt] = useState<string | null>(null);
  const pausedRef = useRef(paused);
  pausedRef.current = paused;
  // 上一帧的 at：帧环 500ms 才编码一帧，轮询多半取到同一帧。
  const lastAtRef = useRef<string | null>(null);

  const fetchFrame = useCallback(async () => {
    if (pausedRef.current) return;
    try {
      const f = await previewFrame();
      // at 不变说明是同一帧，不换 state——否则每 500ms 一个新 base64
      //（640×360 PNG，约 100–300KB）进 IPC + React 重渲染 + img
      // 重新解码上屏；只有新帧才 setFrame / 更新取帧时间。
      if (lastAtRef.current === f.at) return;
      lastAtRef.current = f.at;
      setFrame(f);
      setFetchedAt(new Date().toLocaleTimeString());
      setError(null);
    } catch (err) {
      setError(friendlyInvokeError(err));
    }
  }, []);

  useEffect(() => {
    void fetchFrame();
    const t = window.setInterval(() => void fetchFrame(), effectiveInterval);
    return () => window.clearInterval(t);
  }, [fetchFrame, effectiveInterval]);

  const onGrab = () => {
    if (!frame) return;
    enqueueFrame(frame, "预览面板手动抓帧");
    // B3：主窗口的标注队列就挂在预览下方，提示字面为真；独立预览窗口
    // 是另一个 webview、没有队列，帧只留在本窗口的内存队列里，诚实说明。
    setGrabMsg(
      standalone
        ? "已抓帧入队（独立预览窗口无标注队列，帧只保留在本窗口）"
        : "已抓帧入队，去下方标注队列确认",
    );
    window.setTimeout(() => setGrabMsg(null), 4000);
  };

  const onOpenWindow = async () => {
    setWindowMsg(null);
    try {
      await openStandaloneWindow("preview-window", "预览", 720, 480);
    } catch (err) {
      setWindowMsg(
        err instanceof Error ? err.message : "打开独立窗口失败",
      );
    }
  };

  if (bare) {
    return (
      <div>
        <div
          className="relative flex min-h-40 items-center justify-center overflow-hidden rounded-xl"
          style={{ background: "var(--side-left)", border: "1px solid var(--border)" }}
        >
          {frame ? (
            <img
              src={`data:image/png;base64,${frame.png_base64}`}
              alt={`游戏预览帧 ${frame.at}`}
              className="block max-h-[46vh] w-full object-contain"
            />
          ) : (
            <p className="p-6 text-center text-sm" style={{ color: "var(--text-muted)" }}>
              {error ?? "暂无预览帧（挂机未启动或尚未收到第一帧）"}
            </p>
          )}
          {frame ? (
            <span
              className="absolute bottom-2 left-2 rounded-full px-2 py-0.5 text-xs"
              style={{ background: "rgba(0, 0, 0, 0.55)", color: "#fff" }}
            >
              当前画面：{frame.screen ?? "—"}
            </span>
          ) : null}
        </div>
        {frame?.black ? (
          <p className="mt-2 text-sm" style={{ color: "var(--warn)" }}>
            当前帧为黑帧（游戏最小化 / 停靠移出屏幕 / 画面未出都可能出黑帧）。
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
            {frame
              ? `${frame.width}×${frame.height} · 帧时间 ${frame.at}${fetchedAt ? ` · 取到 ${fetchedAt}` : ""}`
              : "帧环最新 1 帧（节流轮询，非 DWM 零拷贝）"}
          </Muted>
        </div>
        <div className="flex flex-wrap gap-2">
          <GhostButton onClick={() => setPaused((v) => !v)}>
            {paused ? "继续轮询" : "暂停轮询"}
          </GhostButton>
          <GhostButton onClick={onGrab} disabled={!frame}>
            抓帧入队
          </GhostButton>
          {!standalone ? (
            <GhostButton onClick={() => void onOpenWindow()}>
              独立窗口
            </GhostButton>
          ) : null}
        </div>
      </div>

      <div
        className="mt-3 flex min-h-40 items-center justify-center overflow-hidden rounded-xl"
        style={{ background: "var(--side-left)", border: "1px solid var(--border)" }}
      >
        {frame ? (
          <img
            src={`data:image/png;base64,${frame.png_base64}`}
            alt={`游戏预览帧 ${frame.at}`}
            className="block max-h-[46vh] w-full object-contain"
          />
        ) : (
          <p className="p-6 text-center text-sm" style={{ color: "var(--text-muted)" }}>
            {error ?? "暂无预览帧（挂机未启动或尚未收到第一帧）"}
          </p>
        )}
      </div>

      {frame?.black ? (
        <p className="mt-2 text-sm" style={{ color: "var(--warn)" }}>
          当前帧为黑帧（游戏最小化 / 停靠移出屏幕 / 画面未出都可能出黑帧）。
        </p>
      ) : null}
      {grabMsg ? (
        <p className="mt-2 text-sm" style={{ color: "var(--text-secondary)" }}>
          {grabMsg}
        </p>
      ) : null}
      {windowMsg ? (
        <p className="mt-2 text-sm" style={{ color: "var(--danger)" }}>
          {windowMsg}
        </p>
      ) : null}
      <p className="mt-2 text-xs" style={{ color: "var(--text-muted)" }}>
        轮询间隔 {effectiveInterval}ms
        {intervalMs !== undefined && intervalMs < POLL_FLOOR_MS
          ? `（设置里的 ${intervalMs}ms 是 C# DWM 档的间隔，前端帧流下限 500ms）`
          : ""}
        ；独占全屏下本预览与悬浮窗都会被游戏盖住（与 C# 同样受限），切无边框窗口化可缓解。
      </p>
      {!standalone ? (
        <div className="mt-2">
          <AccentButton onClick={() => void fetchFrame()} disabled={paused}>
            立即取一帧
          </AccentButton>
        </div>
      ) : null}
    </Card>
  );
});
