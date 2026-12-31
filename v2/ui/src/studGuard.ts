import type { OkMessage, StudGuardSummary, StudGuardStartReview, StudConfigKey, AppConfig } from "./api";

export type StudGuardChoice = "confirmed" | "not_completed" | "discard";
export const STUD_MODES = ["intlstudbuy", "intlstudtrain", "intlstud"] as const;
export const STUD_PENDING = ["buy_gk", "buy_outfield", "train"] as const;
export type StudGuardRead = { review: StudGuardStartReview } | { error: string } | null;

export function studConfigKey(cfg: AppConfig | null): StudConfigKey {
  const c = cfg?.StudTraining;
  return [c?.BuyGoalkeeperCount ?? 0, c?.BuyOutfieldCount ?? 1, c?.TrainGoalkeepers ?? false,
    c?.SkillCardCount ?? 0, c?.SkillCardAll ?? false];
}

function validConfigKey(key: StudConfigKey): boolean {
  return Array.isArray(key) && key.length === 5 && [key[0],key[1],key[3]].every(Number.isSafeInteger)
    && typeof key[2] === "boolean" && typeof key[4] === "boolean";
}
function sameConfigKey(a: StudConfigKey, b: StudConfigKey): boolean {
  return validConfigKey(a) && validConfigKey(b) && a.every((v,i)=>v===b[i]);
}

export function validStudGuardReview(review: StudGuardStartReview): boolean {
  return !!review && typeof review.start_token === "string" && review.start_token.length > 0
    && validStudGuardSummary(review.summary);
}

export function sameStudGuardReview(a: StudGuardStartReview, b: StudGuardStartReview | null): boolean {
  return !!b && validStudGuardReview(a) && validStudGuardReview(b)
    && a.start_token === b.start_token && sameStudGuardSummary(a.summary,b.summary);
}

export function studGuardModeLabel(mode: string) {
  switch (mode) {
    case "intlstudbuy": return "仅购买";
    case "intlstudtrain": return "仅培训";
    case "intlstud": return "先买后训";
    default: return "未知模式";
  }
}

export function studGuardPendingLabel(pending: string | null) {
  switch (pending) {
    case "buy_gk": return "购买门将胚子（1 人）";
    case "buy_outfield": return "购买非门将胚子（1 人）";
    case "train": return "随机技巧培训（1 次）";
    default: return "未知交易";
  }
}

// Reject malformed data and all unknown pending types/modes. Older or future
// command payloads must not silently permit purchase or training attempts.
export function validStudGuardSummary(summary: StudGuardSummary | null): boolean {
  return summary === null || (typeof summary === "object" && summary !== undefined
    && typeof summary.review_token === "string" && summary.review_token.length > 0
    && validConfigKey(summary.config) && typeof summary.completed === "boolean" && typeof summary.training === "boolean"
    && (STUD_MODES as readonly string[]).includes(summary.mode)
    && (summary.pending === null || (STUD_PENDING as readonly string[]).includes(summary.pending))
    && [summary.gk_left, summary.outfield_left, summary.train_remaining, summary.trained]
      .every(n => Number.isSafeInteger(n) && n >= 0));
}

export function sameStudGuardSummary(a: StudGuardSummary | null, b: StudGuardSummary | null): boolean {
  return a === b || !!a && !!b && a.review_token === b.review_token && a.mode === b.mode && a.pending === b.pending
    && sameConfigKey(a.config,b.config) && a.training === b.training && a.completed === b.completed
    && a.gk_left === b.gk_left && a.outfield_left === b.outfield_left
    && a.train_remaining === b.train_remaining && a.trained === b.trained;
}

