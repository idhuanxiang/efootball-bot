import { useEffect, useState } from "react";
import { queueResumeInfo, type SteamQueueView } from "./api";
import { checkQueueProgress } from "./steamQueuePlan";

// A checkpoint belongs to one plan. Never display the old plan for the
// render between switching scenarios and running the next effect.
export function useQueueProgress(enabled: boolean, scenario: string, revision: string) {
  const [attempt, setAttempt] = useState(0);
  const [reply, setReply] = useState<{ key: string; view: SteamQueueView | null }>();
  const key = enabled ? JSON.stringify([scenario, revision, attempt]) : "";
  useEffect(() => {
    setReply(undefined);
    if (key) return checkQueueProgress(queueResumeInfo(scenario), view => setReply({ key, view }));
  }, [key, scenario]);
  const checkpoint = reply?.key === key ? reply.view : undefined;
  return {
    checkpoint: checkpoint ?? undefined,
    pending: enabled && checkpoint === undefined,
    failed: enabled && checkpoint === null,
    retry: () => setAttempt(n => n + 1),
  };
}
