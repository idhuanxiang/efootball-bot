import type { AppConfig } from "./api";

export const MIN_QUEUE_ACCOUNTS = 2;
export const MAX_QUEUE_ACCOUNTS = 4;

export function toggleQueuedAccount(ids: readonly string[], id: string, checked: boolean, remembered: ReadonlySet<string>): string[] {
  if (!checked) return ids.filter((item) => item !== id);
  const valid = ids.filter((item) => remembered.has(item));
  if (!remembered.has(id) || ids.includes(id) || valid.length >= MAX_QUEUE_ACCOUNTS) return [...ids];
  return [...valid, id];
}

export const CORE_TASKS = [
  { key: "intl", title: "我的联赛", icon: "联" },
  { key: "intlweekly", title: "周活动", icon: "周" },
  { key: "intlladder", title: "AI 天梯联赛", icon: "梯" },
  { key: "stud", title: "种马培训", icon: "训" },
] as const;

export type CoreTask = (typeof CORE_TASKS)[number]["key"];
export type StudTask = "intlstudtrain" | "intlstudbuy";
export type QueueTask = Exclude<CoreTask, "stud"> | StudTask;

export function coreKey(task: string): CoreTask | undefined {
  if (task === "intlstudtrain" || task === "intlstudbuy") return "stud";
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
    return positive(cfg.Weekly?.StopAfterMatches) ? `完成 ${cfg.Weekly?.StopAfterMatches} 场或刷完活动` : "刷完周活动";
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
  if (stud === "intlstudbuy") {
    const gk = c?.BuyGoalkeeperCount ?? 0, outfield = c?.BuyOutfieldCount ?? 1;
    return gk + outfield > 0 ? `购买：门将 ${gk} 名、非门将 ${outfield} 名` : "";
  }
  return c?.SkillCardAll ? "培训：使用全部可用技巧训练道具"
    : positive(c?.SkillCardCount) ? `培训：最多使用 ${c?.SkillCardCount} 张训练卡` : "";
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