export function studGuardBlockReason(read: StudGuardRead, configMode: string | null, config: StudConfigKey, busy: boolean, queued = false, resumeOldBatch = true): string | null {
  if (busy) return "正在核对工坊记录";
  if (read === null) return "正在读取当前账号的工坊记录";
  if ("error" in read) return read.error;
  if (!validStudGuardReview(read.review)) return "工坊记录内容无法核实，请重新核对";
  const batch = read.review.summary;
  if (batch?.pending !== null && batch?.pending !== undefined) return "存在未决交易，请人工核账后再开始";
  if (resumeOldBatch) {
    if (batch && (batch.mode !== configMode || !sameConfigKey(batch.config,config))) return "当前工坊配置或模式与旧批次不同，可关闭「继续旧批次」按当前配置开始，或恢复原配置继续";
    if (batch?.completed && !queued) return "旧批次已完成；如需再次执行，请先明确结束旧批次";
  }
  return null;
}

// The ledger is read in the background. Expose only the action needed to
// resolve a genuine start blocker, never ordinary progress or loading.
export function studGuardPanelAction(read: StudGuardRead, idleBlockReason: string | null): "hidden" | "retry" | "reconcile" | "discard" {
  if (!read) return "hidden";
  if ("error" in read || !validStudGuardReview(read.review)) return "retry";
  if (!idleBlockReason || !read.review.summary) return "hidden";
  return read.review.summary.pending !== null ? "reconcile" : "discard";
}

export function studGuardChoiceAllowed(summary: StudGuardSummary | null, choice: StudGuardChoice): boolean {
  if (!summary || !validStudGuardSummary(summary)) return false;
  return choice === "discard" ? summary.pending === null : summary.pending !== null;
}

/** Recheck the state before applying the second confirmation. Never substitute
 * a fresh token for a different batch/account the user did not review. */
export async function applyStudGuardReview(
  snapshot: StudGuardSummary, choice: StudGuardChoice,
  api: { read:() => Promise<StudGuardSummary | null>; reconcile:(confirmed:boolean, reviewToken:string) => Promise<OkMessage>;
    discard:(reviewToken:string) => Promise<OkMessage> },
  stillCurrent: () => boolean,
): Promise<{ type:"cancelled" } | {type:"changed"; summary:StudGuardSummary | null} | {type:"applied"; receipt:OkMessage}> {
  if (!studGuardChoiceAllowed(snapshot,choice) || !stillCurrent()) return {type:"cancelled"};
  const fresh = await api.read();
  if (!validStudGuardSummary(fresh)) throw new Error("无法核实最新工坊记录");
  if (!stillCurrent()) return {type:"cancelled"};
  if (!sameStudGuardSummary(snapshot,fresh) || !studGuardChoiceAllowed(fresh,choice))
    return {type:"changed",summary:fresh};
  const receipt = choice === "discard" ? await api.discard(snapshot.review_token)
    : await api.reconcile(choice === "confirmed", snapshot.review_token);
  return {type:"applied",receipt};
}

export function studGuardChoiceText(summary: StudGuardSummary, choice: StudGuardChoice) {
  if (choice === "discard") return {
    title:"明确结束旧批次", button:"确认结束旧批次",
    detail:"这会丢弃已核对的旧批次记录（完成或未完成）。之后启动将按当前配置主动开始新批次，而不是按旧剩余量执行；不会撤销游戏中已实际签约或培训的内容，也不会自动开始新批次。请确认是当前 Steam 账号的旧批次，且确实希望重开。",
  };
  const pending = studGuardPendingLabel(summary.pending);
  return choice === "confirmed" ? {
    title:"确认实际交易已完成", button:"确认已完成并记账",
    detail:pending + "。仅当亲自核对当前 Steam 账号中这一笔实际已完成时确认；程序只将这一笔计入本地记录，绝不会再次向游戏提交。",
  } : {
    title:"确认实际交易未完成", button:"确认未完成并保留剩余",
    detail:pending + "。仅当亲自核对当前 Steam 账号中这一笔实际未完成时确认；程序只解除本地未决标记、不扣减剩余，下一次手动启动时可继续，绝不会立即发送按键。",
  };
}
