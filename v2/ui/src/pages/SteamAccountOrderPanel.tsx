import { useEffect, useRef, useState, type PointerEvent } from "react";
import SteamAccountAvatar from "../components/SteamAccountAvatar";
import type { SteamAccountCard } from "../api";
import { Card, Muted, SectionTitle } from "../components/ui";

const panelBorder = "1px solid var(--border)";
type Props = {
  accounts: SteamAccountCard[];
  displayedIds: string[];
  pinned?: string;
  locked: boolean;
  running: boolean;
  loading: boolean;
  saving: boolean;
  onMove: (from: string, to: string) => void;
};

export default function SteamAccountOrderPanel({
  accounts, displayedIds, pinned, locked, running, loading, saving, onMove,
}: Props) {
  const drag = useRef<{ id: string; pointerId: number; x: number; y: number; started: boolean } | null>(null);
  const list = useRef<HTMLDivElement>(null);
  const [hoverAccount, setHoverAccount] = useState<string | null>(null);
  const accountsById = new Map(accounts.map((account) => [account.id, account]));
  const selectedAccounts = displayedIds.flatMap((id) => {
    const account = accountsById.get(id);
    return account?.remembered ? [account] : [];
  });
  const movableIds = selectedAccounts.map(({ id }) => id).filter((id) => id !== pinned);

  useEffect(() => {
    if (locked) {
      drag.current = null;
      setHoverAccount(null);
    }
  }, [locked]);

  function dropTarget(event: PointerEvent<HTMLDivElement>, source: string) {
    const row = event.currentTarget.ownerDocument.elementFromPoint(event.clientX, event.clientY)
      ?.closest<HTMLElement>("[data-steam-order-id]");
    if (!row || !list.current?.contains(row)) return null;
    const id = row.dataset.steamOrderId;
    return id && id !== source && movableIds.includes(id) ? id : null;
  }

  function startDrag(id: string, event: PointerEvent<HTMLDivElement>) {
    if (locked || movableIds.length < 2 || !movableIds.includes(id) || drag.current
      || !event.isPrimary || event.button !== 0 || (event.target as Element).closest("button, input, a")) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = { id, pointerId: event.pointerId, x: event.clientX, y: event.clientY, started: false };
  }

  function moveDrag(event: PointerEvent<HTMLDivElement>) {
    const active = drag.current;
    if (!active || active.pointerId !== event.pointerId || locked) return;
    if (!active.started && Math.hypot(event.clientX - active.x, event.clientY - active.y) < 4) return;
    active.started = true;
    setHoverAccount(dropTarget(event, active.id));
  }

  function finishDrag(event: PointerEvent<HTMLDivElement>, commit: boolean) {
    const active = drag.current;
    if (!active || active.pointerId !== event.pointerId) return;
    drag.current = null;
    setHoverAccount(null);
    if (!commit || locked || !active.started || !movableIds.includes(active.id)) return;
    const target = dropTarget(event, active.id);
    if (target) onMove(active.id, target);
  }

  return (
    <Card>
      <SectionTitle>账号顺序</SectionTitle>
      <Muted>当前已登录且勾选的账号固定第 1；其他账号可以拖动或用箭头排序。未登录时按保存的顺序运行。</Muted>
      {!loading && selectedAccounts.length === 0 && <Muted>请先在上方勾选有效账号。</Muted>}
      {pinned && selectedAccounts.length > 1 && movableIds.length === 1 && (
        <Muted>只有一个可排序账号。再勾选一个账号后，可调整其他账号的顺序。</Muted>
      )}
      {selectedAccounts.length > 0 && <div ref={list} className="grid grid-cols-1 gap-2 xl:grid-cols-2">
            {selectedAccounts.map((account) => {
              const position = displayedIds.indexOf(account.id);
              const fixedFirst = account.id === pinned;
              const badge = fixedFirst ? "当前登录 · 固定第 1" : account.current
                ? "当前登录" : account.remembered ? "Steam 已记住" : "登录信息已失效";
              const sortable = !locked && !fixedFirst && movableIds.length > 1;
              const neighbor = (offset: number) => {
                const index = movableIds.indexOf(account.id);
                return index < 0 ? undefined : movableIds[index + offset];
              };
              const up = neighbor(-1), down = neighbor(1);
              return (
                <div key={account.id} data-testid={`steam-order-account-${account.id}`} data-steam-order-id={account.id}
                  className={`relative flex min-w-0 items-center gap-2 overflow-hidden rounded-xl p-3 ${sortable ? "cursor-grab select-none active:cursor-grabbing" : ""}`}
                  style={{ border: position >= 0 ? "1px solid var(--accent)" : panelBorder,
                    outline: hoverAccount === account.id ? "2px solid var(--accent)" : undefined,
                    outlineOffset: 1, background: "var(--side-left)" }}
                  onPointerDown={(event) => startDrag(account.id, event)}
                  onPointerMove={moveDrag}
                  onPointerUp={(event) => finishDrag(event, true)}
                  onPointerCancel={(event) => finishDrag(event, false)}
                  onLostPointerCapture={(event) => finishDrag(event, false)}>
                  {sortable && (
                    <span aria-hidden="true" data-testid="steam-order-drag-grip" title="按住拖动排序"
                      className="inline-flex size-7 shrink-0 touch-none items-center justify-center text-sec">
                      <svg width="14" height="18" viewBox="0 0 14 18" fill="currentColor" focusable="false">
                        <circle cx="5" cy="4" r="1.2" /><circle cx="9" cy="4" r="1.2" />
                        <circle cx="5" cy="9" r="1.2" /><circle cx="9" cy="9" r="1.2" />
                        <circle cx="5" cy="14" r="1.2" /><circle cx="9" cy="14" r="1.2" />
                      </svg>
                    </span>
                  )}
                  <div className="flex min-w-0 flex-1 items-center gap-2">
                    <SteamAccountAvatar id={account.id} name={account.display_name} />
                    <span className="min-w-0 flex-1">
                      <span className="block truncate font-medium" title={account.display_name}>{account.display_name}</span>
                      <span className="block truncate text-xs" style={{ color: "var(--text-secondary)" }}>
                        {position >= 0 && <span data-testid="account-rank">{position + 1} · </span>}
                        {badge} · {account.id.slice(-4)}
                      </span>
                    </span>
                  </div>
                  {sortable && (
                    <div className="flex shrink-0 flex-col gap-1">
                      <button type="button" disabled={!up} className="px-1 text-xs disabled:opacity-30"
                        aria-label={`提前 ${account.display_name}`} onClick={() => { if (up) onMove(account.id, up); }}>↑</button>
                      <button type="button" disabled={!down} className="px-1 text-xs disabled:opacity-30"
                        aria-label={`延后 ${account.display_name}`} onClick={() => { if (down) onMove(account.id, down); }}>↓</button>
                    </div>
                  )}
                </div>
              );
            })}
      </div>}
      {saving && <Muted>正在保存账号顺序…</Muted>}
      {running && <Muted>本轮顺序已锁定，停止挂机后再修改。</Muted>}
    </Card>
  );
}
