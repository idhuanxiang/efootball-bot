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
import { botStatus, friendlyInvokeError } from "./api";
import type { BotStatus } from "./api";
import { createStatusPoll } from "./statusPolling";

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
    a.pause_pending === b.pause_pending &&
    a.scenario_pending === b.scenario_pending &&
    a.stop_pending === b.stop_pending &&
    a.finish_current_pending === b.finish_current_pending &&
    a.steam_rotation_active === b.steam_rotation_active &&
    a.last_fault_hint === b.last_fault_hint &&
    a.session_phase === b.session_phase &&
    a.session_generation === b.session_generation &&
    a.hotkey_active === b.hotkey_active &&
    a.resume_hotkey_active === b.resume_hotkey_active &&
    a.config_pending === b.config_pending &&
    a.capture_active === b.capture_active &&
    a.ocr_tier_active === b.ocr_tier_active &&
    a.yolo_inference_ms === b.yolo_inference_ms &&
    a.ocr_inference_ms === b.ocr_inference_ms &&
    a.inference_backend_active === b.inference_backend_active &&
    a.inference_device_summary === b.inference_device_summary &&
    a.inference_threads_active === b.inference_threads_active &&
    a.inference_fallback_cpu === b.inference_fallback_cpu &&
    a.config_applied?.revision === b.config_applied?.revision &&
    a.config_applied?.error === b.config_applied?.error &&
    (a.config_applied?.needs_restart ?? []).length === (b.config_applied?.needs_restart ?? []).length &&
    (a.config_applied?.needs_restart ?? []).every((v, i) => v === (b.config_applied?.needs_restart ?? [])[i]) &&
    a.stopped === b.stopped &&
    a.active_scenario === b.active_scenario &&
    a.resume_offer?.scenario === b.resume_offer?.scenario &&
    a.resume_offer?.completed === b.resume_offer?.completed &&
    a.resume_offer?.key === b.resume_offer?.key &&
    a.resume_offer?.limits[0] === b.resume_offer?.limits[0] &&
    a.resume_offer?.limits[1] === b.resume_offer?.limits[1] &&
    a.task_status?.completed === b.task_status?.completed &&
    a.task_status?.key_completed === b.task_status?.key_completed &&
    a.task_status?.target === b.task_status?.target &&
    a.task_status?.key_target === b.task_status?.key_target &&
    a.task_status?.initial_completed === b.task_status?.initial_completed &&
    a.task_status?.started_ms === b.task_status?.started_ms &&
    a.task_status?.last_completed_ms === b.task_status?.last_completed_ms &&
    a.task_status?.paused_ms === b.task_status?.paused_ms &&
    a.task_status?.pre_match === b.task_status?.pre_match &&
    a.task_status?.capture_attempts === b.task_status?.capture_attempts &&
    a.task_status?.recovery?.[0] === b.task_status?.recovery?.[0] &&
    a.task_status?.recovery?.[1] === b.task_status?.recovery?.[1] &&
    (a.task_status?.inference_peak_ms ?? []).length === (b.task_status?.inference_peak_ms ?? []).length &&
    (a.task_status?.inference_peak_ms ?? []).every((v, i) => v === (b.task_status?.inference_peak_ms ?? [])[i]) &&
    a.matches_done === b.matches_done &&
    a.key_matches === b.key_matches &&
    a.skipped_matches === b.skipped_matches &&
    a.last_action === b.last_action &&
    a.current_screen === b.current_screen &&
    a.navigation?.frame === b.navigation?.frame &&
    a.navigation?.observed_frame === b.navigation?.observed_frame &&
    a.match_id === b.match_id &&
    a.recent_issue?.ts === b.recent_issue?.ts &&
    a.recent_issue?.level === b.recent_issue?.level &&
    a.recent_issue?.message === b.recent_issue?.message &&
    a.last_error === b.last_error &&
    a.stop_reason === b.stop_reason &&
    a.hotkey_available === b.hotkey_available &&
    a.maxed_count === b.maxed_count &&
    a.division === b.division &&
    a.pending_power_action === b.pending_power_action &&
    a.pending_power_remaining_secs === b.pending_power_remaining_secs &&
    a.rating === b.rating &&
    a.started_at_ms === b.started_at_ms &&
    (a.warnings ?? []).length === (b.warnings ?? []).length &&
    (a.warnings ?? []).every((w, i) => w === (b.warnings ?? [])[i])
  );
}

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
}

const BotStatusContext = createContext<BotStatusContextValue>({
  status: null,
  error: null,
  updateStatus: () => {},
  transition: null,
  markTransition: () => {},
  clearTransition: () => {},
});

export function BotStatusProvider({ children }: { children: ReactNode }) {
  const [status, setStatus] = useState<BotStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [transition, setTransition] = useState<BotTransition>(null);
  const transitionTimer = useRef<number | undefined>(undefined);
  const statusRevision = useRef(0);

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

  const value = useMemo(
    () => ({
      status,
      error,
      updateStatus,
      transition,
      markTransition,
      clearTransition,
    }),
    [status, error, updateStatus, transition, markTransition, clearTransition],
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
