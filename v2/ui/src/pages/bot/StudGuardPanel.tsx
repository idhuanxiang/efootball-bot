import { useCallback, useEffect, useRef, useState } from "react";
import { friendlyInvokeError, studGuardSummary, studGuardReconcile, studGuardDiscard, type StudGuardSummary, type StudGuardStartReview, type StudConfigKey } from "../../api";
import { GhostButton } from "../../components/ui";
import { Modal } from "../../components/Modal";
import { applyStudGuardReview, sameStudGuardReview, studGuardBlockReason, studGuardChoiceAllowed, studGuardChoiceText, studGuardPanelAction, studGuardPendingLabel, validStudGuardReview, type StudGuardRead, type StudGuardChoice } from "../../studGuard";

type GuardChoice = { choice: StudGuardChoice; summary: StudGuardSummary; key: string };
type Result = { key: string; sessionKey: string; read: Exclude<StudGuardRead, null> };

async function readReview(mode: string, config: StudConfigKey): Promise<StudGuardStartReview> {
  const review = await studGuardSummary(mode,config);
  if (!validStudGuardReview(review)) throw new Error("工坊记录结构无法核实");
  return review;
}

/** Only mount/probe during an idle workshop view. Any hidden/stale read is
 * unusable. The backend repeats current-account and lifecycle checks. */
export function useStudGuard(enabled: boolean, sessionKey: string, scope: string, configMode: string | null, config: StudConfigKey, queued: boolean) {
  const [attempt, setAttempt] = useState(0);
  const activation = useRef({enabled:false,scope:"",revision:0});
  if (activation.current.enabled !== enabled || activation.current.scope !== scope) {
    activation.current = {enabled,scope,revision:activation.current.revision + 1};
  }
  const key = enabled ? JSON.stringify([scope, activation.current.revision, attempt]) : "";
  const latestKey = useRef(key);
  latestKey.current = key;
  const [view, setView] = useState<Result | null>(null);
  const [choice, setChoice] = useState<GuardChoice | null>(null);
  const [receipt, setReceipt] = useState<{ key: string; text: string; failed: boolean } | null>(null);
  const [busy, setBusy] = useState(false);
  const [resumeOldBatch, setResumeOldBatch] = useState(false);
  const lastReconciledToken = useRef<string | null>(null);
  const lock = useRef(false);
  const acquire = () => {
    if (lock.current || !key || latestKey.current !== key) return false;
    lock.current = true;
    setBusy(true);
    return true;
  };
  const release = () => { lock.current = false; setBusy(false); };
  // Strict read requires exact key match (authorizes start_token & ledger actions).
  const read = key && view?.key === key ? view.read : null;
  // Display read keeps the same-session ledger visible while a config-only refresh
  // is in flight so editing workshop knobs never flashes the Start button or jumps layout.
  const displayRead = read ?? (enabled && view?.sessionKey === sessionKey ? view.read : null);
  const activeChoice = key && choice?.key === key ? choice : null;
  const review = read && "review" in read ? read.review : null;
  const summary = review?.summary ?? null;
  const displayReview = displayRead && "review" in displayRead ? displayRead.review : null;
  const displaySummary = displayReview?.summary ?? null;
  const reconciledToken = displaySummary && displaySummary.pending === null ? displaySummary.review_token : null;
  useEffect(() => {
    if (!enabled || !reconciledToken) {
      lastReconciledToken.current = null;
      setResumeOldBatch(false);
      return;
    }
    if (lastReconciledToken.current !== reconciledToken) {
      lastReconciledToken.current = reconciledToken;
      setResumeOldBatch(true);
    }
  }, [enabled, reconciledToken]);
  const blockReason = studGuardBlockReason(read, configMode, config, busy || !!activeChoice, queued, resumeOldBatch);
  const displayBlockReason = studGuardBlockReason(displayRead, configMode, config, busy || !!activeChoice, queued, resumeOldBatch);
  const panelReason = studGuardBlockReason(displayRead, configMode, config, false, queued, resumeOldBatch);
  const panelAction = studGuardPanelAction(displayRead, panelReason);
  const readCurrent = () => readReview(configMode ?? "intlstud",config);

  useEffect(() => {
    if (!enabled) setView(null);
  }, [enabled, sessionKey]);

  useEffect(() => {
    if (!key) return;
    let cancelled = false;
    void readCurrent().then(review => {
      if (!cancelled && latestKey.current === key) setView({ key, sessionKey, read:{review} });
    }).catch(err => {
      if (!cancelled && latestKey.current === key) setView({ key, sessionKey, read:{error:friendlyInvokeError(err)} });
    });
    return () => { cancelled = true; };
  }, [key]);

  const refresh = useCallback(() => {
    if (lock.current) return;
    setChoice(null);
    setAttempt(v => v + 1);
  }, []);
  // An account can change while this page is out of focus. Re-read when it
  // returns; the opaque host token still protects against an intervening switch.
  useEffect(() => {
    if (!enabled) return;
    const onFocus = () => refresh();
    window.addEventListener("focus",onFocus);
    return () => window.removeEventListener("focus",onFocus);
  }, [enabled,refresh]);
  const select = (next: StudGuardChoice) => {
    if (!lock.current && key && summary && studGuardChoiceAllowed(summary,next)) {
      setChoice({choice:next, summary, key});
      setReceipt(null);
    }
  };
  const cancel = () => { if (!lock.current) setChoice(null); };
  const confirm = async () => {
    const selected = activeChoice;
    if (!selected || !acquire()) return;
    setReceipt(null);
    let committedReceipt: string | null = null;
    try {
      const result = await applyStudGuardReview(selected.summary,selected.choice,{
        read:async()=> (await readCurrent()).summary,reconcile:studGuardReconcile,discard:studGuardDiscard,
      },() => latestKey.current === key);
      if (latestKey.current !== key || result.type === "cancelled") return;
      if (result.type === "changed") {
        const updated = await readCurrent();
        if (latestKey.current !== key) return;
        setView({key,sessionKey,read:{review:updated}});
        setReceipt({key,text:"批次状态已变化，请重新核对后再确认",failed:true});
        return;
      }
      if (!result.receipt.ok) throw new Error(result.receipt.message || "本地记录修改未确认");
      committedReceipt = result.receipt.message || "已确认本地记录，未操作游戏";
      // Don't assume successful command means the new summary has been read.
      setView(null);
      setReceipt({key,text:committedReceipt,failed:false});
      const updated = await readCurrent();
      if (latestKey.current === key) setView({key,sessionKey,read:{review:updated}});
    } catch (err) {
      if (latestKey.current === key) {
        const reason = friendlyInvokeError(err);
        // A successful mutation with a failed readback is not a failed
        // mutation. Require a fresh read before permitting any next action.
        const detail = committedReceipt ? committedReceipt + "；重新读取失败，请重新核对。"+reason : reason;
        setReceipt({key,text:detail,failed:true});
        setView({key,sessionKey,read:{error:detail}});
      }
    } finally {
      if (latestKey.current === key) setChoice(null);
      release();
    }
  };

  // Direct workshop start always rechecks; a changed record must be shown
  // before the user can proceed. Starting indirectly via a queue/Home still
  // goes through the host's equivalent admission guard.
  const verifyBeforeStart = async (): Promise<string | null> => {
    if (blockReason || !acquire()) return null;
    try {
      const fresh = await readCurrent();
      if (latestKey.current !== key) return null;
      setView({key,sessionKey,read:{review:fresh}});
      if (!sameStudGuardReview(fresh,review)) {
        setReceipt({key,text:"账号或批次状态已变化，已重新载入；请核对后再次开始",failed:true});
        return null;
      }
      if (!resumeOldBatch && fresh.summary && fresh.summary.pending === null) {
        const receipt = await studGuardDiscard(fresh.summary.review_token);
        if (!receipt.ok) throw new Error(receipt.message || "清理旧批次失败");
        const cleaned = await readCurrent();
        if (latestKey.current !== key) return null;
        setView({key,sessionKey,read:{review:cleaned}});
        if (cleaned.summary !== null) {
          setReceipt({key,text:"账号或批次状态已变化，已重新载入；请核对后再次开始",failed:true});
          return null;
        }
        return studGuardBlockReason({review:cleaned},configMode,config,false,queued,true) === null ? cleaned.start_token : null;
      }
      return studGuardBlockReason({review:fresh},configMode,config,false,queued,resumeOldBatch) === null ? fresh.start_token : null;
    } catch (err) {
      if (latestKey.current === key) {
        setView({key,sessionKey,read:{error:friendlyInvokeError(err)}});
      }
      return null;
    } finally {
      release();
    }
  };

  return { enabled, read, summary, displaySummary, resumeOldBatch, setResumeOldBatch, blockReason, displayBlockReason, panelReason, panelAction, busy, activeChoice, receipt:receipt?.key === key ? receipt : null,
    refresh, select, cancel, confirm, verifyBeforeStart, isBusy:() => lock.current };
}

