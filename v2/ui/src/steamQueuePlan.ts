import type { AppConfig, SteamQueueView } from "./api";

// A slow IPC reply must not block startup forever or overwrite a newer plan.
export function checkQueueProgress(
  request: Promise<SteamQueueView>,
  publish: (view: SteamQueueView | null) => void,
) {
  let active = true;
  const finish = (result: SteamQueueView | null) => {
    if (!active) return;
    active = false;
    clearTimeout(timeout);
    publish(result);
  };
  const timeout = setTimeout(() => finish(null), 8000);
  void request.then(finish, () => finish(null));
  return () => {
    active = false;
    clearTimeout(timeout);
  };
}

export function resumeLabel(view?: Partial<SteamQueueView>): string {
  const p = view?.resume_preview;
  if (!p) return view?.resume_issue || "未能核实上次进度";
  const progress = p.games > 0 || p.played ? " · 已完成 " + p.played + (p.games > 0 ? "/" + p.games : "") + " 场" : "";
  const key = p.keys > 0 ? " · 关键场 " + p.key + "/" + p.keys : "";
  const next = p.next_account && p.next_task
    ? " · 将从账号 " + p.next_account + " 的" + taskOrderLabel([p.next_task]) + "继续"
    : p.next_task === null ? " · 所有任务均已处理，继续后结算" : "";
  const skipped = p.skipped_count ? " · 已跳过 " + p.skipped_count + " 项" : "";
  return "账号 " + p.account + " · " + taskOrderLabel([p.task]) + progress + key
    + (p.settled ? " · 已达标，继续时跳过此任务" + next : "") + skipped;
}

export const CORE_TASKS = [
  { key: "intl", title: "我的联赛", icon: "trophy" },
  { key: "intlweekly", title: "每周活动", icon: "calendar" },
  { key: "intlladder", title: "AI排位", icon: "trend" },
  { key: "stud", title: "技巧工坊", icon: "user" },
] as const;

export type CoreTask = (typeof CORE_TASKS)[number]["key"];
export type StudTask = "intlstudtrain" | "intlstudbuy" | "intlstud";
export type QueueTask = Exclude<CoreTask, "stud"> | StudTask;

export function resolveStudFlags(cfg?: AppConfig | null): { buy: boolean; train: boolean } {
  const s = cfg?.StudTraining;
  // Legacy saves keep inactive counts. Their queued mode is the only explicit choice.
  const saved = cfg?.SteamRotationTasks?.find(t => coreKey(t) === "stud");
  const buy = s?.BuyEnabled ?? (saved ? saved !== "intlstudtrain"
    : (s?.BuyGoalkeeperCount ?? 0) + (s?.BuyOutfieldCount ?? 1) > 0);
  const train = s?.TrainEnabled ?? (saved ? saved !== "intlstudbuy"
    : Boolean(s?.SkillCardAll) || (s?.SkillCardCount ?? 0) > 0);
  return { buy, train };
}

// Explicit mode selection follows the training switch. Avoid changing
// saved quotas on page load or replacing "all" with a fixed count.
export function setStudMode(cfg: AppConfig, mode: StudTask) {
  const s = cfg.StudTraining ??= {};
  s.BuyEnabled = mode !== "intlstudtrain";
  s.TrainEnabled = mode !== "intlstudbuy";
  if (s.TrainEnabled && !s.SkillCardAll && !(Number(s.SkillCardCount) > 0)) {
    s.SkillCardCount = 1;
  }
}

export function inferStudTask(cfg?: AppConfig | null): StudTask | null {
  const { buy, train } = resolveStudFlags(cfg);
  if (buy && train) return "intlstud";
  if (buy) return "intlstudbuy";
  if (train) return "intlstudtrain";
  return null;
}

export function studFlowLabel(task: StudTask | null): string {
  if (task === "intlstud") return "先买后训";
  if (task === "intlstudbuy") return "采购胚子";
  if (task === "intlstudtrain") return "技巧训练";
  return "未启用";
}

export function taskOrderLabel(tasks: readonly string[]): string {
  return tasks.map(id => {
    if (id === "intlstud") return "技巧买+训";
    if (id === "intlstudbuy") return "胚子购买";
    return CORE_TASKS.find(task => task.key === coreKey(id))?.title ?? id;
  }).join(" → ");
}

export function missingTaskGoals(cfg: AppConfig, tasks: readonly string[]): string[] {
  return tasks.filter(id => {
    const key = coreKey(id);
    return key && !taskSummary(cfg, key, id === "intlstudbuy" || id === "intlstud" ? id : "intlstudtrain");
  });
}

export function coreKey(task: string): CoreTask | undefined {
  if (task === "intlstudtrain" || task === "intlstudbuy" || task === "intlstud") return "stud";
  return CORE_TASKS.find(({ key }) => key === task)?.key;
}
export function moveCard<T>(items: readonly T[], from: T, to: T): T[] {
  const list = [...items];
  const src = list.indexOf(from), dst = list.indexOf(to);
  if (src < 0 || dst < 0 || src === dst) return list;
  list.splice(src, 1);
  list.splice(dst, 0, from);
  return list;
}
/** Only the four displayed cards are local UI state. The backend's configured
 * execution order of selected tasks always wins over stale local preferences. */
