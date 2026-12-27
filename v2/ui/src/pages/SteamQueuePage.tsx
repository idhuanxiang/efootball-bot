import { useEffect, useRef, useState } from "react";
import SteamAccountOrderPanel from "./SteamAccountOrderPanel";
import SteamAccountAvatar from "../components/SteamAccountAvatar";
import {
  friendlyInvokeError, getSteamQueueConfig, steamQueueAccounts, steamQueueSave,
  steamQueueStatus, steamQueueStop, type AppConfig, type SteamAccountCard, type SteamQueueView,
} from "../api";
import { Card, GhostButton, Muted, PageContainer, SectionTitle, Toggle } from "../components/ui";
import { QueueSummaryList } from "../components/QueueSummaryList";
import { effectiveAccountOrder, moveQueuedAccount, queueProgress, taskOrderLabel } from "../steamQueuePlan";

const MIN_QUEUE_ACCOUNTS = 2;
const ACTIVE = new Set(["preparing", "switching", "running"]);
const panelBorder = "1px solid var(--border)";

type Props = { onGoBot: (moduleId?: string) => void };

export default function SteamQueuePage({ onGoBot }: Props) {
  return (
    <div className="h-full overflow-x-hidden overflow-y-auto px-4 py-4 sm:px-5" data-testid="steam-queue-page">
      <PageContainer>
        <AccountRotation onGoBot={onGoBot} />
      </PageContainer>
    </div>
  );
}

