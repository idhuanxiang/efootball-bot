import { useCallback, useEffect, useRef, useState } from "react";
import type React from "react";
import { setRightPanelWidth } from "../../api";
import type { AppConfig } from "../../api";
import { RAIL_WIDTH_KEY } from "./botPageConstants";

/**
 * 右侧状态栏宽度拖动与本地/配置双持久化。
 */
export function useResizableRail(config: AppConfig | null) {
  const [railWidth, setRailWidth] = useState(() => {
    try {
      const v = Number(localStorage.getItem(RAIL_WIDTH_KEY));
      return Number.isFinite(v) && v >= 280 && v <= 520 ? v : 360;
    } catch {
      return 360;
    }
  });
  const railWidthRef = useRef(railWidth);
  const [railCollapsed, setRailCollapsed] = useState(false);

  // 配置到手且本地没有记忆时，用配置里的宽度（换机器/清缓存后还原）。
  useEffect(() => {
    if (!config) return;
    let hasLocal = false;
    try {
      hasLocal = localStorage.getItem(RAIL_WIDTH_KEY) !== null;
    } catch {
      /* 读不到 localStorage 就当没有记忆 */
    }
    if (hasLocal) return;
    const v = Number(config.Appearance?.RightPanelWidth ?? 0);
    if (Number.isFinite(v) && v >= 280 && v <= 520) {
      railWidthRef.current = v;
      setRailWidth(v);
    }
  }, [config]);

  const persistRailWidth = useCallback(async (w: number) => {
    try {
      localStorage.setItem(RAIL_WIDTH_KEY, String(w));
    } catch {
      /* 本地写失败不影响本次宽度 */
    }
    try {
      await setRightPanelWidth(w);
    } catch {
      /* 配置回写失败不打扰用户：下次拖动会再试 */
    }
  }, []);

  const railDragCleanupRef = useRef<(() => void) | null>(null);
  useEffect(() => () => {
    railDragCleanupRef.current?.();
  }, []);

  const onRailDragStart = useCallback(
    (e: React.PointerEvent) => {
      e.preventDefault();
      railDragCleanupRef.current?.();
      const startX = e.clientX;
      const startW = railWidthRef.current;
      const onMove = (ev: PointerEvent) => {
        const w = Math.min(520, Math.max(280, startW + (startX - ev.clientX)));
        railWidthRef.current = w;
        setRailWidth(w);
      };
      const cleanup = () => {
        document.removeEventListener("pointermove", onMove);
        document.removeEventListener("pointerup", onUp);
        document.removeEventListener("pointercancel", onUp);
        if (railDragCleanupRef.current === cleanup) {
          railDragCleanupRef.current = null;
        }
      };
      const onUp = () => {
        cleanup();
        void persistRailWidth(railWidthRef.current);
      };
      railDragCleanupRef.current = cleanup;
      document.addEventListener("pointermove", onMove);
      document.addEventListener("pointerup", onUp);
      document.addEventListener("pointercancel", onUp);
    },
    [persistRailWidth],
  );

  return { railWidth, railCollapsed, setRailCollapsed, onRailDragStart };
}
