export interface JumpPlan<TTab extends string> {
  tab: TTab | null;
  rowId: string | null;
}

/**
 * Decide jump target when navigating from search results to a tab:
 * - 0 visible matching rows -> do not jump (`tab: null`)
 * - 1 visible matching row  -> jump to `tab` and scroll/highlight `rowId`
 * - 2+ visible matching rows -> jump to `tab` and keep user choice (`rowId: null`)
 */
export function resolveSearchJump<TTab extends string>(
  visibleRowIds: readonly string[],
  rowTabMap: Readonly<Record<string, TTab | undefined>>,
  requestedTab: TTab,
): JumpPlan<TTab> {
  const matching = visibleRowIds.filter((id) => rowTabMap[id] === requestedTab);
  if (matching.length === 0) {
    return { tab: null, rowId: null };
  }
  if (matching.length === 1) {
    return { tab: requestedTab, rowId: matching[0] };
  }
  return { tab: requestedTab, rowId: null };
}

export function scrollBehaviorForMotion(
  motionMode: string,
  prefersReduced = false,
): "auto" | "smooth" {
  if (motionMode === "off" || motionMode === "reduced") return "auto";
  if ((motionMode === "system" || motionMode === "auto") && prefersReduced) return "auto";
  return "smooth";
}

export interface AutosaveToastDecision {
  emitSuccessToast: boolean;
  nextLastSuccessAt: number | null;
}

export const AUTOSAVE_TOAST_COALESCE_MS = 1500;

/**
 * Never show "设置已保存" while a follow-up save (`pendingFollowUp`) is queued,
 * and coalesce rapid consecutive success toasts within `AUTOSAVE_TOAST_COALESCE_MS`.
 */
export function decideAutosaveSuccessToast(
  pendingFollowUp: boolean,
  lastSuccessAt: number | null,
  nowMs: number,
  hasRestartNote: boolean,
): AutosaveToastDecision {
  if (pendingFollowUp) {
    return { emitSuccessToast: false, nextLastSuccessAt: lastSuccessAt };
  }
  if (
    !hasRestartNote &&
    lastSuccessAt !== null &&
    nowMs - lastSuccessAt < AUTOSAVE_TOAST_COALESCE_MS
  ) {
    return { emitSuccessToast: false, nextLastSuccessAt: nowMs };
  }
  return { emitSuccessToast: true, nextLastSuccessAt: nowMs };
}
