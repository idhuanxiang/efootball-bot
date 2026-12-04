import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";
import type { ReactNode } from "react";
import { MotionConfig } from "framer-motion";

/**
 * 减弱动态三态门控：
 * - system: 跟随系统 prefers-reduced-motion
 * - reduced: 强制关闭
 * - full: 强制开启
 *
 * 生效分两路：<html> 的 data-motion 属性（CSS 强制关动画，见 index.css）
 * 与 Framer Motion 的 MotionConfig reducedMotion（JS 驱动动画同样停下）。
 */
export type MotionMode = "system" | "reduced" | "full";

export const MOTION_MODES: readonly {
  id: MotionMode;
  name: string;
  desc: string;
}[] = [
  { id: "system", name: "跟随系统", desc: "按系统减弱动态设置" },
  { id: "full", name: "强制开启", desc: "全部动画正常播放" },
  { id: "reduced", name: "强制关闭", desc: "所有动画静止" },
];

const STORAGE_KEY = "efootball-bot.motion";
const DEFAULT_MODE: MotionMode = "system";

function readStoredMode(): MotionMode {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw === "system" || raw === "reduced" || raw === "full") return raw;
  } catch {
    /* localStorage 不可用时用默认 */
  }
  return DEFAULT_MODE;
}

function systemPrefersReduced(): boolean {
  return (
    typeof window !== "undefined" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

interface MotionContextValue {
  mode: MotionMode;
  /** 当前是否实际处于减弱动态状态 */
  reduced: boolean;
  setMode: (mode: MotionMode) => void;
}

const MotionContext = createContext<MotionContextValue>({
  mode: DEFAULT_MODE,
  reduced: false,
  setMode: () => {},
});

export function MotionProvider({ children }: { children: ReactNode }) {
  const [mode, setModeState] = useState<MotionMode>(readStoredMode);
  const [systemReduced, setSystemReduced] = useState(systemPrefersReduced);

  useEffect(() => {
    const mq = window.matchMedia("(prefers-reduced-motion: reduce)");
    const onChange = () => setSystemReduced(mq.matches);
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  }, []);

  const reduced = mode === "reduced" || (mode === "system" && systemReduced);

  useEffect(() => {
    document.documentElement.setAttribute(
      "data-motion",
      reduced ? "reduced" : "full",
    );
  }, [reduced]);

  const setMode = useCallback((next: MotionMode) => {
    setModeState(next);
    try {
      localStorage.setItem(STORAGE_KEY, next);
    } catch {
      /* 持久化失败不影响当前会话 */
    }
  }, []);

  const value = useMemo(() => ({ mode, reduced, setMode }), [mode, reduced, setMode]);

  return (
    <MotionContext.Provider value={value}>
      <MotionConfig
        reducedMotion={reduced ? "always" : mode === "full" ? "never" : "user"}
      >
        {children}
      </MotionConfig>
    </MotionContext.Provider>
  );
}

export function useMotion(): MotionContextValue {
  return useContext(MotionContext);
}
