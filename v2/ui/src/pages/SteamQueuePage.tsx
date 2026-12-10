import { useEffect, useRef, useState } from "react";
import SteamAccountAvatar from "../components/SteamAccountAvatar";
import {
  friendlyInvokeError, getConfig, steamQueueAccounts, steamQueueSave,
  steamQueueStatus, steamQueueStop, type AppConfig, type SteamAccountCard, type SteamQueueView,
} from "../api";
import { AccentButton, Card, GhostButton, Muted, PageContainer, SectionTitle, Toggle } from "../components/ui";
import { CORE_TASKS, coreKey, effectiveAccountOrder, MIN_QUEUE_ACCOUNTS, MAX_QUEUE_ACCOUNTS, toggleQueuedAccount } from "../steamQueuePlan";

const ACTIVE = new Set(["preparing", "switching", "running"]);
const panelBorder = "1px solid var(--border)";

export default function SteamQueuePage({ onGoBot }: { onGoBot: (id?: string) => void }) {
  const [cfg, setCfg] = useState<AppConfig>();
  const [enabled, setEnabled] = useState(false);
  const [manualOrder, setManualOrder] = useState(true);
  const [accounts, setAccounts] = useState<SteamAccountCard[]>([]);
  const [accountIds, setAccountIds] = useState<string[]>([]);
  const [view, setView] = useState<SteamQueueView>();
  const [busy, setBusy] = useState(false);
  const [accountLoading, setAccountLoading] = useState(true);
  const [loadError, setLoadError] = useState("");
  const [error, setError] = useState("");
  const savedPlan = useRef("");
  const active = ACTIVE.has(view?.phase ?? "");
  const locked = active || busy || !cfg;
  const accountsById = new Map(accounts.map((a) => [a.id, a]));
  const remembered = new Set(accounts.filter((account) => account.remembered).map((account) => account.id));
  const validSelected = accountIds.filter((id) => remembered.has(id));
  const atAccountLimit = validSelected.length >= MAX_QUEUE_ACCOUNTS;
  const overSavedLimit = accountIds.length > MAX_QUEUE_ACCOUNTS;
  const canEnable = !accountLoading && !loadError && !overSavedLimit
    && validSelected.length >= MIN_QUEUE_ACCOUNTS && validSelected.length <= MAX_QUEUE_ACCOUNTS;
  const pinned = manualOrder ? undefined : accounts.find((a) => a.current && validSelected.includes(a.id))?.id;
  const skipped = view?.skipped_accounts ?? [];
  const displayedIds = active && view?.account_order
    ? view.account_order : effectiveAccountOrder(validSelected, pinned);
  const visibleIds = [...displayedIds, ...accountIds.filter((id) => !displayedIds.includes(id))];
  const visibleAccounts = [
    ...visibleIds.map((id) => accountsById.get(id) ?? {
      id, display_name: `账号 · ${id.slice(-4)}`, remembered: false, current: false,
    }),
    ...accounts.filter((a) => !accountIds.includes(a.id)),
  ];
  const taskNames = (cfg?.SteamRotationTasks ?? []).map((id) => CORE_TASKS.find((t) => t.key === coreKey(id))?.title).filter(Boolean);

  useEffect(() => {
    let gone = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    void getConfig().then((data) => {
      if (gone) return;
      setCfg(data);
      setEnabled(data.SteamRotationEnabled ?? false);
      setManualOrder(data.SteamRotationManualOrder ?? true);
      const savedIds = (data.SteamRotationAccounts ?? "").split(/[\s,，]+/).filter(Boolean);
      savedPlan.current = JSON.stringify(savedIds);
      setAccountIds(savedIds);
    }).catch((e) => { if (!gone) setError(friendlyInvokeError(e)); });
    void steamQueueAccounts().then((data) => {
      if (!gone) setAccounts(data);
    }).catch((e) => { if (!gone) setLoadError(friendlyInvokeError(e)); })
      .finally(() => { if (!gone) setAccountLoading(false); });
    const poll = async () => {
      try {
        const data = await steamQueueStatus();
        if (!gone) setView(data);
      } catch { /* keep the last confirmed progress */ }
      finally { if (!gone) timer = setTimeout(poll, document.hidden ? 2000 : 650); }
    };
    void poll();
    return () => { gone = true; clearTimeout(timer); };
  }, []);

  useEffect(() => {
    if (!view?.phase || !["running", "complete", "failed", "stopped"].includes(view.phase)) return;
    let gone = false;
    void steamQueueAccounts().then((data) => { if (!gone) setAccounts(data); }).catch(() => undefined);
    return () => { gone = true; };
  }, [view?.phase, view?.account_id]);

  useEffect(() => {
    if (manualOrder || active) return;
    let gone = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const updateCurrent = async () => {
      try {
        if (!document.hidden) {
          const data = await steamQueueAccounts();
          if (!gone) setAccounts(data);
        }
      } catch { /* explicit refresh remains available */ }
      finally { if (!gone) timer = setTimeout(updateCurrent, 4000); }
    };
    void updateCurrent();
    return () => { gone = true; clearTimeout(timer); };
  }, [manualOrder, active]);

  const planKey = JSON.stringify(accountIds);
  useEffect(() => {
    if (!cfg || active || overSavedLimit || savedPlan.current === planKey) return;
    const ids = JSON.parse(planKey) as string[];
    savedPlan.current = planKey;
    const pending = steamQueueSave(undefined, ids);
    void pending.catch((e) => {
      if (savedPlan.current === planKey) savedPlan.current = "";
      setError(friendlyInvokeError(e));
    });
  }, [cfg, active, overSavedLimit, planKey]);

  const refreshAccounts = async () => {
    setAccountLoading(true); setLoadError("");
    try { setAccounts(await steamQueueAccounts()); }
    catch (e) { setLoadError(friendlyInvokeError(e)); }
    finally { setAccountLoading(false); }
  };

  const switchEnabled = async (value: boolean) => {
    if (value && !canEnable) return;
    setBusy(true); setError("");
    try {
      const result = await steamQueueSave(value, value && !active && !overSavedLimit ? accountIds : undefined);
      setEnabled(value); setView(result);
    } catch (e) { setError(friendlyInvokeError(e)); }
    finally { setBusy(false); }
  };

  const goToOrdering = async () => {
    setBusy(true); setError("");
    try {
      setView(await steamQueueSave(undefined, accountIds));
      savedPlan.current = planKey;
      onGoBot("task-queue");
    } catch (e) { setError(friendlyInvokeError(e)); }
    finally { setBusy(false); }
  };

  const stop = async () => {
    setBusy(true); setError("");
    try { setView(await steamQueueStop()); }
    catch (e) { setError(friendlyInvokeError(e)); }
    finally { setBusy(false); }
  };

  const toggleAccount = (id: string, checked: boolean) =>
    setAccountIds((list) => toggleQueuedAccount(list, id, checked, remembered));

  return (
    <div className="h-full overflow-x-hidden overflow-y-auto px-4 py-4 sm:px-5" data-testid="steam-queue-page">
      <PageContainer>
        <Card>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="min-w-0">
              <SectionTitle>自动换号</SectionTitle>
              <Muted>开关开启时，从原来的「开始挂机」启动此队列。最后一个号跑完只停止挂机，不关闭软件。</Muted>
            </div>
            <Toggle label="启用自动换号" checked={enabled} onChange={(value) => void switchEnabled(value)} disabled={busy || !cfg || (!enabled && !canEnable)} />
          </div>
          <div className="mt-4 flex flex-wrap items-center gap-2">
            {!active && <AccentButton disabled={locked || accountLoading || overSavedLimit} onClick={() => void goToOrdering()}>设置账号和任务顺序</AccentButton>}
            {active && <GhostButton disabled={busy} onClick={() => void stop()}>停止队列</GhostButton>}
            <span className="text-xs" style={{ color: "var(--text-secondary)" }}>
              {view?.total_accounts ? `已完成 ${view.completed_accounts.length}/${view.total_accounts} 个账号` : `已选 ${validSelected.length} 个账号 · ${taskNames.length} 项任务`}
              {skipped.length > 0 ? ` · 已跳过 ${skipped.length}` : ""}
            </span>
          </div>
          <Muted>{taskNames.length ? taskNames.join(" → ") : "还没有选择任务。到「挂机 → 自动切换」设置。"} </Muted>
          {view?.message && <p className="mt-2 text-sm" role="status" style={{ color: view.phase === "failed" ? "var(--danger)" : "var(--text-secondary)" }}>{view.message}</p>}
          {error && <p className="mt-2 text-sm" role="alert" style={{ color: "var(--danger)" }}>{error}</p>}
        </Card>

        <Card>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div><SectionTitle>Steam 账号</SectionTitle><Muted>勾选 {MIN_QUEUE_ACCOUNTS} 至 {MAX_QUEUE_ACCOUNTS} 个有效账号。到「挂机 → 自动切换」调整顺序。</Muted></div>
            <GhostButton disabled={accountLoading || active} onClick={() => void refreshAccounts()}>刷新账号</GhostButton>
          </div>
          {!accountLoading && !loadError && <p className="mt-2 text-sm" style={{ color: "var(--text-secondary)" }}>
            已选 {validSelected.length} / {MAX_QUEUE_ACCOUNTS} 个有效账号
            {overSavedLimit ? ` · 请取消多余选项或移除失效账号，保留最多 ${MAX_QUEUE_ACCOUNTS} 个`
              : atAccountLimit ? " · 最多可选 4 个账号，不能再勾选；取消一个后可换选"
                : validSelected.length < MIN_QUEUE_ACCOUNTS ? ` · 还差 ${MIN_QUEUE_ACCOUNTS - validSelected.length} 个有效账号，至少选 ${MIN_QUEUE_ACCOUNTS} 个才能开启` : ""}
          </p>}
          {loadError && <p className="mt-2 text-sm" role="status" style={{ color: "var(--warn)" }}>{loadError}</p>}
          {!accountLoading && !loadError && accounts.length === 0 && <Muted>还没读到 Steam 账号。先在 Steam 登录并勾选记住我，再刷新。</Muted>}
          {accountLoading && <Muted>正在读取本机账号…</Muted>}
          <div className="mt-3 grid grid-cols-1 gap-2 sm:grid-cols-2 xl:grid-cols-3">
            {visibleAccounts.map((account) => {
              const position = displayedIds.indexOf(account.id);
              const done = view?.completed_accounts.includes(account.id);
              const wasSkipped = skipped.includes(account.id);
              const needsLogin = view?.login_unconfirmed_accounts?.includes(account.id);
              const checked = account.remembered && accountIds.includes(account.id);
              const current = active && view?.account_id === account.id;
              const badge = current ? "处理中" : (!active && account.current ? "当前登录" : account.remembered ? "Steam 已记住" : "需先记住登录");
              return (
                <label key={account.id} data-testid={`steam-account-${account.id}`}
                  className="relative flex min-w-0 items-center gap-2 overflow-hidden rounded-xl p-3"
                  style={{ border: position >= 0 || current ? "1px solid var(--accent)" : panelBorder,
                    background: "var(--side-left)" }}>
                  <input className="z-10 size-4 shrink-0 accent-[var(--accent)]" type="checkbox"
                    disabled={locked || !account.remembered || (!checked && atAccountLimit)}
                    checked={checked} onChange={(e) => toggleAccount(account.id, e.target.checked)} aria-label={`选择 ${account.display_name}`} />
                  <SteamAccountAvatar id={account.id} name={account.display_name} />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate font-medium" title={account.display_name}>{account.display_name}</span>
                    <span className="block truncate text-xs" style={{ color: "var(--text-secondary)" }}>
                      {position >= 0 && checked ? `${position + 1} · ` : ""}{badge} · {account.id.slice(-4)}
                    </span>
                    {needsLogin && <span className="block text-xs" style={{ color: "var(--warn)" }}>未确认登录，可能需要验证</span>}
                  </span>
                  {(done || wasSkipped) && <span className="pointer-events-none absolute right-1 top-4 -rotate-12 rounded-md border px-2 py-0.5 text-sm font-bold"
                    style={{ color: wasSkipped ? "var(--warn)" : "var(--accent)", background: "var(--surface-elevated)" }}>
                    {wasSkipped ? "已跳过" : "已完成"}
                  </span>}
                </label>
              );
            })}
          </div>
          {accountIds.some((id) => !accounts.some((account) => account.id === id && account.remembered)) && !accountLoading && !loadError &&
            <GhostButton disabled={locked} onClick={() => setAccountIds((ids) => ids.filter((id) => accounts.some((a) => a.id === id && a.remembered)))}>移除失效账号</GhostButton>}
        </Card>

      </PageContainer>
    </div>
  );
}
