import { useRef, useState } from "react";
import SteamAccountAvatar from "../components/SteamAccountAvatar";
import type { SteamAccountCard } from "../api";
import { Card, Muted, SectionTitle, Toggle } from "../components/ui";

const panelBorder = "1px solid var(--border)";
type Props = {
  accounts: SteamAccountCard[];
  displayedIds: string[];
  pinned?: string;
  manualOrder: boolean;
  locked: boolean;
  running: boolean;
  loading: boolean;
  saving: boolean;
  onManualOrderChange: (value: boolean) => void;
  onMove: (from: string, to: string) => void;
};

export default function SteamAccountOrderPanel({
  accounts, displayedIds, pinned, manualOrder, locked, running, loading, saving,
  onManualOrderChange, onMove,
}: Props) {
  const draggedAccount = useRef<string | null>(null);
  const [hoverAccount, setHoverAccount] = useState<string | null>(null);
  const accountsById = new Map(accounts.map((account) => [account.id, account]));
  const selectedAccounts = displayedIds.flatMap((id) => {
    const account = accountsById.get(id);
    return account?.remembered ? [account] : [];
  });
  const movableIds = selectedAccounts.map(({ id }) => id).filter((id) => id !== pinned);

  return (
    <Card>
      <SectionTitle>账号顺序</SectionTitle>
      <Muted>仅显示上方已勾选且有效的账号。拖动或用箭头排序，改动会自动保存，用于下一轮。</Muted>
      <div className="my-3 flex flex-wrap items-start gap-2">
        <Toggle label="完全按拖动顺序" checked={manualOrder} disabled={locked}
          onChange={onManualOrderChange} />
        <div className="text-xs" style={{ color: "var(--text-secondary)" }}>
          <p>开：已勾选的账号都能拖，完全按拖动顺序执行。</p>
          <p>关：当前登录的账号若已勾选，就固定第一且不能拖；其余照拖动顺序执行。</p>
          <p>只影响账号顺序，不启停自动换号。</p>
        </div>
      </div>
      {!loading && selectedAccounts.length === 0 && <Muted>请先在上方勾选有效账号。</Muted>}
      {selectedAccounts.length > 0 && <div className="grid grid-cols-1 gap-2 xl:grid-cols-2">
            {selectedAccounts.map((account) => {
              const position = displayedIds.indexOf(account.id);
              const fixedFirst = account.id === pinned;
              const badge = fixedFirst ? "当前登录 · 固定第 1" : account.current
                ? "当前登录" : account.remembered ? "Steam 已记住" : "登录信息已失效";
              const sortable = !locked && !fixedFirst && position >= 0 && account.remembered;
              const neighbor = (offset: number) => {
                const index = movableIds.indexOf(account.id);
                return index < 0 ? undefined : movableIds[index + offset];
              };
              const up = neighbor(-1), down = neighbor(1);
              return (
                <div key={account.id} data-testid={`steam-order-account-${account.id}`}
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
                    onMove(source, account.id);
                  }}
                  onDragEnd={() => { draggedAccount.current = null; setHoverAccount(null); }}>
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
                  {sortable && selectedAccounts.length > 1 && (
                    <div className="flex shrink-0 flex-col gap-1">
                      <button type="button" draggable={false} disabled={!up} className="px-1 text-xs disabled:opacity-30"
                        aria-label={`提前 ${account.display_name}`} onClick={() => { if (up) onMove(account.id, up); }}>↑</button>
                      <button type="button" draggable={false} disabled={!down} className="px-1 text-xs disabled:opacity-30"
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
