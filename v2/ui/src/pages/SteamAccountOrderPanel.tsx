import { useEffect, useRef, useState } from "react";
import { friendlyInvokeError, getSteamQueueConfig, steamQueueAccounts, steamQueueSave, type SteamAccountCard } from "../api";
import { Card, Muted, SectionTitle, Toggle } from "../components/ui";
import { effectiveAccountOrder, moveQueuedAccount } from "../steamQueuePlan";

const panelBorder = "1px solid var(--border)";
const parseIds = (ids = "") => ids.split(/[\s,，]+/).filter(Boolean);

export default function SteamAccountOrderPanel({ running }: { running: boolean }) {
  const [accounts, setAccounts] = useState<SteamAccountCard[]>([]);
  const [accountIds, setAccountIds] = useState<string[]>([]);
  const [manualOrder, setManualOrder] = useState(true);
  const [baseline, setBaseline] = useState<{ ids: string[]; manual: boolean }>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const draggedAccount = useRef<string | null>(null);
  const attempted = useRef("");
  const [hoverAccount, setHoverAccount] = useState<string | null>(null);
  const locked = running || busy || !baseline;
  const accountsById = new Map(accounts.map((a) => [a.id, a]));
  const validIds = accountIds.filter((id) => accountsById.get(id)?.remembered);
  const pinned = manualOrder ? undefined : accounts.find((a) => a.current && validIds.includes(a.id))?.id;
  const displayedIds = effectiveAccountOrder(validIds, pinned);
  const selectedAccounts = [...displayedIds, ...accountIds.filter((id) => !validIds.includes(id))].map((id) => accountsById.get(id) ?? {
    id, display_name: `账号 · ${id.slice(-4)}`, remembered: false, current: false,
  });
  const changed = !!baseline && (manualOrder !== baseline.manual || JSON.stringify(accountIds) !== JSON.stringify(baseline.ids));

  useEffect(() => {
    let gone = false;
    Promise.all([getSteamQueueConfig(), steamQueueAccounts()]).then(([cfg, list]) => {
      if (gone) return;
      const ids = parseIds(cfg.SteamRotationAccounts);
      const manual = cfg.SteamRotationManualOrder ?? true;
      setAccounts(list); setAccountIds(ids); setManualOrder(manual); setBaseline({ ids, manual });
    }).catch((e) => { if (!gone) setError(friendlyInvokeError(e)); });
    return () => { gone = true; };
  }, []);

  useEffect(() => {
    if (manualOrder || running || !baseline) return;
    let gone = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const refresh = async () => {
      try {
        if (!document.hidden) {
          const data = await steamQueueAccounts();
          if (!gone) setAccounts(data);
        }
      } catch { /* keep the last successful read */ }
      finally { if (!gone) timer = setTimeout(refresh, 4000); }
    };
    void refresh();
    return () => { gone = true; clearTimeout(timer); };
  }, [manualOrder, running, baseline]);

  const moveAccount = (from: string, to: string) => {
    if (locked || !accountsById.get(from)?.remembered || !accountsById.get(to)?.remembered) return;
    setNotice("");
    setAccountIds((list) => moveQueuedAccount(list, from, to, pinned));
  };

  useEffect(() => {
    if (locked || !changed || !baseline) return;
    const key = JSON.stringify([accountIds, manualOrder]);
    if (attempted.current === key) return;
    attempted.current = key;
    setBusy(true); setError(""); setNotice("");
    void steamQueueSave(undefined, accountIds, undefined, manualOrder, baseline)
      .then(() => {
        setBaseline({ ids: accountIds, manual: manualOrder });
        setNotice("账号顺序已自动保存");
      })
      .catch((e) => setError(friendlyInvokeError(e)))
      .finally(() => setBusy(false));
  }, [accountIds, manualOrder, baseline, locked, changed]);

  return (
    <Card>
      <SectionTitle>账号顺序</SectionTitle>
      <Muted>仅显示在「自动换号」勾选的账号。拖动或用箭头排序，改动会自动保存，用于下一轮。</Muted>
      <div className="my-3 flex flex-wrap items-start gap-2">
        <Toggle label="完全按拖动顺序" checked={manualOrder} disabled={locked}
          onChange={(value) => { setManualOrder(value); setNotice(""); }} />
        <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
          <p>开：已勾选的账号都能拖，完全按拖动顺序执行。</p>
          <p>关：当前登录的账号若已勾选，就固定第一且不能拖；其余照拖动顺序执行。</p>
          <p>只影响账号顺序，不启停自动换号。</p>
        </div>
      </div>
      {baseline && selectedAccounts.length === 0 && <Muted>还没有勾选账号。请在「自动换号」勾选后再排序。</Muted>}
      {selectedAccounts.length > 0 && <div className="grid grid-cols-1 gap-2 xl:grid-cols-2">
            {selectedAccounts.map((account) => {
              const position = displayedIds.indexOf(account.id);
              const fixedFirst = account.id === pinned;
              const badge = fixedFirst ? "当前登录 · 固定第 1" : account.current
                ? "当前登录" : account.remembered ? "Steam 已记住" : "登录信息已失效";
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
                  style={{ border: position >= 0 ? "1px solid var(--accent)" : panelBorder,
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
                  <div className="flex min-w-0 flex-1 items-center gap-2">
                    <span aria-hidden className="grid size-9 shrink-0 place-items-center rounded-xl font-semibold"
                      style={{ color: "var(--accent)", background: "var(--surface-elevated)" }}>{Array.from(account.display_name)[0] ?? "S"}</span>
                    <span className="min-w-0 flex-1">
                      <span className="block truncate font-medium" title={account.display_name}>{account.display_name}</span>
                      <span className="block truncate text-xs" style={{ color: "var(--text-secondary)" }}>
                        {position >= 0 && <span data-testid="account-rank">{position + 1} · </span>}
                        {badge} · {account.id.slice(-4)}
                      </span>
                    </span>
                  </div>
                  {sortable && accountIds.length > 1 && (
                    <div className="flex shrink-0 flex-col gap-1">
                      <button type="button" draggable={false} disabled={!up} className="px-1 text-xs disabled:opacity-30"
                        aria-label={`提前 ${account.display_name}`} onClick={() => { if (up) moveAccount(account.id, up); }}>↑</button>
                      <button type="button" draggable={false} disabled={!down} className="px-1 text-xs disabled:opacity-30"
                        aria-label={`延后 ${account.display_name}`} onClick={() => { if (down) moveAccount(account.id, down); }}>↓</button>
                    </div>
                  )}
                </div>
              );
            })}
      </div>}
      {busy && <Muted>正在保存账号顺序…</Muted>}
      {running && <Muted>本轮顺序已锁定，停止挂机后再修改。</Muted>}
      {notice && <p role="status" className="mt-2 text-sm">{notice}</p>}
      {error && <p role="alert" className="mt-2 text-sm" style={{ color: "var(--danger)" }}>{error}</p>}
    </Card>
  );
}
