import { useEffect, useRef, useState } from "react";
import {
  friendlyInvokeError, getConfig, steamQueueAccounts, steamQueueSave,
  steamQueueStatus, steamQueueStop, type AppConfig, type SteamAccountCard, type SteamQueueView,
} from "../api";
import { AccentButton, Card, GhostButton, Muted, PageContainer, SectionTitle, Toggle } from "../components/ui";
import { CORE_TASKS, coreKey, moveCard, taskSummary, type CoreTask, type QueueTask, type StudTask } from "../steamQueuePlan";

const ACTIVE = new Set(["preparing", "switching", "running"]);
const initialOrder = CORE_TASKS.map(({ key }) => key);
const panelBorder = "1px solid var(--border)";

export default function SteamQueuePage({ onGoBot }: { onGoBot: (id?: string) => void }) {
  const [cfg, setCfg] = useState<AppConfig>();
  const [enabled, setEnabled] = useState(false);
  const [accounts, setAccounts] = useState<SteamAccountCard[]>([]);
  const [accountIds, setAccountIds] = useState<string[]>([]);
  const [order, setOrder] = useState<CoreTask[]>(initialOrder);
  const [selected, setSelected] = useState<CoreTask[]>([]);
  const [stud, setStud] = useState<StudTask>("intlstudtrain");
  const [view, setView] = useState<SteamQueueView>();
  const [busy, setBusy] = useState(false);
  const [accountLoading, setAccountLoading] = useState(true);
  const [loadError, setLoadError] = useState("");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const dragged = useRef<CoreTask | null>(null);
  const savedPlan = useRef("");
  const writing = useRef<Promise<unknown>>(Promise.resolve());
  const [dragOver, setDragOver] = useState<CoreTask | null>(null);
  const active = ACTIVE.has(view?.phase ?? "");
  const locked = active || busy || !cfg;
  const orderedTasks = order.filter((key) => selected.includes(key));
  const queueTasks: QueueTask[] = orderedTasks.map((key) => key === "stud" ? stud : key);

  useEffect(() => {
    let gone = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    void getConfig().then((data) => {
      if (gone) return;
      const tasks = data.SteamRotationTasks ?? [];
      const selections = Array.from(new Set(tasks.map(coreKey).filter((key): key is CoreTask => !!key)));
      setCfg(data);
      setEnabled(data.SteamRotationEnabled ?? false);
      const savedIds = (data.SteamRotationAccounts ?? "").split(/[\s,，]+/).filter(Boolean);
      savedPlan.current = JSON.stringify([savedIds, tasks]);
      setAccountIds(savedIds);
      setOrder([...selections, ...initialOrder.filter((key) => !selections.includes(key))]);
      setSelected(selections);
      setStud(tasks.includes("intlstudbuy") ? "intlstudbuy" : "intlstudtrain");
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

  const planKey = JSON.stringify([accountIds, queueTasks]);
  useEffect(() => {
    if (!cfg || active || savedPlan.current === planKey) return;
    const [ids, tasks] = JSON.parse(planKey) as [string[], QueueTask[]];
    savedPlan.current = planKey;
    const pending = writing.current.catch(() => undefined).then(() => steamQueueSave(undefined, ids, tasks));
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
      const result = await steamQueueSave(value, value && !active ? accountIds : undefined,
        value && !active ? queueTasks : undefined);
      setEnabled(value); setView(result);
    } catch (e) { setError(friendlyInvokeError(e)); }
    finally { setBusy(false); }
  };

  const save = async (goToBot = false) => {
    setBusy(true); setError(""); setNotice("");
    try {
      await writing.current.catch(() => undefined);
      setView(await steamQueueSave(undefined, accountIds, queueTasks));
      savedPlan.current = planKey;
      if (goToBot) onGoBot();
      else setNotice("账号和任务顺序已保存");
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
  const toggleTask = (key: CoreTask, checked: boolean) =>
    setSelected((list) => checked ? list.includes(key) ? list : [...list, key] : list.filter((x) => x !== key));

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
            {!active && <AccentButton disabled={locked || accountLoading} onClick={() => void save(true)}>保存并去挂机</AccentButton>}
            {active && <GhostButton disabled={busy} onClick={() => void stop()}>停止队列</GhostButton>}
            <GhostButton disabled={locked} onClick={() => void save()}>保存顺序</GhostButton>
            <span className="text-xs" style={{ color: "var(--text-secondary)" }}>
              {view?.total_accounts ? `已完成 ${view.completed_accounts.length}/${view.total_accounts} 个账号` : `已选 ${accountIds.length} 个账号 · ${orderedTasks.length} 项任务`}
            </span>
          </div>
          {view?.message && <p className="mt-2 text-sm" role="status" style={{ color: view.phase === "failed" ? "var(--danger)" : "var(--text-secondary)" }}>{view.message}</p>}
          {error && <p className="mt-2 text-sm" role="alert" style={{ color: "var(--danger)" }}>{error}</p>}
          {notice && <Muted>{notice}</Muted>}
        </Card>

        <Card>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div><SectionTitle>Steam 账号</SectionTitle><Muted>只列本机已知账号，按勾选先后执行。登录验证仍在 Steam 里完成。</Muted></div>
            <GhostButton disabled={accountLoading || active} onClick={() => void refreshAccounts()}>刷新账号</GhostButton>
          </div>
          {loadError && <p className="mt-2 text-sm" role="status" style={{ color: "var(--warn)" }}>{loadError}</p>}
          {!accountLoading && !loadError && accounts.length === 0 && <Muted>还没读到 Steam 账号。先在 Steam 登录并勾选记住我，再刷新。</Muted>}
          {accountLoading && <Muted>正在读取本机账号…</Muted>}
          <div className="mt-3 grid grid-cols-1 gap-2 sm:grid-cols-2 xl:grid-cols-3">
            {accounts.map((account) => {
              const position = accountIds.indexOf(account.id);
              const done = view?.completed_accounts.includes(account.id);
              const current = active && view?.account_id === account.id;
              const badge = current ? "处理中" : (!active && account.current ? "当前登录" : account.remembered ? "Steam 已记住" : "需先记住登录");
              return (
                <label key={account.id} className="relative flex min-w-0 cursor-pointer items-center gap-3 overflow-hidden rounded-xl p-3"
                  style={{ border: position >= 0 || current ? "1px solid var(--accent)" : panelBorder, background: "var(--side-left)" }}>
                  <input className="z-10 size-4 shrink-0 accent-[var(--accent)]" type="checkbox" disabled={locked || (!account.remembered && position < 0)}
                    checked={position >= 0} onChange={(e) => toggleAccount(account.id, e.target.checked)} aria-label={`选择 ${account.display_name}`} />
                  <span aria-hidden className="grid size-10 shrink-0 place-items-center rounded-xl text-lg font-semibold"
                    style={{ color: "var(--accent)", background: "var(--surface-elevated)" }}>{Array.from(account.display_name)[0] ?? "S"}</span>
                  <span className="min-w-0 flex-1"><span className="block truncate font-medium" title={account.display_name}>{account.display_name}</span>
                    <span className="block truncate text-xs" style={{ color: "var(--text-secondary)" }}>{position >= 0 ? `第 ${position + 1} 个 · ` : ""}{badge} · {account.id.slice(-4)}</span></span>
                  {done && <span className="pointer-events-none absolute right-1 top-4 -rotate-12 rounded-md border px-2 py-0.5 text-sm font-bold"
                    style={{ color: "var(--accent)", background: "var(--surface-elevated)" }}>已完成</span>}
                </label>
              );
            })}
          </div>
          {accountIds.some((id) => !accounts.some((account) => account.id === id)) && !accountLoading && !loadError &&
            <GhostButton disabled={locked} onClick={() => setAccountIds((ids) => ids.filter((id) => accounts.some((a) => a.id === id)))}>移除不在本机的已选账号</GhostButton>}
        </Card>

        <Card>
          <SectionTitle>任务顺序</SectionTitle>
          <Muted>勾选才执行。拖动卡片或用上下箭头排序；具体参数沿用「挂机」页。种马会按现有设定购买球员或使用技巧训练道具。</Muted>
          <div className="mt-3 flex flex-col gap-2">
            {order.map((key, idx) => {
              const meta = CORE_TASKS.find((task) => task.key === key)!;
              const position = orderedTasks.indexOf(key);
              const id = key === "stud" ? stud : key;
              const complete = active && view?.completed_tasks.includes(id);
              const current = active && view?.task_id === id && !complete;
              return (
                <div key={key} className="flex flex-wrap items-center gap-2 rounded-xl px-3 py-2.5"
                  data-testid={`steam-task-${key}`} draggable={!locked}
                  style={{ cursor: locked ? undefined : "grab", background: "var(--side-left)",
                    border: dragOver === key || current ? "1px solid var(--accent)" : panelBorder }}
                  onDragStart={(e) => { dragged.current = key; e.dataTransfer.setData("text/plain", key); e.dataTransfer.effectAllowed = "move"; }}
                  onDragOver={(e) => { if (!locked && dragged.current) { e.preventDefault(); setDragOver(key); } }}
                  onDrop={(e) => { e.preventDefault(); const source = dragged.current;
                    if (source && !locked) setOrder((list) => moveCard(list, source, key));
                    dragged.current = null; setDragOver(null); }}
                  onDragEnd={() => { dragged.current = null; setDragOver(null); }}>
                  <label className="flex min-w-40 flex-1 items-center gap-2">
                    <input className="size-4 accent-[var(--accent)]" type="checkbox" disabled={locked}
                      checked={position >= 0} onChange={(e) => toggleTask(key, e.target.checked)} />
                    <span aria-hidden style={{ color: "var(--accent)" }}>{position >= 0 ? String(position + 1).padStart(2, "0") : meta.icon}</span>
                    <span className="min-w-0"><span className="block font-medium">{meta.title}</span>
                      <span className="block truncate text-xs" style={{ color: "var(--text-secondary)" }}>
                        {complete ? "已完成" : current ? "正在处理" : cfg ? taskSummary(cfg, key, stud) || "需到功能页设定目标" : "读取设定中"}
                      </span>
                    </span>
                  </label>
                  {key === "stud" && <select aria-label="种马任务方式" disabled={locked} value={stud}
                    onChange={(e) => setStud(e.currentTarget.value as StudTask)} draggable={false}
                    className="rounded-md p-1.5 text-xs" style={{ border: panelBorder, background: "var(--surface-elevated)", color: "var(--text-primary)" }}>
                    <option value="intlstudtrain">培训</option><option value="intlstudbuy">购买</option>
                  </select>}
                  <div className="flex gap-1">
                    <button type="button" draggable={false} className="px-1 text-sm disabled:opacity-30" aria-label={`上移${meta.title}`}
                      disabled={locked || idx === 0} onClick={() => setOrder((list) => moveCard(list, key, list[idx - 1]))}>↑</button>
                    <button type="button" draggable={false} className="px-1 text-sm disabled:opacity-30" aria-label={`下移${meta.title}`}
                      disabled={locked || idx + 1 === order.length} onClick={() => setOrder((list) => moveCard(list, key, list[idx + 1]))}>↓</button>
                  </div>
                </div>
              );
            })}
          </div>
        </Card>
      </PageContainer>
    </div>
  );
}
