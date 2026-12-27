import { useEffect, useRef, useState, type PointerEvent } from "react";
import { friendlyInvokeError, getSteamQueueConfig, steamQueueSave, steamQueueStatus, type AppConfig, type SteamQueueView } from "../api";
import { useBotStatus } from "../botStatus";
import { taskPresentation } from "../eta";
import { ModuleIcon } from "../components/ModuleIcon";
import { QueueSummaryList } from "../components/QueueSummaryList";
import { AccentButton, Card, Dropdown, GhostButton, Muted, SectionTitle, Toggle } from "../components/ui";
import { CORE_TASKS, coreKey, inferStudTask, moveCard, queueDropTarget, restoreTaskDisplayOrder, studFlowLabel, taskSummary, type CoreTask, type QueueTask, type StudTask } from "../steamQueuePlan";

const initialOrder = CORE_TASKS.map(({ key }) => key);
const panelBorder = "1px solid var(--border)";
const taskDisplayOrderKey = "task-queue-display-order";

export default function TaskQueuePanel({ running, botBusy, onPlan, draft, unsavedStudHint, onSaveDraft, onOpenTask }: {
  running: boolean;
  botBusy: boolean;
  onPlan?: (enabled: boolean, tasks: string[]) => void;
  draft?: AppConfig | null;
  unsavedStudHint?: boolean;
  onSaveDraft?: () => Promise<void> | void;
  onOpenTask: (id: QueueTask) => void;
}) {
  const { status } = useBotStatus();
  const [cfg, setCfg] = useState<AppConfig>();
  const [order, setOrder] = useState<CoreTask[]>(initialOrder);
  const [selected, setSelected] = useState<CoreTask[]>([]);
  const [stud, setStud] = useState<StudTask>("intlstudtrain");
  const [view, setView] = useState<SteamQueueView>();
  const [enabled, setEnabled] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [retryPlan, setRetryPlan] = useState(false);
  const [notice, setNotice] = useState("");
  const dragged = useRef<{ key: CoreTask; pointerId: number; x: number; y: number; started: boolean } | null>(null);
  const list = useRef<HTMLDivElement>(null);
  const savedPlan = useRef("");
  const [dragOver, setDragOver] = useState<CoreTask | null>(null);
  const active = ["preparing", "switching", "running"].includes(view?.phase ?? "");
  const locked = active || running || botBusy || busy || !cfg;
  const goals = draft ?? cfg;
  // Auto-save must only infer Stud mode from persisted config (`cfg`) so an
  // unsaved draft in BotPage never persists a mismatched SteamRotationTasks list.
  const persistedStud = inferStudTask(cfg);
  const inferredStud = inferStudTask(goals);
  const showUnsavedStudBanner = unsavedStudHint ?? (!!draft && !!cfg && inferredStud !== persistedStud);
  const effectiveStud: StudTask = persistedStud ?? stud;
  const savedStudTask: StudTask = effectiveStud;
  const orderedTasks = order.filter((key) => selected.includes(key));
  const queueTasks: QueueTask[] = orderedTasks.map((key) => key === "stud" ? savedStudTask : key);

  useEffect(() => {
    let gone = false;
    void getSteamQueueConfig().then((data) => {
      if (gone) return;
      const tasks = data.SteamRotationTasks ?? [];
      const selections = Array.from(new Set(tasks.map(coreKey).filter((k): k is CoreTask => !!k)));
      savedPlan.current = JSON.stringify(tasks);
      setCfg(data);
      setEnabled(data.TaskQueueEnabled ?? false);
      onPlan?.(!!data.TaskQueueEnabled, tasks);
      setSelected(selections);
      let stored: unknown;
      try { stored = JSON.parse(localStorage.getItem(taskDisplayOrderKey) ?? "null"); }
      catch { /* Missing or invalid UI preference is safe to ignore. */ }
      setOrder(restoreTaskDisplayOrder(selections, stored));
      setStud(tasks.includes("intlstud") ? "intlstud" : tasks.includes("intlstudbuy") ? "intlstudbuy" : "intlstudtrain");
    }).catch((e) => { if (!gone) setError(friendlyInvokeError(e)); });
    return () => { gone = true; };
  }, [onPlan]);

  useEffect(() => {
    let gone = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const poll = async () => {
      try {
        const data = await steamQueueStatus();
        if (!gone) setView(data);
      } catch { /* keep the last confirmed progress */ }
      finally { if (!gone && running) timer = setTimeout(poll, document.hidden ? 2000 : 650); }
    };
    void poll();
    return () => { gone = true; clearTimeout(timer); };
  }, [running]);

  useEffect(() => {
    if (!cfg) return;
    try { localStorage.setItem(taskDisplayOrderKey, JSON.stringify(order)); }
    catch { /* Queue save does not depend on browser storage. */ }
  }, [cfg, order]);

  useEffect(() => {
    if (!locked) return;
    dragged.current = null;
    setDragOver(null);
  }, [locked]);

  const planKey = JSON.stringify(queueTasks);
  useEffect(() => {
    if (!cfg || active || savedPlan.current === planKey) return;
    const tasks = JSON.parse(planKey) as QueueTask[];
    savedPlan.current = planKey;
    const pending = steamQueueSave(undefined, undefined, tasks);
    setRetryPlan(false);
    setNotice("正在保存…");
    setError("");
    void pending.then(() => {
      if (savedPlan.current === planKey) {
        setNotice("已自动保存");
        onPlan?.(enabled, tasks);
      }
    }).catch((e) => {
      if (savedPlan.current !== planKey) return;
      savedPlan.current = "";
      setRetryPlan(true);
      setNotice("");
      setError(friendlyInvokeError(e));
    });
  }, [cfg, active, planKey, enabled, onPlan]);

  const save = async () => {
    setBusy(true); setError(""); setNotice("");
    try {
      setView(await steamQueueSave(undefined, undefined, queueTasks));
      savedPlan.current = planKey;
      setRetryPlan(false);
      onPlan?.(enabled, queueTasks);
      setNotice("任务顺序已保存");
    } catch (e) { setError(friendlyInvokeError(e)); }
    finally { setBusy(false); }
  };

  const switchEnabled = async (next: boolean) => {
    if (locked) return;
    setBusy(true); setError(""); setNotice("");
    try {
      setView(await steamQueueSave(undefined, undefined, queueTasks, undefined, undefined, next));
      savedPlan.current = planKey;
      setRetryPlan(false);
      setEnabled(next);
      onPlan?.(next, queueTasks);
    } catch (e) { setError(friendlyInvokeError(e)); }
    finally { setBusy(false); }
  };

  const toggleTask = (key: CoreTask, checked: boolean) => {
    if (enabled && !checked && selected.length === 1) {
      setNotice("自动切换至少保留一项任务。要清空列表，请先关闭自动切换。");
      return;
    }
    setNotice("");
    setSelected((list) => checked ? list.includes(key) ? list : [...list, key] : list.filter((x) => x !== key));
  };
  const dragTarget = (event: PointerEvent<HTMLSpanElement>) => {
    const rows = [...list.current?.querySelectorAll<HTMLElement>("[data-task-order-row]") ?? []]
      .map((row) => {
        const { top, bottom, left, right } = row.getBoundingClientRect();
        return { key: row.dataset.taskOrderRow as CoreTask, top, bottom, left, right };
      });
    return queueDropTarget(rows, event.clientX, event.clientY);
  };

  const startDrag = (key: CoreTask, event: PointerEvent<HTMLSpanElement>) => {
    if (locked || dragged.current || !event.isPrimary || event.button !== 0) return;
    // WebView2 does not reliably deliver HTML draggable/drop over controls.
    // Keep tracking this pointer locally even after it leaves the narrow grip.
    event.currentTarget.setPointerCapture(event.pointerId);
    dragged.current = { key, pointerId: event.pointerId, x: event.clientX, y: event.clientY, started: false };
  };

  const moveDrag = (event: PointerEvent<HTMLSpanElement>) => {
    const drag = dragged.current;
    if (!drag || drag.pointerId !== event.pointerId || locked) return;
    if (!drag.started && Math.hypot(event.clientX - drag.x, event.clientY - drag.y) < 4) return;
    drag.started = true;
    setDragOver(dragTarget(event) ?? null);
  };

  const finishDrag = (event: PointerEvent<HTMLSpanElement>, commit: boolean) => {
    const drag = dragged.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    dragged.current = null;
    setDragOver(null);
    if (commit && !locked && drag.started) {
      const target = dragTarget(event);
      if (target && target !== drag.key) setOrder((items) => moveCard(items, drag.key, target));
    }
  };

  const policy = cfg?.QueueFailurePolicy ?? "stop";
  const changePolicy = async (value: NonNullable<AppConfig["QueueFailurePolicy"]>) => {
    if (locked || !cfg) return;
    setBusy(true); setError(""); setNotice("");
    try {
      await steamQueueSave(undefined, undefined, undefined, undefined, undefined, undefined, value);
      setCfg({ ...cfg, QueueFailurePolicy: value });
      setNotice("异常处理方式已保存");
    } catch (e) { setError(friendlyInvokeError(e)); }
    finally { setBusy(false); }
  };
  const live = active && view?.phase === "running" && status?.running
    && status.active_scenario === view.task_id && !view.task_id?.startsWith("intlstud") && status.task_status
    ? taskPresentation(status.task_status, status.paused) : null;
  return (
        <Card>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <SectionTitle bar={false}><ModuleIcon icon="arrows-right-left" size={18} />任务顺序</SectionTitle>
            <div className="flex items-center gap-2 text-sm">自动切换任务
              <Toggle label="启用自动切换任务" checked={enabled} disabled={locked || (!enabled && !orderedTasks.length)} onChange={(value) => void switchEnabled(value)} />
            </div>
          </div>
          <Muted>{enabled ? (cfg?.SteamRotationEnabled ? "每个账号都按下方顺序执行。" : "仅用当前账号，完成一项自动进入下一项。全部完成后停止，不换号。") : "当前只运行启动时选择的任务。下方顺序会保留，开启后才生效。"}</Muted>
          {active && view && <div className="mt-3 rounded-xl p-3 text-sm" role="status" style={{ background: "var(--side-left)" }}>
            <strong>{view.message}</strong>
            <div>本账号已完成 {view.completed_tasks.length} / {view.total_tasks} 项 · 跳过 {view.skipped_tasks?.length ?? 0} 项
              {!!view.retry_count && <span> · 重试 {view.retry_count}/3</span>}</div>
            {live && <Muted>{[live.counts, live.key, live.review || live.eta].filter(Boolean).join(" · ")}</Muted>}
          </div>}
          {!active && view?.message && <div className="mt-3 text-sm" role="status">上次运行 · {view.message}</div>}
          <QueueSummaryList summaries={view?.task_summaries} multiAccount={(view?.total_accounts ?? 0) > 1} />
          <div className="mt-4 flex flex-wrap justify-between gap-2 text-sm">
            <strong>已选 {orderedTasks.length} 项</strong>
            <Muted>{active ? "停止队列后可调整顺序和目标。" : orderedTasks.length ? "拖动或用箭头排序，点击「设置」调整任务目标。" : "先勾选任务，再开启自动切换。"}</Muted>
          </div>
          <div ref={list} className="mt-3 flex flex-col gap-2">
            {showUnsavedStudBanner ? (
              <div
                className="flex flex-wrap items-center justify-between gap-2 rounded-xl px-3 py-2 text-xs"
                style={{
                  border: "1px solid var(--warn)",
                  background: "color-mix(in srgb, var(--warn) 10%, transparent)",
                  color: "var(--text-primary)",
                }}
              >
                <span>你在「技巧工坊」修改了执行模式但尚未保存，任务顺序仍按已保存配置执行。</span>
                {onSaveDraft ? (
                  <GhostButton onClick={() => void onSaveDraft()} disabled={locked}>
                    保存并同步
                  </GhostButton>
                ) : null}
              </div>
            ) : null}
            {order.map((key, idx) => {
              const meta = CORE_TASKS.find((task) => task.key === key)!;
              const position = orderedTasks.indexOf(key);
              const id = key === "stud" ? effectiveStud : key;
              const showResult = active || (view?.phase === "complete" && !!view.account_id);
              const complete = showResult && view?.completed_tasks.includes(id);
              const skipped = showResult && view?.skipped_tasks?.includes(id);
              const current = active && view?.task_id === id && !complete && !skipped;
              const seconds = showResult ? view?.task_seconds?.[id] : undefined;
              return (
                <div key={key} className="flex flex-wrap items-center gap-2 rounded-xl px-3 py-2.5"
                  data-testid={"steam-task-" + key} data-task-order-row={key}
                  style={{ background: "var(--side-left)",
                    border: (!locked && dragOver === key) || current ? "1px solid var(--accent)" : panelBorder }}>
                  <label className="flex min-w-40 flex-1 items-center gap-2">
                    <input className="size-4 accent-[var(--accent)]" type="checkbox" disabled={locked}
                      checked={position >= 0} onChange={(e) => toggleTask(key, e.target.checked)} />
                    <span aria-hidden="true" className="flex w-5 shrink-0 items-center justify-center tabular-nums" style={{ color: "var(--accent)" }}>
                      {position >= 0 ? String(position + 1).padStart(2, "0") : <ModuleIcon icon={meta.icon} size={18} />}
                    </span>
                    <span className="min-w-0">
                      <span className="flex flex-wrap items-center gap-2 font-medium">
                        <span>{meta.title}</span>
                        {current ? (
                          <span className="rounded-full px-2 py-0.5 text-[11px] font-medium" style={{ color: "var(--accent)", border: "1px solid var(--accent)", background: "color-mix(in srgb, var(--accent) 12%, transparent)" }}>
                            进行中
                          </span>
                        ) : active && complete ? (
                          <span className="rounded-full px-2 py-0.5 text-[11px] font-medium" style={{ color: "var(--success)", border: "1px solid var(--success)", background: "color-mix(in srgb, var(--success) 10%, transparent)" }}>
                            已完成
                          </span>
                        ) : active && skipped ? (
                          <span className="rounded-full px-2 py-0.5 text-[11px] font-medium" style={{ color: "var(--warn)", border: "1px solid var(--warn)", background: "color-mix(in srgb, var(--warn) 10%, transparent)" }}>
                            已跳过
                          </span>
                        ) : null}
                      </span>
                      <span className="block break-words text-sm leading-relaxed" style={{ color: "var(--text-secondary)" }}>
                        {active && skipped ? "已跳过" : active && complete ? "已完成" : current ? "正在处理" : goals ? taskSummary(goals, key, effectiveStud) || "需到功能页设定目标" : "读取设定中"}
                      </span>
                    </span>
                  </label>
                  {seconds != null && <span className="text-sm tabular-nums">{!active && (skipped ? "上次跳过 · " : "上次 · ")}{Math.floor(seconds / 60)} 分 {seconds % 60} 秒</span>}
                  {key === "stud" && (
                    <span
                      className="rounded-full px-2.5 py-0.5 text-[11px] font-medium whitespace-nowrap"
                      style={{
                        color: inferredStud ? "var(--accent)" : "var(--text-muted)",
                        border: "1px solid var(--border)",
                        background: "var(--surface-elevated)",
                      }}
                    >
                      {studFlowLabel(inferredStud)}
                    </span>
                  )}
                  <GhostButton small onClick={() => onOpenTask(id)}>{current ? "查看运行" : "设置"}</GhostButton>
                  <span aria-hidden="true" data-testid="task-drag-grip" title={locked ? undefined : "按住拖动排序"}
                    onPointerDown={(e) => startDrag(key, e)} onPointerMove={moveDrag}
                    onPointerUp={(e) => finishDrag(e, true)} onPointerCancel={(e) => finishDrag(e, false)}
                    onLostPointerCapture={(e) => finishDrag(e, false)}
                    className={`inline-flex size-6 shrink-0 touch-none select-none items-center justify-center ${locked ? "opacity-35" : "cursor-grab active:cursor-grabbing"}`}
                    style={{ color: "var(--text-secondary)" }}>
                    <svg width="14" height="18" viewBox="0 0 14 18" fill="currentColor" focusable="false">
                      <circle cx="5" cy="4" r="1.2" /><circle cx="9" cy="4" r="1.2" />
                      <circle cx="5" cy="9" r="1.2" /><circle cx="9" cy="9" r="1.2" />
                      <circle cx="5" cy="14" r="1.2" /><circle cx="9" cy="14" r="1.2" />
                    </svg>
                  </span>
                  <div className="flex gap-1">
                    <button type="button" draggable={false} className="size-8 rounded-lg text-sm hover:bg-[var(--surface-subtle)] disabled:opacity-30" aria-label={`上移${meta.title}`}
                      disabled={locked || idx === 0} onClick={() => setOrder((list) => moveCard(list, key, list[idx - 1]))}>↑</button>
                    <button type="button" draggable={false} className="size-8 rounded-lg text-sm hover:bg-[var(--surface-subtle)] disabled:opacity-30" aria-label={`下移${meta.title}`}
                      disabled={locked || idx + 1 === order.length} onClick={() => setOrder((list) => moveCard(list, key, list[idx + 1]))}>↓</button>
                  </div>
                </div>
              );
            })}
          </div>
          <div className="mt-4 flex flex-wrap items-center justify-between gap-2 border-t pt-3" style={{ borderColor: "var(--border)" }}>
            <label htmlFor="queue-policy" className="text-sm font-medium">导航卡住时</label>
            <Dropdown
              ariaLabel="导航卡住时"
              disabled={locked || retryPlan}
              value={policy}
              className="h-9 rounded-xl px-3 text-sm"
              options={[
                { value: "stop", label: "停止队列（默认）" },
                { value: "retry", label: "重启游戏重试，最多 3 次" },
                { value: "skip", label: "跳过当前任务" },
              ]}
              onChange={(next) => void changePolicy(next as typeof policy)}
            />
          </div>
          <Muted>仅用于已确认的普通弹窗或菜单卡住。账号异常、购买和培训操作不会自动重试或跳过。</Muted>
          <div className="mt-3 flex flex-wrap items-center gap-2">
            {retryPlan && error && cfg && <AccentButton disabled={locked} onClick={() => void save()}>重试保存</AccentButton>}
            {active && <Muted>任务队列正在执行，停止后可修改。</Muted>}
            {error && <p role="alert" className="text-sm" style={{ color: "var(--danger)" }}>{error}</p>}
            {notice && <span role="status" className="text-sm">{notice}</span>}
          </div>
        </Card>
  );
}
