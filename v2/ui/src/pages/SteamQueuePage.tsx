import { useEffect, useRef, useState } from "react";
import {
  friendlyInvokeError, getConfig, steamQueueAccounts, steamQueueSave,
  steamQueueStatus, steamQueueStop, type AppConfig, type SteamAccountCard, type SteamQueueView,
} from "../api";
import { AccentButton, Card, GhostButton, Muted, PageContainer, SectionTitle, Toggle } from "../components/ui";
import { CORE_TASKS, coreKey, effectiveAccountOrder, moveQueuedAccount } from "../steamQueuePlan";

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
  const [notice, setNotice] = useState("");
  const savedPlan = useRef("");
  const writing = useRef<Promise<unknown>>(Promise.resolve());
  const draggedAccount = useRef<string | null>(null);
  const [hoverAccount, setHoverAccount] = useState<string | null>(null);
  const active = ACTIVE.has(view?.phase ?? "");
  const locked = active || busy || !cfg;
  const accountsById = new Map(accounts.map((a) => [a.id, a]));
  const pinned = manualOrder ? undefined : accounts.find((a) => a.current && accountIds.includes(a.id))?.id;
  const displayedIds = active && view?.account_order?.length
    ? view.account_order : effectiveAccountOrder(accountIds, pinned);
  const visibleAccounts = [
    ...displayedIds.flatMap((id) => { const a = accountsById.get(id); return a ? [a] : []; }),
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
    if (!cfg || active || savedPlan.current === planKey) return;
    const ids = JSON.parse(planKey) as string[];
    savedPlan.current = planKey;
    const pending = writing.current.catch(() => undefined).then(() => steamQueueSave(undefined, ids));
    writing.current = pending;
    void pending.catch((e) => {
      if (savedPlan.current === planKey) savedPlan.current = "";
      setError(friendlyInvokeError(e));
    });
  }, [cfg, active, planKey]);

  const refreshAccounts = async () => {
    setAccountLoading(true); setLoadError("");
    try { setAccounts(await steamQueueAccounts()); }
    catch (e) { setLoadError(friendlyInvokeError(e)); }
    finally { setAccountLoading(false); }
  };

  const switchEnabled = async (value: boolean) => {
    setBusy(true); setError(""); setNotice("");
    try {
      await writing.current.catch(() => undefined);
      const result = await steamQueueSave(value, value && !active ? accountIds : undefined);
      setEnabled(value); setView(result);
    } catch (e) { setError(friendlyInvokeError(e)); }
    finally { setBusy(false); }
  };

  const switchOrdering = async (value: boolean) => {
    if (locked) return;
    setBusy(true); setError(""); setNotice("");
    try {
      await writing.current.catch(() => undefined);
      setView(await steamQueueSave(undefined, undefined, undefined, value));
      setManualOrder(value);
    } catch (e) { setError(friendlyInvokeError(e)); }
    finally { setBusy(false); }
  };

  const save = async (goToBot = false) => {
    setBusy(true); setError(""); setNotice("");
    try {
      await writing.current.catch(() => undefined);
      setView(await steamQueueSave(undefined, accountIds));
      savedPlan.current = planKey;
      if (goToBot) onGoBot("task-queue");
      else setNotice("已保存账号顺序");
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
    setAccountIds((list) => checked ? list.includes(id) ? list : [...list, id] : list.filter((x) => x !== id));
  const moveAccount = (from: string, to: string) => {
    if (locked || !accountsById.get(from)?.remembered || !accountsById.get(to)?.remembered) return;
    setNotice("");
    setAccountIds((list) => moveQueuedAccount(list, from, to, pinned));
  };

  return (
    <div className="h-full overflow-x-hidden overflow-y-auto px-4 py-4 sm:px-5" data-testid="steam-queue-page">
      <PageContainer>
        <Card>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="min-w-0">
              <SectionTitle>自动换号</SectionTitle>
              <Muted>开关开启时，从原来的「开始挂机」启动此队列。最后一个号跑完只停止挂机，不关闭软件。</Muted>
            </div>
            <Toggle label="启用自动换号" checked={enabled} onChange={(value) => void switchEnabled(value)} disabled={busy || !cfg} />
          </div>
          <div className="mt-4 flex flex-wrap items-center gap-2">
            {!active && <AccentButton disabled={locked || accountLoading} onClick={() => void save(true)}>设置任务顺序</AccentButton>}
            {active && <GhostButton disabled={busy} onClick={() => void stop()}>停止队列</GhostButton>}
            <GhostButton disabled={locked} onClick={() => void save()}>保存账号</GhostButton>
            <span className="text-xs" style={{ color: "var(--text-secondary)" }}>
              {view?.total_accounts ? `已完成 ${view.completed_accounts.length}/${view.total_accounts} 个账号` : `已选 ${accountIds.length} 个账号 · ${taskNames.length} 项任务`}
            </span>
          </div>
          <Muted>{taskNames.length ? taskNames.join(" → ") : "还没有选择任务。到「挂机 → 自动切换」设置。"} </Muted>
          {view?.message && <p className="mt-2 text-sm" role="status" style={{ color: view.phase === "failed" ? "var(--danger)" : "var(--text-secondary)" }}>{view.message}</p>}
          {error && <p className="mt-2 text-sm" role="alert" style={{ color: "var(--danger)" }}>{error}</p>}
          {notice && <Muted>{notice}</Muted>}
        </Card>

        <Card>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div><SectionTitle>Steam 账号</SectionTitle><Muted>只执行已勾选的账号。开始后本轮账号顺序锁定。</Muted></div>
            <GhostButton disabled={accountLoading || active} onClick={() => void refreshAccounts()}>刷新账号</GhostButton>
          </div>
          <div className="my-3 flex flex-wrap items-start gap-2">
            <Toggle label="完全按拖动顺序" checked={manualOrder} disabled={locked} onChange={(value) => void switchOrdering(value)} />
            <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
              <p>开：完全按卡片拖动顺序执行，已勾选的账号都能拖。</p>
              <p>关：当前登录的账号若已勾选，就固定在第一且不能拖；其余已勾选账号仍可拖动。</p>
              <p>只影响账号顺序，不启停自动换号。</p>
            </div>
          </div>
          {loadError && <p className="mt-2 text-sm" role="status" style={{ color: "var(--warn)" }}>{loadError}</p>}
          {!accountLoading && !loadError && accounts.length === 0 && <Muted>还没读到 Steam 账号。先在 Steam 登录并勾选记住我，再刷新。</Muted>}
          {accountLoading && <Muted>正在读取本机账号…</Muted>}
          <div className="mt-3 grid grid-cols-1 gap-2 sm:grid-cols-2 xl:grid-cols-3">
            {visibleAccounts.map((account) => {
              const position = displayedIds.indexOf(account.id);
              const fixedFirst = !active && account.id === pinned;
              const done = view?.completed_accounts.includes(account.id);
              const current = active && view?.account_id === account.id;
              const badge = current ? "处理中" : fixedFirst ? "当前登录 · 固定第 1" : (!active && account.current ? "当前登录" : account.remembered ? "Steam 已记住" : "需先记住登录");
              const sortable = !locked && !fixedFirst && position >= 0 && account.remembered;
              const neighbor = (offset: number) => {
                const visibleSelected = displayedIds.filter((id) => id !== pinned && accountsById.get(id)?.remembered);
                const index = visibleSelected.indexOf(account.id);
                return index < 0 ? undefined : visibleSelected[index + offset];
              };
              const up = neighbor(-1), down = neighbor(1);
              return (
                <div key={account.id} data-testid={`steam-account-${account.id}`}
                  className={`relative flex min-w-0 items-center gap-2 overflow-hidden rounded-xl p-3 ${sortable ? "cursor-grab select-none active:cursor-grabbing" : ""}`}
                  style={{ border: position >= 0 || current ? "1px solid var(--accent)" : panelBorder,
                    outline: hoverAccount === account.id ? "2px solid var(--accent)" : undefined,
                    outlineOffset: 1, background: "var(--side-left)" }} draggable={sortable}
                  onDragStart={(event) => {
                    if (!sortable || (event.target as Element).closest("input, button")) { event.preventDefault(); return; }
                    draggedAccount.current = account.id;
                    event.dataTransfer.setData("text/plain", account.id);
                    event.dataTransfer.effectAllowed = "move";
                  }}
                  onDragOver={(event) => {
                    if (!sortable || !draggedAccount.current || draggedAccount.current === account.id) return;
                    event.preventDefault();
                    event.dataTransfer.dropEffect = "move";
                    setHoverAccount(account.id);
                  }}
                  onDrop={(event) => {
                    const source = draggedAccount.current;
                    draggedAccount.current = null;
                    setHoverAccount(null);
                    if (!sortable || !source) return;
                    event.preventDefault();
                    moveAccount(source, account.id);
                  }}
                  onDragEnd={() => { draggedAccount.current = null; setHoverAccount(null); }}>
                  <label className="flex min-w-0 flex-1 items-center gap-2">
                    <input className="z-10 size-4 shrink-0 accent-[var(--accent)]" type="checkbox"
                      disabled={locked || (!account.remembered && position < 0)}
                      checked={position >= 0} onChange={(e) => toggleAccount(account.id, e.target.checked)} aria-label={`选择 ${account.display_name}`} />
                    <span aria-hidden className="grid size-9 shrink-0 place-items-center rounded-xl font-semibold"
                      style={{ color: "var(--accent)", background: "var(--surface-elevated)" }}>{Array.from(account.display_name)[0] ?? "S"}</span>
                    <span className="min-w-0 flex-1">
                      <span className="block truncate font-medium" title={account.display_name}>{account.display_name}</span>
                      <span className="block truncate text-xs" style={{ color: "var(--text-secondary)" }}>
                        {position >= 0 && <span data-testid="account-rank">{position + 1} · </span>}
                        {badge} · {account.id.slice(-4)}
                      </span>
                    </span>
                  </label>
                  {sortable && accountIds.length > 1 && (
                    <div className="flex shrink-0 flex-col gap-1">
                      <button type="button" draggable={false} disabled={!up} className="px-1 text-xs disabled:opacity-30"
                        aria-label={`提前 ${account.display_name}`} onClick={() => { if (up) moveAccount(account.id, up); }}>↑</button>
                      <button type="button" draggable={false} disabled={!down} className="px-1 text-xs disabled:opacity-30"
                        aria-label={`延后 ${account.display_name}`} onClick={() => { if (down) moveAccount(account.id, down); }}>↓</button>
                    </div>
                  )}
                  {done && <span className="pointer-events-none absolute right-1 top-4 -rotate-12 rounded-md border px-2 py-0.5 text-sm font-bold"
                    style={{ color: "var(--accent)", background: "var(--surface-elevated)" }}>已完成</span>}
                </div>
              );
            })}
          </div>
          {accountIds.some((id) => !accounts.some((account) => account.id === id)) && !accountLoading && !loadError &&
            <GhostButton disabled={locked} onClick={() => setAccountIds((ids) => ids.filter((id) => accounts.some((a) => a.id === id)))}>移除不在本机的已选账号</GhostButton>}
        </Card>

      </PageContainer>
    </div>
  );
}
