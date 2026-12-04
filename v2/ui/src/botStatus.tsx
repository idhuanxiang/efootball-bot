import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";
import type { ReactNode } from "react";
import { botStatus, friendlyInvokeError } from "./api";
import type { BotStatus } from "./api";

/**
 * 共享 bot_status 数据源（卡顿审计 P0）。
 *
 * 此前 RunBar / BotPage / HomePage 各自 1s 轮询 bot_status：每秒 3 次
 * IPC，每次都拿到一个新对象引用、各自无条件 setState，于是三棵子树
 * 每秒全量重渲染一次——即使挂机根本没跑、状态一个字节都没变。
 * 现在全应用只有这里一个 1s 轮询；新值与旧值逐字段比对，不变时复用
 * 旧引用、不触发任何重渲染（与 StatusBar get_readiness 的做法一致）。
 * 挂机静止时（已停止 / 暂停且无动作变化）轮询零渲染；运行中
 * matches_done / last_action 变化时才按 1s 节奏刷新一次。
 */

export function sameBotStatus(a: BotStatus | null, b: BotStatus | null): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.running === b.running &&
    a.paused === b.paused &&
    a.stopped === b.stopped &&
    a.active_scenario === b.active_scenario &&
    a.matches_done === b.matches_done &&
    a.key_matches === b.key_matches &&
    a.skipped_matches === b.skipped_matches &&
    a.last_action === b.last_action &&
    a.last_error === b.last_error &&
    a.hotkey_available === b.hotkey_available &&
    a.maxed_count === b.maxed_count &&
    a.division === b.division &&
    a.rating === b.rating &&
    (a.warnings ?? []).length === (b.warnings ?? []).length &&
    (a.warnings ?? []).every((w, i) => w === (b.warnings ?? [])[i])
  );
}

interface BotStatusContextValue {
  /** 最新状态（未变时引用稳定，消费方不会被空转轮询拖着重渲染）。 */
  status: BotStatus | null;
  /** 最近一次轮询失败的文案；成功即清。状态为 null 时页面据此展示。 */
  error: string | null;
  /**
   * 动作（启动/停止/暂停/切换…）返回的 BotStatus 直接并入共享态，
   * 与轮询同一条比对路径；不等下一轮 tick 就刷新。
   */
  updateStatus: (next: BotStatus) => void;
}

const BotStatusContext = createContext<BotStatusContextValue>({
  status: null,
  error: null,
  updateStatus: () => {},
});

export function BotStatusProvider({ children }: { children: ReactNode }) {
  const [status, setStatus] = useState<BotStatus | null>(null);
  const [error, setError] = useState<string | null>(null);

  const applyStatus = useCallback((next: BotStatus) => {
    // 函数式比对：不变时返回旧引用，React 跳过本次渲染。
    setStatus((prev) => (sameBotStatus(prev, next) ? prev : next));
  }, []);

  useEffect(() => {
    let cancelled = false;
    const load = async () => {
      try {
        const s = await botStatus();
        if (cancelled) return;
        applyStatus(s);
        setError(null);
      } catch (err) {
        if (cancelled) return;
        // 轮询失败不清空上次状态（RunBar 此前也是静默保持旧态）。
        setError(friendlyInvokeError(err));
      }
    };
    void load();
    const t = window.setInterval(() => void load(), 1000);
    return () => {
      cancelled = true;
      window.clearInterval(t);
    };
  }, [applyStatus]);

  const value = useMemo(
    () => ({ status, error, updateStatus: applyStatus }),
    [status, error, applyStatus],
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