export function restoreTaskDisplayOrder(selected: readonly CoreTask[], stored: unknown): CoreTask[] {
  const defaults = CORE_TASKS.map(({ key }) => key);
  if (!Array.isArray(stored) || stored.length !== defaults.length
    || new Set(stored).size !== defaults.length || !stored.every(key => defaults.includes(key))) {
    return [...selected, ...defaults.filter(key => !selected.includes(key))];
  }
  let next = 0;
  return (stored as CoreTask[]).map(key => selected.includes(key) ? selected[next++] : key);
}

export type QueueRowBounds<T> = {
  key: T; top: number; bottom: number; left: number; right: number;
};

/** Resolve a captured pointer against geometry, not event.target (the handle
 * owns pointer capture). Neighboring row gaps use the nearest row edge. */
export function queueDropTarget<T>(
  rows: readonly QueueRowBounds<T>[], x: number, y: number,
): T | undefined {
  if (!rows.length || y < rows[0].top || y > rows[rows.length - 1].bottom) return;
  let nearest: T | undefined;
  let best = Infinity;
  for (const row of rows) {
    if (x < row.left || x > row.right || row.top >= row.bottom) continue;
    const distance = Math.max(0, row.top - y, y - row.bottom);
    if (distance < best) {
      nearest = row.key;
      best = distance;
    }
  }
  return nearest;
}

export function taskSummary(cfg: AppConfig, key: CoreTask, stud: StudTask): string {
  const positive = (n?: number) => (n ?? 0) > 0;
  if (key === "intl") {
    const c = cfg.MyLeague;
    return [
      positive(c?.StopAfterMatches) ? `完成 ${c?.StopAfterMatches} 场` : "",
      positive(c?.StopAfterKeyMatches) ? `完成 ${c?.StopAfterKeyMatches} 场关键比赛` : "",
    ].filter(Boolean).join(" 或 ");
  }
  if (key === "intlweekly") {
    return positive(cfg.Weekly?.StopAfterMatches) ? `完成 ${cfg.Weekly?.StopAfterMatches} 场或刷完活动` : "刷完每周活动";
  }
  if (key === "intlladder") {
    const c = cfg.AiLadder;
    const division = c?.StopAtDivision ?? 0;
    return [
      positive(c?.StopAfterMatches) ? `完成 ${c?.StopAfterMatches} 场` : "",
      division >= 1 && division <= 10 ? `达到组别 ${division}` : "",
      positive(c?.StopAtRating) ? `实力评分达到 ${c?.StopAtRating}` : "",
    ].filter(Boolean).join(" 或 ");
  }
  const c = cfg.StudTraining;
  const gk = c?.BuyGoalkeeperCount ?? 0, outfield = c?.BuyOutfieldCount ?? 1;
  const buyCount = gk + outfield;
  const buyOk = buyCount > 0;
  const buyLabel = `购买 ${buyCount} 人`;
  const trainLabel = c?.SkillCardAll ? "训练全部"
    : positive(c?.SkillCardCount) ? `最多训练 ${c?.SkillCardCount} 次` : "";
  const buyOn = c?.BuyEnabled !== false && buyOk;
  const trainOn = c?.TrainEnabled !== false && Boolean(trainLabel);
  if (stud === "intlstud") {
    return buyOn && trainOn ? `${buyLabel} → ${trainLabel}` : "";
  }
  if (stud === "intlstudbuy") {
    return buyOn ? buyLabel : "";
  }
  return trainOn ? trainLabel : "";
}

// A selected current account is pinned only in the visible/effective queue.
export function effectiveAccountOrder(ids: readonly string[], pinned?: string): string[] {
  return pinned && ids.includes(pinned) ? [pinned, ...ids.filter((id) => id !== pinned)] : [...ids];
}

export function moveQueuedAccount(ids: readonly string[], from: string, to: string, pinned?: string): string[] {
  if (from === pinned || to === pinned) return [...ids];
  const movable = moveCard(ids.filter((id) => id !== pinned), from, to);
  // Don't lose the pinned account's former manual position when switching back.
  let index = 0;
  return ids.map((id) => id === pinned ? id : movable[index++]);
}

// total_accounts is the remaining plan size after skipped accounts are removed.
export function queueProgress(done: number, eligible: number, skipped: number, unconfirmed: number) {
  const planned = eligible + skipped;
  if (!planned) return "";
  const details = [`已完成 ${done}/${planned} 个账号`];
  if (skipped) details.push(`已跳过 ${skipped}`);
  if (unconfirmed) details.push(`其中 ${unconfirmed} 个登录未确认`);
  return details.join(" · ");
}
