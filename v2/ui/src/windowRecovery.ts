import type { BotStatus } from "./api";

type WindowState = Pick<BotStatus, "running" | "paused" | "stop_pending" | "steam_rotation_active" | "session_phase">;
const BUSY_PHASES = new Set(["starting", "stopping", "running", "paused", "waiting_for_game", "restarting", "degraded", "updating"]);

// A recovery operation is never admitted on a stale snapshot or while the host
// owns a game window. The host repeats the check with its own lifecycle lock.
export function canRecoverWindow(status: WindowState | null, transition: string | null, error: string | null) {
  return Boolean(status && !transition && !error && !status.running && !status.paused && !status.stop_pending
    && !status.steam_rotation_active && !BUSY_PHASES.has(status.session_phase ?? ""));
}

export function isWindowRecoveryIssue(...reasons: (string | null | undefined)[]) {
  return reasons.some(reason => reason != null && /停靠|窗口恢复|恢复窗口|窗口不可用|窗口未核实|找回游戏窗口|游戏窗口未/.test(reason));
}

// Both UI entry points share a synchronous lease (React state is only feedback).
export function createWindowRecoveryLease() {
  let active = false;
  return {
    busy: () => active,
    acquire: () => {
      if (active) return false;
      active = true;
      return true;
    },
    release: () => { active = false; },
  };
}