export function StudGuardPanel({ guard }: { guard: ReturnType<typeof useStudGuard> }) {
  if (!guard.enabled) return null;
  const { displaySummary: summary, busy, panelReason, panelAction, activeChoice, receipt } = guard;
  if (panelAction === "hidden" && !activeChoice && !receipt?.failed) return null;
  const confirmText = activeChoice && studGuardChoiceText(activeChoice.summary, activeChoice.choice);
  return (
    <div className="run-resume mt-2 space-y-2 text-sm" role="status">
      {panelAction === "retry" && <>
        <p style={{color:"var(--warn)"}}>无法核实工坊记录，请重新核对后再开始。</p>
        <GhostButton small disabled={busy} onClick={guard.refresh}>重新核对</GhostButton>
      </>}
      {panelAction === "reconcile" && summary && <>
        <p style={{color:"var(--warn)"}}>上次{studGuardPendingLabel(summary.pending)}结果未确认，请先在游戏内核对。</p>
        <div className="flex flex-wrap gap-2">
          <GhostButton small disabled={busy} onClick={()=>guard.select("confirmed")}>实际已完成</GhostButton>
          <GhostButton small disabled={busy} onClick={()=>guard.select("not_completed")}>实际未完成</GhostButton>
        </div>
      </>}
      {panelAction === "discard" && summary && <>
        <p style={{color:"var(--warn)"}}>{panelReason}</p>
        <GhostButton small danger disabled={busy} onClick={()=>guard.select("discard")}>结束旧批次</GhostButton>
      </>}
      {receipt?.failed && <p className="text-xs break-words" style={{color:"var(--warn)"}}>{receipt.text}</p>}
      {activeChoice && confirmText && <Modal title={confirmText.title} confirmLabel={busy ? "核对中…" : confirmText.button}
        cancelLabel="返回核对" confirmDisabled={busy} onClose={guard.cancel} onConfirm={() => void guard.confirm()}>
        <p>{confirmText.detail}</p>
        <p className="mt-2" style={{color:"var(--warn)"}}>若未亲自核对，不要确认；可以返回后保留当前记录。</p>
      </Modal>}
    </div>
  );
}