function AccountRotation({ onGoBot }: Props) {
  const [cfg, setCfg] = useState<AppConfig>();
  const [enabled, setEnabled] = useState(false);
  const [accounts, setAccounts] = useState<SteamAccountCard[]>([]);
  const [accountIds, setAccountIds] = useState<string[]>([]);
  const [view, setView] = useState<SteamQueueView>();
  const [busy, setBusy] = useState(false);
  const [accountLoading, setAccountLoading] = useState(true);
  const [loadError, setLoadError] = useState("");
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const [saveFailed, setSaveFailed] = useState(false);
  const savedPlan = useRef<{ ids: string[]; manual: boolean } | null>(null);
  const active = ACTIVE.has(view?.phase ?? "");
  const locked = active || busy || saving || !cfg;
  const accountsById = new Map(accounts.map((a) => [a.id, a]));
  const validSelected = accountIds.filter((id) => accountsById.get(id)?.remembered);
  const canEnable = !accountLoading && !loadError && validSelected.length >= MIN_QUEUE_ACCOUNTS;
  const pinned = accounts.find((a) => a.current && validSelected.includes(a.id))?.id;
  const skipped = view?.skipped_accounts ?? [];
  const progress = view && queueProgress(view.completed_accounts.length, view.total_accounts,
    skipped.length, view.login_unconfirmed_accounts?.length ?? 0);
  const partial = view?.phase === "complete" && skipped.length > 0;
  const displayedIds = active && view?.account_order
    ? view.account_order : effectiveAccountOrder(validSelected, pinned);
  const visibleIds = [...displayedIds, ...accountIds.filter((id) => !displayedIds.includes(id))];
  const visibleAccounts = [
    ...visibleIds.map((id) => accountsById.get(id) ?? {
      id, display_name: `账号 · ${id.slice(-4)}`, remembered: false, current: false,
    }),
    ...accounts.filter((a) => !accountIds.includes(a.id)),
  ];

  useEffect(() => {
    let gone = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    void getSteamQueueConfig().then((data) => {
      if (gone) return;
      setCfg(data);
      setEnabled(data.SteamRotationEnabled ?? false);
      const savedIds = (data.SteamRotationAccounts ?? "").split(/[\s,，]+/).filter(Boolean);
      savedPlan.current = { ids: savedIds, manual: data.SteamRotationManualOrder ?? true };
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
    if (active) return;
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
  }, [active]);

  useEffect(() => {
    const baseline = savedPlan.current;
    if (!baseline || active || saving || saveFailed) return;
    const idsChanged = JSON.stringify(baseline.ids) !== JSON.stringify(accountIds);
    if (!idsChanged) return;
    setSaving(true);
    setError("");
    void steamQueueSave(undefined, accountIds, undefined, undefined, baseline)
      .then(() => { savedPlan.current = { ids: accountIds, manual: baseline.manual }; })
      .catch((e) => { setSaveFailed(true); setError(friendlyInvokeError(e)); })
      .finally(() => setSaving(false));
  }, [accountIds, active, saving, saveFailed]);

  const refreshAccounts = async () => {
    setAccountLoading(true); setLoadError("");
    try { setAccounts(await steamQueueAccounts()); }
    catch (e) { setLoadError(friendlyInvokeError(e)); }
    finally { setAccountLoading(false); }
  };

  const switchEnabled = async (value: boolean) => {
    if (busy || saving || (value && (!canEnable || saveFailed))) return;
    setBusy(true); setError("");
    try {
      const result = await steamQueueSave(value);
      setEnabled(value); setView(result);
    } catch (e) { setError(friendlyInvokeError(e)); }
    finally { setBusy(false); }
  };

  const stop = async () => {
    setBusy(true); setError("");
    try { setView(await steamQueueStop()); }
    catch (e) { setError(friendlyInvokeError(e)); }
    finally { setBusy(false); }
  };

  const toggleAccount = (id: string, checked: boolean) => {
    if (locked || (checked && !accountsById.get(id)?.remembered)) return;
    if (enabled && !checked && validSelected.includes(id) && validSelected.length <= MIN_QUEUE_ACCOUNTS) {
      setError("自动换号至少需要两个账号。要只用当前账号，请先关闭自动换号。");
      return;
    }
    setSaveFailed(false);
    setAccountIds((list) => checked ? list.includes(id) ? list : [...list, id] : list.filter((x) => x !== id));
  };

  const moveAccount = (from: string, to: string) => {
    if (locked || !validSelected.includes(from) || !validSelected.includes(to)) return;
    setSaveFailed(false);
    setAccountIds((list) => moveQueuedAccount(list, from, to, pinned));
  };

  return (
    <>
        <Card>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="min-w-0">
              <div className="flex flex-wrap items-center gap-2">
                <SectionTitle>自动换号</SectionTitle>
                <span
                  className="rounded-full px-2 py-0.5 text-xs font-medium"
                  style={{
                    color: active ? "var(--success)" : enabled ? "var(--accent)" : "var(--text-muted)",
                    border: `1px solid ${active ? "var(--success)" : enabled ? "var(--accent)" : "var(--border)"}`,
                    background: "var(--surface-subtle)",
                  }}
                >
                  {active ? "运行中" : enabled ? "已启用" : "未启用"}
                </span>
              </div>
              <Muted>{enabled ? "每个账号完成后自动切换，最后一个账号完成后停止挂机。" : "当前只用已登录的账号。单号也能按顺序完成多项任务。"}</Muted>
            </div>
            <Toggle label="启用自动换号" checked={enabled} onChange={(value) => void switchEnabled(value)} disabled={busy || saving || !cfg || (!enabled && (!canEnable || saveFailed))} />
          </div>
          <div className="mt-4 flex flex-wrap items-center gap-2">
            {active && <GhostButton disabled={busy} onClick={() => void stop()}>停止队列</GhostButton>}
            <span className="text-xs" style={{ color: "var(--text-secondary)" }}>
              {(active && progress) || (saving ? "正在保存…" : enabled ? `已选 ${validSelected.length} 个账号` : "自动换号已关闭")}
            </span>
          </div>
          <div className="mt-3 flex flex-wrap items-center justify-between gap-3 border-t pt-3" style={{ borderColor: "var(--border)" }}>
            <div className="min-w-0">
              <strong className="text-sm">{enabled ? "每个账号" : "当前账号"} · {cfg?.TaskQueueEnabled ? "任务顺序" : "启动任务"}</strong>
              <Muted>{!cfg ? "暂未读取任务设置" : cfg.TaskQueueEnabled
                ? taskOrderLabel(cfg.SteamRotationTasks ?? []) || "请先选择任务"
                : "只运行启动时选择的任务"}</Muted>
            </div>
            <GhostButton small onClick={() => onGoBot("task-queue")}>{active ? "查看任务顺序" : "修改任务顺序"}</GhostButton>
          </div>
          {view?.message && <p className="mt-2 text-sm" role="status" style={{ color: view.phase === "failed" ? "var(--danger)" : partial ? "var(--warn)" : "var(--text-secondary)" }}>{view.message}</p>}
          <QueueSummaryList summaries={view?.task_summaries} multiAccount={(view?.total_accounts ?? 0) > 1} />
          {error && <p className="mt-2 text-sm" role="alert" style={{ color: "var(--danger)" }}>{error}</p>}
        </Card>

        <Card>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div><SectionTitle>Steam 账号</SectionTitle><Muted>只有自动换号需要勾选至少 {MIN_QUEUE_ACCOUNTS} 个账号。单号挂机无需勾选。</Muted></div>
            <GhostButton disabled={accountLoading || active} onClick={() => void refreshAccounts()}>刷新账号</GhostButton>
          </div>
          {!accountLoading && !loadError && <p className="mt-2 text-sm" style={{ color: "var(--text-secondary)" }}>
            已选 {validSelected.length} 个有效账号
            {validSelected.length < MIN_QUEUE_ACCOUNTS ? ` · 还差 ${MIN_QUEUE_ACCOUNTS - validSelected.length} 个才能开启自动换号` : ""}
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
                  className="flex min-w-0 items-center gap-2 overflow-hidden rounded-xl p-3"
                  style={{ border: position >= 0 || current ? "1px solid var(--accent)" : panelBorder,
                    background: "var(--side-left)" }}>
                  <input className="z-10 size-4 shrink-0 accent-[var(--accent)]" type="checkbox"
                    disabled={locked || !account.remembered}
                    checked={checked} onChange={(e) => toggleAccount(account.id, e.target.checked)} aria-label={`选择 ${account.display_name}`} />
                  <SteamAccountAvatar id={account.id} name={account.display_name} />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate font-medium" title={account.display_name}>{account.display_name}</span>
                    <span className="block truncate text-xs" style={{ color: "var(--text-secondary)" }}>
                      {position >= 0 && checked ? `${position + 1} · ` : ""}{badge} · {account.id.slice(-4)}
                    </span>
                    {needsLogin && <span className="block text-xs" style={{ color: "var(--warn)" }}>未确认登录，可能需要验证</span>}
                  </span>
                  {(done || wasSkipped) && <span className="pointer-events-none shrink-0 rounded-md border px-2 py-0.5 text-xs font-semibold"
                    style={{ color: wasSkipped ? "var(--warn)" : "var(--accent)", background: "var(--surface-elevated)" }}>
                    {wasSkipped ? "已跳过" : "已完成"}
                  </span>}
                </label>
              );
            })}
          </div>
          {accountIds.some((id) => !accounts.some((account) => account.id === id && account.remembered)) && !accountLoading && !loadError &&
            <GhostButton disabled={locked} onClick={() => { setSaveFailed(false); setAccountIds((ids) => ids.filter((id) => accountsById.get(id)?.remembered)); }}>移除失效账号</GhostButton>}
        </Card>

        <SteamAccountOrderPanel
          accounts={accounts}
          displayedIds={displayedIds}
          pinned={pinned}
          locked={locked || accountLoading || Boolean(loadError)}
          running={active}
          loading={accountLoading}
          saving={saving}
          onMove={moveAccount}
        />
        {saveFailed && <GhostButton disabled={locked} onClick={() => setSaveFailed(false)}>重试保存账号设置</GhostButton>}
    </>
  );
}
