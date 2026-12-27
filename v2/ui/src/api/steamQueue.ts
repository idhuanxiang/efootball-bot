import { createSteamQueueSaveGate } from "../steamQueueSaveGate";
import { call } from "./core";
import { getConfig, type AppConfig } from "./config";

export const steamQueueSaveGate = createSteamQueueSaveGate();

export async function getSteamQueueConfig(): Promise<AppConfig> {
  await steamQueueSaveGate.wait();
  return getConfig();
}

export interface SteamAccountCard {
  id: string;
  display_name: string;
  remembered: boolean;
  current: boolean;
}
export interface QueueTaskSummary {
  account_id: string;
  account_label: string;
  task_id: string;
  task_name: string;
  outcome: "completed" | "skipped" | "failed" | "stopped";
  duration_secs: number;
  matches_done: number;
  key_matches: number;
  maxed_count: number;
  retries: number;
  note?: string | null;
}

export interface SteamQueueView {
  resume_count?: number;
  resume_issue?: string | null;
  resume_preview?: { account: number; task: string; played: number; key: number; games: number; keys: number; settled: boolean; next_account?: number | null; next_task?: string | null; skipped_count?: number } | null;
  task_summaries?: QueueTaskSummary[];
  skipped_tasks?: string[];
  skipped_task_count?: number;
  task_seconds?: Record<string, number>;
  retry_count?: number;
  account_order?: string[];
  phase: "" | "preparing" | "switching" | "running" | "complete" | "failed" | "stopped";
  message: string;
  account_id: string | null;
  task_id: string | null;
  completed_accounts: string[];
  skipped_accounts?: string[];
  login_unconfirmed_accounts?: string[];
  completed_tasks: string[];
  total_accounts: number;
  total_tasks: number;
}
export const steamQueueAccounts = () => call<SteamAccountCard[]>("steam_queue_accounts");
export const steamQueueAvatar = (id: string) => call<string | null>("steam_queue_avatar", { id });
export const steamQueueStatus = () => call<SteamQueueView>("steam_queue_status");
export const queueResumeInfo = (scenario: string) => call<SteamQueueView>("steam_queue_status", { includeResume: true, scenario });
export const steamQueueSave = (enabled?: boolean, accounts?: string[], tasks?: string[], manualOrder?: boolean,
  expected?: { ids: string[]; manual: boolean }, taskQueueEnabled?: boolean,
  queueFailurePolicy?: AppConfig["QueueFailurePolicy"]) => {
  const args = { enabled, accounts, tasks, manualOrder, taskQueueEnabled, queueFailurePolicy };
  const fields = (Object.keys(args) as (keyof typeof args)[]).filter((key) => args[key] !== undefined);
  return steamQueueSaveGate.write(fields, async () => {
    if (expected) {
      const cfg = await getConfig();
      const ids = (cfg.SteamRotationAccounts ?? "").split(/[\s,，]+/).filter(Boolean);
      if (JSON.stringify(ids) !== JSON.stringify(expected.ids) || (cfg.SteamRotationManualOrder ?? true) !== expected.manual) {
        throw new Error("账号选择或顺序已在别处变更，未覆盖。请重新打开此页再排序。");
      }
    }
    return call<SteamQueueView>("steam_queue_save", args);
  });
};
export const steamQueueStop = () => call<SteamQueueView>("steam_queue_stop");
