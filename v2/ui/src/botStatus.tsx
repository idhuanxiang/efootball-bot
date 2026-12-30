import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type { ReactNode } from "react";
import { botStatus, friendlyInvokeError, rescueGameWindow } from "./api";
import { canRecoverWindow, createWindowRecoveryLease } from "./windowRecovery";
import { refreshReadiness } from "./readiness";
import type { BotStatus } from "./api";
import { createStatusPoll } from "./statusPolling";
import { sameBotStatus } from "./botStatusEquality";
export { sameBotStatus } from "./botStatusEquality";

/**
 * 启动/停止过渡态：后端 bot_status 只有 running/paused/stopped，
 * 没有“启动中/停止中”字段；启动、停止命令发出后到状态翻转前
 * 有一段窗口（停止 join 最长 5s），前端自记这段过渡态，
 * 供 RunBar/首页状态卡显示“启动中…/停止中…”（原版 RunStateViewModel
 * 的 IsStarting/IsStopping 同款）；15 秒兜底清零，防状态丢失后常驻。
 */
export type BotTransition = "starting" | "stopping" | null;

interface BotStatusContextValue {
  /** 最新状态（未变时引用稳定，消费方不会被空转轮询拖着重渲染）。 */
  status: BotStatus | null;
  /** 轮询失败或后台响应慢时的提示；不覆盖最后一次状态。 */
  error: string | null;
  /**
   * 动作（启动/停止/暂停/切换…）返回的 BotStatus 直接并入共享态，
   * 与轮询同一条比对路径；不等下一轮 tick 就刷新。
   */
  updateStatus: (next: BotStatus) => void;
  /** 启动/停止过渡态（见上）。 */
  transition: BotTransition;
  /** 标记一次过渡开始（启动/停止命令发出时调用）。 */
  markTransition: (t: Exclude<BotTransition, null>) => void;
  /** 立即清除过渡态（命令失败时调用）。 */
  clearTransition: () => void;
  rescueBusy: boolean;
  rescueAllowed: boolean;
  rescueWindow: () => Promise<string>;
  isRescueBusy: () => boolean;
}

const BotStatusContext = createContext<BotStatusContextValue>({
  status: null,
  error: null,
  updateStatus: () => {},
  transition: null,
  markTransition: () => {},
  clearTransition: () => {},
  rescueBusy: false,
  rescueAllowed: false,
  rescueWindow: async () => { throw new Error("暂不可恢复游戏窗口"); },
  isRescueBusy: () => false,
});

export function BotStatusProvider({ children }: { children: ReactNode }) {
  const [status, setStatus] = useState<BotStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [transition, setTransition] = useState<BotTransition>(null);
  const transitionTimer = useRef<number | undefined>(undefined);
  const statusRevision = useRef(0);
  const recoveryLease = useRef(createWindowRecoveryLease());
  const [rescueBusy, setRescueBusy] = useState(false);
  const rescueAllowed = canRecoverWindow(status, transition, error);
  const isRescueBusy = useCallback(() => recoveryLease.current.busy(), []);

  const markTransition = useCallback((t: Exclude<BotTransition, null>) => {
    setTransition(t);
    window.clearTimeout(transitionTimer.current);
    transitionTimer.current = window.setTimeout(() => setTransition(null), 15000);
  }, []);

  const clearTransition = useCallback(() => {
    window.clearTimeout(transitionTimer.current);
    transitionTimer.current = undefined;
    setTransition(null);
  }, []);

  useEffect(() => {
    return () => {
      window.clearTimeout(transitionTimer.current);
    };
  }, []);

  const applyStatus = useCallback((next: BotStatus) => {
    // 过渡态到达终态即清：启动中且已 running、停止中且已 stopped。
    setTransition((prev) => {
      if (prev === "starting" && next.running) return null;
      if (prev === "stopping" && next.stopped) return null;
      return prev;
    });
    // 函数式比对：不变时返回旧引用，React 跳过本次渲染。
    setStatus((prev) => (sameBotStatus(prev, next) ? prev : next));
  }, []);

  const updateStatus = useCallback((next: BotStatus) => {
    statusRevision.current++;
    applyStatus(next);
  }, [applyStatus]);

  useEffect(() => {
    let requestedRevision = statusRevision.current;
    const poller = createStatusPoll(() => {
      requestedRevision = statusRevision.current;
      return botStatus();
    }, {
      accept: (next) => {
        // 动作回执可能晚于请求发出、早于旧状态返回；不把状态回滚。
        if (requestedRevision === statusRevision.current) applyStatus(next);
        setError(null);
      },
      failed: (err) => setError(friendlyInvokeError(err)),
      delayed: () => setError("后台状态读取较慢，显示上次可用状态。"),
    }, 5_000);
    const load = () => {
      if (!document.hidden) void poller.poll();
    };
    load();
    const timer = window.setInterval(load, 1_000);
    document.addEventListener("visibilitychange", load);
    return () => {
      poller.dispose();
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", load);
    };
  }, [applyStatus]);

  const rescueWindow = useCallback(async () => {
    if (!rescueAllowed || !recoveryLease.current.acquire()) {
      throw new Error("当前状态不允许恢复游戏窗口；请先停止挂机并等待状态核实");
    }
    setRescueBusy(true);
    try {
      const result = await rescueGameWindow();
      if (!result.ok) throw new Error(result.message || "窗口恢复未核实");
      // Never clear a historical fault just because a recovery button returned.
      // Refresh both shared snapshots; the host is the source of truth.
      try { updateStatus(await botStatus()); } catch (err) { setError(friendlyInvokeError(err)); }
      void refreshReadiness();
      return result.message || "窗口恢复已核实，请重新开始挂机";
    } finally {
      recoveryLease.current.release();
      setRescueBusy(false);
    }
  }, [rescueAllowed, updateStatus]);

  const value = useMemo(
    () => ({
      status,
      error,
      updateStatus,
      transition,
      markTransition,
      clearTransition,
      rescueBusy,
      rescueAllowed,
      rescueWindow,
      isRescueBusy,
    }),
    [status, error, updateStatus, transition, markTransition, clearTransition, rescueBusy, rescueAllowed, rescueWindow, isRescueBusy],
  );
  return (
    <BotStatusContext.Provider value={value}>
      {children}
    </BotStatusContext.Provider>
  );
}

export function useBotStatus(): BotStatusContextValue {
  return useContext(BotStatusContext);
}
